//! Remembers the order of the apps on the dock, also of those that aren't open.

use std::path::PathBuf;

/// Everything an app is known by. Sharing one of them makes it the same app.
type Ids = Vec<String>;

/// Empty until something is moved by hand.
#[derive(Default)]
pub struct Order(Vec<Ids>);

impl Order {
    pub fn load() -> Self {
        let text = path().and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
        Self::parse(&text)
    }

    pub fn save(&self) {
        let Some(path) = path() else { return };
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        // Written next to it first, so that a crash can't leave half a file.
        let new = path.with_extension("new");
        if std::fs::write(&new, self.text()).is_ok() {
            let _ = std::fs::rename(new, path);
        }
    }

    /// An app on each line, with tabs between its ids.
    fn parse(text: &str) -> Self {
        let ids = |line: &str| line.split('\t').map(str::to_string).collect();
        Self(text.lines().filter(|line| !line.is_empty()).map(ids).collect())
    }

    fn text(&self) -> String {
        // Without an id or a program, an app is known by its window, which won't be back.
        let lasting = self.0.iter().filter(|ids| !ids[0].starts_with("HWND("));
        lasting.map(|ids| ids.join("\t") + "\n").collect()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn rank(&self, app: &Ids) -> Option<usize> {
        self.0.iter().position(|known| is_same(known, app))
    }

    /// Where an app that isn't on the dock yet was before, if that's known.
    pub fn place_for(&self, app: &Ids, open: &[Ids]) -> Option<usize> {
        let rank = self.rank(app)?;
        let is_before = |other: &Ids| self.rank(other).is_some_and(|other| other < rank);
        Some(open.iter().rposition(is_before).map_or(0, |last| last + 1))
    }

    /// Takes over the order on the dock after one app was moved. The ones that aren't
    /// there stay next to the same neighbours.
    pub fn moved(&mut self, moved: usize, open: &[Ids]) {
        self.0.retain(|known| !is_same(known, &open[moved]));
        for (index, app) in open.iter().enumerate() {
            let previous = index.checked_sub(1).and_then(|before| self.rank(&open[before]));
            if self.rank(app).is_some_and(|rank| previous.is_none_or(|previous| rank > previous)) {
                continue;
            }
            self.0.retain(|known| !is_same(known, app));
            let place = match index.checked_sub(1) {
                Some(before) => self.rank(&open[before]).map(|rank| rank + 1),
                None => open.iter().find_map(|next| self.rank(next)),
            };
            self.0.insert(place.unwrap_or(self.0.len()), app.clone());
        }
    }
}

fn is_same(one: &Ids, other: &Ids) -> bool {
    one.iter().any(|id| other.contains(id))
}

fn path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Driftglass\\dock.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apps are separated by spaces, and their ids by slashes.
    fn apps(text: &str) -> Vec<Ids> {
        text.split_whitespace().map(|app| app.split('/').map(str::to_string).collect()).collect()
    }

    fn after_move(known: &str, moved: usize, open: &str) -> String {
        let mut order = Order(apps(known));
        order.moved(moved, &apps(open));
        order.0.iter().map(|ids| ids.join("/")).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn closed_apps_keep_their_neighbours() {
        assert_eq!(after_move("", 0, "c a b"), "c a b");
        assert_eq!(after_move("a x c", 0, "c a"), "c a x");
        assert_eq!(after_move("a x c", 1, "c a"), "x c a");
        assert_eq!(after_move("a x b c", 1, "a c b"), "a c x b");
        assert_eq!(after_move("a x", 1, "new a"), "x new a", "one that wasn't known yet");
    }

    #[test]
    fn apps_come_back_where_they_were() {
        let order = Order(apps("a b c"));
        let place = |app: &str, open: &str| order.place_for(&apps(app)[0], &apps(open));
        assert_eq!(place("b", "a c new"), Some(1));
        assert_eq!(place("a", "new c"), Some(0));
        assert_eq!(place("c", "a new"), Some(1), "before the ones that were never moved");
        assert_eq!(place("other", "a c"), None);
    }

    #[test]
    fn any_id_will_do() {
        assert_eq!(after_move("id/a.exe b", 1, "b a.exe"), "b a.exe");
        let order = Order(apps("id/a.exe b"));
        assert_eq!(order.place_for(&apps("a.exe")[0], &apps("b")), Some(0));
    }

    #[test]
    fn remembers_everything_that_lasts() {
        let order = Order(apps("id/a.exe HWND(0x1) b"));
        assert_eq!(Order::parse(&order.text()).0, apps("id/a.exe b"));
    }
}

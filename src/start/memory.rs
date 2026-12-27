//! What the start menu remembers: pinned apps, and how often each was started.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default, Debug, PartialEq)]
pub struct Memory {
    /// Ids, in the order they're shown.
    pub pins: Vec<String>,
    /// Starts from this menu, which Windows doesn't always count.
    pub starts: HashMap<String, u32>,
}

impl Memory {
    pub fn load() -> Self {
        path().and_then(|path| std::fs::read_to_string(path).ok()).map_or_else(Self::default, |text| Self::parse(&text))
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

    pub fn toggle_pin(&mut self, id: &str) {
        match self.pins.iter().position(|pin| pin == id) {
            Some(place) => drop(self.pins.remove(place)),
            None => self.pins.push(id.to_string()),
        }
        self.save();
    }

    pub fn count_start(&mut self, id: &str) {
        *self.starts.entry(id.to_string()).or_default() += 1;
        self.save();
    }

    fn parse(text: &str) -> Self {
        let mut memory = Self::default();
        for line in text.lines() {
            match line.split_once('\t') {
                Some(("pin", id)) => memory.pins.push(id.to_string()),
                Some((count, id)) => {
                    if let Ok(count) = count.parse() {
                        memory.starts.insert(id.to_string(), count);
                    }
                }
                None => {}
            }
        }
        memory
    }

    fn text(&self) -> String {
        let pins = self.pins.iter().map(|id| format!("pin\t{id}\n"));
        let starts = self.starts.iter().map(|(id, count)| format!("{count}\t{id}\n"));
        pins.chain(starts).collect()
    }
}

fn path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Driftglass\\start.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_everything() {
        let mut memory = Memory { pins: vec!["b".into(), "C:\\a b.exe".into()], ..Default::default() };
        memory.starts.insert("b".into(), 7);
        assert_eq!(Memory::parse(&memory.text()), memory);
        assert_eq!(Memory::parse("nonsense\nx\ty\n"), Memory::default());
    }
}

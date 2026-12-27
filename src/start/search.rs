//! What the start menu can find, and what comes first.

use super::calc;
use super::extensions::{Command, Launch};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Its id in Windows' list of apps.
    App(String),
    File(String),
    /// A page in Windows' settings.
    Open(&'static str),
    Power(Power),
    Copy(String),
    Web(String),
    Run(Runner, String),
    /// Goes to an open window, by its handle.
    Window(isize),
    AllApps,
    /// What an extension opens: an address or a path.
    Go(String),
    /// Starts the program of an extension.
    Launch(Launch),
    /// Puts this in the search box.
    Type(String),
}

/// What runs a command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Runner {
    Cmd,
    PowerShell,
    /// None, like the Run dialog in Windows.
    Direct,
}

/// What to look for. Starting with a certain character picks one; they're the same
/// ones as in PowerToys Run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    Everything,
    Command,
    Apps,
    Files,
    Settings,
    Windows,
    Sum,
    Web,
}

pub const PREFIXES: &str = "> run   . apps   ? files   $ settings   < windows";

impl Scope {
    /// Also returns the rest of what was typed.
    pub fn of(query: &str) -> (Self, &str) {
        let query = query.trim();
        // The start of a number, such as .5*3.
        let is_number = query.starts_with('.') && query[1..].starts_with(|c: char| c.is_ascii_digit());
        let prefixes = [
            ("??", Self::Web), // before the shorter one
            ("?", Self::Files),
            (">", Self::Command),
            (".", Self::Apps),
            ("$", Self::Settings),
            ("<", Self::Windows),
            ("=", Self::Sum),
        ];
        let found = prefixes.into_iter().filter(|_| !is_number);
        found
            .filter_map(|(prefix, scope)| Some((scope, query.strip_prefix(prefix)?.trim_start())))
            .next()
            .unwrap_or((Self::Everything, query))
    }

    /// Shown in the search box.
    pub fn name(self) -> &'static str {
        match self {
            Self::Everything => "",
            Self::Command => "Run",
            Self::Apps => "Apps",
            Self::Files => "Files",
            Self::Settings => "Settings",
            Self::Windows => "Open windows",
            Self::Sum => "Calculator",
            Self::Web => "Web",
        }
    }

    /// Shown when there are no results.
    pub fn note(self, rest: &str) -> &'static str {
        match self {
            Self::Command => "Type a command, such as ipconfig",
            Self::Web => "Type what to search the web for",
            Self::Sum => "Type a sum or a conversion, such as 12*7.5 or 5 miles in km",
            _ if rest.is_empty() => "Nothing here",
            _ => "Nothing found",
        }
    }
}

/// What there is to choose from.
#[derive(Clone, Copy, Default)]
pub struct Sources<'a> {
    pub apps: &'a [App],
    pub commands: &'a [Command],
    pub windows: &'a [Entry],
    pub files: &'a [Entry],
}

/// Everything that fits in one scope.
pub fn find_in(scope: Scope, rest: &str, from: Sources) -> Vec<Entry> {
    let Sources { apps, commands: extra, windows, files } = from;
    match scope {
        Scope::Everything => complete(rest, find(rest, apps, extra), files),
        Scope::Command => commands(rest),
        Scope::Files => files.to_vec(),
        Scope::Sum => sum(rest).into_iter().collect(),
        Scope::Web => (!rest.is_empty()).then(|| web(rest)).into_iter().collect(),
        Scope::Apps => {
            let mut found: Vec<_> =
                apps.iter().filter_map(|app| Some((app_score(rest, app)?, app.entry()))).collect();
            found.sort_by_key(|(score, _)| -score);
            tidy(&mut found);
            found.into_iter().map(|(_, entry)| entry).collect()
        }
        Scope::Settings => {
            let mut found: Vec<_> = settings(rest).collect();
            found.sort_by_key(|(score, _)| -score);
            tidy(&mut found);
            found.into_iter().map(|(_, entry)| entry).collect()
        }
        Scope::Windows => {
            let score = |window: &Entry| {
                let by_app = score(rest, &window.detail).map(|score| score - 60);
                if rest.is_empty() { Some(0) } else { score(rest, &window.title).max(by_app) }
            };
            let mut found: Vec<_> =
                windows.iter().filter_map(|window| Some((score(window)?, window.clone()))).collect();
            // Those that fit equally well stay in the order they were used.
            found.sort_by_key(|(score, _)| -score);
            found.into_iter().map(|(_, entry)| entry).collect()
        }
    }
}

fn commands(command: &str) -> Vec<Entry> {
    if command.is_empty() {
        return Vec::new();
    }
    [
        (Runner::Cmd, "Command Prompt", '\u{E756}'),
        (Runner::PowerShell, "PowerShell", '\u{E756}'),
        (Runner::Direct, "Without a console, like Win+R", '\u{E768}'),
    ]
    .map(|(runner, detail, glyph)| Entry {
        title: command.to_string(),
        detail: detail.into(),
        action: Action::Run(runner, command.to_string()),
        icon: Icon::Glyph(glyph),
    })
    .to_vec()
}

fn sum(text: &str) -> Option<Entry> {
    let answer = calc::answer(text)?;
    let action = Action::Copy(answer.clone());
    let icon = Icon::Glyph('\u{E8EF}');
    Some(Entry { title: answer, detail: "Press Enter to copy".into(), action, icon })
}

pub fn web(query: &str) -> Entry {
    Entry {
        title: format!("Search the web for “{query}”"),
        detail: "Opens in your browser".into(),
        action: Action::Web(query.to_string()),
        icon: Icon::Glyph('\u{E774}'),
    }
}

/// Without a query every app fits.
fn app_score(query: &str, app: &App) -> Option<i32> {
    // Often used ones come first among similar matches, but not before better ones.
    let bonus = (30.0 * (1.0 + app.uses as f32).ln()).min(150.0) as i32;
    let score = if query.is_empty() { GUESS + 201 } else { score(query, &app.name)? };
    Some(score + bonus)
}

fn settings(query: &str) -> impl Iterator<Item = (i32, Entry)> {
    SETTINGS.iter().filter_map(move |(name, words, page)| {
        let best = score(query, name).max(score(query, words).map(|score| score - 60));
        let score = if query.is_empty() { GUESS + 201 } else { best? };
        let (title, detail) = (name.to_string(), "Windows settings".into());
        let icon = Icon::Glyph('\u{E713}');
        Some((score, Entry { title, detail, action: Action::Open(page), icon }))
    })
}

/// Drops what doesn't belong in a sorted list.
fn tidy(found: &mut Vec<(i32, Entry)>) {
    // Guesses are only for when nothing really fits.
    if found.first().is_some_and(|(score, _)| *score > GUESS + 200) {
        found.retain(|(score, _)| *score > GUESS + 200);
    }
    // Some apps are in Windows' list twice.
    let mut names = std::collections::HashSet::new();
    found.retain(|(_, entry)| names.insert(entry.title.clone()));
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
}

impl Power {
    /// Would close what's open, so it's asked twice.
    pub fn needs_confirming(self) -> bool {
        matches!(self, Self::SignOut | Self::Restart | Self::ShutDown)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    /// What the shell calls the thing whose icon it is.
    Shell(String),
    Glyph(char),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub title: String,
    pub detail: String,
    pub action: Action,
    pub icon: Icon,
}

#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub name: String,
    /// How often it was started.
    pub uses: u32,
}

impl App {
    pub fn entry(&self) -> Entry {
        Entry {
            title: self.name.clone(),
            detail: "App".into(),
            action: Action::App(self.id.clone()),
            icon: Icon::Shell(format!("shell:AppsFolder\\{}", self.id)),
        }
    }
}

const MOST_APPS: usize = 6;
/// The score of names that only have the right letters somewhere.
const GUESS: i32 = 200;
pub const MOST_ROWS: usize = 9;

/// Everything but files, which take longer. Best first.
fn find(query: &str, apps: &[App], commands: &[Command]) -> Vec<Entry> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(i32, Entry)> =
        apps.iter().filter_map(|app| Some((app_score(query, app)?, app.entry()))).collect();
    for (name, words, power, glyph) in POWER {
        let best = score(query, name).max(score(query, words).map(|score| score - 60));
        if let Some(score) = best {
            let action = Action::Power(*power);
            let (title, detail) = (name.to_string(), "Power".into());
            found.push((score - 20, Entry { title, detail, action, icon: Icon::Glyph(*glyph) }));
        }
    }
    found.extend(commands.iter().filter_map(|command| Some((command.score(query)?, command.entry()))));
    found.extend(settings(query).map(|(score, entry)| (score - 80, entry)));
    found.sort_by_key(|(score, _)| -score);
    tidy(&mut found);
    let found = found.into_iter().map(|(_, entry)| entry).take(MOST_APPS);
    sum(query).into_iter().chain(found).collect()
}

/// Adds what was found on the PC, and the web as a last resort.
fn complete(query: &str, mut entries: Vec<Entry>, files: &[Entry]) -> Vec<Entry> {
    entries.extend(files.iter().take(MOST_ROWS - 1 - entries.len().min(MOST_ROWS - 1)).cloned());
    entries.push(web(query));
    entries
}

/// How well a name fits, or `None` if it doesn't.
pub fn score(query: &str, name: &str) -> Option<i32> {
    let (query, name) = (query.to_lowercase(), name.to_lowercase());
    if query.is_empty() {
        return None;
    }
    let is_break = |c: char| !c.is_alphanumeric();
    let words: Vec<&str> = name.split(is_break).filter(|word| !word.is_empty()).collect();
    let length = name.chars().count() as i32;
    if name == query {
        return Some(1100);
    }
    if name.starts_with(&query) {
        return Some(1000 - length);
    }
    // Every word that was typed starts a word of the name, in any order.
    let mut typed = query.split(is_break).filter(|word| !word.is_empty()).peekable();
    if typed.peek().is_some() && typed.all(|part| words.iter().any(|word| word.starts_with(part))) {
        return Some(800 - length);
    }
    let initials: String = words.iter().filter_map(|word| word.chars().next()).collect();
    if query.len() > 1 && initials.starts_with(&query) {
        return Some(700 - length);
    }
    if name.contains(&query) {
        return Some(500 - length);
    }
    // The letters in the right order, for typing quickly: "ffox".
    let mut letters = name.chars();
    let first_fits = name.starts_with(query.chars().next()?);
    let in_order = first_fits && query.chars().count() > 2 && query.chars().all(|c| letters.any(|n| n == c));
    in_order.then_some(GUESS - length)
}

/// Name, other words to find it by, and its icon.
const POWER: &[(&str, &str, Power, char)] = &[
    ("Shut down", "power off turn off shutdown", Power::ShutDown, '\u{E7E8}'),
    ("Restart", "power reboot", Power::Restart, '\u{E72C}'),
    ("Sleep", "power suspend", Power::Sleep, '\u{E708}'),
    ("Lock", "power screen", Power::Lock, '\u{E72E}'),
    ("Sign out", "power log off logout", Power::SignOut, '\u{F3B1}'),
];

const SETTINGS: &[(&str, &str, &str)] = &[
    ("Settings", "windows preferences options", "ms-settings:"),
    ("Display", "screen resolution monitor scale refresh hdr", "ms-settings:display"),
    ("Night light", "blue warm colours", "ms-settings:nightlight"),
    ("Sound", "audio volume speakers output microphone", "ms-settings:sound"),
    ("Notifications", "do not disturb alerts", "ms-settings:notifications"),
    ("Power and battery", "energy screen timeout", "ms-settings:powersleep"),
    ("Storage", "disk space cleanup", "ms-settings:storagesense"),
    ("Multitasking", "snap windows desktops", "ms-settings:multitasking"),
    ("Clipboard", "history copy paste", "ms-settings:clipboard"),
    ("About this PC", "system specifications name version processor ram", "ms-settings:about"),
    ("Bluetooth and devices", "pair headphones", "ms-settings:bluetooth"),
    ("Printers and scanners", "print", "ms-settings:printers"),
    ("Mouse", "pointer speed scroll", "ms-settings:mousetouchpad"),
    ("Typing", "keyboard autocorrect", "ms-settings:typing"),
    ("USB", "", "ms-settings:usb"),
    ("Network and internet", "ethernet connection ip", "ms-settings:network-status"),
    ("Wi-Fi", "wifi wireless network", "ms-settings:network-wifi"),
    ("VPN", "network", "ms-settings:network-vpn"),
    ("Mobile hotspot", "tethering share", "ms-settings:network-mobilehotspot"),
    ("Proxy", "network", "ms-settings:network-proxy"),
    ("Background", "wallpaper desktop picture", "ms-settings:personalization-background"),
    ("Colours", "colors accent dark light mode transparency", "ms-settings:colors"),
    ("Themes", "personalisation", "ms-settings:themes"),
    ("Lock screen", "personalisation", "ms-settings:lockscreen"),
    ("Fonts", "typeface", "ms-settings:fonts"),
    ("Installed apps", "uninstall remove programs", "ms-settings:appsfeatures"),
    ("Default apps", "browser file types open with", "ms-settings:defaultapps"),
    ("Startup apps", "login boot autostart", "ms-settings:startupapps"),
    ("Optional features", "", "ms-settings:optionalfeatures"),
    ("Your account", "user profile picture", "ms-settings:yourinfo"),
    ("Sign-in options", "password pin fingerprint face hello", "ms-settings:signinoptions"),
    ("Date and time", "clock time zone", "ms-settings:dateandtime"),
    ("Language and region", "locale format keyboard layout", "ms-settings:regionlanguage"),
    ("Game Mode", "gaming", "ms-settings:gaming-gamemode"),
    ("Accessibility", "ease of access", "ms-settings:easeofaccess"),
    ("Text size", "accessibility bigger", "ms-settings:easeofaccess-display"),
    ("Magnifier", "accessibility zoom", "ms-settings:easeofaccess-magnifier"),
    ("Location privacy", "permissions", "ms-settings:privacy-location"),
    ("Camera privacy", "webcam permissions", "ms-settings:privacy-webcam"),
    ("Microphone privacy", "permissions", "ms-settings:privacy-microphone"),
    ("Windows Update", "updates check", "ms-settings:windowsupdate"),
    ("Recovery", "reset pc restore", "ms-settings:recovery"),
    ("Troubleshoot", "problems fix", "ms-settings:troubleshoot"),
    ("Activation", "product key licence", "ms-settings:activation"),
    ("For developers", "developer mode", "ms-settings:developers"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, uses: u32) -> App {
        App { id: name.to_lowercase(), name: name.into(), uses }
    }
    fn titles(query: &str, apps: &[App]) -> Vec<String> {
        find(query, apps, &[]).into_iter().map(|entry| entry.title).collect()
    }

    #[test]
    fn finds_apps_the_way_people_type() {
        let apps = [
            app("Firefox", 90),
            app("Visual Studio Code", 5),
            app("File Explorer", 0),
            app("Microsoft Word", 0),
            app("WordPad", 0),
        ];
        assert_eq!(titles("fire", &apps)[0], "Firefox");
        assert_eq!(titles("vsc", &apps)[0], "Visual Studio Code");
        assert_eq!(titles("code", &apps)[0], "Visual Studio Code");
        assert_eq!(titles("ffox", &apps)[0], "Firefox");
        assert_eq!(titles("fire", &[&apps[..], &[app("Firefox", 0)]].concat()), ["Firefox"]);
        assert_eq!(titles("exp file", &apps)[0], "File Explorer");
        assert_eq!(titles("word", &apps)[..2], ["WordPad", "Microsoft Word"]);
        assert!(titles("zzz", &apps).is_empty());
    }

    #[test]
    fn use_only_decides_between_similar_matches() {
        let apps = [app("Paint", 0), app("Pain tracker", 500), app("Old paint", 5000)];
        assert_eq!(titles("pain", &apps)[..2], ["Pain tracker", "Paint"]);
        assert_eq!(titles("paint", &apps)[0], "Paint");
    }

    #[test]
    fn finds_settings_power_and_sums() {
        assert_eq!(titles("wallpaper", &[])[0], "Background");
        assert_eq!(titles("reboot", &[])[0], "Restart");
        assert_eq!(titles("power", &[]).len(), MOST_APPS);
        assert_eq!(titles("6*7", &[]), ["42"]);
    }

    #[test]
    fn the_web_is_always_last_and_there_is_room_for_it() {
        let files = vec![app("a", 0).entry(); 20];
        let entries = complete("a", find("a", &vec![app("abc", 0); 10], &[]), &files);
        assert_eq!(entries.len(), MOST_ROWS);
        assert_eq!(entries.last().unwrap().action, Action::Web("a".into()));
    }

    #[test]
    fn prefixes_pick_what_to_look_for() {
        assert_eq!(Scope::of("> ping 1.1.1.1"), (Scope::Command, "ping 1.1.1.1"));
        assert_eq!(Scope::of(".fire"), (Scope::Apps, "fire"));
        assert_eq!(Scope::of("?tax"), (Scope::Files, "tax"));
        assert_eq!(Scope::of("?? tax"), (Scope::Web, "tax"));
        assert_eq!(Scope::of("="), (Scope::Sum, ""));
        assert_eq!(Scope::of(".5*4"), (Scope::Everything, ".5*4"));
        assert_eq!(Scope::of(" c++ "), (Scope::Everything, "c++"));
    }

    #[test]
    fn a_scope_has_only_its_own_kind() {
        let apps = [app("Display Tool", 0), app("Firefox", 3), app("Paint", 0)];
        let window = |title: &str, detail: &str| Entry { detail: detail.into(), ..app(title, 0).entry() };
        let windows = [window("Inbox", "Firefox"), window("Display notes", "Notepad")];
        let titles = |query: &str| -> Vec<String> {
            let (scope, rest) = Scope::of(query);
            let from = Sources { apps: &apps, windows: &windows, ..Default::default() };
            find_in(scope, rest, from).into_iter().map(|entry| entry.title).collect()
        };
        assert_eq!(titles(".disp"), ["Display Tool"]);
        assert_eq!(titles("."), ["Firefox", "Display Tool", "Paint"]);
        assert_eq!(titles("$display")[0], "Display");
        assert_eq!(titles("$").len(), SETTINGS.len());
        assert_eq!(titles("<"), ["Inbox", "Display notes"]);
        assert_eq!(titles("<fire"), ["Inbox"]);
        assert_eq!(titles("=6*7"), ["42"]);
        assert_eq!(titles(">dir").len(), 3);
        for empty in [">", "=", "??", "=hello", ".zzz"] {
            assert!(titles(empty).is_empty(), "{empty}");
        }
    }
}

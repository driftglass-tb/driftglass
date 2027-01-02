//! Extensions for the start menu: folders with an `extension.json` that adds commands.
//!
//! A command opens something, runs a program or copies text. It can have a keyword, for
//! passing on what's typed after it, and its program can answer with results of its own.
//! It can also have widgets, which are cards, and programs that get the data for them.
//! They're off until they're turned on in the settings, because they can run programs.
//! See `docs/extensions.md`.

use super::act;
use super::search::{Action, Entry, Icon, score};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use windows::Data::Json::{JsonArray, JsonObject, JsonValueType};
use windows::core::HSTRING;

pub const MANIFEST: &str = "extension.json";
/// What the toolkit for widgets is called. It's in the catalog for versions that don't have it.
pub const TOOLKIT: &str = "widget-toolkit";
const PUZZLE: char = '\u{EA86}';
/// Programs that take longer than this are stopped.
const LONGEST: Duration = Duration::from_secs(10);
/// Typing goes on for this long before a program is started for it.
const PAUSE: Duration = Duration::from_millis(120);
const MOST_OUTPUT: u64 = 1 << 20;
const MOST_RESULTS: usize = 100;
/// Searches the web. Extensions can use it as a keyword, to add to that.
const WEB: &str = "??";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Default)]
pub struct Extension {
    /// The name of its folder.
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub author: String,
    pub enabled: bool,
    pub commands: Vec<Command>,
    /// Extra features, which are off until they're turned on.
    pub settings: Vec<Setting>,
    pub widgets: Vec<Widget>,
    providers: Vec<Provider>,
    /// What's wrong with its file, for whoever is writing it.
    pub errors: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Setting {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub on: bool,
}

#[derive(Debug, PartialEq)]
pub struct Widget {
    pub id: String,
    pub title: String,
    pub detail: String,
    /// The file of its card.
    pub card: PathBuf,
}

/// A program that prints data for the widgets, as JSON.
#[derive(Debug, PartialEq)]
struct Provider {
    id: String,
    does: Does,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// Stays the same between runs, for pins.
    pub id: String,
    pub title: String,
    detail: String,
    words: String,
    /// Empty if it has none.
    pub keyword: String,
    icon: Icon,
    does: Does,
    /// The setting it belongs to, if it's not always there.
    when: String,
    folder: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
enum Does {
    Open(String),
    Run { program: String, arguments: Vec<String>, console: bool, results: bool, settings: String },
    Copy(String),
    Type(String),
}

/// A program that's ready to start.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    program: String,
    arguments: Vec<String>,
    console: bool,
    folder: PathBuf,
    query: String,
    /// The ids of the settings that are on, with spaces between them.
    settings: String,
}

// ---------------------------------------------------------------- finding them

pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Driftglass\\extensions"))
}

/// Every extension there is, by name.
pub fn all() -> Vec<Extension> {
    folder().map(|folder| all_in(&folder)).unwrap_or_default()
}

/// The commands of those that are turned on, and of the toolkit for widgets.
pub fn commands() -> Vec<Command> {
    // It was an extension before, which does the same with Node.js.
    let others = all().into_iter().filter(|extension| extension.enabled && extension.id != TOOLKIT);
    others.chain(toolkit()).flat_map(Extension::active).collect()
}

/// Part of Driftglass, and the Start menu can use it like any other.
fn toolkit() -> Option<Extension> {
    let program = std::env::current_exe().ok()?;
    let manifest = include_str!("../toolkit/extension.json").replace("PROGRAM", program.file_name()?.to_str()?);
    Some(Extension::parse(TOOLKIT, program.parent()?, &manifest))
}

/// The card of a widget, by the id of its extension and its own.
pub fn card(extension: &str, widget: &str) -> Result<PathBuf, String> {
    let widgets = turned_on(extension)?.widgets;
    let widget = widgets.into_iter().find(|other| other.id == widget);
    widget.map(|widget| widget.card).ok_or("That widget is gone.".into())
}

/// The program of a provider, ready to start.
pub fn provider(extension: &str, provider: &str) -> Result<Launch, String> {
    let folder = folder().unwrap_or_default().join(extension);
    let providers = turned_on(extension)?.providers;
    let found = providers.iter().find(|other| other.id == provider);
    match found.map(|provider| provider.does.action(&folder, Some(""))) {
        Some(Action::Launch(launch)) => Ok(launch),
        _ => Err(format!("The extension has no provider called “{provider}”.")),
    }
}

fn turned_on(id: &str) -> Result<Extension, String> {
    let extension = all().into_iter().find(|extension| extension.id == id && extension.enabled);
    extension.ok_or(format!("The extension “{id}” isn’t there, or it’s turned off."))
}

pub fn all_in(folder: &Path) -> Vec<Extension> {
    let enabled = enabled_in(folder);
    let folders = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<Extension> = folders
        .filter_map(|entry| {
            let text = std::fs::read_to_string(entry.path().join(MANIFEST)).ok()?;
            let id = entry.file_name().into_string().ok()?;
            let mut extension = Extension::parse(&id, &entry.path(), &text);
            extension.enabled = enabled.contains(&id);
            for setting in &mut extension.settings {
                setting.on = enabled.contains(&line_of(&id, &setting.id));
            }
            extension.pass_settings();
            Some(extension)
        })
        .collect();
    all.sort_by_cached_key(|extension| extension.name.to_lowercase());
    all
}

/// How a setting that's on is remembered. No folder can have a colon in its name.
fn line_of(id: &str, setting: &str) -> String {
    format!("{id}:{setting}")
}

/// One id on each line, or that of an extension and one of its settings.
fn enabled_in(folder: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(folder.join("enabled.txt")).unwrap_or_default();
    text.lines().filter(|line| !line.is_empty()).map(str::to_string).collect()
}

pub fn set_enabled(id: &str, on: bool) -> Result<(), String> {
    let folder = folder().ok_or("There's no folder for extensions.")?;
    set_enabled_in(&folder, id, on)
}

pub fn set_enabled_in(folder: &Path, id: &str, on: bool) -> Result<(), String> {
    if on && !all_in(folder).iter().any(|extension| extension.id == id) {
        return Err("That extension is gone.".into());
    }
    let mut enabled = enabled_in(folder);
    enabled.retain(|other| other != id);
    if on {
        enabled.push(id.to_string());
    }
    save_enabled(folder, &enabled)
}

pub fn set_setting(id: &str, setting: &str, on: bool) -> Result<(), String> {
    let folder = folder().ok_or("There's no folder for extensions.")?;
    set_setting_in(&folder, id, setting, on)
}

fn set_setting_in(folder: &Path, id: &str, setting: &str, on: bool) -> Result<(), String> {
    let all = all_in(folder);
    let extension = all.iter().find(|extension| extension.id == id).ok_or("That extension is gone.")?;
    if !extension.settings.iter().any(|other| other.id == setting) {
        return Err("That setting is gone.".into());
    }
    let line = line_of(id, setting);
    let mut enabled = enabled_in(folder);
    enabled.retain(|other| *other != line);
    if on {
        enabled.push(line);
    }
    save_enabled(folder, &enabled)
}

/// Turns it off with all its settings, so that it starts afresh if it ever comes back.
pub fn forget_in(folder: &Path, id: &str) -> Result<(), String> {
    let mut enabled = enabled_in(folder);
    let settings = line_of(id, "");
    enabled.retain(|line| line != id && !line.starts_with(&settings));
    save_enabled(folder, &enabled)
}

fn save_enabled(folder: &Path, enabled: &[String]) -> Result<(), String> {
    // Written next to it first, so that a crash can't leave half a file.
    let (path, new) = (folder.join("enabled.txt"), folder.join("enabled.new"));
    std::fs::write(&new, enabled.join("\n"))
        .and_then(|()| std::fs::rename(new, path))
        .map_err(|error| error.to_string())
}

/// Makes a working example to start from, turned on. Returns its id.
pub fn create(name: &str) -> Result<String, String> {
    let folder = folder().ok_or("There's no folder for extensions.")?;
    create_in(&folder, name)
}

fn create_in(folder: &Path, name: &str) -> Result<String, String> {
    let is_fine = |c: &char| c.is_alphanumeric() || " -_".contains(*c);
    let name: String = name.chars().filter(is_fine).take(40).collect();
    let name = name.trim();
    if name.is_empty() {
        return Err("Give it a name with letters or numbers.".into());
    }
    let id = name.to_lowercase().replace(' ', "-");
    let own = folder.join(&id);
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    // Fails for what's already there, and for names that Windows keeps for itself.
    std::fs::create_dir(&own).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => "There's already an extension with that name.".into(),
        _ => error.to_string(),
    })?;
    let manifest = include_str!("template/extension.json").replace("NAME", name);
    std::fs::write(own.join(MANIFEST), manifest)
        .and_then(|()| std::fs::write(own.join("results.ps1"), include_str!("template/results.ps1")))
        .map_err(|error| error.to_string())?;
    set_enabled_in(folder, &id, true)?;
    Ok(id)
}

/// Shows the folder of one, or the one they're all in.
pub fn show_folder(id: &str) -> Result<(), String> {
    let mut path = folder().ok_or("There's no folder for extensions.")?;
    if id.is_empty() {
        std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
    } else if all().iter().any(|extension| extension.id == id) {
        path.push(id);
    } else {
        return Err("That extension is gone.".into());
    }
    act::open(path.to_string_lossy().into_owned(), false);
    Ok(())
}

// ---------------------------------------------------------------- reading them

fn text(json: &JsonObject, name: &str) -> String {
    json.GetNamedString(&HSTRING::from(name)).map(|text| text.to_string()).unwrap_or_default()
}

/// The things in the list called `name`, each with an id of its own.
fn read_list<T>(
    json: &JsonObject,
    (name, what): (&str, &str),
    errors: &mut Vec<String>,
    parse: impl Fn(String, &JsonObject) -> Result<T, String>,
) -> Vec<T> {
    let mut ids = Vec::new();
    let mut read = Vec::new();
    for (index, item) in objects(&json.GetNamedArray(&HSTRING::from(name)).ok()).enumerate() {
        let parsed = item.ok_or("isn't an object".to_string()).and_then(|json| {
            let id = text(&json, "id");
            let is_fine = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
            if id.is_empty() || !id.chars().all(is_fine) {
                return Err("needs an id of small letters, digits and hyphens".into());
            }
            if ids.contains(&id) {
                return Err("has the id of another one".into());
            }
            let parsed = parse(id.clone(), &json)?;
            ids.push(id);
            Ok(parsed)
        });
        match parsed {
            Ok(item) => read.push(item),
            Err(error) => errors.push(format!("{what} {} {error}.", index + 1)),
        }
    }
    read
}

fn title(json: &JsonObject) -> Result<String, String> {
    let title = text(json, "title");
    if title.trim().is_empty() || title.contains(char::is_control) {
        return Err("needs a title of one line".into());
    }
    Ok(title)
}

fn flag(json: &JsonObject, name: &str) -> bool {
    json.GetNamedBoolean(&HSTRING::from(name)).unwrap_or(false)
}

impl Extension {
    fn parse(id: &str, folder: &Path, json: &str) -> Self {
        let mut extension = Self { id: id.into(), name: id.into(), ..Self::default() };
        // Some editors put a mark at the start.
        let Ok(json) = JsonObject::Parse(&HSTRING::from(json.trim_start_matches('\u{feff}'))) else {
            extension.errors.push(format!("{MANIFEST} isn't valid JSON. Look for a missing comma or quote."));
            return extension;
        };
        let name = text(&json, "name");
        if !name.is_empty() {
            extension.name = name;
        }
        extension.description = text(&json, "description");
        extension.version = text(&json, "version");
        extension.author = text(&json, "author");
        let icon = icon(&text(&json, "icon"), folder).unwrap_or(Icon::Glyph(PUZZLE));

        let errors = &mut extension.errors;
        extension.settings = read_list(&json, ("settings", "Setting"), errors, |id, json| {
            Ok(Setting { id, title: title(json)?, detail: text(json, "detail"), on: false })
        });
        extension.widgets = read_list(&json, ("widgets", "Widget"), errors, |id, json| {
            let card = folder.join(text(json, "card"));
            if !card.is_file() {
                return Err("needs a card, which is a file in the folder".into());
            }
            Ok(Widget { id, title: title(json)?, detail: text(json, "detail"), card })
        });
        extension.providers = read_list(&json, ("providers", "Provider"), errors, |id, json| {
            match Does::parse(json)? {
                Some(does @ Does::Run { .. }) => Ok(Provider { id, does }),
                _ => Err("needs a program to run".into()),
            }
        });

        let commands = json.GetNamedArray(&HSTRING::from("commands")).ok();
        for (index, command) in objects(&commands).enumerate() {
            let command = command.ok_or("isn't an object".to_string());
            let command = command.and_then(|json| Command::parse(&json, folder, &extension.name, &icon));
            match command {
                Ok(command) if !command.when.is_empty() && !extension.has_setting(&command.when) => {
                    let when = command.when;
                    extension.errors.push(format!("Command {} needs a setting called {when}.", index + 1));
                }
                Ok(mut command) => {
                    command.id = format!("extension:{id}/{}", command.title);
                    extension.commands.push(command);
                }
                Err(error) => extension.errors.push(format!("Command {} {error}.", index + 1)),
            }
        }
        if extension.commands.is_empty() && extension.widgets.is_empty() && extension.errors.is_empty() {
            extension.errors.push("It has no commands or widgets yet.".into());
        }
        extension
    }

    fn has_setting(&self, id: &str) -> bool {
        self.settings.iter().any(|setting| setting.id == id)
    }

    /// Tells its programs which settings are on.
    fn pass_settings(&mut self) {
        let on: Vec<&str> =
            self.settings.iter().filter(|setting| setting.on).map(|setting| setting.id.as_str()).collect();
        let on = on.join(" ");
        let commands = self.commands.iter_mut().map(|command| &mut command.does);
        for does in commands.chain(self.providers.iter_mut().map(|provider| &mut provider.does)) {
            if let Does::Run { settings, .. } = does {
                settings.clone_from(&on);
            }
        }
    }

    /// Its commands, without those of settings that are off.
    fn active(self) -> Vec<Command> {
        let Self { commands, settings, .. } = self;
        let is_on = |id: &str| settings.iter().any(|setting| setting.on && setting.id == id);
        commands.into_iter().filter(|command| command.when.is_empty() || is_on(&command.when)).collect()
    }

    /// Whether it starts programs, rather than only opening or copying things.
    #[cfg(test)]
    pub fn runs_programs(&self) -> bool {
        let is_program = |command: &Command| matches!(command.does, Does::Run { .. });
        !self.providers.is_empty() || self.commands.iter().any(is_program)
    }
}

/// `None` for those that are something else.
fn objects(array: &Option<JsonArray>) -> impl Iterator<Item = Option<JsonObject>> {
    let size = array.as_ref().and_then(|array| array.Size().ok()).unwrap_or(0);
    (0..size).map(move |index| array.as_ref()?.GetObjectAt(index).ok())
}

impl Command {
    fn parse(json: &JsonObject, folder: &Path, detail: &str, usual: &Icon) -> Result<Self, String> {
        let title = title(json)?;
        let keyword = text(json, "keyword");
        if keyword.contains(char::is_whitespace) {
            return Err("has a space in its keyword".into());
        }
        let does = Does::parse(json)?.ok_or("needs open, run, copy or type")?;
        if keyword.is_empty() && matches!(does, Does::Run { results: true, .. }) {
            return Err("needs a keyword to show results".into());
        }
        let own = text(json, "detail");
        Ok(Self {
            id: String::new(),
            title,
            detail: if own.is_empty() { detail.into() } else { own },
            words: text(json, "words"),
            keyword,
            icon: icon(&text(json, "icon"), folder).unwrap_or(usual.clone()),
            does,
            when: text(json, "when"),
            folder: folder.to_path_buf(),
        })
    }

    /// How it's found by its name, and how it's pinned.
    pub fn entry(&self) -> Entry {
        let action = if self.keyword.is_empty() {
            self.does.action(&self.folder, Some(""))
        } else {
            // It wants something typed first.
            Action::Type(format!("{} ", self.keyword))
        };
        Entry {
            title: self.title.replace("{query}", "…"),
            detail: if self.keyword.is_empty() {
                self.detail.clone()
            } else {
                format!("{}  ·  {}", self.keyword, self.detail)
            },
            action,
            icon: self.icon.clone(),
        }
    }

    pub fn score(&self, query: &str) -> Option<i32> {
        let by_words = score(query, &self.words).map(|score| score - 60);
        let is_keyword = self.keyword.eq_ignore_ascii_case(query);
        let by_keyword = (!self.keyword.is_empty() && is_keyword).then_some(1200);
        score(query, &self.title.replace("{query}", "")).max(by_words).max(by_keyword)
    }

    /// With what was typed after its keyword. `None` if its program has to be asked.
    fn answer(&self, query: &str) -> Option<Entry> {
        if self.launch(query).is_some() {
            return None;
        }
        if query.is_empty() {
            return Some(self.entry());
        }
        Some(Entry {
            title: self.title.replace("{query}", query),
            action: self.does.action(&self.folder, Some(query)),
            detail: self.detail.clone(),
            icon: self.icon.clone(),
        })
    }

    /// The program that has the results, if there is one.
    fn launch(&self, query: &str) -> Option<Launch> {
        let Does::Run { results: true, .. } = self.does else { return None };
        match self.does.action(&self.folder, Some(query)) {
            Action::Launch(launch) => Some(launch),
            _ => None,
        }
    }
}

impl Does {
    fn parse(json: &JsonObject) -> Result<Option<Self>, String> {
        let [open, run, copy, typed] = ["open", "run", "copy", "type"].map(|name| text(json, name));
        Ok(Some(if !open.is_empty() {
            Self::Open(open)
        } else if !run.is_empty() {
            let mut arguments = Vec::new();
            if let Ok(list) = json.GetNamedArray(&HSTRING::from("arguments")) {
                for index in 0..list.Size().unwrap_or(0) {
                    let argument = list.GetStringAt(index).map_err(|_| "has an argument that isn't text")?;
                    arguments.push(argument.to_string());
                }
            } else if json.HasKey(&HSTRING::from("arguments")).unwrap_or(false) {
                return Err("needs a list for its arguments".into());
            }
            Self::Run { program: run, arguments, console: flag(json, "console"), results: flag(json, "results"), settings: String::new() }
        } else if !copy.is_empty() {
            Self::Copy(copy)
        } else if !typed.is_empty() {
            Self::Type(typed)
        } else {
            return Ok(None);
        }))
    }

    /// Fills in `{query}`, `{folder}` and variables such as `%APPDATA%`. Without a query
    /// everything is used as it is, for results that a program already filled in.
    fn action(&self, folder: &Path, query: Option<&str>) -> Action {
        // The query goes in last, so that nothing in it is filled in again.
        let ready = |text: &str| match query {
            Some(_) => act::expand(text).replace("{folder}", &folder.to_string_lossy()),
            None => text.to_string(),
        };
        let fill = |text: &str| match query {
            Some(query) => ready(text).replace("{query}", query),
            None => text.to_string(),
        };
        match self {
            Self::Open(target) => {
                let target = ready(target);
                let is_address = is_address(&target);
                let query = query.map(|query| if is_address { act::escape(query) } else { query.into() });
                let target = match query {
                    Some(query) => target.replace("{query}", &query),
                    None => target,
                };
                Action::Go(if is_address { target } else { inside(folder, &target) })
            }
            Self::Run { program, arguments, console, settings, .. } => Action::Launch(Launch {
                program: inside(folder, &fill(program)),
                arguments: arguments.iter().map(|argument| fill(argument)).collect(),
                console: *console,
                folder: folder.to_path_buf(),
                query: query.unwrap_or_default().to_string(),
                settings: settings.clone(),
            }),
            Self::Copy(text) => Action::Copy(match query {
                Some(query) => text.replace("{query}", query),
                None => text.clone(),
            }),
            Self::Type(text) => Action::Type(text.clone()),
        }
    }
}

/// Such as `https:` or `ms-settings:`, but not `C:`.
fn is_address(target: &str) -> bool {
    target.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// The full path if it's a file of the extension.
fn inside(folder: &Path, name: &str) -> String {
    let own = folder.join(name);
    if !name.is_empty() && own.exists() { own.to_string_lossy().into_owned() } else { name.into() }
}

/// A character of Segoe Fluent Icons by its code, or an .ico or .exe in the folder.
fn icon(text: &str, folder: &Path) -> Option<Icon> {
    if text.is_empty() {
        return None;
    }
    let mut letters = text.chars();
    if let (Some(letter), None) = (letters.next(), letters.next()) {
        return Some(Icon::Glyph(letter));
    }
    let path = folder.join(text);
    if path.is_file() {
        return Some(Icon::Shell(path.to_string_lossy().into_owned()));
    }
    u32::from_str_radix(text, 16).ok().and_then(char::from_u32).map(Icon::Glyph)
}

// ---------------------------------------------------------------- keywords

/// What was typed after a keyword.
pub struct Asked {
    /// From commands that only fill it in.
    pub entries: Vec<Entry>,
    /// Programs to ask for more.
    pub launches: Vec<Launch>,
}

/// `None` if this doesn't start with a keyword and a space, or with `??`.
pub fn asked(commands: &[Command], typed: &str) -> Option<Asked> {
    let typed = typed.trim_start();
    // Like the other signs, this one doesn't need a space.
    let (keyword, query) = match typed.strip_prefix(WEB) {
        Some(query) => (WEB, query),
        None => typed.split_once(' ')?,
    };
    let query = query.trim();
    let fits = |command: &&Command| !command.keyword.is_empty() && command.keyword.eq_ignore_ascii_case(keyword);
    let fitting: Vec<&Command> = commands.iter().filter(fits).collect();
    (!fitting.is_empty()).then(|| Asked {
        entries: fitting.iter().filter_map(|command| command.answer(query)).collect(),
        launches: fitting.iter().filter_map(|command| command.launch(query)).collect(),
    })
}

// ---------------------------------------------------------------- running them

impl Launch {
    fn process(&self) -> Process {
        let is_script = self.program.to_lowercase().ends_with(".ps1");
        let mut process = Process::new(if is_script { "powershell.exe" } else { &self.program });
        if is_script {
            process.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &self.program]);
        }
        process.args(&self.arguments).current_dir(&self.folder).env("DRIFTGLASS_QUERY", &self.query);
        process.env("DRIFTGLASS_SETTINGS", &self.settings);
        process.creation_flags(if self.console { 0 } else { CREATE_NO_WINDOW });
        process
    }

    pub fn start(&self) -> Result<(), String> {
        let mut process = self.process();
        if !self.console {
            process.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        }
        process.spawn().map(drop).map_err(|error| format!("Could not run {}: {error}", self.program))
    }

    /// What it prints.
    pub fn data(&self) -> Result<String, String> {
        self.output(|| true).map(Option::unwrap_or_default)
    }

    /// Asks it for results. Stops when they're no longer wanted, and is empty then.
    pub fn results(&self, is_wanted: impl Fn() -> bool) -> Vec<Entry> {
        if is_wanted() {
            std::thread::sleep(PAUSE);
        }
        if !is_wanted() {
            return Vec::new();
        }
        match self.output(is_wanted).and_then(|output| match output {
            Some(output) => read_results(&output, &self.folder),
            None => Ok(Vec::new()),
        }) {
            Ok(mut entries) => {
                for entry in &mut entries {
                    if let Action::Launch(launch) = &mut entry.action {
                        launch.settings.clone_from(&self.settings);
                    }
                }
                entries
            }
            Err(error) => vec![Entry {
                title: error.clone(),
                detail: "Enter copies this".into(),
                action: Action::Copy(error),
                icon: Icon::Glyph('\u{E783}'),
            }],
        }
    }

    /// `None` if it was stopped because nobody is waiting for it.
    fn output(&self, is_wanted: impl Fn() -> bool) -> Result<Option<String>, String> {
        let mut process = self.process();
        process.creation_flags(CREATE_NO_WINDOW);
        process.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child =
            process.spawn().map_err(|error| format!("Could not run {}: {error}", self.program))?;
        let output = read_all(child.stdout.take());
        let errors = read_all(child.stderr.take());
        let since = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Err(error) => return Err(error.to_string()),
                Ok(None) => {}
            }
            let is_late = since.elapsed() > LONGEST;
            if is_late || !is_wanted() {
                let _ = child.kill();
                let _ = child.wait();
                return if is_late { Err("The extension took too long.".into()) } else { Ok(None) };
            }
            std::thread::sleep(Duration::from_millis(15));
        };
        // Something it started may keep these open, so this doesn't wait for long.
        let text = |from: Receiver<String>| from.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
        let output = text(output);
        if status.success() {
            return Ok(Some(output));
        }
        let errors = text(errors);
        let mut lines = errors.lines().map(str::trim).filter(|line| !line.is_empty());
        // Python says it at the end, and most others at the start.
        let is_python = errors.trim_start().starts_with("Traceback");
        let line = if is_python { lines.next_back() } else { lines.next() };
        Err(line.map_or_else(|| format!("The extension stopped with {status}."), str::to_string))
    }
}

fn read_all(from: Option<impl Read + Send + 'static>) -> Receiver<String> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(from) = from {
            let _ = from.take(MOST_OUTPUT).read_to_end(&mut bytes);
        }
        let _ = sender.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    receiver
}

/// A list of results, or an object that has one.
fn read_results(output: &str, folder: &Path) -> Result<Vec<Entry>, String> {
    let output = output.trim_start_matches('\u{feff}').trim();
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let json = HSTRING::from(output);
    let list = JsonArray::Parse(&json)
        .or_else(|_| JsonObject::Parse(&json)?.GetNamedArray(&HSTRING::from("results")))
        .map_err(|_| "The extension didn't answer with a JSON list of results.")?;
    let mut entries = Vec::new();
    for index in 0..list.Size().unwrap_or(0).min(MOST_RESULTS as u32) {
        let Ok(value) = list.GetAt(index) else { continue };
        let (title, detail, does, own) = match value.ValueType() {
            Ok(JsonValueType::String) => {
                (value.GetString().unwrap_or_default().to_string(), String::new(), None, None)
            }
            Ok(JsonValueType::Object) => {
                let json = value.GetObject().map_err(|error| error.message())?;
                let does = Does::parse(&json).map_err(|error| format!("Result {} {error}.", index + 1))?;
                (text(&json, "title"), text(&json, "detail"), does, icon(&text(&json, "icon"), folder))
            }
            _ => continue,
        };
        if title.is_empty() {
            continue;
        }
        // One that does nothing is an answer, and those are useful to copy.
        let action = does.map_or_else(|| Action::Copy(title.clone()), |does| does.action(folder, None));
        entries.push(Entry { title, detail, action, icon: own.unwrap_or(Icon::Glyph(PUZZLE)) });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(commands: &str) -> Extension {
        let json = format!("\u{feff}{{\"name\":\"Test\",\"commands\":[{commands}]}}");
        Extension::parse("test", Path::new("C:\\nowhere"), &json)
    }

    /// Its own empty folder, removed at the end.
    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("driftglass-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fills_in_what_was_typed() {
        let extension = parse(
            r#"{"title":"Find {query}","keyword":"gh","open":"https://x.com/?q={query}"},
               {"title":"Run","keyword":"r","run":"a.exe","arguments":["{query}","{folder}"]}"#,
        );
        assert!(extension.errors.is_empty(), "{:?}", extension.errors);
        let asked = |typed| asked(&extension.commands, typed);
        assert!(asked("gh").is_none(), "not yet a keyword");
        assert!(asked("other a").is_none());
        let found = asked("GH a&b c ").unwrap().entries;
        assert_eq!(found[0].title, "Find a&b c");
        assert_eq!(found[0].action, Action::Go("https://x.com/?q=a%26b%20c".into()));
        // What's typed is never filled in itself.
        let Action::Launch(launch) = asked("r {folder} %PATH%").unwrap().entries.remove(0).action else { panic!() };
        assert_eq!(launch.arguments, ["{folder} %PATH%", "C:\\nowhere"]);
        // Without anything to pass on, it waits for it.
        assert_eq!(asked("gh ").unwrap().entries[0].action, Action::Type("gh ".into()));
    }

    #[test]
    fn says_what_is_wrong() {
        let extension = parse(
            r#"{"open":"x"}, {"title":"a"}, 5, {"title":"b","run":"x","results":true},
               {"title":"c","keyword":"a b","copy":"x"}, {"title":"d","run":"x","arguments":"y"},
               {"title":"fine","copy":"x"}"#,
        );
        assert_eq!(extension.commands.len(), 1);
        assert_eq!(extension.errors.len(), 6);
        assert_eq!(extension.errors[0], "Command 1 needs a title of one line.");
        assert_eq!(Extension::parse("x", Path::new(""), "{,}").errors.len(), 1);
    }

    #[test]
    fn settings_are_off_until_turned_on() {
        let folder = Folder::new("settings");
        std::fs::create_dir(folder.0.join("a")).unwrap();
        let manifest = r#"{"settings":[{"id":"web","title":"Web"},{"id":"b","title":"B"}],
            "commands":[{"title":"Ask {query}","keyword":"ai","run":"a.exe"},
                        {"title":"Sum up {query}","keyword":"??","run":"a.exe","when":"web"}]}"#;
        std::fs::write(folder.0.join("a").join(MANIFEST), manifest).unwrap();
        let first = || all_in(&folder.0).remove(0);
        let settings = |typed| {
            let action = asked(&first().active(), typed)?.entries.remove(0).action;
            let Action::Launch(launch) = action else { panic!() };
            Some(launch.settings)
        };
        assert!(first().errors.is_empty(), "{:?}", first().errors);
        assert_eq!(settings("ai x"), Some(String::new()));
        assert_eq!(settings("?? x"), None, "not there yet");

        set_enabled_in(&folder.0, "a", true).unwrap();
        set_setting_in(&folder.0, "a", "web", true).unwrap();
        assert_eq!(settings("ai x").unwrap(), "web");
        assert_eq!(settings("??x").unwrap(), "web", "with or without a space");
        assert!(set_setting_in(&folder.0, "a", "gone", true).is_err());

        set_enabled_in(&folder.0, "a", false).unwrap();
        assert!(!first().enabled && first().settings[0].on, "remembered");
        forget_in(&folder.0, "a").unwrap();
        assert!(!first().settings[0].on);
    }

    #[test]
    fn says_what_is_wrong_with_settings() {
        let json = r#"{"settings":[{"id":"A b","title":"x"},{"id":"a"},{"id":"b"},{"id":"b","title":"x"},{"id":"b","title":"y"}],
            "commands":[{"title":"x","copy":"x","when":"c"},{"title":"y","copy":"y","when":"b"}]}"#;
        let extension = Extension::parse("x", Path::new(""), json);
        assert_eq!(extension.errors.len(), 5, "{:?}", extension.errors);
        assert_eq!(extension.errors[4], "Command 1 needs a setting called c.");
        assert_eq!((extension.commands.len(), extension.settings.len()), (1, 1));
    }

    #[test]
    fn has_widgets_with_data() {
        let folder = Folder::new("widgets");
        std::fs::write(folder.0.join("a.json"), "{}").unwrap();
        std::fs::write(folder.0.join("a.ps1"), "\"{`\"on`\":`\"$env:DRIFTGLASS_SETTINGS`\"}\"").unwrap();
        let json = r#"{"settings":[{"id":"web","title":"Web"}],
            "widgets":[{"id":"a","title":"A","card":"a.json"},{"id":"b","title":"B","card":"b.json"},
                       {"id":"a","title":"C","card":"a.json"},{"id":"d","card":"a.json"}],
            "providers":[{"id":"a","run":"a.ps1"},{"id":"b","open":"a.ps1"}]}"#;
        let mut extension = Extension::parse("x", &folder.0, json);
        assert_eq!(extension.errors.len(), 4, "{:?}", extension.errors);
        assert_eq!(extension.widgets.len(), 1);
        assert!(extension.runs_programs());
        extension.settings[0].on = true;
        extension.pass_settings();
        let Action::Launch(launch) = extension.providers[0].does.action(&folder.0, Some("")) else { panic!() };
        assert_eq!(launch.data().unwrap().trim(), r#"{"on":"web"}"#);
    }

    #[test]
    fn reads_results() {
        let read = |text| read_results(text, Path::new("C:\\nowhere"));
        let found = read(r#"{"results":["plain",{"title":"a","open":"C:\\{query}"},{"detail":"no title"}]}"#).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].action, Action::Copy("plain".into()));
        assert_eq!(found[1].action, Action::Go("C:\\{query}".into()), "already filled in");
        assert!(read("").unwrap().is_empty());
        assert!(read("oops").is_err());
    }

    #[test]
    fn addresses_are_not_paths() {
        assert!(is_address("https://a.b") && is_address("ms-settings:") && is_address("shell:startup"));
        assert!(!is_address("C:\\a") && !is_address("notes.txt") && !is_address("a b: c"));
    }

    /// The example has to work, because that's what everyone starts from.
    #[test]
    fn a_new_one_works() {
        let folder = Folder::new("extensions");
        let id = create_in(&folder.0, "My ../tools").unwrap();
        assert_eq!(id, "my-tools");
        assert!(create_in(&folder.0, "My tools").is_err(), "never replaces one");
        assert!(create_in(&folder.0, "../..").is_err());
        let all = all_in(&folder.0);
        assert!(all[0].enabled && all[0].runs_programs() && all[0].errors.is_empty(), "{:?}", all[0].errors);

        let asked = asked(&all[0].commands, "ps powershell").unwrap();
        let found = asked.launches[0].results(|| true);
        assert_eq!(found[0].title.to_lowercase(), "powershell", "the script finds itself");
        assert!(asked.launches[0].results(|| false).is_empty());

        set_enabled_in(&folder.0, &id, false).unwrap();
        assert!(!all_in(&folder.0)[0].enabled);
        assert!(set_enabled_in(&folder.0, "gone", true).is_err());
    }

    #[test]
    fn failing_programs_say_why() {
        let folder = Folder::new("failing");
        std::fs::write(folder.0.join("a.ps1"), "[Console]::Error.WriteLine('Broken'); exit 3").unwrap();
        let extension = Extension::parse(
            "a",
            &folder.0,
            r#"{"commands":[{"title":"a","keyword":"a","run":"a.ps1","results":true},
                            {"title":"b","keyword":"b","run":"no-such-program","results":true}]}"#,
        );
        let first = |typed| asked(&extension.commands, typed).unwrap().launches[0].results(|| true).remove(0);
        assert_eq!(first("a x").action, Action::Copy("Broken".into()));
        assert!(first("b x").title.starts_with("Could not run no-such-program"));
    }

    #[test]
    fn the_toolkit_answers_in_the_start_menu() {
        let toolkit = toolkit().unwrap();
        assert!(toolkit.errors.is_empty(), "{:?}", toolkit.errors);
        let asked = asked(&toolkit.active(), "widget https://github.com/a/b").unwrap();
        assert_eq!((asked.launches[0].arguments.join(" "), asked.launches[0].query.as_str()), ("--widget list".into(), "https://github.com/a/b"));
        let found = crate::cards::value::Value::List(crate::toolkit::list(&asked.launches[0].query, Path::new("none"))).json();
        let found = read_results(&found, Path::new("none")).unwrap();
        let Action::Launch(check) = &found[0].action else { panic!("{found:?}") };
        assert_eq!((&check.arguments[1..], check.console), (["check".to_string(), "https://github.com/a/b".into()].as_slice(), true));
    }
}

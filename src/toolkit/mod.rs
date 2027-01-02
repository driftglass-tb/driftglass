//! For making widgets, and for checking those of others. The Start menu starts these, and
//! they work in a terminal too. See docs/widgets.md.

mod compiler;
mod source;

use crate::cards::script::{self, MANIFEST, SCRIPT, trust::plain};
use crate::cards::value::Value;
use compiler::Compiler;
use source::Address;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Console::*;
use windows::core::{HSTRING, w};

const USE: &str = "Use this with: new <name>, try <folder>, build <folder>, check <folder or address> or setup";
const SOURCE: &str = "widget.ts";
/// For editors. The compiler has its own.
const TYPES: &str = "driftglass.d.ts";

pub fn run(arguments: &[&str]) {
    let arguments: Vec<String> = arguments.iter().map(|argument| argument.to_string()).collect();
    if arguments == ["list"] {
        let query = std::env::var("DRIFTGLASS_QUERY").unwrap_or_default();
        return println!("{}", Value::List(list(&query, &projects())).json());
    }
    let is_own_window = open_window();
    let work = move || {
        let result = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["setup"] => set_up().map(|()| true),
            ["new", name] => set_up().and_then(|()| create(name, &projects())).and_then(|folder| {
                println!("Made {}", folder.display());
                let _ = std::process::Command::new("explorer.exe").arg(&folder).spawn();
                try_out(&folder)
            }),
            ["try", folder] => set_up().and_then(|()| try_out(&full(folder)?)),
            ["build", folder] => set_up().and_then(|()| {
                let folder = full(folder)?;
                let is_fine = build(&Compiler::load()?, &folder)?;
                if is_fine {
                    println!("{}", folder.join("build").display());
                    println!("To have it in Add widget, copy that folder to %APPDATA%\\Driftglass\\widgets, and give it the name of the widget.");
                }
                Ok(is_fine)
            }),
            ["check", what] => set_up().and_then(|()| check(what)),
            _ => Err(USE.into()),
        };
        result.unwrap_or_else(|error| {
            println!("{error}");
            false
        })
    };
    // TypeScript goes deep.
    let thread = std::thread::Builder::new().stack_size(compiler::THREAD_STACK).spawn(work);
    let is_fine = thread.is_ok_and(|thread| thread.join().unwrap_or(false));
    if is_own_window {
        // It would be gone before anyone could read it.
        println!("\nPress Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    std::process::exit(if is_fine { 0 } else { 1 });
}

/// Unless what it says goes to another program or a file. This isn't a program for a terminal,
/// so those don't wait for it, and it can't use theirs.
fn open_window() -> bool {
    unsafe {
        let output = GetStdHandle(STD_OUTPUT_HANDLE).unwrap_or_default();
        if !output.is_invalid() && [FILE_TYPE_PIPE, FILE_TYPE_DISK].contains(&GetFileType(output)) {
            return false;
        }
        if AllocConsole().is_err() {
            return false;
        }
        let _ = SetConsoleTitleW(w!("Widget toolkit"));
        // There can still be others, from whatever started this.
        for (name, which) in [("CONIN$", STD_INPUT_HANDLE), ("CONOUT$", STD_OUTPUT_HANDLE), ("CONOUT$", STD_ERROR_HANDLE)] {
            let (access, share) = (GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_READ | FILE_SHARE_WRITE);
            if let Ok(handle) = CreateFileW(&HSTRING::from(name), access, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) {
                let _ = SetStdHandle(which, handle);
            }
        }
    }
    true
}

fn projects() -> PathBuf {
    std::env::var_os("DRIFTGLASS_WIDGETS").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Documents\\Driftglass widgets")
    })
}

fn full(folder: &str) -> Result<PathBuf, String> {
    std::path::absolute(folder).map_err(|error| error.to_string())
}

/// Gets TypeScript the first time, after asking.
fn set_up() -> Result<(), String> {
    if compiler::is_there() {
        return Ok(());
    }
    print!("This needs {}. Download it now? [Y/n] ", compiler::ABOUT);
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let length = std::io::stdin().read_line(&mut answer).unwrap_or(0);
    if length == 0 || !["", "y", "yes"].contains(&answer.trim().to_lowercase().as_str()) {
        return Err("It doesn’t work without that.".into());
    }
    compiler::download()?;
    println!("Done.");
    Ok(())
}

/// Whether it worked. Says what's wrong if it didn't.
fn build(compiler: &Compiler, folder: &Path) -> Result<bool, String> {
    let (manifest, script) = match compiler.compile(folder) {
        Ok(files) => files,
        Err(errors) => {
            let count = if errors.len() == 1 { "1 mistake".into() } else { format!("{} mistakes", errors.len()) };
            println!("\n{}\n\n{count}", errors.iter().map(|error| plain_lines(error)).collect::<Vec<_>>().join("\n"));
            return Ok(false);
        }
    };
    let into = folder.join("build");
    let show = |error: std::io::Error| format!("The package can’t be saved: {error}");
    std::fs::create_dir_all(&into).map_err(show)?;
    if !into.symlink_metadata().map_err(show)?.is_dir() {
        return Err(format!("{} leads to somewhere else.", into.display()));
    }
    for (name, text) in [(MANIFEST, manifest), (SCRIPT, script)] {
        // Replaces what's there, also if that's a link.
        let new = into.join(format!("{name}.new"));
        let _ = std::fs::remove_file(&new);
        std::fs::File::create_new(&new).and_then(|mut file| file.write_all(text.as_bytes())).map_err(show)?;
        std::fs::rename(&new, into.join(name)).map_err(show)?;
    }
    // With a key that stays on this PC, so it runs here and nowhere else. Before it does, people
    // see what it can do, because this can be the source of someone else.
    let _ = std::fs::remove_file(into.join(script::SIGNATURE));
    script::sign_own(&into, folder)?;
    println!("Built {}", folder.file_name().unwrap_or_default().display());
    Ok(true)
}

/// Makes one that works, and gives its folder.
fn create(name: &str, projects: &Path) -> Result<PathBuf, String> {
    let title = name.trim();
    let id: String = title.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).collect();
    let id: String = id.split_whitespace().collect::<Vec<_>>().join("-").chars().take(40).collect();
    let id = id.trim_end_matches('-');
    if id.is_empty() {
        return Err("Give it a name with letters or digits.".into());
    }
    let folder = projects.join(id);
    if folder.exists() {
        return Err(format!("There’s already something in {}", folder.display()));
    }
    let quoted = |text: &str| Value::Text(text.into()).json();
    let source = include_str!("template.ts").replace("'ID'", &quoted(id)).replace("'TITLE'", &quoted(title));
    std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(folder.join(SOURCE), source))
        // Only for the editor.
        .and_then(|()| std::fs::write(folder.join("tsconfig.json"), include_str!("template.json")))
        .and_then(|()| std::fs::write(folder.join(".gitignore"), "build/\n"))
        .map_err(|error| format!("The widget can’t be made: {error}"))?;
    Ok(folder)
}

/// Builds and shows it, again every time that something is saved. Ends when it's closed.
fn try_out(folder: &Path) -> Result<bool, String> {
    if !folder.join(SOURCE).exists() {
        return Err(format!("There is no {SOURCE} in this folder."));
    }
    // For the editor. Not over something of the user with the same name, or through a link.
    let types = folder.join(TYPES);
    let is_ours = || {
        let start = compiler::TYPES.lines().next().unwrap_or_default();
        types.symlink_metadata().is_ok_and(|data| data.is_file()) && std::fs::read_to_string(&types).is_ok_and(|text| text.starts_with(start))
    };
    if types.symlink_metadata().is_err() || is_ours() {
        let _ = std::fs::write(&types, compiler::TYPES);
    }
    let compiler = Compiler::load()?;
    println!("Save a file to see it change. Close the widget to stop.");
    let (mut shown, mut built) = (None, Vec::new());
    loop {
        let now = saved(folder);
        if now != built {
            built = now;
            if build(&compiler, folder)? && shown.is_none() {
                // The widget notices new files by itself.
                let exe = std::env::current_exe().map_err(|error| error.to_string())?;
                let mut card = std::ffi::OsString::from("script:");
                card.push(folder.join("build"));
                shown = Some(std::process::Command::new(exe).arg("--card").arg(card).spawn().map_err(|error| error.to_string())?);
            }
        }
        if let Some(widget) = &mut shown
            && widget.try_wait().map_err(|error| error.to_string())?.is_some()
        {
            std::process::exit(0);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// What a widget is made of, and when that was last saved.
fn saved(folder: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name().to_string_lossy().to_lowercase());
        let is_part = [".ts", ".png", ".jpg", ".jpeg", ".webp", ".gif"].iter().any(|kind| name.ends_with(kind)) && name != TYPES;
        if is_inside(&entry) {
            all.extend(saved(&path));
        } else if is_part {
            all.push((path, entry.metadata().and_then(|data| data.modified()).ok()));
        }
    }
    all
}

/// Whether it's a folder that can have source in it. Links aren't.
fn is_inside(entry: &std::fs::DirEntry) -> bool {
    let is_other = [".git", "node_modules", "build"].iter().any(|other| entry.file_name().eq_ignore_ascii_case(other));
    !is_other && entry.file_type().is_ok_and(|kind| kind.is_dir())
}

// ---------------------------------------------------------------- checking

/// Of a folder, or of a repository. Says whether every widget in it follows the standard, and
/// what those can do. A package that comes with it isn't looked at, because only source can be checked.
fn check(what: &str) -> Result<bool, String> {
    let (root, start) = if source::is_address(what) {
        let address = Address::read(what)?;
        println!("Downloading {address}");
        let (root, commit) = address.download(&projects().join("checked"))?;
        println!("Commit {commit}, in {}", root.display());
        (root.clone(), if address.folder.is_empty() { root } else { root.join(address.folder.replace('/', "\\")) })
    } else {
        (full(what)?, full(what)?)
    };
    let widgets = find(&start);
    if widgets.is_empty() {
        return Err(format!("There’s no widget here: no folder has a {SOURCE}."));
    }
    let compiler = Compiler::load()?;
    let mut passed = Vec::new();
    for widget in &widgets {
        let place = widget.strip_prefix(&root).ok().filter(|place| !place.as_os_str().is_empty()).unwrap_or(widget);
        println!("\n{}", plain(&place.to_string_lossy()));
        match verdict(&compiler, widget) {
            Ok(text) => {
                println!("{text}");
                passed.push(widget);
            }
            Err(errors) => {
                println!("DOESN’T FOLLOW THE STANDARD");
                for error in errors {
                    println!("- {}", plain_lines(&error));
                }
            }
        }
    }
    if !passed.is_empty() {
        println!("\nThis doesn’t say that a widget is safe or does what it promises. Read its code before you trust it.");
        println!("To use one after that, build it from this same source, in PowerShell:");
        let exe = std::env::current_exe().unwrap_or_default();
        for widget in &passed {
            println!("  & {} --widget build {}", quoted(&exe.to_string_lossy()), quoted(&widget.to_string_lossy()));
        }
    }
    Ok(passed.len() == widgets.len())
}

fn verdict(compiler: &Compiler, widget: &Path) -> Result<String, Vec<String>> {
    let (manifest, _) = compiler.compile(widget)?;
    let manifest = Value::parse(&manifest).ok_or_else(|| vec!["The package can’t be read.".to_string()])?;
    let can = script::explain(manifest.get("needs")).map_err(|error| vec![error])?;
    let (title, version) = (plain(manifest.get("title").text()), plain(manifest.get("version").text()));
    Ok(format!("Follows the standard: “{title}” {version}\n\nWhat it can do:\n{}", can.trim_end()))
}

/// Every folder in there with a widget.
fn find(folder: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    if folder.join(SOURCE).is_file() {
        all.push(folder.to_path_buf());
    }
    let mut inside: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().filter(is_inside).map(|entry| entry.path()).collect();
    inside.sort();
    all.extend(inside.iter().flat_map(|folder| find(folder)));
    all
}

/// Someone else wrote it, so it can't change the rest of what's shown.
fn plain_lines(text: &str) -> String {
    text.lines().map(plain).collect::<Vec<_>>().join("\n  ")
}

/// For PowerShell, which takes more than one kind of quote. In double ones, a name could have
/// a command in it.
fn quoted(text: &str) -> String {
    let mut all = String::from("'");
    for c in plain(text).chars() {
        all.extend(std::iter::repeat_n(c, if "'‘’‚‛".contains(c) { 2 } else { 1 }));
    }
    all + "'"
}

// ---------------------------------------------------------------- in the Start menu

/// What it shows for what's typed after `widget`.
pub fn list(query: &str, projects: &Path) -> Vec<Value> {
    let text = |text: &str| Value::Text(text.into());
    let exe = std::env::current_exe().unwrap_or_default();
    let run = |title: String, detail: &str, command: &str, what: &str| {
        let arguments = Value::List(["--widget", command, what].map(text).into());
        Value::object([("title", text(&title)), ("detail", text(detail)), ("run", text(&exe.to_string_lossy())), ("arguments", arguments), ("console", Value::Bool(true))])
    };
    let query = query.trim();
    if source::is_address(query) {
        return vec![run("Check this widget".into(), "Downloads its source, and says if it follows the standard and what it can do", "check", query)];
    }
    let wanted = query.to_lowercase().replace(' ', "-");
    let mut found: Vec<(Option<SystemTime>, String, String)> = std::fs::read_dir(projects).into_iter().flatten().flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let is_one = name.contains(&wanted) && entry.path().join(SOURCE).is_file();
            is_one.then(|| (entry.metadata().and_then(|data| data.modified()).ok(), name, entry.path().to_string_lossy().into_owned()))
        })
        .collect();
    found.sort_by_key(|one| std::cmp::Reverse(one.0));
    let mut all = Vec::new();
    for (_, name, folder) in found {
        all.push(run(format!("Try {name}"), "Shows it, and again when you save", "try", &folder));
        all.push(Value::object([("title", text(&format!("Open the folder of {name}"))), ("detail", text("widget.ts is the widget")), ("open", text(&folder))]));
        all.push(run(format!("Build {name}"), "Makes the package", "build", &folder));
        all.push(run(format!("Check {name}"), "Whether it follows the standard, and what it can do", "check", &folder));
    }
    if !query.is_empty() {
        all.push(run(format!("New widget called {query}"), "Makes one that works", "new", query));
    }
    if all.is_empty() {
        let detail = "Or paste the address of someone else’s on GitHub, to check it";
        all.push(Value::object([("title", text("Type a name for your first widget")), ("detail", text(detail)), ("type", text("widget "))]));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("driftglass-toolkit-{name}-{}", std::process::id()))
    }

    #[test]
    fn makes_and_lists_widgets() {
        let projects = temporary("new");
        let folder = create(" My \"first\" Widget! ", &projects).unwrap();
        assert_eq!(folder, projects.join("my-first-widget"));
        let source = std::fs::read_to_string(folder.join(SOURCE)).unwrap();
        assert!(source.contains(r#"id: "my-first-widget""#) && source.contains(r#"title: "My \"first\" Widget!""#), "{source}");
        assert!(create("my first widget", &projects).is_err() && create("é", &projects).is_err());
        let titles = |query: &str| list(query, &projects).iter().map(|one| one.get("title").text().to_string()).collect::<Vec<_>>();
        assert_eq!(titles("my first")[0], "Try my-first-widget");
        assert_eq!(titles("other"), ["New widget called other"]);
        assert_eq!(titles("https://github.com/a/b"), ["Check this widget"]);
        // Nothing of a package, or of what it was made with.
        for name in ["a/b", "a/build", "node_modules/c"] {
            std::fs::create_dir_all(projects.join(name)).unwrap();
            std::fs::write(projects.join(name).join(SOURCE), "").unwrap();
        }
        assert_eq!(find(&projects), [projects.join("a\\b"), folder]);
        std::fs::remove_dir_all(projects).unwrap();
    }

    #[test]
    fn names_of_others_stay_names() {
        assert_eq!(quoted("a $(b) ' ’"), "'a $(b) '' ’’'");
        assert_eq!(plain_lines("a\u{1b}[2J\r\nb\u{202e}"), "a\u{FFFD}[2J\n  b\u{FFFD}");
    }
}

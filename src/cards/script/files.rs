//! Reads JSON from files for widgets, and only from what they were approved for.

use super::super::value::Value;
use super::shape::{Shape, now};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};
use windows::core::w;

const LARGEST_FILE: u64 = 1 << 20;
/// Of what a widget gets from it, and from one line.
const MOST_PICKED: usize = 2 << 20;
const LARGEST_RECORD: usize = 16 << 10;
/// Longer lines are skipped.
const LONGEST_LINE: usize = 16 << 20;
/// Of what's new, for one look at all the files of a need.
const MOST_BYTES: u64 = 2 << 30;
const MOST_FILES: usize = 5000;
const LONGEST: Duration = Duration::from_secs(10);
const MOST_DAYS: f64 = 31.0;
/// So that people can see all of it.
const LONGEST_PATH: usize = 250;
/// Clocks of programs can differ a little from ours.
const FUTURE_MS: f64 = 60_000.0;

/// Where `{home}` and the others are.
pub type Folders<'a> = &'a dyn Fn(&str) -> Option<PathBuf>;

pub fn folders(name: &str) -> Option<PathBuf> {
    let variable = match name {
        "home" => "USERPROFILE",
        "appdata" => "APPDATA",
        "localappdata" => "LOCALAPPDATA",
        _ => return None,
    };
    std::env::var_os(variable).map(PathBuf::from)
}

/// Such as `{home}/.codex/sessions/{year}/*.jsonl`.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    base: String,
    /// The folder that was approved, below that.
    fixed: Vec<String>,
    /// What's looked for in there. The last is the name of the file.
    rest: Vec<String>,
}

impl Pattern {
    /// `one_file` is for a path without anything to fill in.
    pub fn read(text: &str, one_file: bool) -> Result<Self, String> {
        if text.len() > LONGEST_PATH {
            return Err("A path is too long.".into());
        }
        let wrong = |why: &str| Err(format!("The path “{text}” {why}."));
        let mut parts = text.split('/').map(str::to_string);
        let base = parts.next().unwrap_or_default();
        let base = match base.strip_prefix('{').and_then(|base| base.strip_suffix('}')) {
            Some(base @ ("home" | "appdata" | "localappdata")) => base.to_string(),
            _ => return wrong("has to start with {home}, {appdata} or {localappdata}"),
        };
        let mut fixed: Vec<String> = parts.collect();
        let is_date = |part: &str| ["{year}", "{month}", "{day}"].contains(&part);
        for (index, part) in fixed.iter().enumerate() {
            let is_last = index + 1 == fixed.len();
            let has_wrong = |c: char| c.is_control() || "\\:?\"<>|".contains(c);
            // Windows leaves out dots and spaces at the end, so those could mean something else.
            let is_odd = part.is_empty() || part.ends_with(['.', ' ']) || part.contains(has_wrong);
            if is_odd || (part.contains(['{', '}']) && !is_date(part)) || (part.contains('*') && !is_last) {
                return wrong("has a part that isn’t allowed");
            }
        }
        let is_open = |part: &String| is_date(part) || part.contains('*');
        let split = match fixed.iter().position(is_open) {
            Some(_) if one_file => return wrong("has to be one file"),
            Some(split) => split,
            None => fixed.len().saturating_sub(1),
        };
        let rest = fixed.split_off(split);
        if rest.is_empty() || rest.last().is_some_and(|name| is_date(name)) {
            return wrong("needs the name of a file");
        }
        if fixed.is_empty() && !one_file {
            return wrong("needs a folder before the part that can differ");
        }
        Ok(Self { base, fixed, rest })
    }

    fn folder(&self, folders: Folders) -> Result<PathBuf, String> {
        let base = folders(&self.base).ok_or("That folder isn’t there.")?;
        Ok(self.fixed.iter().fold(base, |path, part| path.join(part)))
    }

    /// Folders in the approved one, each once, that can have files in them.
    fn days(&self, days: u32) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = Vec::new();
        for ago in 0..days {
            let Some((year, month, day)) = date(ago) else { continue };
            let fill = |part: &String| match part.as_str() {
                "{year}" => format!("{year:04}"),
                "{month}" => format!("{month:02}"),
                "{day}" => format!("{day:02}"),
                _ => part.clone(),
            };
            let folder: PathBuf = self.rest[..self.rest.len() - 1].iter().map(fill).collect();
            if !all.contains(&folder) {
                all.push(folder);
            }
        }
        all
    }
}

/// The local date, this many days ago.
fn date(ago: u32) -> Option<(u16, u16, u16)> {
    unsafe {
        let (mut ticks, mut day) = (FILETIME::default(), GetLocalTime());
        SystemTimeToFileTime(&day, &mut ticks).ok()?;
        let count = (ticks.dwHighDateTime as u64) << 32 | ticks.dwLowDateTime as u64;
        let count = count - ago as u64 * 24 * 60 * 60 * 10_000_000;
        ticks = FILETIME { dwLowDateTime: count as u32, dwHighDateTime: (count >> 32) as u32 };
        FileTimeToSystemTime(&ticks, &mut day).ok()?;
        Some((day.wYear, day.wMonth, day.wDay))
    }
}

/// `*` is any text, also none.
fn matches(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.to_lowercase(), name.to_lowercase());
    let Some((start, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(mut left) = name.strip_prefix(start) else { return false };
    let mut parts: Vec<&str> = rest.split('*').collect();
    let end = parts.pop().unwrap_or_default();
    for part in parts {
        let Some(at) = left.find(part) else { return false };
        left = &left[at + part.len()..];
    }
    left.ends_with(end)
}

/// Opens `inside` in the approved `folder`. Fails if a link leads to anywhere else. The
/// folder can be a link itself, for people who moved it.
fn open(folder: &Path, inside: &Path) -> Result<File, String> {
    let folder = folder.canonicalize().map_err(|_| "The folder isn’t there.")?;
    let file = File::open(folder.join(inside)).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "The file isn’t there.".to_string(),
        _ => format!("The file can’t be read: {error}"),
    })?;
    let real = real_path(&file).ok_or("The file can’t be read.")?;
    let is_same = real.to_string_lossy().to_lowercase() == folder.join(inside).to_string_lossy().to_lowercase();
    if is_same && is_on_this_pc(&real) { Ok(file) } else { Err("The file is a link to somewhere else.".into()) }
}

/// Where an open file really is, whatever the way that led to it.
fn real_path(file: &File) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32 * 1024];
    let flags = GETFINALPATHNAMEBYHANDLE_FLAGS(0);
    let length = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buffer, flags) } as usize;
    (length > 0 && length < buffer.len()).then(|| OsString::from_wide(&buffer[..length]).into())
}

/// `\\?\C:\`, and not `\\?\UNC\`.
fn is_on_this_pc(path: &Path) -> bool {
    let path = path.to_string_lossy();
    path.starts_with(r"\\?\") && path.as_bytes().get(5) == Some(&b':')
}

/// So that many widgets don't all go through files at the same time.
struct Turn(HANDLE);

impl Turn {
    fn wait() -> Result<Self, String> {
        unsafe {
            let mutex = CreateMutexW(None, false, w!("Local\\DriftglassFiles")).map_err(|error| error.message())?;
            let result = WaitForSingleObject(mutex, 30_000);
            // Abandoned is fine: there's nothing that could be half done.
            if result == WAIT_OBJECT_0 || result == WAIT_ABANDONED {
                return Ok(Self(mutex));
            }
            let _ = CloseHandle(mutex);
            Err("Other widgets are still reading files.".into())
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// The fields of one file.
pub fn json(pattern: &Pattern, shape: &Shape, folders: Folders) -> Result<Value, String> {
    let _turn = Turn::wait()?;
    let inside: PathBuf = pattern.rest.iter().collect();
    let mut text = Vec::new();
    let file = open(&pattern.folder(folders)?, &inside)?;
    file.take(LARGEST_FILE + 1).read_to_end(&mut text).map_err(|error| error.to_string())?;
    if text.len() as u64 > LARGEST_FILE {
        return Err("The file is too large.".into());
    }
    let json = std::str::from_utf8(&text).ok().and_then(Value::parse).ok_or("The file isn’t valid JSON.")?;
    shape.pick(&json, MOST_PICKED).ok_or("The file doesn’t have what this widget needs.".into())
}

/// Finds the newest record in files that programs add lines to.
pub struct Newest {
    pattern: Pattern,
    shape: Shape,
    /// The field with the time.
    by: String,
    days: u32,
    /// Lines without all of these can't match.
    always_has: Vec<String>,
    /// What was found so far, so that only what's new has to be read.
    seen: HashMap<PathBuf, Seen>,
}

#[derive(Default)]
struct Seen {
    /// Until the end of the last whole line.
    bytes: u64,
    best: Option<Value>,
}

impl Newest {
    pub fn new(pattern: Pattern, shape: Shape, by: &str, days: f64) -> Result<Self, String> {
        let is_time = matches!(&shape, Shape::Object(fields)
            if fields.iter().any(|(name, shape)| name == by && *shape == Shape::Time));
        if !is_time {
            return Err(format!("“{by}” has to be a time in the shape."));
        }
        if !(1.0..=MOST_DAYS).contains(&days) {
            return Err(format!("“days” has to be from 1 to {MOST_DAYS}."));
        }
        let mut always_has = Vec::new();
        shape.always_has(&mut always_has);
        // The longest is the least likely to be in other lines.
        always_has.sort_by_key(|text| std::cmp::Reverse(text.len()));
        Ok(Self { pattern, shape, by: by.into(), days: days as u32, always_has, seen: HashMap::new() })
    }

    pub fn find(&mut self, folders: Folders) -> Result<Value, String> {
        let _turn = Turn::wait()?;
        let until = Instant::now() + LONGEST;
        let folder = self.pattern.folder(folders)?;
        let name = self.pattern.rest.last().cloned().unwrap_or_default();
        let mut files = Vec::new();
        for day in self.pattern.days(self.days) {
            for entry in std::fs::read_dir(folder.join(&day)).into_iter().flatten().flatten() {
                let file = entry.file_name();
                if file.to_str().is_some_and(|file| matches(&name, file)) {
                    files.push(day.join(file));
                }
                if files.len() > MOST_FILES || Instant::now() > until {
                    return Err("There are too many files.".into());
                }
            }
        }
        self.seen.retain(|file, _| files.contains(file));
        let mut left = MOST_BYTES;
        for file in files {
            // One that's gone or locked doesn't stop the others.
            let Ok(opened) = open(&folder, &file) else { continue };
            let mut seen = self.seen.remove(&file).unwrap_or_default();
            let result = self.read_new(opened, &mut seen, &mut left, until);
            self.seen.insert(file, seen);
            result?;
        }
        let best = self.seen.values().filter_map(|seen| seen.best.as_ref());
        let best = best.max_by(|a, b| self.time(a).total_cmp(&self.time(b)));
        best.cloned().ok_or("Nothing was found yet.".into())
    }

    fn time(&self, record: &Value) -> f64 {
        record.get(&self.by).number().unwrap_or(0.0)
    }

    fn read_new(&self, mut file: File, seen: &mut Seen, left: &mut u64, until: Instant) -> Result<(), String> {
        let size = file.metadata().map_or(0, |data| data.len());
        if size < seen.bytes {
            *seen = Seen::default(); // it was written again
        }
        if size == seen.bytes || file.seek(SeekFrom::Start(seen.bytes)).is_err() {
            return Ok(());
        }
        let latest = now() + FUTURE_MS;
        let (mut line, mut is_too_long) = (Vec::new(), false);
        let mut buffer = vec![0; 1 << 18];
        loop {
            // Something else can go wrong with a file while it's read, and then it's for next time.
            let read = file.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                break;
            }
            *left = left.saturating_sub(read as u64);
            if *left == 0 || Instant::now() > until {
                return Err("There’s too much in the files to go through.".into());
            }
            let mut rest = &buffer[..read];
            while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
                line.extend_from_slice(&rest[..end]);
                seen.bytes += line.len() as u64 + 1;
                if !is_too_long {
                    self.look_at(&line, seen, latest);
                }
                (is_too_long, rest) = (false, &rest[end + 1..]);
                line.clear();
            }
            line.extend_from_slice(rest);
            if line.len() > LONGEST_LINE {
                seen.bytes += line.len() as u64;
                is_too_long = true;
                line.clear();
            }
        }
        // It can be whole without a new line after it. If not, it's read again next time.
        if !is_too_long {
            self.look_at(&line, seen, latest);
        }
        Ok(())
    }

    fn look_at(&self, line: &[u8], seen: &mut Seen, latest: f64) {
        let Ok(text) = std::str::from_utf8(line) else { return };
        if !self.always_has.iter().all(|part| text.contains(part)) {
            return;
        }
        let Some(record) = Value::parse(text).and_then(|json| self.shape.pick(&json, LARGEST_RECORD)) else { return };
        let time = self.time(&record);
        if time <= latest && seen.best.as_ref().is_none_or(|best| time > self.time(best)) {
            seen.best = Some(record);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    struct Home(PathBuf);
    impl Home {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("driftglass-files-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
        fn write(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        fn junction(&self, name: &str, to: &str) {
            let mut command = Command::new("cmd");
            command.args(["/c", "mklink", "/J"]).arg(plain(&self.0.join(name))).arg(plain(&self.0.join(to)));
            assert!(command.output().unwrap().status.success());
        }
        fn json(&self, path: &str) -> Result<String, String> {
            let shape = Shape::read(&Value::parse(r#"{"object":{"a":"number"}}"#).unwrap()).unwrap();
            json(&Pattern::read(path, true)?, &shape, &|_| Some(self.0.clone())).map(|value| value.json())
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn plain(path: &Path) -> String {
        path.to_string_lossy().trim_start_matches(r"\\?\").to_string()
    }

    #[test]
    fn paths_stay_in_a_named_folder() {
        for (path, one_file) in [
            ("C:/Users/a.json", true),
            ("{windows}/a.json", true),
            ("{home}", true),
            ("{home}/../b/a.json", true),
            ("{home}/a/./a.json", true),
            ("{home}/a\\..\\a.json", true),
            ("{home}/a.json:hidden", true),
            ("{home}//a.json", true),
            ("{home}/a. /a.json", true),
            ("{home}/*.json", true),
            ("{home}/*.json", false),
            ("{home}/{year}/a.json", false),
            ("{home}/a/*/a.json", false),
            ("{home}/a/{year}", false),
            ("{home}/a/{name}/a.json", false),
        ] {
            assert!(Pattern::read(path, one_file).is_err(), "{path}");
        }
        assert!(Pattern::read("{home}/.codex/sessions/{year}/{month}/{day}/rollout-*.jsonl", false).is_ok());
        assert!(Pattern::read("{home}/a.json", true).is_ok());
    }

    #[test]
    fn stars_match() {
        for (pattern, name, is_match) in [
            ("rollout-*.jsonl", "rollout-1.jsonl", true),
            ("rollout-*.jsonl", "Rollout-.JSONL", true),
            ("rollout-*.jsonl", "rollout-1.json", false),
            ("a*b*c", "a1b2b3c", true),
            ("a*b*c", "ac", false),
            ("a*a", "a", false),
            ("a", "ab", false),
        ] {
            assert_eq!(matches(pattern, name), is_match, "{pattern} {name}");
        }
    }

    #[test]
    fn links_below_the_folder_are_refused() {
        let home = Home::new("links");
        home.write("real/a.json", r#"{"a":1,"b":"private"}"#);
        home.write("app/a.json", r#"{"a":2}"#);
        assert_eq!(home.json("{home}/real/a.json").unwrap(), r#"{"a":1}"#);
        // The folder itself can be somewhere else.
        home.junction("moved", "real");
        assert_eq!(home.json("{home}/moved/a.json").unwrap(), r#"{"a":1}"#);
        home.junction("app/{year}", "real");
        let pattern = Pattern { base: "home".into(), fixed: vec!["app".into()], rest: vec!["{year}".into(), "a.json".into()] };
        let shape = Shape::Object(vec![("a".into(), Shape::Number)]);
        assert!(json(&pattern, &shape, &|_| Some(home.0.clone())).unwrap_err().contains("link"));
        assert!(home.json("{home}/app/none.json").unwrap_err().contains("isn’t there"));
    }

    #[test]
    fn finds_the_newest_and_reads_only_what_is_new() {
        let home = Home::new("newest");
        let (year, month, day) = date(1).unwrap();
        let folder = format!("log/{year:04}/{month:02}/{day:02}");
        let line = |ago: f64, n: u32| format!(r#"{{"at":{},"n":{n},"text":"private"}}"#, now() - ago);
        home.write(&format!("{folder}/a.jsonl"), &format!("{}\n{{broken\n{}\n", line(9e6, 1), line(8e6, 2)));
        home.write(&format!("{folder}/b.jsonl"), &format!("{}\n{}", line(-9e6, 3), line(8.5e6, 4)));
        home.write(&format!("{folder}/other.txt"), &line(0.0, 5));
        let shape = Shape::Object(vec![("at".into(), Shape::Time), ("n".into(), Shape::Number)]);
        let pattern = Pattern::read("{home}/log/{year}/{month}/{day}/*.jsonl", false).unwrap();
        let mut newest = Newest::new(pattern, shape, "at", 3.0).unwrap();
        let mut find = || newest.find(&|_| Some(home.0.clone())).map(|found| (found.get("n").number(), found.get("text").clone()));
        assert_eq!(find().unwrap(), (Some(2.0), Value::Null));

        // A line that's still being written counts once it's whole.
        let path = home.0.join(&folder).join("b.jsonl");
        let old = std::fs::read_to_string(&path).unwrap();
        let next = line(1e6, 6);
        std::fs::write(&path, format!("{old}\n{}", &next[..20])).unwrap();
        assert_eq!(find().unwrap().0, Some(2.0));
        std::fs::write(&path, format!("{old}\n{next}\n")).unwrap();
        assert_eq!(find().unwrap().0, Some(6.0));
        // Written again, or gone.
        std::fs::write(&path, line(9.5e6, 7)).unwrap();
        assert_eq!(find().unwrap().0, Some(2.0));
        std::fs::remove_dir_all(home.0.join("log")).unwrap();
        assert!(find().is_err());
    }
}

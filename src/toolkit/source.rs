//! Gets the source of a widget from a repository on GitHub.

use crate::http;
use flate2::read::GzDecoder;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const LARGEST_DOWNLOAD: usize = 50 << 20;
/// Everything in it together, because little can become a lot.
const LARGEST: u64 = 300 << 20;

/// A repository, or a folder in one.
#[derive(Debug, PartialEq)]
pub struct Address {
    owner: String,
    name: String,
    /// A branch, tag or commit.
    version: String,
    pub folder: String,
}

pub fn is_address(text: &str) -> bool {
    let text = text.trim();
    text.starts_with("git@") || text.split_once("://").is_some_and(|(scheme, _)| scheme.len() > 1)
}

impl Address {
    /// As the browser shows it.
    pub fn read(text: &str) -> Result<Self, String> {
        let wrong = "Use the address of a repository on GitHub, such as https://github.com/someone/their-widget";
        let path = text.trim().split(['?', '#']).next().unwrap_or_default();
        let (site, path) = path.strip_prefix("https://").and_then(|rest| rest.split_once('/')).ok_or(wrong)?;
        if !["github.com", "www.github.com"].contains(&site.to_ascii_lowercase().as_str()) {
            return Err(wrong.into());
        }
        // These become part of another address.
        let is_fine = |part: &str| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && !part.chars().all(|c| c == '.')
        };
        let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
        let (owner, name, version, folder) = match parts[..] {
            [owner, name] => (owner, name, "HEAD", String::new()),
            [owner, name, "tree", version, ref folder @ ..] => (owner, name, version, decode(&folder.join("/")).ok_or(wrong)?),
            _ => return Err(wrong.into()),
        };
        let name = name.strip_suffix(".git").unwrap_or(name);
        if ![owner, name, version].into_iter().all(is_fine) {
            return Err(wrong.into());
        }
        // Not out of the repository.
        if !folder.is_empty() && !folder.split('/').all(is_safe) {
            return Err(wrong.into());
        }
        Ok(Self { owner: owner.into(), name: name.into(), version: version.into(), folder })
    }

    /// Everything of one commit, in a new folder in `into`. Gives that folder and the commit.
    pub fn download(&self, into: &Path) -> Result<(PathBuf, String), String> {
        let Self { owner, name, version, .. } = self;
        let address = format!("https://codeload.github.com/{owner}/{name}/tar.gz/{version}");
        let packed = http::download(&address, LARGEST_DOWNLOAD)
            .map_err(|error| format!("The repository can’t be downloaded. Is the address right, and is it public? {}", error.message()))?;
        let unfinished = into.join(format!("new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&unfinished);
        let result = unpack(&packed, &unfinished, |_| true).and_then(|commit| {
            let commit = commit.filter(|commit| commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()));
            let commit = commit.ok_or("The repository can’t be read.")?;
            let own = format!("{owner}-{name}-{}", &commit[..12]);
            // Never over one from before, because someone could have changed that.
            let names = std::iter::once(own.clone()).chain((2..).map(|count| format!("{own}-{count}")));
            let folder = names.map(|name| into.join(name)).find(|folder| !folder.exists()).ok_or("There’s no place for it.")?;
            std::fs::rename(&unfinished, &folder).map_err(|error| format!("The source can’t be saved: {error}"))?;
            Ok((folder, commit))
        });
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&unfinished);
        }
        result
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "https://github.com/{}/{}", self.owner, self.name)
    }
}

/// With `%20` and such filled in.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        if *first == b'%' {
            let digits = std::str::from_utf8(after.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(*first);
        }
    }
    String::from_utf8(bytes).ok()
}

/// Whether it's one name that Windows takes as it is, so not another folder, drive or device.
fn is_safe(name: &str) -> bool {
    let start = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let is_numbered = |kind: &str| start.strip_prefix(kind).is_some_and(|rest| rest.chars().count() == 1);
    let is_device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&start.as_str()) || is_numbered("COM") || is_numbered("LPT");
    !name.is_empty() && !name.ends_with(['.', ' ']) && !name.contains(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c)) && !is_device
}

/// Writes the files of a `.tar.gz` to `into`, without the folder that they're all in. Links
/// and names that can't be used are left out. Gives the commit, if it says that.
pub fn unpack(packed: &[u8], into: &Path, is_needed: impl Fn(&str) -> bool) -> Result<Option<String>, String> {
    let broken = |_| "The download can’t be read.".to_string();
    let mut archive = GzDecoder::new(packed).take(LARGEST);
    let (mut commit, mut long_name) = (None, None);
    loop {
        let mut head = [0; 512];
        archive.read_exact(&mut head).map_err(broken)?;
        if head[0] == 0 {
            return Ok(commit);
        }
        let text = |from: usize, to: usize| {
            let field = &head[from..to];
            String::from_utf8_lossy(&field[..field.iter().position(|byte| *byte == 0).unwrap_or(field.len())]).into_owned()
        };
        let size = u64::from_str_radix(text(124, 136).trim(), 8).map_err(|_| "The download can’t be read.")?;
        let mut data = Vec::new();
        (&mut archive).take(size).read_to_end(&mut data).map_err(broken)?;
        let rest = size.next_multiple_of(512) - size;
        if data.len() as u64 != size || std::io::copy(&mut (&mut archive).take(rest), &mut std::io::sink()).map_err(broken)? != rest {
            return Err("The download is too large, or a part is missing.".into());
        }
        match head[156] {
            // About all files, or only the next one.
            b'g' => commit = facts(&data).remove("comment").or(commit),
            b'x' => long_name = facts(&data).remove("path"),
            b'0' | 0 => {
                let start = text(345, 500);
                let name = text(0, 100);
                let name = long_name.take().unwrap_or(if start.is_empty() { name } else { format!("{start}/{name}") });
                let Some((_, name)) = name.split_once('/') else { continue };
                if !name.split('/').all(is_safe) || !is_needed(name) {
                    continue;
                }
                let path = into.join(name.replace('/', "\\"));
                let folder = path.parent().unwrap_or(into);
                // Not over another one, which would be the same name with other capitals.
                std::fs::create_dir_all(folder)
                    .and_then(|()| std::fs::File::create_new(&path))
                    .and_then(|mut file| file.write_all(&data))
                    .map_err(|error| format!("{name} can’t be saved: {error}"))?;
            }
            _ => long_name = None,
        }
    }
}

/// Lines such as `20 path=a/b`, which start with how long they are.
fn facts(data: &[u8]) -> HashMap<String, String> {
    let mut facts = HashMap::new();
    let mut rest = data;
    while let Some(space) = rest.iter().position(|byte| *byte == b' ') {
        let length = std::str::from_utf8(&rest[..space]).ok().and_then(|length| length.parse::<usize>().ok());
        let Some(line) = length.filter(|length| *length > space + 1).and_then(|length| rest.get(space + 1..length)) else { break };
        rest = &rest[space + 1 + line.len()..];
        let line = String::from_utf8_lossy(line);
        if let Some((name, value)) = line.trim_end_matches('\n').split_once('=') {
            facts.insert(name.into(), value.into());
        }
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    #[test]
    fn reads_addresses() {
        let read = |rest: &str| Address::read(&format!("https://github.com/a/b{rest}")).map(|address| (address.version, address.folder));
        for (rest, version, folder) in [
            ("", "HEAD", ""),
            ("/", "HEAD", ""),
            (".git", "HEAD", ""),
            ("?tab=readme#top", "HEAD", ""),
            ("/tree/v1.0", "v1.0", ""),
            ("/tree/main/widgets/my%20clock/", "main", "widgets/my clock"),
        ] {
            assert_eq!(read(rest), Ok((version.into(), folder.into())), "{rest}");
        }
        for rest in ["/issues", "/tree/main/../..", "/tree/main/%2e%2e/c", "/tree/main/a%5Cb", "/tree/..", "/tree/a%2Fb", "/tree/main/%zz"] {
            assert!(read(rest).is_err(), "{rest}");
        }
        for wrong in ["http://github.com/a/b", "git@github.com:a/b", "https://github.com/a", "https://me:key@github.com/a/b", "https://github.com.evil.com/a/b", "https://gitlab.com/a/b"] {
            assert!(Address::read(wrong).is_err() && is_address(wrong), "{wrong}");
        }
        assert!(!is_address(r"C:\a") && !is_address("C://a") && !is_address("my widget"));
    }

    fn pack(files: &[(&str, u8, &str)]) -> Vec<u8> {
        let mut archive = Vec::new();
        for (name, kind, text) in files {
            let mut head = [0; 512];
            head[..name.len()].copy_from_slice(name.as_bytes());
            head[124..135].copy_from_slice(format!("{:011o}", text.len()).as_bytes());
            head[156] = *kind;
            archive.extend(head);
            archive.extend(text.as_bytes());
            archive.resize(archive.len().next_multiple_of(512), 0);
        }
        archive.resize(archive.len() + 1024, 0);
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(&archive).unwrap();
        packed.finish().unwrap()
    }

    #[test]
    fn nothing_ends_up_outside_the_folder() {
        let root = std::env::temp_dir().join(format!("driftglass-unpack-{}", std::process::id()));
        let into = root.join("in");
        let packed = pack(&[
            ("pax", b'g', "14 comment=ab\n"),
            ("a/", b'5', ""),
            ("a/widget.ts", b'0', "one"),
            ("a/../../out.ts", b'0', "x"),
            ("a/C:/out.ts", b'0', "x"),
            ("a/b\\..\\..\\..\\out.ts", b'0', "x"),
            ("a/nul.ts", b'0', "x"),
            ("a/c.ts:d", b'0', "x"),
            ("a/link.ts", b'2', ""),
            ("pax", b'x', "20 path=a/deep/b.ts\n"),
            ("a/short", b'0', "two"),
        ]);
        assert_eq!(unpack(&packed, &into, |_| true), Ok(Some("ab".into())));
        assert_eq!(std::fs::read_to_string(into.join("widget.ts")).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(into.join("deep/b.ts")).unwrap(), "two");
        assert_eq!(std::fs::read_dir(&into).unwrap().count(), 2);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        // The same file twice, or only a part of the download.
        assert!(unpack(&pack(&[("a/b.ts", b'0', "x"), ("a/B.ts", b'0', "y")]), &root.join("two"), |_| true).is_err());
        assert!(unpack(&packed[..packed.len() / 2], &root.join("half"), |_| true).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}

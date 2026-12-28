//! What is in the folders of a project, on this Mac or reached over SSH.

use crate::ssh::{Remote, quote};
use anyhow::{Context as _, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Also a link to one
    pub folder: bool,
}

#[derive(Debug, Default)]
pub struct Folder {
    pub path: String,
    /// Folders first
    pub entries: Vec<Entry>,
    /// Changes when something is added, removed or renamed. Not known over SSH
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Root {
    Here(PathBuf),
    There(Remote),
}

/// Dragged from the list of files, to a terminal.
pub struct DraggedPath(pub String);

impl Root {
    pub fn path(&self) -> String {
        match self {
            Self::Here(path) => path.to_string_lossy().into_owned(),
            Self::There(remote) => remote.path.clone(),
        }
    }

    /// Only this folder, not those inside of it. May take a moment.
    pub fn read(&self, path: &str) -> anyhow::Result<Folder> {
        let mut folder = match self {
            Self::Here(_) => read_here(Path::new(path))?,
            Self::There(remote) => remote.files(path)?,
        };
        folder.entries.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
        Ok(folder)
    }
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn read_here(path: &Path) -> anyhow::Result<Folder> {
    // Before the names, so that a change in between is noticed later
    let modified = modified(path);
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        let kind = entry.file_type()?;
        entries.push(Entry { name, folder: kind.is_dir() || kind.is_symlink() && entry.path().is_dir() });
    }
    Ok(Folder { path: path.to_string_lossy().into_owned(), entries, modified })
}

/// Left out unless asked for: hidden ones and what programs generate, as in
/// the Electron app.
pub fn is_minor(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "dist" | "build" | "out" | "target" | "__pycache__" | "coverage")
}

pub fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

/// None for "/" and what is not a full path.
pub fn parent(path: &str) -> Option<&str> {
    match path.rsplit_once('/')? {
        ("", _) => Some("/"),
        (parent, _) => Some(parent),
    }
}

/// As one word for a shell.
pub fn as_word(path: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+,:@%".contains(c);
    if path.chars().all(plain) {
        path.into()
    } else if path.contains(char::is_control) {
        // A line break would run what comes before it
        let escaped: String = path.chars().map(|c| if c.is_control() { format!("\\{:03o}", c as u32) } else if "\\'".contains(c) { format!("\\{c}") } else { c.into() }).collect();
        format!("$'{escaped}'")
    } else {
        quote(path)
    }
}

fn check_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty() || name.contains(['/', '\0']) || name == "." || name == ".." {
        bail!("“{name}” cannot be a name");
    }
    Ok(())
}

/// Never replaces anything.
pub fn create(folder: &Path, name: &str, as_folder: bool) -> anyhow::Result<()> {
    check_name(name)?;
    let path = folder.join(name);
    let result = if as_folder { fs::create_dir(&path) } else { fs::File::create_new(&path).map(drop) };
    match result {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => bail!("There is already a “{name}”"),
        result => result.with_context(|| format!("Could not make “{name}”")),
    }
}

/// Never replaces anything.
pub fn rename(path: &Path, name: &str) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    check_name(name)?;
    let new = path.with_file_name(name);
    let old = fs::symlink_metadata(path)?;
    // The same one if only the case changes
    if fs::symlink_metadata(&new).is_ok_and(|n| (n.dev(), n.ino()) != (old.dev(), old.ino())) {
        bail!("There is already a “{name}”");
    }
    fs::rename(path, new).with_context(|| format!("Could not rename to “{name}”"))
}

/// Returns where it is now.
pub fn trash(path: &Path) -> anyhow::Result<Option<PathBuf>> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().context("the path is not text")?));
    let mut now = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut now))
        .map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))?;
    Ok(now.and_then(|url| url.path()).map(|path| path.to_string().into()))
}

pub fn icon(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_lowercase()).unwrap_or_default();
    match ending.as_str() {
        "md" | "txt" | "rst" | "hwp" | "hwpx" | "doc" | "docx" => "📝",
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "icns" | "heic" => "🖼",
        "pdf" => "📕",
        "json" | "toml" | "yaml" | "yml" | "lock" | "ini" | "conf" | "env" | "plist" => "⚙️",
        "csv" | "xls" | "xlsx" | "db" | "sqlite" => "📊",
        "zip" | "gz" | "tar" | "7z" | "dmg" => "📦",
        "mp3" | "wav" | "m4a" | "mp4" | "mov" | "mkv" => "🎬",
        _ => "📄",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("claudex-files-{name}-{}", std::process::id()));
        _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn folders_come_first() {
        let directory = directory("read");
        for folder in ["src", "Docs", ".git"] {
            fs::create_dir(directory.join(folder)).unwrap();
        }
        for file in ["b.rs", "A.md", "한글.txt"] {
            fs::write(directory.join(file), "").unwrap();
        }
        std::os::unix::fs::symlink("src", directory.join("link")).unwrap();
        std::os::unix::fs::symlink("nowhere", directory.join("broken")).unwrap();
        let root = Root::Here(directory.clone());
        let list = root.read(&root.path()).unwrap();
        let names: Vec<_> = list.entries.iter().map(|e| (e.name.as_str(), e.folder)).collect();
        assert_eq!(names, [(".git", true), ("Docs", true), ("link", true), ("src", true), ("A.md", false), ("b.rs", false), ("broken", false), ("한글.txt", false)]);
        assert!(root.read("/no/such").is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn nothing_is_replaced() {
        let directory = directory("change");
        let read = |name: &str| fs::read_to_string(directory.join(name)).unwrap();
        fs::write(directory.join("a"), "a").unwrap();
        create(&directory, "b", false).unwrap();
        create(&directory, "folder", true).unwrap();
        for name in ["a", "folder", "", "..", "x/y"] {
            assert!(create(&directory, name, false).is_err(), "{name}");
            assert!(rename(&directory.join("b"), name).is_err(), "{name}");
        }
        assert!(create(&directory, "a", true).is_err());
        rename(&directory.join("a"), "A").unwrap();
        rename(&directory.join("b"), "비").unwrap();
        assert_eq!((read("A"), read("비")), ("a".into(), "".into()));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn paths_become_one_word() {
        for path in ["/a/b-c_1.rs", "/한글/파일.md", "/it's $HOME `x` 한글", "/a\nrm -rf x\\'", "/a b;c"] {
            let output = std::process::Command::new("/bin/zsh").args(["-fc", &format!("printf %s {}", as_word(path))]).output().unwrap();
            assert_eq!(String::from_utf8(output.stdout).unwrap(), path);
            assert!(!as_word(path).contains('\n'));
        }
        assert_eq!(as_word("/한글/파일.md"), "/한글/파일.md");
    }
}

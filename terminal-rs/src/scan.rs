//! Finds the projects in a folder.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    /// "Rust", "Git" and so on; empty for a folder that is only a folder
    pub kind: &'static str,
    pub icon: &'static str,
}

pub struct Scan {
    pub root: Found,
    /// Those further down, by path
    pub inside: Vec<Found>,
    /// There were too many folders to look at all of them
    pub incomplete: bool,
}

const DEPTH: usize = 4;
const MOST_FOLDERS: usize = 20_000;
/// Large, and nothing in them is a project of its own
const SKIPPED: [&str; 11] =
    ["node_modules", "target", "build", "dist", "vendor", "Pods", "venv", "__pycache__", "DerivedData", "Library", "Applications"];

/// The first that is there says what the project is.
const KINDS: [(&str, &str, &str); 16] = [
    ("ProjectSettings", "Unity", "🎮"),
    ("pubspec.yaml", "Flutter", "📱"),
    ("Cargo.toml", "Rust", "💻"),
    ("Package.swift", "Swift", "📱"),
    ("build.gradle", "Gradle", "📱"),
    ("build.gradle.kts", "Gradle", "📱"),
    ("go.mod", "Go", "💻"),
    ("pyproject.toml", "Python", "🔬"),
    ("requirements.txt", "Python", "🔬"),
    ("setup.py", "Python", "🔬"),
    ("package.json", "Node", "🌐"),
    ("CMakeLists.txt", "CMake", "🔧"),
    ("Gemfile", "Ruby", "💻"),
    ("pom.xml", "Java", "💻"),
    (".git", "Git", "📁"),
    ("CLAUDE.md", "Claude", "📁"),
];

/// Also the folders to look into next.
fn look(path: PathBuf) -> (Found, Vec<PathBuf>) {
    let (mut names, mut folders) = (HashSet::new(), Vec::new());
    for entry in std::fs::read_dir(&path).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        // Links are not followed: they may lead anywhere, even back up
        if entry.file_type().is_ok_and(|t| t.is_dir()) && !name.starts_with('.') && !SKIPPED.contains(&name.as_str()) {
            folders.push(entry.path());
        }
        names.insert(name);
    }
    let kind = KINDS.iter().find(|(marker, ..)| names.contains(*marker)).map(|(_, kind, icon)| (*kind, *icon));
    let xcode = || names.iter().any(|n| n.ends_with(".xcodeproj")).then_some(("Xcode", "📱"));
    let (kind, icon) = match kind {
        Some(kind) if kind.0 != "Git" && kind.0 != "Claude" => kind,
        other => xcode().or(other).unwrap_or(("", "📁")),
    };
    (Found { path, kind, icon }, folders)
}

/// Takes a moment for large folders. Does not look for projects inside of those
/// that are found, except for `root`.
pub fn scan(root: &Path) -> Scan {
    let (root, folders) = look(root.to_path_buf());
    let mut waiting: Vec<_> = folders.into_iter().map(|f| (f, 1)).collect();
    let (mut inside, mut looked, mut incomplete) = (Vec::new(), 0, false);
    while let Some((folder, depth)) = waiting.pop() {
        looked += 1;
        if looked > MOST_FOLDERS {
            incomplete = true;
            break;
        }
        let (found, folders) = look(folder);
        if !found.kind.is_empty() {
            inside.push(found);
        } else if depth < DEPTH {
            waiting.extend(folders.into_iter().map(|f| (f, depth + 1)));
        }
    }
    inside.sort_by_cached_key(|f| f.path.to_string_lossy().to_lowercase());
    Scan { root, inside, incomplete }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_projects_at_different_depths() {
        let root = std::env::temp_dir().join(format!("claudex-scan-{}", std::process::id()));
        for folder in ["app/.git", "app/packages/inner", "group/한글 앱", "group/tool", "x/node_modules/dep", "1/2/3/4/5", "ios/App.xcodeproj", "empty", ".hidden"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["app/package.json", "app/packages/inner/package.json", "group/한글 앱/CLAUDE.md", "group/tool/Cargo.toml", "x/node_modules/dep/package.json", "1/2/3/4/go.mod", "1/2/3/4/5/go.mod", ".hidden/go.mod"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::os::unix::fs::symlink(&root, root.join("group/loop")).unwrap();

        let found = scan(&root);
        assert_eq!((found.root.kind, found.incomplete), ("", false));
        let names: Vec<_> = found.inside.iter().map(|f| (f.path.strip_prefix(&root).unwrap().to_str().unwrap().to_string(), f.kind)).collect();
        let names: Vec<_> = names.iter().map(|(name, kind)| (name.as_str(), *kind)).collect();
        assert_eq!(names, [("1/2/3/4", "Go"), ("app", "Node"), ("group/tool", "Rust"), ("group/한글 앱", "Claude"), ("ios", "Xcode")]);
        // What is inside of a chosen project is still offered
        let found = scan(&root.join("app"));
        assert_eq!((found.root.kind, found.inside.len()), ("Node", 1));
        // Nothing there, or nothing at all
        assert!(scan(&root.join("empty")).inside.is_empty() && scan(&root.join("none")).inside.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

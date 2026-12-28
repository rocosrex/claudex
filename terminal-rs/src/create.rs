//! Creates project folders by the rules in ~/Rocos/_docs/folder-structure:
//! what is confidential or large is on an external disk, and linked to.

use anyhow::{Context, Result, bail, ensure};
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Client,
    Internal,
    Study,
}

impl Kind {
    fn folder(self) -> &'static str {
        match self {
            Kind::Client => "clients",
            Kind::Internal => "internal",
            Kind::Study => "study",
        }
    }
}

/// Where projects go.
#[derive(Clone, Debug, PartialEq)]
pub struct Places {
    pub root: PathBuf,
    /// The external disk, with the same folders as `root`
    pub vault: PathBuf,
}

impl Places {
    /// None on a Mac that is not set up that way.
    pub fn here() -> Option<Self> {
        let root = PathBuf::from(std::env::var_os("HOME")?).join("Rocos");
        root.is_dir().then(|| Self { root, vault: "/Volumes/RocosBlaze/Rocos".into() })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub kind: Kind,
    /// Only for clients, as is `client`
    pub year: String,
    pub client: String,
    pub name: String,
    /// Clients always have it, and no repository at the top
    pub data: bool,
    pub git: bool,
}

fn part<'a>(text: &'a str, what: &str) -> Result<&'a str> {
    let text = text.trim();
    ensure!(!text.is_empty(), "Enter {what}.");
    ensure!(!text.contains(|c: char| matches!(c, '/' | ':') || c.is_control()), "“{text}” cannot be used: / and : are not allowed.");
    ensure!(!text.starts_with(['.', '-', '_']), "“{text}” cannot be used: it must not start with “.”, “-” or “_”.");
    Ok(text)
}

impl Plan {
    /// Of the folder, or what is wrong with it.
    pub fn folder_name(&self) -> Result<String> {
        let name = if self.kind == Kind::Client {
            let year = self.year.trim();
            ensure!(year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()), "The year must have four digits.");
            format!("{year}-{}-{}", part(&self.client, "the client")?, part(&self.name, "a project name")?)
        } else {
            part(&self.name, "a project name")?.to_string()
        };
        let name = crate::hangul::compose(&name).into_owned();
        ensure!(name.len() <= 255, "The name is too long.");
        Ok(name)
    }

    pub fn path(&self, places: &Places) -> Result<PathBuf> {
        Ok(places.root.join(self.kind.folder()).join(self.folder_name()?))
    }

    /// Takes a moment if the external disk is asleep. Either all of the folder
    /// is there afterwards or nothing; what is on the disk already is kept.
    pub fn create(&self, places: &Places) -> Result<PathBuf> {
        let name = self.folder_name()?;
        let path = self.path(places)?;
        let linked = self.data || self.kind == Kind::Client;
        ensure!(!linked || places.vault.is_dir(), "The external disk is not connected: there is no {}.", places.vault.display());
        let above = places.root.join(self.kind.folder());
        std::fs::create_dir_all(&above).with_context(|| format!("Could not create {}", above.display()))?;
        match std::fs::create_dir(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => bail!("{} exists already.", path.display()),
            other => other.with_context(|| format!("Could not create {}", path.display()))?,
        }
        if let Err(error) = self.fill(&path, &places.vault.join(self.kind.folder()).join(&name), &name) {
            // Does not follow the links
            _ = std::fs::remove_dir_all(&path);
            return Err(error);
        }
        Ok(path)
    }

    fn fill(&self, path: &Path, vault: &Path, name: &str) -> Result<()> {
        let today = today();
        match self.kind {
            Kind::Client => {
                link(path, vault, "_biz", &["proposals", "contracts", "invoices", "correspondence", "deliverables"])?;
                link(path, vault, "_data", &["raw", "processed", "results"])?;
                write_new(&vault.join("_data/README.md"), &data_readme(name))?;
                write_new(&path.join("STATUS.md"), &client_status(self.client.trim(), &today))?;
            }
            Kind::Internal => {
                folders(path, &["docs/planning", "docs/specs"])?;
                if self.data {
                    link(path, vault, "_data", &["raw", "processed", "results"])?;
                }
                write_new(&path.join("STATUS.md"), &internal_status(name, &today))?;
            }
            Kind::Study => {
                folders(path, &["notes", "examples", "references"])?;
                if self.data {
                    link(path, vault, "_data", &["dataset", "output"])?;
                }
                write_new(&path.join("README.md"), &study_readme(name, &today))?;
            }
        }
        if self.git && self.kind != Kind::Client {
            if self.data {
                // No slash behind it: that would not match a link
                write_new(&path.join(".gitignore"), "_data\n")?;
            }
            let output = Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(path).stdin(Stdio::null()).output();
            let output = output.context("Could not run git")?;
            ensure!(output.status.success(), "git init failed: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }
}

fn folders(path: &Path, names: &[&str]) -> Result<()> {
    for name in names {
        let folder = path.join(name);
        std::fs::create_dir_all(&folder).with_context(|| format!("Could not create {}", folder.display()))?;
    }
    Ok(())
}

/// Folders on the external disk, below `name`, which the project links to.
fn link(path: &Path, vault: &Path, name: &str, names: &[&str]) -> Result<()> {
    let target = vault.join(name);
    folders(&target, names)?;
    symlink(&target, path.join(name)).with_context(|| format!("Could not link to {}", target.display()))
}

/// Leaves a file that is there alone.
fn write_new(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    match std::fs::File::create_new(path) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        file => file.and_then(|mut f| f.write_all(text.as_bytes())).with_context(|| format!("Could not write {}", path.display())),
    }
}

/// YYYY-MM-DD, by the clock on the wall.
pub fn today() -> String {
    // SAFETY: both pointers are valid, and all zeros is a valid tm
    let now = unsafe {
        let time = libc::time(std::ptr::null_mut());
        let mut now: libc::tm = std::mem::zeroed();
        libc::localtime_r(&time, &mut now);
        now
    };
    format!("{:04}-{:02}-{:02}", now.tm_year + 1900, now.tm_mon + 1, now.tm_mday)
}

fn client_status(client: &str, today: &str) -> String {
    format!(
        "# 프로젝트 상태

- 상태: 검토중
- 유형: 수주 | 공동개발(Co-work)
- 발주처: {client}
- 파트너: [파트너사명] (공동개발인 경우)
- 검토 시작: {today}
- 계약일:
- 납품 예정:
- 비고:
"
    )
}

fn data_readme(name: &str) -> String {
    format!(
        "# _data - {name}

## 데이터 출처
- YYYY-MM-DD: [설명]

## 용량
- raw/: ~XX GB
- processed/: ~XX GB

## 백업 상태
- NAS: ❌
- 외장HDD: ❌
"
    )
}

fn internal_status(name: &str, today: &str) -> String {
    format!(
        "# 프로젝트 상태

- 상태: 기획중 | 개발중 | 운영중 | 중단
- 프로젝트명: {name}
- 시작일: {today}
- 목적: [프로젝트 목적]
- 플랫폼: [Unity/Flutter/Web 등]
- 비고:
"
    )
}

fn study_readme(name: &str, today: &str) -> String {
    format!(
        "# {name}

## 목적
- [학습 목표]

## 참고 자료
- [링크 또는 출처]

## 시작일
- {today}
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(name: &str) -> (PathBuf, Places) {
        let base = std::env::temp_dir().join(format!("claudex-create-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&base);
        let places = Places { root: base.join("Rocos"), vault: base.join("vault") };
        std::fs::create_dir_all(&places.root).unwrap();
        std::fs::create_dir_all(&places.vault).unwrap();
        (base, places)
    }

    fn plan(kind: Kind, name: &str) -> Plan {
        Plan { kind, year: "2026".into(), client: "KRRI".into(), name: name.into(), data: false, git: false }
    }

    #[test]
    fn names_follow_the_rules() {
        assert_eq!(plan(Kind::Client, " catenary ").folder_name().unwrap(), "2026-KRRI-catenary");
        assert_eq!(plan(Kind::Internal, "Mac Deck").folder_name().unwrap(), "Mac Deck");
        assert_eq!(plan(Kind::Study, "\u{1112}\u{1161}\u{11ab}").folder_name().unwrap(), "한");
        for wrong in ["", "  ", "..", ".git", "a/b", "../a", "a:b", "-x", "_data", "a\nb"] {
            for kind in [Kind::Client, Kind::Internal, Kind::Study] {
                assert!(plan(kind, wrong).folder_name().is_err(), "{wrong:?}");
            }
        }
        assert!(plan(Kind::Internal, &"한".repeat(86)).folder_name().is_err());
        for year in ["", "26", "２０２６", "20261"] {
            assert!(Plan { year: year.into(), ..plan(Kind::Client, "a") }.folder_name().is_err());
        }
        assert!(Plan { client: "../x".into(), ..plan(Kind::Client, "a") }.folder_name().is_err());
    }

    #[test]
    fn client_projects_keep_documents_and_data_on_the_disk() {
        let (base, places) = places("client");
        // As left behind by an earlier project of that name
        let vault = places.vault.join("clients/2026-KRRI-선로");
        std::fs::create_dir_all(vault.join("_data")).unwrap();
        std::fs::write(vault.join("_data/README.md"), "mine").unwrap();

        // There is never a repository at the top
        let path = Plan { git: true, ..plan(Kind::Client, "선로") }.create(&places).unwrap();
        assert_eq!(path, places.root.join("clients/2026-KRRI-선로"));
        assert_eq!(std::fs::read_link(path.join("_biz")).unwrap(), vault.join("_biz"));
        assert_eq!(std::fs::read_link(path.join("_data")).unwrap(), vault.join("_data"));
        for folder in ["_biz/proposals", "_biz/contracts", "_biz/invoices", "_biz/correspondence", "_biz/deliverables", "_data/raw", "_data/processed", "_data/results"] {
            assert!(path.join(folder).is_dir(), "{folder}");
        }
        let status = std::fs::read_to_string(path.join("STATUS.md")).unwrap();
        assert!(status.contains("- 발주처: KRRI\n") && status.contains(&format!("- 검토 시작: {}\n", today())), "{status}");
        assert_eq!(std::fs::read_to_string(path.join("_data/README.md")).unwrap(), "mine");
        assert!(!path.join(".git").exists());

        // Not a second time
        std::fs::write(path.join("STATUS.md"), "changed").unwrap();
        let error = plan(Kind::Client, "선로").create(&places).unwrap_err();
        assert!(error.to_string().contains("exists already"), "{error}");
        assert_eq!(std::fs::read_to_string(path.join("STATUS.md")).unwrap(), "changed");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn internal_and_study_projects() {
        let (base, places) = places("internal");
        let path = Plan { data: true, git: true, ..plan(Kind::Internal, "viewer") }.create(&places).unwrap();
        for folder in ["docs/planning", "docs/specs", "_data/raw", "_data/processed", "_data/results", ".git"] {
            assert!(path.join(folder).is_dir(), "{folder}");
        }
        assert!(std::fs::read_to_string(path.join("STATUS.md")).unwrap().contains("- 프로젝트명: viewer\n"));
        std::fs::write(path.join("_data/raw/large"), "").unwrap();
        let output = Command::new("git").args(["status", "--porcelain", "-uall"]).current_dir(&path).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "?? .gitignore\n?? STATUS.md\n");

        let path = plan(Kind::Study, "shader").create(&places).unwrap();
        for folder in ["notes", "examples", "references"] {
            assert!(path.join(folder).is_dir(), "{folder}");
        }
        assert!(std::fs::read_to_string(path.join("README.md")).unwrap().starts_with("# shader\n"));
        assert!(!path.join("_data").exists() && !path.join(".git").exists());
        let path = Plan { data: true, ..plan(Kind::Study, "training") }.create(&places).unwrap();
        assert!(path.join("_data/dataset").is_dir() && path.join("_data/output").is_dir());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn nothing_is_left_of_a_project_that_failed() {
        let (base, places) = places("failed");
        // The disk refuses: a file is where the folder should go
        std::fs::write(places.vault.join("internal"), "").unwrap();
        let wanted = Plan { data: true, ..plan(Kind::Internal, "x") };
        assert!(wanted.create(&places).is_err());
        assert!(!places.root.join("internal/x").exists());

        std::fs::remove_dir_all(&places.vault).unwrap();
        for wanted in [wanted, plan(Kind::Client, "x")] {
            assert!(wanted.create(&places).unwrap_err().to_string().contains("not connected"));
        }
        assert!(!places.root.join("clients").exists() && !places.vault.exists());
        plan(Kind::Internal, "x").create(&places).expect("does not need the disk");
        std::fs::remove_dir_all(base).unwrap();
    }
}

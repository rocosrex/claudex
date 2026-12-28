//! The projects: those of the Claudex app, and those added here. The database of
//! that app is only ever read: a copy is taken whenever it has changed, and
//! everything else works on the copy. Those added here are in a database of
//! their own with the same columns, so that they can be moved there some day.

use crate::hangul;
use crate::ssh::Remote;
use anyhow::Context as _;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub icon: String,
    /// 0xRRGGBB
    pub color: u32,
    pub status: String,
    pub place: Place,
    /// Added here, so it can be changed here
    pub own: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Folder(PathBuf),
    /// This folder is not there now; empty if there never was one
    Missing(PathBuf),
    Ssh(Remote),
}

impl Project {
    pub fn folder(&self) -> Option<&Path> {
        match &self.place {
            Place::Folder(path) => Some(path),
            _ => None,
        }
    }

    pub fn remote(&self) -> Option<&Remote> {
        match &self.place {
            Place::Ssh(remote) => Some(remote),
            _ => None,
        }
    }

    pub fn can_open(&self) -> bool {
        !matches!(self.place, Place::Missing(_))
    }

    pub fn is_same_place(&self, other: &Self) -> bool {
        match (&self.place, &other.place) {
            (Place::Ssh(a), Place::Ssh(b)) => a.is_same_place(b),
            (Place::Folder(a), Place::Folder(b)) => a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b)),
            _ => false,
        }
    }
}

pub struct Projects {
    source: PathBuf,
    copy: PathBuf,
    /// Those added here
    own: PathBuf,
    /// Of the source, when it was copied
    changed: Option<[Option<SystemTime>; 2]>,
}

impl Projects {
    pub fn new(source: PathBuf, copy: PathBuf) -> Self {
        Self { own: copy.with_extension("own.db"), source, copy, changed: None }
    }

    pub fn default_places() -> Option<Self> {
        let support = std::env::home_dir()?.join("Library/Application Support");
        let own = support.join("Claudex Terminal");
        Some(Self { own: own.join("projects.db"), ..Self::new(support.join("claudex/claudex.db"), own.join("claudex.db")) })
    }

    /// In the order they were put in. Others come first, those added here
    /// before the rest, as they are the newest. Also says what went wrong, as
    /// one half may be there without the other.
    pub fn load(&mut self) -> (Vec<Project>, Option<String>) {
        let mut projects = Vec::new();
        let mut problem = None;
        for part in [self.load_own(), self.load_copy()] {
            match part {
                Ok(part) => projects.extend(part),
                Err(error) => problem = Some(format!("{error:#}")),
            }
        }
        match self.positions() {
            Ok(positions) => projects.sort_by_key(|p| positions.get(&p.id).copied()),
            Err(error) => problem = Some(format!("could not read the order of the projects: {error:#}")),
        }
        (projects, problem)
    }

    fn positions(&self) -> anyhow::Result<HashMap<String, i64>> {
        if !self.own.exists() {
            return Ok(HashMap::new());
        }
        let own = open(&self.own)?;
        if !own.table_exists(None, "positions")? {
            return Ok(HashMap::new()); // made before there was an order
        }
        let mut query = own.prepare("SELECT id, position FROM positions")?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keep the projects in this order, also those of the other app: its own
    /// order is not changed.
    pub fn arrange(&self, ids: &[String]) -> anyhow::Result<()> {
        let mut own = self.write()?;
        let transaction = own.transaction()?;
        for (position, id) in ids.iter().enumerate() {
            transaction.execute("INSERT OR REPLACE INTO positions (id, position) VALUES (?1, ?2)", rusqlite::params![id, position as i64])?;
        }
        Ok(transaction.commit()?)
    }

    fn load_own(&self) -> anyhow::Result<Vec<Project>> {
        if !self.own.exists() {
            return Ok(Vec::new());
        }
        let own = list(&self.own, "created_at DESC, rowid ASC").with_context(|| format!("could not read {}", self.own.display()))?;
        Ok(own.into_iter().map(|p| Project { own: true, ..p }).collect())
    }

    fn write(&self) -> anyhow::Result<Connection> {
        if let Some(parent) = self.own.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let own = Connection::open(&self.own).with_context(|| format!("could not open {}", self.own.display()))?;
        std::fs::set_permissions(&self.own, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        own.busy_timeout(Duration::from_millis(500))?;
        own.execute_batch(SCHEMA)?;
        own.execute_batch("CREATE TABLE IF NOT EXISTS positions (id TEXT PRIMARY KEY, position INTEGER NOT NULL)")?;
        Ok(own)
    }

    /// All or none. Their ids are made here.
    pub fn add(&self, projects: &mut [Project]) -> anyhow::Result<()> {
        let mut own = self.write()?;
        let transaction = own.transaction()?;
        // The same for all, which keeps them in this order
        let now: String = transaction.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |row| row.get(0))?;
        for project in projects {
            project.id = uuid::Uuid::new_v4().to_string();
            transaction.execute("INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)", [&project.id, &project.name, &now])?;
            update(&transaction, project)?;
        }
        Ok(transaction.commit()?)
    }

    pub fn update(&self, project: &Project) -> anyhow::Result<()> {
        update(&self.write()?, project)
    }

    /// Only from the list: the folder stays.
    pub fn remove(&self, id: &str) -> anyhow::Result<()> {
        self.write()?.execute("DELETE FROM projects WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Copies the database if it has changed. If that fails the last copy is
    /// used, so the projects do not disappear with the other app.
    fn load_copy(&mut self) -> anyhow::Result<Vec<Project>> {
        let modified = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if !self.source.exists() && !self.copy.exists() {
            return Ok(Vec::new()); // the other app was never used here
        }
        // Recent changes are only in the log
        let changed = Some([modified(&self.source), modified(&beside(&self.source, "-wal"))]);
        if changed != self.changed {
            match self.take_copy() {
                Ok(()) => self.changed = changed,
                Err(error) if self.copy.exists() => eprintln!("using the last copy of the projects: {error:#}"),
                Err(error) => return Err(error),
            }
        }
        // Another window of this app may be replacing the copy right now
        let mut projects = list(&self.copy, ORDER);
        for _ in 0..5 {
            if projects.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            projects = list(&self.copy, ORDER);
        }
        projects.with_context(|| format!("could not read {}", self.copy.display()))
    }

    fn take_copy(&self) -> anyhow::Result<()> {
        let source = open_source(&self.source).with_context(|| format!("could not open {}", self.source.display()))?;
        if let Some(parent) = self.copy.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Another window of this app may be doing the same
        let new = self.copy.with_extension(format!("{}.new", std::process::id()));
        if new.exists() {
            std::fs::remove_file(&new)?; // left over from a crash
        }
        source.execute("VACUUM INTO ?1", [new.to_str().context("the path is not text")?])?;
        // There may be encrypted passwords
        std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        std::fs::rename(new, &self.copy)?;
        Ok(())
    }
}

/// The log ("-wal") or its index ("-shm").
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Both files usually go when the last program closes the database, and SQLite
/// would have to make them again even for reading. It does without if told
/// that nothing will change.
fn open_source(path: &Path) -> rusqlite::Result<Connection> {
    let logged = std::fs::metadata(beside(path, "-wal")).is_ok_and(|m| m.len() > 0);
    if logged || beside(path, "-shm").exists() || !path.exists() {
        return open(path);
    }
    let mut uri = String::from("file:");
    for byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'/' | b'.' | b'-' | b'_' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => uri.push(*byte as char),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri.push_str("?immutable=1");
    Connection::open_with_flags(uri, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI)
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_millis(500))?;
    Ok(connection)
}

/// That of the Claudex app, where each column has been there from the start or
/// is added when it starts.
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS projects (
        id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT, description TEXT DEFAULT '', color TEXT DEFAULT '#6366f1',
        icon TEXT DEFAULT '📁', status TEXT DEFAULT 'active', kanban_stage TEXT DEFAULT 'backlog',
        created_at DATETIME DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')), updated_at DATETIME DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
        sort_order INTEGER DEFAULT 0, ssh_host TEXT DEFAULT '', ssh_port INTEGER DEFAULT 22, ssh_username TEXT DEFAULT '',
        ssh_auth_type TEXT DEFAULT 'key', ssh_password_encrypted TEXT DEFAULT '', ssh_key_path TEXT DEFAULT '',
        ssh_startup_command TEXT DEFAULT '', ssh_remote_path TEXT DEFAULT ''
    )";

fn update(own: &Connection, project: &Project) -> anyhow::Result<()> {
    let nowhere = Remote::default();
    let remote = project.remote().unwrap_or(&nowhere);
    let path = match &project.place {
        Place::Folder(path) | Place::Missing(path) => path.to_str().context("the path is not text")?,
        Place::Ssh(_) => "",
    };
    let port = if remote.port == 0 { 22 } else { remote.port };
    own.execute(
        "UPDATE projects SET name = ?2, icon = ?3, color = ?4, status = ?5, path = ?6, ssh_host = ?7, ssh_port = ?8, ssh_username = ?9,
         ssh_key_path = ?10, ssh_startup_command = ?11, ssh_remote_path = ?12, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
        rusqlite::params![
            project.id, project.name, project.icon, format!("#{:06x}", project.color), project.status, path,
            remote.host, port, remote.user, remote.key, remote.startup, remote.path
        ],
    )?;
    Ok(())
}

const ORDER: &str = "sort_order ASC, created_at DESC";

/// In the order of the Claudex sidebar, which also leaves out archived ones.
fn list(path: &Path, order: &str) -> rusqlite::Result<Vec<Project>> {
    let connection = open(path)?;
    let mut query = connection.prepare(&format!(
        "SELECT id, name, coalesce(icon, ''), coalesce(color, ''), coalesce(status, ''), coalesce(path, ''), coalesce(ssh_host, ''),
         coalesce(ssh_port, 22), coalesce(ssh_username, ''), coalesce(ssh_key_path, ''), coalesce(ssh_startup_command, ''), coalesce(ssh_remote_path, '')
         FROM projects WHERE status IS NOT 'archived' ORDER BY {order}"
    ))?;
    let rows = query.query_map([], |row| {
        let (color, path, host): (String, String, String) = (row.get(3)?, row.get(5)?, row.get(6)?);
        let place = if !host.is_empty() {
            Place::Ssh(Remote {
                host,
                port: row.get::<_, i64>(7)?.try_into().unwrap_or(22),
                user: row.get(8)?,
                key: row.get(9)?,
                startup: row.get(10)?,
                path: row.get(11)?,
            })
        } else if Path::new(&path).is_absolute() && Path::new(&path).is_dir() {
            Place::Folder(path.into())
        } else {
            Place::Missing(path.into())
        };
        Ok(Project {
            id: row.get(0)?,
            name: hangul::compose(&row.get::<_, String>(1)?).into_owned(),
            icon: row.get(2)?,
            color: color.strip_prefix('#').and_then(|c| u32::from_str_radix(c, 16).ok()).filter(|c| *c <= 0xffffff).unwrap_or(0x6366f1),
            status: row.get(4)?,
            place,
            own: false,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_normalization::UnicodeNormalization;

    /// A database like that of Claudex, still open there.
    fn claudex(directory: &Path) -> Connection {
        std::fs::create_dir_all(directory.join("한글 폴더")).unwrap();
        let db = Connection::open(directory.join("claudex.db")).unwrap();
        db.pragma_update(None, "journal_mode", "WAL").unwrap();
        db.execute_batch(
            "CREATE TABLE projects (id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT, color TEXT, icon TEXT, status TEXT DEFAULT 'active',
             created_at DATETIME, sort_order INTEGER DEFAULT 0, ssh_host TEXT DEFAULT '', ssh_port INTEGER DEFAULT 22, ssh_username TEXT, ssh_key_path TEXT, ssh_startup_command TEXT, ssh_remote_path TEXT)",
        )
        .unwrap();
        db
    }

    fn insert(db: &Connection, id: &str, name: &str, path: &str, status: &str, order: i32, host: &str) {
        db.execute(
            "INSERT INTO projects (id, name, path, color, icon, status, created_at, sort_order, ssh_host) VALUES (?1, ?2, ?3, '#22c55e', '📁', ?4, ?1, ?5, ?6)",
            rusqlite::params![id, name, path, status, order, host],
        )
        .unwrap();
    }

    #[test]
    fn reads_a_database_in_use_without_changing_it() {
        let directory = std::env::temp_dir().join(format!("claudex projects 한글 {}", std::process::id()));
        let db = claudex(&directory);
        let folder = directory.join("한글 폴더");
        let nfd: String = "한글 프로젝트".nfd().collect();
        insert(&db, "a", "Later", folder.to_str().unwrap(), "paused", 2, "");
        insert(&db, "b", &nfd, folder.to_str().unwrap(), "active", 1, "");
        insert(&db, "c", "Gone", "/no/such/folder", "active", 3, "");
        insert(&db, "d", "Server", "", "active", 4, "example.com");
        insert(&db, "e", "Old", "/tmp", "archived", 0, "");
        let read = |name: &str| std::fs::read(directory.join(name)).unwrap();
        let before = (read("claudex.db"), read("claudex.db-wal"));

        let mut projects = Projects::new(directory.join("claudex.db"), directory.join("copy/claudex.db"));
        let list = projects.load_copy().unwrap();
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["한글 프로젝트", "Later", "Gone", "Server"]);
        assert_eq!(list.iter().map(|p| &p.place).collect::<Vec<_>>(), [&Place::Folder(folder.clone()), &Place::Folder(folder), &Place::Missing("/no/such/folder".into()), &Place::Ssh(Remote { host: "example.com".into(), port: 22, ..Default::default() })]);
        assert_eq!((list[0].color, list[1].status.as_str()), (0x22c55e, "paused"));
        assert_eq!((read("claudex.db"), read("claudex.db-wal")), before);

        // Changes made by the other app are seen
        insert(&db, "f", "New", "/tmp", "active", 5, "");
        assert_eq!(projects.load_copy().unwrap().len(), 5);
        // Also after it was closed and its log removed; the SQLite of macOS
        // leaves that to us
        insert(&db, "g", "Last", "/tmp", "active", 6, "");
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        drop(db);
        for name in ["claudex.db-wal", "claudex.db-shm"] {
            _ = std::fs::remove_file(directory.join(name));
        }
        let before = read("claudex.db");
        assert_eq!(projects.load_copy().unwrap().len(), 6);
        assert_eq!(read("claudex.db"), before);
        assert!(!directory.join("claudex.db-wal").exists());
        // Without the database the last copy is used
        std::fs::rename(directory.join("claudex.db"), directory.join("moved.db")).unwrap();
        assert_eq!(projects.load_copy().unwrap().len(), 6);
        assert_eq!(Projects::new(directory.join("none.db"), directory.join("none/copy.db")).load(), (Vec::new(), None));
        std::fs::write(directory.join("bad.db"), "not a database").unwrap();
        assert!(Projects::new(directory.join("bad.db"), directory.join("none/copy.db")).load().1.is_some());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn projects_added_here_are_kept_apart() {
        let directory = std::env::temp_dir().join(format!("claudex-projects-own-{}", std::process::id()));
        let db = claudex(&directory);
        insert(&db, "a", "Theirs", "/tmp", "active", 0, "");
        let mut projects = Projects::new(directory.join("claudex.db"), directory.join("copy.db"));
        let before = std::fs::read(directory.join("claudex.db-wal")).unwrap();
        let project = |name: &str, place| Project { id: String::new(), name: name.into(), icon: "🚀".into(), color: 0x00ff7f, status: "active".into(), place, own: true };
        let remote = Remote { host: "box".into(), user: "me".into(), port: 2222, key: "~/.ssh/k".into(), path: "~/앱".into(), startup: "ls".into() };
        let mut new = [project("한글", Place::Folder(directory.join("한글 폴더"))), project("Server", Place::Ssh(remote))];
        projects.add(&mut new).unwrap();
        let (list, problem) = projects.load();
        assert_eq!((&list[..2], problem), (&new[..], None));
        assert_eq!((list.len(), list[2].name.as_str(), list[2].own), (3, "Theirs", false));
        assert!(new[0].id.len() == 36 && new[0].id != new[1].id);

        new[0].name = "Renamed".into();
        new[0].place = Place::Missing("/no/such".into());
        projects.update(&new[0]).unwrap();
        projects.remove(&new[1].id).unwrap();
        let list = projects.load().0;
        assert_eq!((list.len(), &list[0]), (2, &new[0]));
        new[0].status = "archived".into();
        projects.update(&new[0]).unwrap();
        assert_eq!(projects.load().0.len(), 1);
        assert_eq!(std::fs::read(directory.join("claudex.db-wal")).unwrap(), before);
        // They do not depend on the other app
        drop(db);
        new[0].status = "active".into();
        projects.update(&new[0]).unwrap();
        let mut alone = Projects { own: projects.own.clone(), ..Projects::new(directory.join("none.db"), directory.join("none-copy.db")) };
        assert_eq!((alone.load().0.len(), alone.load().1), (1, None));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_order_is_kept() {
        let directory = std::env::temp_dir().join(format!("claudex-projects-order-{}", std::process::id()));
        let db = claudex(&directory);
        for (order, id) in ["a", "b", "c"].into_iter().enumerate() {
            insert(&db, id, id, "/tmp", "active", order as i32, "");
        }
        let mut projects = Projects::new(directory.join("claudex.db"), directory.join("copy.db"));
        let before = std::fs::read(directory.join("claudex.db-wal")).unwrap();
        let names = |projects: &mut Projects| {
            let (list, problem) = projects.load();
            assert_eq!(problem, None);
            list.into_iter().map(|p| p.name).collect::<String>()
        };
        projects.arrange(&["c".into(), "a".into(), "b".into()]).unwrap();
        assert_eq!(names(&mut projects), "cab");
        assert_eq!(std::fs::read(directory.join("claudex.db-wal")).unwrap(), before);
        // New ones are first, wherever they come from
        let new = |name: &str| Project { id: String::new(), name: name.into(), icon: String::new(), color: 0, status: "active".into(), place: Place::Folder("/tmp".into()), own: true };
        let mut own = [new("x")];
        projects.add(&mut own).unwrap();
        insert(&db, "d", "d", "/tmp", "active", 9, "");
        assert_eq!(names(&mut projects), "xdcab");
        projects.arrange(&["b".into(), own[0].id.clone(), "a".into(), "d".into(), "c".into()]).unwrap();
        assert_eq!(names(&mut projects), "bxadc");
        // A database from before there was an order
        Connection::open(&projects.own).unwrap().execute_batch("DROP TABLE positions").unwrap();
        assert_eq!(names(&mut projects), "xabcd");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn found_while_a_syllable_is_being_composed() {
        for typed in ["", "ㅎ", "하", "한", "한ㄱ", "한그", "한글", "글 앱", "claude", " 한글 "] {
            assert!(hangul::contains("한글 앱 Claudex", typed), "{typed}");
        }
        // "각" is on the way to "가구", "갃" to "각시"
        assert!(hangul::contains("가구", "각"));
        assert!(hangul::contains("각시", "갃"));
        assert!(!hangul::contains("한글", "한국"));
    }

    #[test]
    fn several_windows_can_load_at_once() {
        let directory = std::env::temp_dir().join(format!("claudex-projects-at-once-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let (source, copy) = (directory.join("source.db"), directory.join("copy.db"));
        let db = Connection::open(&source).unwrap();
        db.execute_batch(
            "CREATE TABLE projects (id, name, path, color, icon, status, created_at, sort_order, ssh_host, ssh_port, ssh_username, ssh_key_path, ssh_startup_command, ssh_remote_path);
             INSERT INTO projects (id, name) VALUES ('a', 'A');",
        )
        .unwrap();
        // Each thread is a process in reality, so do not share the name of the
        // file that is being made: only replacing and reading are tried here
        Projects::new(source.clone(), copy.clone()).load_copy().unwrap();
        let replacing = {
            let (directory, copy) = (directory.clone(), copy.clone());
            std::thread::spawn(move || {
                for _ in 0..200 {
                    std::fs::copy(&copy, directory.join("next.db")).unwrap();
                    std::fs::rename(directory.join("next.db"), &copy).unwrap();
                }
            })
        };
        let mut projects = Projects::new(source, copy);
        projects.load_copy().unwrap();
        while !replacing.is_finished() {
            assert_eq!(projects.load_copy().unwrap().len(), 1);
        }
        replacing.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

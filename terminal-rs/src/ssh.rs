//! Projects on other computers, reached through the `ssh` of the Mac. It knows
//! the user's keys, agent and `~/.ssh/config`; passwords are asked for in the
//! terminal and never kept.

use crate::files::{Entry, Folder};
use anyhow::{Context as _, bail};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remote {
    /// Also a name from `~/.ssh/config`
    pub host: String,
    /// Empty: whatever ssh takes
    pub user: String,
    /// 0 or 22: whatever ssh takes
    pub port: u16,
    pub key: String,
    /// Empty: where one gets after login
    pub path: String,
    /// Run in each new terminal
    pub startup: String,
}

/// Also right for the shells of other systems.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Like `quote`, but "~" is still the home folder there.
fn quote_path(path: &str) -> String {
    match path.strip_prefix('~') {
        Some("") => "\"$HOME\"".into(),
        Some(rest) if rest.starts_with('/') => format!("\"$HOME\"{}", quote(rest)),
        _ => quote(path),
    }
}

/// It wants a password, which only a terminal can ask for.
#[derive(Debug)]
pub struct NoKey;

impl std::fmt::Display for NoKey {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("This computer did not accept a key. You can still add the project: the terminal will ask for the password.")
    }
}

impl std::error::Error for NoKey {}

/// Where ssh keeps its connections, so that all terminals and lists of files
/// of one computer share one: it is quick, and a password is asked for once.
fn connections() -> Option<String> {
    let folder = std::env::home_dir()?.join(".ssh");
    let path = folder.join("cdx-%C").to_str()?.to_string();
    // "%C" becomes 40 characters and ssh adds 17; the system allows 103
    (folder.is_dir() && !path.contains(' ') && path.len() - 2 + 40 + 17 <= 103).then_some(path)
}

#[derive(Debug, PartialEq)]
pub struct Listing {
    pub path: String,
    /// Names of the folders there, and whether each looks like a project
    pub folders: Vec<(String, bool)>,
}

impl Remote {
    pub fn is_same_place(&self, other: &Self) -> bool {
        let port = |r: &Self| if r.port == 0 { 22 } else { r.port };
        let path = |r: &Self| r.path.trim_end_matches('/').to_string();
        (&self.host, &self.user, port(self), path(self)) == (&other.host, &other.user, port(other), path(other))
    }

    fn options(&self) -> Vec<String> {
        // Remembers new computers, still refuses one that has changed
        let mut options = vec!["-o".into(), "StrictHostKeyChecking=accept-new".into(), "-o".into(), "ServerAliveInterval=30".into()];
        if let Some(path) = connections() {
            // Kept for a while after the last one is done
            for option in ["ControlMaster=auto".into(), "ControlPersist=120".into(), format!("ControlPath={path}")] {
                options.extend(["-o".into(), option]);
            }
        }
        if !self.key.is_empty() {
            let home = std::env::home_dir().unwrap_or_default();
            let key = self.key.strip_prefix("~/").map(|rest| home.join(rest).to_string_lossy().into_owned());
            options.extend(["-i".into(), key.unwrap_or_else(|| self.key.clone())]);
        }
        if self.port != 0 && self.port != 22 {
            options.extend(["-p".into(), self.port.to_string()]);
        }
        options
    }

    pub fn destination(&self) -> String {
        if self.user.is_empty() { self.host.clone() } else { format!("{}@{}", self.user, self.host) }
    }

    /// For a terminal: a shell in the folder there, after `run` if given.
    pub fn command(&self, run: Option<&str>) -> String {
        let mut there = String::new();
        if !self.path.is_empty() {
            there += &format!("cd {} || echo; ", quote_path(&self.path));
        }
        let shell = r#"exec "${SHELL:-/bin/sh}" -l"#;
        let first: Vec<_> = [self.startup.trim(), run.unwrap_or_default()].into_iter().filter(|c| !c.is_empty()).collect();
        if first.is_empty() {
            there += shell;
        } else {
            // Interactive, as programs are often only found through .zshrc and
            // the like. On lines of their own: a command may end in a comment
            there += &format!("{shell} -i -c {}", quote(&format!("{}\n{shell}", first.join("\n"))));
        }
        let ssh: Vec<_> = ["ssh".into(), "-t".into()]
            .into_iter()
            .chain(self.options())
            .chain(["--".into(), self.destination(), format!("exec sh -c {}", quote(&there))])
            .map(|word: String| quote(&word))
            .collect();
        // 255 is an error of ssh itself. The terminal would close before it
        // could be read
        format!(
            "while {}; [ $? -eq 255 ]; do printf '\\r\\n[Not connected. Return: try again, Control-C: close] '; read -r _ || break; done",
            ssh.join(" ")
        )
    }

    /// Folders in `path` there. Takes a moment, and never asks for anything.
    pub fn list(&self, path: &str) -> anyhow::Result<Listing> {
        self.list_with(&program(), path)
    }

    /// Everything in `path` there. Like `list`.
    pub fn files(&self, path: &str) -> anyhow::Result<Folder> {
        self.files_with(&program(), path)
    }

    fn files_with(&self, ssh: &str, path: &str) -> anyhow::Result<Folder> {
        let each = r#"for f in * .[!.]* ..?*; do
  if [ -d "$f" ]; then t=d; elif [ -e "$f" ] || [ -L "$f" ]; then t=f; else continue; fi
  printf '%s%s\0' "$t" "$f"
done
"#;
        let (path, parts) = self.ask(ssh, path, each)?;
        let entries = parts.iter().filter_map(|p| Some(Entry { name: p.get(1..)?.to_string(), folder: p.starts_with('d') })).collect();
        Ok(Folder { path, entries, modified: None })
    }

    fn list_with(&self, ssh: &str, path: &str) -> anyhow::Result<Listing> {
        let each = r#"for d in */; do
  [ -d "$d" ] || continue
  p=0
  for f in .git CLAUDE.md package.json Cargo.toml pyproject.toml requirements.txt go.mod pubspec.yaml CMakeLists.txt docker-compose.yml; do
    [ -e "$d$f" ] && p=1 && break
  done
  printf '%s%s\0' "$p" "${d%/}"
done
"#;
        let (path, parts) = self.ask(ssh, path, each)?;
        let mut folders: Vec<_> = parts.iter().filter_map(|p| Some((p.get(1..)?.to_string(), p.starts_with('1')))).collect();
        folders.sort_by_cached_key(|(name, _)| name.to_lowercase());
        Ok(Listing { path, folders })
    }

    /// Run a script in the folder there. Returns the full path of the folder
    /// and what was printed, split at each \0.
    fn ask(&self, ssh: &str, path: &str, script: &str) -> anyhow::Result<(String, Vec<String>)> {
        const START: &str = "claudex-list";
        let target = if path.is_empty() { "~" } else { path };
        let script = format!("cd {} || exit 3\nprintf '{START}\\0%s\\0' \"$(pwd)\"\n{script}", quote_path(target));
        let mut child = Command::new(ssh)
            .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
            .args(self.options())
            .args(["--", &self.destination(), "exec sh -s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start ssh")?;
        // Fails if ssh ends early; it then says why itself
        _ = child.stdin.take().context("no input")?.write_all(script.as_bytes());
        let output = child.wait_with_output()?;
        let text = String::from_utf8_lossy(&output.stdout);
        // The shell there may greet first
        let Some((_, list)) = text.split_once(&format!("{START}\0")) else {
            let error = String::from_utf8_lossy(&output.stderr);
            let error = error.lines().map(str::trim).rfind(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added")).unwrap_or("no answer");
            if output.status.code() == Some(3) {
                bail!("There is no folder {target}");
            }
            if error.contains("Permission denied") {
                return Err(NoKey.into());
            }
            bail!("{error}");
        };
        let mut parts = list.split('\0');
        let path = parts.next().unwrap_or_default().to_string();
        Ok((path, parts.filter(|p| p.len() > 1).map(String::from).collect()))
    }
}

fn program() -> String {
    // Pictures are taken with a server that must not get into known_hosts
    #[cfg(feature = "snapshot")]
    if let Ok(ssh) = std::env::var("CLAUDEX_SSH") {
        return ssh;
    }
    "/usr/bin/ssh".into()
}

/// Only for git
const NO_SHELL: [&str; 4] = ["github.com", "gitlab.com", "bitbucket.org", "ssh.dev.azure.com"];

/// The names in `~/.ssh/config`, without patterns.
pub fn known_hosts() -> Vec<String> {
    let path = std::env::home_dir().unwrap_or_default().join(".ssh/config");
    hosts_in(&path)
}

fn hosts_in(config: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(config).unwrap_or_default();
    let mut hosts = Vec::new();
    for line in text.lines() {
        let mut words = line.split(|c: char| c.is_whitespace() || c == '=').filter(|w| !w.is_empty());
        if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("host")) {
            continue;
        }
        for host in words.take_while(|w| !w.starts_with('#')).map(|w| w.trim_matches('"')) {
            if !host.contains(['*', '?', '!']) && !NO_SHELL.contains(&host) && !hosts.iter().any(|h| h == host) {
                hosts.push(host.to_string());
            }
        }
    }
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Stands in for ssh: notes its arguments and runs the command here, like
    /// the login shell of the other computer would.
    fn fake(name: &str, login: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join(format!("claudex-ssh-{name}-{}", std::process::id()));
        std::fs::create_dir_all(directory.join("it's 한글 $x/app/.git")).unwrap();
        std::fs::create_dir_all(directory.join("it's 한글 $x/Notes")).unwrap();
        let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n{login}\nfor last; do :; done\nexec /bin/zsh -c \"$last\"\n");
        std::fs::write(directory.join("ssh"), script).unwrap();
        std::fs::set_permissions(directory.join("ssh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        directory
    }

    #[test]
    fn folders_are_listed_whatever_their_names() {
        let directory = fake("list", "echo 'Welcome!'");
        let ssh = directory.join("ssh");
        let remote = Remote { host: "box".into(), user: "me".into(), port: 2222, key: "~/.ssh/k".into(), ..Default::default() };
        let folder = directory.join("it's 한글 $x");
        let list = remote.list_with(ssh.to_str().unwrap(), folder.to_str().unwrap()).unwrap();
        assert_eq!(list.folders, [("app".to_string(), true), ("Notes".into(), false)]);
        assert!(list.path.ends_with("it's 한글 $x"));
        let args = std::fs::read_to_string(directory.join("args")).unwrap();
        assert!(args.contains("BatchMode=yes") && args.contains("-p\n2222\n") && args.contains("--\nme@box\n") && !args.contains("~/"));
        std::fs::write(folder.join(".env"), "").unwrap();
        std::fs::write(folder.join("line\nbreak"), "").unwrap();
        let files = remote.files_with(ssh.to_str().unwrap(), folder.to_str().unwrap()).unwrap();
        let mut names: Vec<_> = files.entries.iter().map(|e| (e.name.as_str(), e.folder)).collect();
        names.sort();
        assert_eq!((names, files.path), (vec![(".env", false), ("Notes", true), ("app", true), ("line\nbreak", false)], list.path.clone()));
        assert!(remote.files_with(ssh.to_str().unwrap(), folder.join("Notes").to_str().unwrap()).unwrap().entries.is_empty());
        let home = remote.list_with(ssh.to_str().unwrap(), "").unwrap();
        assert_eq!(Path::new(&home.path).canonicalize().unwrap(), std::env::home_dir().unwrap().canonicalize().unwrap());
        assert!(remote.list_with(ssh.to_str().unwrap(), "/no/such").unwrap_err().to_string().contains("no folder"));
        std::fs::remove_dir_all(directory).unwrap();

        let directory = fake("refused", "echo 'me@box: Permission denied (publickey,password).' >&2; exit 255");
        let error = remote.list_with(directory.join("ssh").to_str().unwrap(), "").unwrap_err().to_string();
        assert!(error.contains("will ask for the password"), "{error}");
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// Runs what the terminal would, with the stand-in for ssh.
    fn terminal(directory: &Path, command: &str) -> String {
        let path = format!("{}:/usr/bin:/bin", directory.display());
        // The shell there: says what it was asked to run, then runs it
        let shell = directory.join("shell");
        std::fs::write(&shell, "#!/bin/sh\necho \"shell in $(pwd | sed 's,.*/,,')\"\n[ \"$3\" = -c ] && SHELL=/usr/bin/true && export SHELL && eval \"$4\"\nexit 0\n").unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new("/bin/zsh").args(["-c", command]).env("PATH", path).env("SHELL", shell).stdin(Stdio::null()).output().unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn a_terminal_opens_in_the_folder_and_runs_what_was_asked() {
        let directory = fake("terminal", "");
        let path = directory.join("it's 한글 $x").to_str().unwrap().to_string();
        let mut remote = Remote { host: "box".into(), path, ..Default::default() };
        assert_eq!(terminal(&directory, &remote.command(None)).trim(), "shell in it's 한글 $x");
        remote.startup = "echo \"it's $((1+1))\" # comment".into();
        assert_eq!(terminal(&directory, &remote.command(Some("echo claude"))).lines().collect::<Vec<_>>(), ["shell in it's 한글 $x", "it's 2", "claude"]);
        // A folder that is gone still gives a shell
        remote = Remote { path: "/no/such".into(), ..remote };
        assert!(terminal(&directory, &remote.command(None)).contains("shell in"));
        std::fs::remove_dir_all(directory).unwrap();

        // An error stays readable
        let directory = fake("error", "exit 255");
        assert!(terminal(&directory, &remote.command(None)).contains("Not connected"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn hosts_come_from_the_ssh_config() {
        let path = std::env::temp_dir().join(format!("claudex-ssh-config-{}", std::process::id()));
        std::fs::write(&path, "# Host no\nHost one two *.example.com github.com\n  HostName 1.2.3.4\nhost=three # four\nHost *\nHost one\nMatch host x\n").unwrap();
        assert_eq!(hosts_in(&path), ["one", "two", "three"]);
        std::fs::remove_file(path).unwrap();
        assert!(hosts_in(Path::new("/no/such")).is_empty());
    }
}

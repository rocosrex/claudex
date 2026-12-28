//! What Claude Code tells about itself: it finished, or it waits for the user.
//! Its hooks (`claude_hooks.rs`) send this to a socket of this app.

use crate::terminal::process;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::EntityId;
use serde_json::Value;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Holds the path of the socket in all terminals of this app. Hooks do nothing
/// where it is missing.
pub const VARIABLE: &str = "CLAUDEX_TERMINAL";

pub const TICK: Duration = Duration::from_millis(500);
/// How long a card stays, in ticks. One with a question stays until it is seen
const CARD: u32 = 16;
/// Ticks of blinking, if it is not a question
const BLINKS: u32 = 6;

static SOCKET: OnceLock<PathBuf> = OnceLock::new();

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// It cannot go on without the user
    Asks(String),
    Finished(String),
    /// It goes on, or is gone: nothing to tell any more
    Works,
}

#[derive(Debug, PartialEq)]
pub struct Message {
    /// The terminal it comes from, see `Session::device`
    pub device: u32,
    pub event: Event,
}

/// For the terminals of this app; empty if there is no socket, so that they
/// do not inherit that of another copy.
pub fn socket() -> String {
    SOCKET.get().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Call this before the first terminal is opened.
pub fn listen() -> anyhow::Result<UnboundedReceiver<Message>> {
    let folder = std::env::home_dir().unwrap_or_default().join("Library/Application Support/Claudex Terminal");
    std::fs::create_dir_all(&folder)?;
    remove_old(&folder);
    let path = folder.join(format!("notify-{}.sock", std::process::id()));
    let messages = listen_at(&path)?;
    _ = SOCKET.set(path);
    Ok(messages)
}

pub fn listen_at(path: &Path) -> anyhow::Result<UnboundedReceiver<Message>> {
    _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, PermissionsExt::from_mode(0o600))?;
    let (tx, rx) = unbounded();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            // One that is slow must not hold up the others
            std::thread::spawn(move || receive(stream, &tx));
        }
    });
    Ok(rx)
}

/// Sockets of copies that are no longer running.
fn remove_old(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours = name.to_str().is_some_and(|n| n.starts_with("notify-") && n.ends_with(".sock"));
        if ours && UnixStream::connect(entry.path()).is_err() {
            _ = std::fs::remove_file(entry.path());
        }
    }
}

fn receive(stream: UnixStream, tx: &UnboundedSender<Message>) {
    // Before reading: the sender is still waiting, so it can be looked up
    let Some(origin) = peer(&stream).and_then(process::origin) else { return };
    let mut json = Vec::new();
    _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if stream.take(1 << 24).read_to_end(&mut json).is_err() || is_script(&origin.arguments) {
        return;
    }
    if let Some(event) = claude(&json) {
        _ = tx.unbounded_send(Message { device: origin.device, event });
    }
}

fn peer(stream: &UnixStream) -> Option<i32> {
    let mut pid: libc::pid_t = 0;
    let mut size = size_of_val(&pid) as libc::socklen_t;
    // SAFETY: the option is a pid_t, and `size` is that of `pid`.
    let result = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&raw mut pid).cast(), &mut size) };
    (result == 0 && pid > 0).then_some(pid)
}

/// Claude answers a program (`claude -p`), not the user.
fn is_script(arguments: &[String]) -> bool {
    arguments.iter().skip(1).take_while(|a| *a != "--").any(|a| matches!(a.as_str(), "-p" | "--print" | "-cp" | "-pc"))
}

/// The input of a hook of Claude Code.
fn claude(json: &[u8]) -> Option<Event> {
    let input: Value = serde_json::from_slice(json).ok()?;
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    Some(match input["hook_event_name"].as_str()? {
        "Stop" => Event::Finished(plain(text("last_assistant_message"))),
        "StopFailure" => Event::Finished(plain(&format!("Stopped by an error: {}", text("error")))),
        "PermissionRequest" | "PreToolUse" => Event::Asks(question(text("tool_name"), &input["tool_input"])),
        "UserPromptSubmit" | "SessionEnd" => Event::Works,
        _ => return None,
    })
}

fn question(tool: &str, input: &Value) -> String {
    match tool {
        "AskUserQuestion" => plain(input["questions"][0]["question"].as_str().unwrap_or("Claude has a question")),
        "ExitPlanMode" => "The plan is ready for your approval".into(),
        _ => {
            let detail = ["command", "file_path", "url", "description"].iter().find_map(|key| input[key].as_str());
            let detail = detail.map(|d| format!(": {}", short(d))).unwrap_or_default();
            format!("Allow {tool}{detail}?")
        }
    }
}

/// The beginning, on one line.
fn short(text: &str) -> String {
    const MOST: usize = 160;
    // Enough of it, even if most is white space
    let words = text.split_whitespace().take(MOST).collect::<Vec<_>>().join(" ");
    let words: String = words.chars().filter(|c| !c.is_control()).collect();
    match words.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", words[..end].trim_end()),
        None => words,
    }
}

/// Without most of the Markdown.
fn plain(text: &str) -> String {
    let lines = text.lines().map(|line| line.trim_start().trim_start_matches(['#', '>']).trim_start()).filter(|line| !line.starts_with("```"));
    let text = lines.take(40).collect::<Vec<_>>().join(" ");
    short(&text.replace("**", "").replace('`', ""))
}

/// About one terminal, until the user has seen it.
pub struct Notice {
    pub terminal: EntityId,
    pub asks: bool,
    pub text: String,
    /// In ticks
    age: u32,
    /// Ticks left for its card
    card: u32,
}

impl Notice {
    pub fn has_card(&self) -> bool {
        self.card > 0
    }

    fn blinks(&self) -> bool {
        self.asks || self.age <= BLINKS
    }

    /// Off for every other tick while it blinks.
    pub fn is_lit(&self) -> bool {
        !self.blinks() || self.age.is_multiple_of(2)
    }
}

/// The newest is last. One for each terminal at most.
#[derive(Default)]
pub struct Notices(Vec<Notice>);

impl Notices {
    pub fn add(&mut self, terminal: EntityId, asks: bool, text: String) {
        self.remove(terminal);
        self.0.push(Notice { terminal, asks, text, age: 0, card: CARD });
    }

    pub fn remove(&mut self, terminal: EntityId) {
        self.0.retain(|n| n.terminal != terminal);
    }

    pub fn retain(&mut self, keep: impl Fn(EntityId) -> bool) {
        self.0.retain(|n| keep(n.terminal));
    }

    pub fn close_card(&mut self, terminal: EntityId) {
        if let Some(notice) = self.0.iter_mut().find(|n| n.terminal == terminal) {
            notice.card = 0;
        }
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Notice> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Time goes on for the cards only while the window is `watched`. Returns
    /// whether anything looks different.
    pub fn tick(&mut self, watched: bool) -> bool {
        let mut changed = false;
        for notice in &mut self.0 {
            changed |= notice.blinks();
            // Stays even for a question that is open for days
            notice.age = notice.age.wrapping_add(1);
            if watched && !notice.asks && notice.card > 0 {
                notice.card -= 1;
                changed |= notice.card == 0;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_hooks::COMMAND;
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn event(json: &str) -> Option<Event> {
        claude(json.as_bytes())
    }

    #[test]
    fn hooks_are_understood() {
        let asks = |text: &str| Some(Event::Asks(text.into()));
        assert_eq!(event(r###"{"hook_event_name":"Stop","last_assistant_message":"## 완료\n\n**테스트**를 `모두` 통과했습니다.\n```sh\nls"}"###), Some(Event::Finished("완료 테스트를 모두 통과했습니다. ls".into())));
        assert_eq!(event(r#"{"hook_event_name":"Stop"}"#), Some(Event::Finished("".into())));
        assert_eq!(event(r#"{"hook_event_name":"PermissionRequest","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Tea or coffee?"}]}}"#), asks("Tea or coffee?"));
        assert_eq!(event(r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"git push\n  origin","description":"Push"}}"#), asks("Allow Bash: git push origin?"));
        assert_eq!(event(r#"{"hook_event_name":"PermissionRequest","tool_name":"mcp__x"}"#), asks("Allow mcp__x?"));
        assert_eq!(event(r#"{"hook_event_name":"UserPromptSubmit","prompt":"x"}"#), Some(Event::Works));
        for other in ["", "{", "[]", "3", r#"{"hook_event_name":"Notification"}"#, r#"{"hook_event_name":7}"#] {
            assert_eq!(event(other), None, "{other}");
        }
        assert_eq!(short(&"가".repeat(500)).chars().count(), 161);
    }

    #[test]
    fn scripts_are_told_apart() {
        let is_script = |line: &str| is_script(&line.split(' ').map(String::from).collect::<Vec<_>>());
        assert!(is_script("claude -p hello") && is_script("node /x/claude --print"));
        assert!(!is_script("claude") && !is_script("claude --model haiku") && !is_script("claude -- -p"));
    }

    /// Run the hook as Claude Code does, in a terminal of its own.
    fn run_hook(socket: Option<&Path>, program: &str) -> std::process::Output {
        // `script` opens a terminal; perl leaves it, as the hooks do, and has
        // the name and arguments of `program`
        let hook = r#"use POSIX; my $p = fork; if (!$p) { setsid; exec '/bin/sh', '-c', $ENV{HOOK} } waitpid $p, 0; exit $? >> 8"#;
        let mut command = Command::new("/usr/bin/script");
        command.args(["-q", "/dev/null", "/usr/bin/perl", "-e", hook]).args(program.split(' ')).env_remove(VARIABLE);
        command.env("HOOK", format!("printf '%s' '{{\"hook_event_name\":\"Stop\",\"last_assistant_message\":\"done\"}}' | ({COMMAND})"));
        if let Some(socket) = socket {
            command.env(VARIABLE, socket);
        }
        command.stdin(Stdio::null()).output().unwrap()
    }

    #[test]
    fn the_hook_reaches_the_socket() {
        let folder = std::env::temp_dir().join(format!("claudex notices {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("notify-1.sock");
        let mut messages = listen_at(&path).unwrap();
        let output = run_hook(Some(&path), "claude");
        // Claude would show what is printed, or read it. The rest is the end of
        // the input of `script`
        let printed = String::from_utf8_lossy(&output.stdout).replace("^D\u{8}\u{8}", "");
        assert!(output.status.success() && printed.is_empty(), "{output:?}");
        let message = messages.try_recv().unwrap();
        assert_eq!(message.event, Event::Finished("done".into()));
        assert!(message.device != 0 && message.device != u32::MAX);

        // Answers to a program, and what is not from a hook
        run_hook(Some(&path), "claude -p");
        UnixStream::connect(&path).unwrap().write_all(b"nonsense").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(messages.try_recv().is_err());

        // Outside of the app, and after it was quit
        assert!(run_hook(None, "claude").status.success());
        assert!(run_hook(Some(Path::new("")), "claude").status.success());
        assert!(run_hook(Some(&folder.join("gone")), "claude").status.success());

        drop(UnixListener::bind(folder.join("notify-2.sock")).unwrap());
        std::fs::write(folder.join("state.json"), "").unwrap();
        remove_old(&folder);
        let mut left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["notify-1.sock", "state.json"]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn cards_go_but_questions_stay() {
        let (a, b) = (EntityId::from(1), EntityId::from(2));
        let mut notices = Notices::default();
        notices.add(a, false, "a".into());
        notices.add(b, true, "b".into());
        for _ in 0..100 {
            notices.tick(false);
        }
        assert!(notices.iter().all(Notice::has_card), "nobody was there to see them");
        assert!(notices.0[0].is_lit());
        for _ in 0..CARD {
            assert!(notices.0[0].has_card());
            notices.tick(true);
        }
        assert_eq!(notices.iter().map(Notice::has_card).collect::<Vec<_>>(), [false, true]);
        let lit = notices.0[1].is_lit();
        notices.tick(true);
        assert_ne!(notices.0[1].is_lit(), lit);
        notices.add(b, false, "c".into());
        assert_eq!((notices.len(), notices.0[1].asks), (2, false));
    }
}

//! A terminal grid plus whatever is on the other end of it.

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term};
use alacritty_terminal::tty::{self, Shell};
use alacritty_terminal::vte::ansi::Processor;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use crate::notices;
use crate::terminal::process;
use crate::settings::HISTORY;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Proxy(UnboundedSender<Event>);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.unbounded_send(event);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

enum Peer {
    Pty(Pty),
    /// No process: tests feed output in and read back what was typed.
    Capture(Arc<Mutex<Vec<u8>>>),
}

struct Pty {
    tx: EventLoopSender,
    file: File,
    /// The process we started: `login`, whose child is the shell
    child: i32,
    /// Started for one command, so there is no idle prompt
    command: bool,
    /// Last known folder, for when the process in front cannot be read: while
    /// `login` starts the shell, or under `sudo`
    directory: RefCell<Option<PathBuf>>,
}

pub struct Session {
    pub term: Arc<FairMutex<Term<Proxy>>>,
    peer: Peer,
    hung_up: Cell<bool>,
}

fn config(history: usize) -> Config {
    Config { scrolling_history: history, osc52: Osc52::OnlyCopy, ..Default::default() }
}

fn window_size(size: GridSize, cell: (f32, f32)) -> WindowSize {
    WindowSize {
        num_cols: size.cols as u16,
        num_lines: size.rows as u16,
        cell_width: cell.0.round() as u16,
        cell_height: cell.1.round() as u16,
    }
}

impl Session {
    /// Start a login shell, or `command` through one.
    pub fn spawn(command: Option<String>, cwd: Option<PathBuf>, size: GridSize) -> anyhow::Result<(Self, UnboundedReceiver<Event>)> {
        let (tx, rx) = unbounded();
        let proxy = Proxy(tx);
        let is_command = command.is_some();
        let directory = cwd.or_else(|| std::env::var_os("HOME").map(PathBuf::from));
        let options = tty::Options {
            shell: command.map(|c| Shell::new("/bin/zsh".into(), vec!["-lic".into(), c])),
            working_directory: directory.clone(),
            drain_on_exit: true,
            env: environment(),
        };
        let pty = tty::new(&options, window_size(size, (8., 16.)), 0)?;
        let (file, child) = (pty.file().try_clone()?, pty.child().id() as i32);
        let term = Arc::new(FairMutex::new(Term::new(config(HISTORY[0]), &size, proxy.clone())));
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let tx = event_loop.channel();
        event_loop.spawn();
        Ok((Self { term, peer: Peer::Pty(Pty { tx, file, child, command: is_command, directory: RefCell::new(directory) }), hung_up: Cell::default() }, rx))
    }

    pub fn capture(size: GridSize) -> (Self, UnboundedReceiver<Event>, Arc<Mutex<Vec<u8>>>) {
        let (tx, rx) = unbounded();
        let written = Arc::new(Mutex::new(Vec::new()));
        let term = Arc::new(FairMutex::new(Term::new(config(HISTORY[0]), &size, Proxy(tx))));
        (Self { term, peer: Peer::Capture(written.clone()), hung_up: Cell::default() }, rx, written)
    }

    /// Program output, for sessions without a process.
    pub fn feed(&self, bytes: &[u8]) {
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *self.term.lock(), bytes);
    }

    pub fn write(&self, bytes: Vec<u8>) {
        match &self.peer {
            Peer::Pty(pty) => {
                let _ = pty.tx.send(Msg::Input(bytes.into()));
            }
            Peer::Capture(out) => out.lock().unwrap().extend(bytes),
        }
    }

    pub fn resize(&self, size: GridSize, cell: (f32, f32)) {
        self.term.lock().resize(size);
        if let Peer::Pty(pty) = &self.peer {
            let _ = pty.tx.send(Msg::Resize(window_size(size, cell)));
        }
    }

    /// Lines to keep above the screen.
    pub fn set_history(&self, lines: usize) {
        self.term.lock().set_options(config(lines));
    }

    /// Whether something waits for input after a prompt on its line.
    pub fn has_prompt(&self) -> bool {
        self.term.lock().grid().cursor.point.column.0 > 0
    }

    pub fn has_process(&self) -> bool {
        matches!(self.peer, Peer::Pty(_))
    }

    /// The process the keyboard goes to.
    pub fn foreground(&self) -> Option<i32> {
        match &self.peer {
            Peer::Pty(pty) => process::foreground(&pty.file),
            Peer::Capture(_) => None,
        }
    }

    pub fn working_directory(&self) -> Option<PathBuf> {
        let Peer::Pty(pty) = &self.peer else { return None };
        if let Some(directory) = self.foreground().and_then(process::working_directory) {
            pty.directory.replace(Some(directory));
        }
        pty.directory.borrow().clone()
    }

    /// Name of the program in front, or None at an idle shell prompt.
    pub fn running(&self) -> Option<String> {
        let Peer::Pty(pty) = &self.peer else { return None };
        let front = self.foreground()?;
        let (parent, name) = match process::parent_and_name(front) {
            Some((parent, name)) => (Some(parent), name),
            None => (None, "program".into()),
        };
        let shell = front == pty.child || parent == Some(pty.child);
        (pty.command || !shell).then_some(name)
    }

    /// The process that all others in here come from.
    pub fn root(&self) -> Option<i32> {
        match &self.peer {
            Peer::Pty(pty) => Some(pty.child),
            Peer::Capture(_) => None,
        }
    }

    /// Tells this terminal from all others on the Mac.
    pub fn device(&self) -> Option<u32> {
        match &self.peer {
            Peer::Pty(pty) => process::device(&pty.file),
            Peer::Capture(_) => None,
        }
    }

    /// Close the terminal, but keep showing it. Its programs are told, and
    /// most of them end.
    pub fn hang_up(&self) {
        self.hung_up.set(true);
        if let Peer::Pty(pty) = &self.peer {
            let _ = pty.tx.send(Msg::Shutdown);
        }
    }

    pub fn is_hung_up(&self) -> bool {
        self.hung_up.get()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.hang_up();
    }
}

fn environment() -> HashMap<String, String> {
    let mut env = HashMap::from([
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "claudex-terminal".into()),
        ("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()),
        (notices::VARIABLE.into(), notices::socket()),
    ]);
    // Apps opened from Finder get no locale. Without a UTF-8 one, zsh treats
    // each Hangul syllable as three unknown bytes and line editing breaks.
    let utf8 = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .is_some_and(|v| v.to_ascii_uppercase().replace('-', "").contains("UTF8"));
    if !utf8 {
        env.insert("LANG".into(), system_locale());
        env.insert("LC_CTYPE".into(), "UTF-8".into());
    }
    env
}

fn system_locale() -> String {
    std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| format!("{}.UTF-8", s.trim().split('@').next().unwrap_or_default()))
        .filter(|l| std::path::Path::new("/usr/share/locale").join(l).exists())
        .unwrap_or_else(|| "en_US.UTF-8".into())
}

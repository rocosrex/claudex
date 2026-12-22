//! A terminal grid plus whatever is on the other end of it.

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term};
use alacritty_terminal::tty::{self, Shell};
use alacritty_terminal::vte::ansi::Processor;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::collections::HashMap;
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
    Pty(EventLoopSender),
    /// No process: tests feed output in and read back what was typed.
    Capture(Arc<Mutex<Vec<u8>>>),
}

pub struct Session {
    pub term: Arc<FairMutex<Term<Proxy>>>,
    peer: Peer,
}

fn config() -> Config {
    Config { scrolling_history: 10_000, osc52: Osc52::OnlyCopy, ..Default::default() }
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
        let options = tty::Options {
            shell: command.map(|c| Shell::new("/bin/zsh".into(), vec!["-lic".into(), c])),
            working_directory: cwd.or_else(|| std::env::var_os("HOME").map(PathBuf::from)),
            drain_on_exit: true,
            env: environment(),
        };
        let pty = tty::new(&options, window_size(size, (8., 16.)), 0)?;
        let term = Arc::new(FairMutex::new(Term::new(config(), &size, proxy.clone())));
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();
        Ok((Self { term, peer: Peer::Pty(sender) }, rx))
    }

    pub fn capture(size: GridSize) -> (Self, UnboundedReceiver<Event>, Arc<Mutex<Vec<u8>>>) {
        let (tx, rx) = unbounded();
        let written = Arc::new(Mutex::new(Vec::new()));
        let term = Arc::new(FairMutex::new(Term::new(config(), &size, Proxy(tx))));
        (Self { term, peer: Peer::Capture(written.clone()) }, rx, written)
    }

    /// Program output, for sessions without a process.
    pub fn feed(&self, bytes: &[u8]) {
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *self.term.lock(), bytes);
    }

    pub fn write(&self, bytes: Vec<u8>) {
        match &self.peer {
            Peer::Pty(tx) => {
                let _ = tx.send(Msg::Input(bytes.into()));
            }
            Peer::Capture(out) => out.lock().unwrap().extend(bytes),
        }
    }

    pub fn resize(&self, size: GridSize, cell: (f32, f32)) {
        self.term.lock().resize(size);
        if let Peer::Pty(tx) = &self.peer {
            let _ = tx.send(Msg::Resize(window_size(size, cell)));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Peer::Pty(tx) = &self.peer {
            let _ = tx.send(Msg::Shutdown);
        }
    }
}

fn environment() -> HashMap<String, String> {
    let mut env = HashMap::from([
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "claudex-terminal".into()),
        ("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()),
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

//! What is running in a terminal: used for tab titles, for opening a new tab
//! in the same folder, for asking before a busy tab is closed,
//! and for finding what goes on without its terminal.

use std::ffi::{CStr, c_char, c_int};
use std::fs::File;
use std::mem::{MaybeUninit, size_of};
use std::os::fd::AsRawFd;
use std::path::PathBuf;

/// Leader of the process group that currently owns the terminal.
pub fn foreground(pty: &File) -> Option<i32> {
    // SAFETY: the descriptor is open for as long as `pty` is borrowed.
    let pid = unsafe { libc::tcgetpgrp(pty.as_raw_fd()) };
    (pid > 0).then_some(pid)
}

/// SAFETY: `T` must be the plain C struct that `flavor` fills in.
unsafe fn info<T>(pid: i32, flavor: c_int) -> Option<T> {
    let mut value = MaybeUninit::<T>::zeroed();
    let size = size_of::<T>() as c_int;
    let written = unsafe { libc::proc_pidinfo(pid, flavor, 0, value.as_mut_ptr().cast(), size) };
    (written == size).then(|| unsafe { value.assume_init() })
}

fn text(chars: &[c_char]) -> Option<String> {
    // SAFETY: c_char and u8 have the same layout.
    let bytes = unsafe { std::slice::from_raw_parts(chars.as_ptr().cast::<u8>(), chars.len()) };
    let text = CStr::from_bytes_until_nul(bytes).ok()?.to_string_lossy().into_owned();
    (!text.is_empty()).then_some(text)
}

/// Parent and name. None for processes of other users, such as `sudo`.
pub fn parent_and_name(pid: i32) -> Option<(i32, String)> {
    // SAFETY: PROC_PIDTBSDINFO fills in a proc_bsdinfo.
    let info: libc::proc_bsdinfo = unsafe { info(pid, libc::PROC_PIDTBSDINFO) }?;
    let name = text(&info.pbi_name).or_else(|| text(&info.pbi_comm))?;
    Some((info.pbi_ppid as i32, name))
}

pub fn working_directory(pid: i32) -> Option<PathBuf> {
    // SAFETY: PROC_PIDVNODEPATHINFO fills in a proc_vnodepathinfo.
    let info: libc::proc_vnodepathinfo = unsafe { info(pid, libc::PROC_PIDVNODEPATHINFO) }?;
    text(info.pvi_cdir.vip_path.as_flattened()).map(PathBuf::from)
}

/// One process of a terminal, wherever it runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub pid: i32,
    parent: i32,
    /// Processes of one command share it
    group: i32,
    /// Together with the number this tells it from a later one with that
    /// number. None for processes of other users.
    started: Option<(u64, u64)>,
}

impl Process {
    /// None if it has ended.
    fn find(pid: i32) -> Option<Self> {
        // SAFETY: PROC_PIDT_SHORTBSDINFO fills in a proc_bsdshortinfo.
        let short: libc::proc_bsdshortinfo = unsafe { info(pid, libc::PROC_PIDT_SHORTBSDINFO) }?;
        if short.pbsi_status == libc::SZOMB {
            return None;
        }
        // SAFETY: PROC_PIDTBSDINFO fills in a proc_bsdinfo.
        let full: Option<libc::proc_bsdinfo> = unsafe { info(pid, libc::PROC_PIDTBSDINFO) };
        let started = full.map(|i| (i.pbi_start_tvsec, i.pbi_start_tvusec));
        Some(Self { pid, parent: short.pbsi_ppid as i32, group: short.pbsi_pgid as i32, started })
    }

    fn is_alive(&self) -> bool {
        Self::find(self.pid).is_some_and(|now| now.started == self.started)
    }

    pub fn signal(&self, signal: c_int) {
        if self.is_alive() {
            // SAFETY: only sends a signal.
            unsafe { libc::kill(self.pid, signal) };
        }
    }

    /// As it was typed, more or less.
    fn command(&self) -> String {
        let command = arguments(self.pid).filter(|a| !a.is_empty()).map(|mut arguments| {
            if let Some((_, name)) = arguments[0].rsplit_once('/') {
                arguments[0] = name.to_string();
            }
            arguments.join(" ")
        });
        let command = command.or_else(|| parent_and_name(self.pid).map(|(_, name)| name)).unwrap_or_else(|| "program".into());
        let command: String = command.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        match command.char_indices().nth(60) {
            Some((end, _)) => format!("{}…", &command[..end]),
            None => command,
        }
    }
}

/// Where a process was started.
pub struct Origin {
    /// Its terminal
    pub device: u32,
    /// Of the program there
    pub arguments: Vec<String>,
}

/// The nearest terminal of a process or of those it comes from: what Claude
/// Code starts has none itself.
pub fn origin(mut pid: i32) -> Option<Origin> {
    for _ in 0..32 {
        // SAFETY: PROC_PIDTBSDINFO fills in a proc_bsdinfo.
        let info: libc::proc_bsdinfo = unsafe { info(pid, libc::PROC_PIDTBSDINFO) }?;
        if info.e_tdev != 0 && info.e_tdev != u32::MAX {
            return Some(Origin { device: info.e_tdev, arguments: arguments(pid).unwrap_or_default() });
        }
        pid = i32::try_from(info.pbi_ppid).ok().filter(|p| *p > 1)?;
    }
    None
}

/// Of the terminal that this file controls, as in `Origin`.
pub fn device(controller: &File) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: returns a string that is valid until the next call, or null. Only
    // called on the main thread, and copied at once.
    let name = unsafe {
        let name = libc::ptsname(controller.as_raw_fd());
        (!name.is_null()).then(|| CStr::from_ptr(name).to_str().ok().map(String::from)).flatten()
    }?;
    Some(std::fs::metadata(name).ok()?.rdev() as u32)
}

fn arguments(pid: i32) -> Option<Vec<String>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut bytes = vec![0u8; 1 << 20]; // the most that macOS allows
    let mut size = bytes.len();
    // SAFETY: `size` is that of the buffer, and is set to what was written.
    let result = unsafe { libc::sysctl(name.as_mut_ptr(), 3, bytes.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
    if result != 0 {
        return None;
    }
    // The count, the path of the program, zeros, and the arguments
    let count = i32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?);
    let rest = bytes.get(4..size)?;
    let rest = &rest[rest.iter().position(|b| *b == 0)?..];
    let rest = &rest[rest.iter().position(|b| *b != 0)?..];
    Some(rest.split(|b| *b == 0).take(count as usize).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
}

fn everything() -> Vec<Process> {
    // SAFETY: without a buffer it only counts.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) }.max(0) as usize;
    let mut pids = vec![0i32; count + 64]; // some may start meanwhile
    // SAFETY: the size is that of the buffer.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size_of_val(&pids[..]) as c_int) };
    pids.truncate(count.max(0) as usize);
    pids.into_iter().filter(|pid| *pid > 0).filter_map(Process::find).collect()
}

/// All that was started from these, directly or not, but not these themselves.
/// A job whose parent has ended is known by its group.
fn descendants(roots: &[i32]) -> Vec<Process> {
    let mut rest = everything();
    let mut found: Vec<Process> = Vec::new();
    rest.retain(|p| !roots.contains(&p.pid));
    loop {
        let (new, others): (Vec<_>, Vec<_>) =
            rest.into_iter().partition(|p| roots.contains(&p.parent) || found.iter().any(|f| f.pid == p.parent || f.group == p.group));
        if new.is_empty() {
            return found;
        }
        found.extend(new);
        rest = others;
    }
}

/// All processes of the terminals that were started with these.
pub fn family(roots: &[i32]) -> Vec<Process> {
    // For one command that is the program itself; `login`, which belongs to
    // another user, only waits for the shell
    let mut all: Vec<_> = roots.iter().filter_map(|pid| Process::find(*pid)).filter(|p| p.started.is_some()).collect();
    all.extend(descendants(roots));
    all
}

/// Those that are still there, with what they have started since.
pub fn remaining(processes: &[Process]) -> Vec<Process> {
    let mut alive: Vec<_> = processes.iter().filter(|p| p.is_alive()).cloned().collect();
    let roots: Vec<_> = alive.iter().map(|p| p.pid).collect();
    if !roots.is_empty() {
        alive.extend(descendants(&roots));
    }
    alive
}

/// One line for each command.
pub fn describe(processes: &[Process]) -> Vec<String> {
    let mut groups: Vec<&Process> = Vec::new();
    for process in processes {
        match groups.iter_mut().find(|g| g.group == process.group) {
            // The leader is what was typed
            Some(first) if process.pid == process.group => *first = process,
            Some(_) => {}
            None => groups.push(process),
        }
    }
    groups.iter().map(|p| format!("{} ({})", p.command(), p.pid)).collect()
}

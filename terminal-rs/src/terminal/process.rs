//! What is running in a terminal: used for tab titles, for opening a new tab
//! in the same folder, and for asking before a busy tab is closed.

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

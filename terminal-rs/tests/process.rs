//! Real shells: what tabs know about the programs running in them.

use claudex_terminal::terminal::process::parent_and_name;
use claudex_terminal::terminal::session::{GridSize, Session};
use std::time::{Duration, Instant};

const GRID: GridSize = GridSize { cols: 80, rows: 24 };

fn wait_for<T>(what: &str, mut get: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if let Some(value) = get() {
            return value;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out: {what}");
}

#[test]
fn knows_the_folder_and_program_and_stops_it_on_close() {
    let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("클로덱스 {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (session, _events) = Session::spawn(None, None, GRID).unwrap();
    session.write(format!("cd '{}' && : > ready\r", dir.display()).into_bytes());
    wait_for("shell in folder", || dir.join("ready").exists().then_some(()));
    wait_for("idle prompt", || session.running().is_none().then_some(()));
    assert_eq!(session.working_directory().unwrap().canonicalize().unwrap(), dir);

    session.write(b"sleep 987\r".to_vec());
    wait_for("sleep in front", || session.running().filter(|name| name == "sleep"));
    let sleep = session.foreground().unwrap();
    let shell = parent_and_name(sleep).unwrap().0;
    assert_eq!(session.working_directory().unwrap().canonicalize().unwrap(), dir);

    drop(session);
    wait_for("sleep to stop", || parent_and_name(sleep).is_none().then_some(()));
    wait_for("shell to stop", || parent_and_name(shell).is_none().then_some(()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn knows_the_folder_before_the_shell_is_up() {
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let (session, _events) = Session::spawn(None, Some(dir.clone()), GRID).unwrap();
    assert_eq!(session.working_directory().unwrap().canonicalize().unwrap(), dir);
}

#[test]
fn a_command_counts_as_running() {
    let (session, _events) = Session::spawn(Some("sleep 986".into()), None, GRID).unwrap();
    wait_for("command", || session.running());
}

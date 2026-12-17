//! Exercise the real terminal paths with an isolated Linux pseudo-terminal.
use super::Lab;
use rustix::{
    fs::{OFlags, fcntl_setfl},
    pty::{self, OpenptFlags},
    termios::{Winsize, tcsetwinsize},
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

fn terminal(lab: &Lab, args: &[&str], steps: &[(&str, &[u8])]) -> String {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let mut master = File::from(pty::openpt(flags).unwrap());
    pty::grantpt(&master).unwrap();
    pty::unlockpt(&master).unwrap();
    let slave = pty::ioctl_tiocgptpeer(&master, flags).unwrap();
    tcsetwinsize(
        &slave,
        Winsize {
            ws_row: 30,
            ws_col: 108,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    fcntl_setfl(&master, OFlags::NONBLOCK).unwrap();
    let mut child = lab
        .cmd(args)
        .env("TERM", "xterm-256color")
        .env("NO_COLOR", "1")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();
    let mut log = Vec::new();
    let mut sent = 0;
    let mut since = 0;
    let start = Instant::now();
    loop {
        let mut chunk = [0; 4096];
        if let Ok(n) = master.read(&mut chunk)
            && n > 0
        {
            log.extend_from_slice(&chunk[..n]);
        } else if child.try_wait().unwrap().is_some() {
            break;
        }
        if let Some((when, keys)) = steps.get(sent)
            && String::from_utf8_lossy(&log[since..]).contains(when)
        {
            master.write_all(keys).unwrap();
            since = log.len();
            sent += 1;
        }
        if start.elapsed() > Duration::from_secs(6) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("terminal command {args:?} stalled after {sent} key sequences");
        }
        thread::sleep(Duration::from_millis(10));
    }
    let status = child.wait().unwrap();
    let log = String::from_utf8_lossy(&log).into_owned();
    assert!(status.success(), "terminal command {args:?} failed");
    assert_eq!(sent, steps.len());
    assert!(log.contains("\x1b[?1049h") && log.contains("\x1b[?1049l"));
    assert!(!log.contains("38;2;"), "NO_COLOR was ignored");
    log
}

#[test]
fn escape_cancels_without_creating_a_test() {
    let lab = Lab::new();
    lab.checkout();
    let before = fs::read(&lab.config).unwrap();
    terminal(&lab, &["new", "--preset", "STC"], &[("Submit", b"\x1b")]);
    terminal(&lab, &["config"], &[("Configuration", b"\x1b")]);
    assert_eq!(fs::read(&lab.config).unwrap(), before);
    assert!(lab.writes().is_empty());
}

#[test]
fn interactive_picker_and_preview_cannot_submit() {
    let lab = Lab::new();
    lab.checkout();
    lab.configure("");
    let log = terminal(
        &lab,
        &["new", "--dry-run"],
        &[("STC", b"stc\r"), ("Finish", b"\r")],
    );
    assert!(log.contains("No test submitted"));
    assert!(lab.writes().is_empty());
}

#[test]
fn interactive_review_submits_once_and_watch_can_quit() {
    let lab = Lab::new();
    lab.checkout();
    terminal(&lab, &["new"], &[("Submit", b"\r")]);
    assert_eq!(lab.writes(), ["POST /test/new/"]);
    terminal(&lab, &["status", "--watch"], &[("Refresh", b"q")]);
}

#[test]
fn editing_config_and_switching_preset_in_review() {
    let lab = Lab::new();
    lab.checkout();
    terminal(
        &lab,
        &["config"],
        &[
            ("Configuration", b"\t\r"),
            ("Clear", b"\x15LTC\r"),
            ("Configuration", b"\x1b[F\r"),
        ],
    );
    let saved = fs::read_to_string(&lab.config).unwrap();
    assert!(saved.contains("LTC"));
    terminal(
        &lab,
        &["new"],
        &[
            ("Submit", b"\t\t\t\r"),
            ("filter", b"stc\r"),
            ("Submit", b"\x1b[H\r"),
        ],
    );
    assert_eq!(
        lab.state.lock().unwrap().forms[0]["dev_time_control"],
        "8.0+0.08"
    );
    assert_eq!(saved, fs::read_to_string(&lab.config).unwrap());
}

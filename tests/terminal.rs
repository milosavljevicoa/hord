mod common;

use std::env;
use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use common::pty::PtyProgram;
use portable_pty::CommandBuilder;
use tempfile::TempDir;

const ENTER_ALTERNATE_SCREEN: &str = "\x1b[?1049h";
const LEAVE_ALTERNATE_SCREEN: &str = "\x1b[?1049l";
const REPORT_MOUSE: &str = "\x1b[?1000h";
const IGNORE_MOUSE: &str = "\x1b[?1000l";
const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";
const F5: &str = "\x1b[15~";
/// Without it, the program reads the escape key and the next key as one.
const ESCAPE_PAUSE: Duration = Duration::from_millis(200);
const PANIC_TEXT: &str = "deliberate panic";
const PICKER_LIMIT: Duration = Duration::from_millis(100);

fn position(output: &str, text: &str) -> usize {
    output
        .rfind(text)
        .unwrap_or_else(|| panic!("no {text:?} in {output:?}"))
}

/// Opens the picker with one saved connection. The folder must outlive the program.
fn start_picker() -> (PtyProgram, TempDir) {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join("hord")).unwrap();
    let config = "[connections.example]\nurl = 'postgres://localhost/app'";
    fs::write(home.path().join("hord/config.toml"), config).unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_hord"));
    command.env("XDG_CONFIG_HOME", home.path());
    command.env("XDG_STATE_HOME", home.path());
    command.env("TERM", "xterm-256color");
    (PtyProgram::start(command), home)
}

#[test]
fn quitting_restores_the_terminal() {
    let (mut program, _home) = start_picker();
    program.wait_for("example");
    assert!(!program.has_initial_modes(), "raw mode must be on");
    program.send("q");
    assert_eq!(program.wait_for_exit(), 0);
    program.wait_for(LEAVE_ALTERNATE_SCREEN);

    let output = program.output();
    assert!(position(&output, SHOW_CURSOR) > position(&output, HIDE_CURSOR));
    assert!(position(&output, IGNORE_MOUSE) > position(&output, REPORT_MOUSE));
    assert!(program.has_initial_modes());
}

#[test]
fn copying_over_ssh_goes_through_the_terminal() {
    let home = tempfile::tempdir().unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_hord"));
    command.arg(common::server_url());
    command.env("XDG_CONFIG_HOME", home.path());
    command.env("XDG_STATE_HOME", home.path());
    command.env("TERM", "xterm-256color");
    command.env("SSH_TTY", "/dev/ttys000");
    let mut program = PtyProgram::start(command);
    // Only single words, because the program sends no cell that did not change.
    program.wait_for("Tree");
    program.send("2iselect 'over ssh' as copied");
    program.send(F5);
    program.wait_for("loaded");
    program.send("\x1b");
    thread::sleep(ESCAPE_PAUSE);
    program.send("3Y");
    // "copied", a line break and "over ssh" in Base64.
    program.wait_for("\x1b]52;c;Y29waWVkCm92ZXIgc3No\x1b\\");
    program.send("q");
    assert_eq!(program.wait_for_exit(), 0);
}

/// Runs only as the child of the next test, in a terminal of its own.
#[test]
#[ignore = "helper process"]
fn panic_with_the_interface_open() {
    let mut terminal = hord::terminal::init().unwrap();
    terminal.draw(|_| {}).unwrap();
    // A background task, because tokio would hide its panic from the interface.
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let _ = tokio::spawn(async { panic!("{PANIC_TEXT}") }).await;
        println!("the interface survived");
    });
}

#[test]
fn panic_restores_the_terminal_before_it_prints() {
    let mut command = CommandBuilder::new(env::current_exe().unwrap());
    command.args([
        "--exact",
        "panic_with_the_interface_open",
        "--ignored",
        "--nocapture",
    ]);
    let mut program = PtyProgram::start(command);
    assert_eq!(program.wait_for_exit(), 101);
    program.wait_for(PANIC_TEXT);

    let output = program.output();
    let restored = position(&output, LEAVE_ALTERNATE_SCREEN);
    assert!(restored > position(&output, ENTER_ALTERNATE_SCREEN));
    assert!(position(&output, SHOW_CURSOR) > position(&output, HIDE_CURSOR));
    assert!(position(&output, IGNORE_MOUSE) > position(&output, REPORT_MOUSE));
    assert!(position(&output, PANIC_TEXT) > restored);
    assert!(position(&output, PANIC_TEXT) > position(&output, IGNORE_MOUSE));
    assert!(!output.contains("the interface survived"));
    assert!(program.has_initial_modes());
}

/// Run with `cargo test --release --test terminal -- --ignored picker --nocapture`.
#[test]
#[ignore = "measures the release build"]
fn picker_appears_quickly() {
    // macOS checks each newly built file on its first launch, which adds about 300 ms to any
    // program, so one launch comes before the measurement.
    let (mut first_launch, _home) = start_picker();
    first_launch.send("q");
    first_launch.wait_for_exit();

    let times: Vec<Duration> = (0..10)
        .map(|_| {
            let start = Instant::now();
            let (mut program, _home) = start_picker();
            program.wait_for("example");
            let elapsed = start.elapsed();
            program.send("q");
            program.wait_for_exit();
            elapsed
        })
        .collect();
    println!("picker times: {times:?}");
    assert!(times.iter().all(|time| *time < PICKER_LIMIT), "{times:?}");
}

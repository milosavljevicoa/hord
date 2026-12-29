use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, PtyPair, PtySize, native_pty_system};

const PATIENCE: Duration = Duration::from_secs(20);

/// A program running in its own terminal.
pub struct PtyProgram {
    /// Also keeps our side of the program's terminal open, so that its modes stay readable.
    pair: PtyPair,
    /// Dropping it sends an end of file, so it stays open between two texts.
    input: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    output: Arc<Mutex<Vec<u8>>>,
    initial_modes: String,
}

impl PtyProgram {
    pub fn start(command: CommandBuilder) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let output = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().unwrap();
        let sink = output.clone();
        thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                sink.lock().unwrap().extend_from_slice(&buffer[..count]);
            }
        });
        let initial_modes = format!("{:?}", pair.master.get_termios().unwrap());
        let input = pair.master.take_writer().unwrap();
        let child = pair.slave.spawn_command(command).unwrap();
        Self {
            pair,
            input,
            child,
            output,
            initial_modes,
        }
    }

    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    pub fn wait_for(&self, text: &str) {
        let start = Instant::now();
        while !self.output().contains(text) {
            assert!(
                start.elapsed() < PATIENCE,
                "never saw {text:?} in {:?}",
                self.output()
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn send(&mut self, text: &str) {
        self.input.write_all(text.as_bytes()).unwrap();
        self.input.flush().unwrap();
    }

    pub fn wait_for_exit(&mut self) -> u32 {
        self.child.wait().unwrap().exit_code()
    }

    /// Whether raw mode and every other terminal mode are back to how they were at the start.
    pub fn has_initial_modes(&self) -> bool {
        format!("{:?}", self.pair.master.get_termios().unwrap()) == self.initial_modes
    }
}

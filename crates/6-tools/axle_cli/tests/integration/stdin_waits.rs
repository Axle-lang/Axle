//! Reading the standard input: the bytes a program sees, and what its other
//! tasks do while it waits for them.
//!
//! The harness is the writer at the other end of the pipe. It holds each piece
//! back until the program has printed the line that asks for it, so a read that
//! kept its only carrier to itself would leave both sides waiting.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::parallel::PermitGuard;
use crate::scratch::ScratchExe;
use crate::support::compile_sample_to_exe;

/// Longer than any answer takes on a loaded host; reached only by a program
/// that is stuck.
const STUCK_AFTER: Duration = Duration::from_secs(60);

/// A program whose standard input and output are pipes held here.
struct Conversation {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Conversation {
    /// Start `exe` with one carrier: a wait that holds it stops every task.
    fn with(exe: &ScratchExe) -> Self {
        let mut child = Command::new(exe.path())
            .env("AXLE_CARRIERS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the program");
        let output = child.stdout.take().expect("the output is a pipe");
        Self {
            child,
            lines: lines_of(output),
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let input = self.child.stdin.as_mut().expect("the input is open");
        input.write_all(bytes).expect("the program reads");
        input.flush().expect("the program reads");
    }

    fn end_input(&mut self) {
        drop(self.child.stdin.take());
    }

    /// The next line the program prints, `None` once it ended or got stuck.
    fn heard(&mut self) -> Option<String> {
        self.lines.recv_timeout(STUCK_AFTER).ok()
    }

    /// Everything the program prints from here to its end.
    fn rest(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.heard()).collect()
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        // Ended already, or stuck: either way it is not left behind.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The lines `output` carries, read on a thread so that a silent program can be
/// given up on.
fn lines_of(output: ChildStdout) -> mpsc::Receiver<String> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    lines
}

/// Two tasks on one carrier: one reads a line, the other prints the question
/// that line answers.
const ASKS_WHILE_READING: &str = r#"
use std::io::Scanner;

fn answer() : string ! IOException {
    let input : Scanner = new Scanner();
    let line : string = input.nextLine();
    input.close();
    return line;
}

fn ask() : void {
    sleep(50);
    println("ready");
}

fn main() : i32 ! IOException {
    let answered = spawn answer();
    let asked = spawn ask();
    await asked;
    println("got " + (await answered));
    return 0;
}
"#;

#[test]
fn test_a_task_reading_stdin_leaves_its_carrier_to_the_one_that_asks() {
    let _permit = PermitGuard::weighted(1);
    let exe = compile_sample_to_exe("stdin_asks", ASKS_WHILE_READING, "stdin_asks.axle");
    let mut program = Conversation::with(&exe);
    assert_eq!(
        program.heard().as_deref(),
        Some("ready"),
        "the read kept the carrier: nobody asked"
    );
    program.send(b"fine\n");
    assert_eq!(program.heard().as_deref(), Some("got fine"));
}

/// Prints each line it reads between bars, from a plain `main` or from a task.
fn echo(reading: &str) -> String {
    format!(
        r#"
use std::io::Scanner;

fn echo() : i32 ! IOException {{
    let input : Scanner = new Scanner();
    while (input.hasNextLine()) {{
        let line : string = input.nextLine();
        println("|" + line + "|" + line.length);
    }}
    input.close();
    return 0;
}}

fn main() : i32 ! IOException {{ {reading} }}
"#
    )
}

/// Every way a line can end, and lines on both sides of the reader's buffer.
#[test]
fn test_scanner_splits_the_same_lines_on_a_stack_and_in_a_task() {
    let _permit = PermitGuard::weighted(1);
    const BLOCK: usize = 4096;

    let long = |bytes: usize| "x".repeat(bytes);
    let mut lines: Vec<(String, &str)> = vec![
        ("plain".into(), "\n"),
        (String::new(), "\n"),
        ("windows".into(), "\r\n"),
        (String::new(), "\r\n"),
        ("lone\rreturn".into(), "\n"),
        ("h\u{e9}l\u{e8}ne \u{2713}".into(), "\n"),
    ];
    for bytes in [
        BLOCK - 2,
        BLOCK - 1,
        BLOCK,
        BLOCK + 1,
        2 * BLOCK,
        3 * BLOCK + 7,
    ] {
        lines.push((long(bytes), "\n"));
        lines.push((long(bytes), "\r\n"));
    }
    lines.push(("no newline at the end".into(), ""));

    let input: String = lines
        .iter()
        .map(|(text, end)| format!("{text}{end}"))
        .collect();
    let expected: Vec<String> = lines
        .iter()
        .flat_map(|(text, _)| {
            let printed = format!("|{text}|{}", text.chars().count());
            // `lines()` takes a `\r` only before the newline, so none is lost.
            printed.lines().map(str::to_owned).collect::<Vec<_>>()
        })
        .collect();

    for (place, reading) in [
        ("on the stack", "return echo();"),
        ("in a task", "return await spawn echo();"),
    ] {
        let exe = compile_sample_to_exe("stdin_echo", &echo(reading), "stdin_echo.axle");
        let mut program = Conversation::with(&exe);
        program.send(input.as_bytes());
        program.end_input();
        assert_eq!(program.rest(), expected, "read {place}");
    }
}

/// An input closed before a byte came is an end, not a wait.
#[test]
fn test_scanner_sees_an_empty_input_as_ended_in_a_task() {
    let _permit = PermitGuard::weighted(1);
    let source = echo("let left = await spawn echo(); println(\"left \" + left); return 0;");
    let exe = compile_sample_to_exe("stdin_empty", &source, "stdin_empty.axle");
    let mut program = Conversation::with(&exe);
    program.end_input();
    assert_eq!(program.rest(), ["left 0"]);
}

/// A line that comes in pieces is one line, whatever ran between them.
#[test]
fn test_a_line_sent_in_pieces_is_read_whole() {
    let _permit = PermitGuard::weighted(1);
    let exe = compile_sample_to_exe("stdin_pieces", ASKS_WHILE_READING, "stdin_pieces.axle");
    let mut program = Conversation::with(&exe);
    assert_eq!(program.heard().as_deref(), Some("ready"));
    for piece in ["one", " two", " three", "\r", "\n"] {
        program.send(piece.as_bytes());
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(program.heard().as_deref(), Some("got one two three"));
}

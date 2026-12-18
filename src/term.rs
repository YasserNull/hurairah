// Terminal: raw-ish input through `stty` (no libc bindings: termios layout differs between glibc and
// Android's bionic, while `stty` exists on both, Termux included), and a decoder from bytes to keys.

use std::io::{self, IsTerminal, Write};
use std::process::{Command, Stdio};

pub fn is_tty() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn stty(args: &[&str]) -> Option<String> {
    let out = Command::new("stty").args(args).stdin(Stdio::inherit()).stderr(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

// While alive: no line buffering, no echo, Ctrl+C and Ctrl+S arrive as bytes, Enter arrives as \r
// (so a pasted \r\n is one newline, not two), bracketed paste on. Output processing stays on: "\n" still
// moves to the start of the next line.
// Dropped (also on panic unwinding): the terminal goes back as it was.
pub struct Raw {
    saved: String,
}

impl Raw {
    pub fn enter() -> Option<Raw> {
        let saved = stty(&["-g"])?;
        stty(&["-icanon", "-echo", "-isig", "-ixon", "-icrnl", "min", "1", "time", "0"])?;
        print!("\x1b[?2004h");
        let _ = io::stdout().flush();
        Some(Raw { saved })
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        print!("\x1b[?2004l");
        let _ = io::stdout().flush();
        let _ = stty(&[&self.saved]);
    }
}

// (rows, cols); a sane default when stty cannot tell
pub fn size() -> (usize, usize) {
    stty(&["size"])
        .and_then(|s| {
            let mut it = s.split_whitespace().map(|x| x.parse::<usize>().ok());
            Some((it.next()??, it.next()??))
        })
        .filter(|&(r, c)| r > 0 && c > 0)
        .unwrap_or((24, 80))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Char(char),
    Cr, // Enter (and \r inside a paste)
    Lf, // \n (Enter on some terminals, newlines inside a paste)
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Esc,
    CtrlC,
    CtrlD,
    CtrlU,
    CtrlW,
    PasteStart,
    PasteEnd,
    Other,
}

#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

fn utf8_len(lead: u8) -> usize {
    match lead {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 0,
    }
}

impl Decoder {
    pub fn push(&mut self, b: u8) -> Vec<Key> {
        let mut out = Vec::new();
        self.feed(b, &mut out);
        out
    }

    fn feed(&mut self, b: u8, out: &mut Vec<Key>) {
        if self.buf.is_empty() {
            match b {
                0x1b => self.buf.push(b),
                0x03 => out.push(Key::CtrlC),
                0x04 => out.push(Key::CtrlD),
                0x15 => out.push(Key::CtrlU),
                0x17 => out.push(Key::CtrlW),
                b'\r' => out.push(Key::Cr),
                b'\n' => out.push(Key::Lf),
                b'\t' => out.push(Key::Tab),
                0x7f | 0x08 => out.push(Key::Backspace),
                0x00..=0x1f => out.push(Key::Other),
                0x20..=0x7e => out.push(Key::Char(b as char)),
                _ if utf8_len(b) > 0 => self.buf.push(b),
                _ => out.push(Key::Other), // stray continuation byte
            }
            return;
        }
        if self.buf[0] == 0x1b {
            if self.buf.len() == 1 {
                if b == b'[' || b == b'O' {
                    self.buf.push(b);
                } else {
                    // a lone Esc, then this byte on its own
                    self.buf.clear();
                    out.push(Key::Esc);
                    self.feed(b, out);
                }
                return;
            }
            self.buf.push(b);
            if (0x40..=0x7e).contains(&b) || self.buf.len() > 16 {
                let seq = std::mem::take(&mut self.buf);
                out.push(match &seq[1..] {
                    b"[A" | b"OA" => Key::Up,
                    b"[B" | b"OB" => Key::Down,
                    b"[C" | b"OC" => Key::Right,
                    b"[D" | b"OD" => Key::Left,
                    b"[200~" => Key::PasteStart,
                    b"[201~" => Key::PasteEnd,
                    _ => Key::Other,
                });
            }
            return;
        }
        // inside a UTF-8 character
        if b & 0xC0 != 0x80 {
            self.buf.clear();
            out.push(Key::Other);
            self.feed(b, out);
            return;
        }
        self.buf.push(b);
        if self.buf.len() == utf8_len(self.buf[0]) {
            let seq = std::mem::take(&mut self.buf);
            out.push(match std::str::from_utf8(&seq).ok().and_then(|s| s.chars().next()) {
                Some(c) => Key::Char(c),
                None => Key::Other,
            });
        }
    }
}

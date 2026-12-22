//! What a running fetch, pull or push reports, and the parser for git's `--progress` output.
//!
//! git writes progress to stderr as lines ending in `\r`, which overwrite each other on a
//! terminal, and ends a phase with a `\n` line (`..., done.`):
//!
//! ```text
//! remote: Compressing objects:  33% (1/3)        \r
//! Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s\r
//! Resolving deltas: 100% (10/10), done.\n
//! ```
//!
//! As in GE (`FormProcess.DataReceivedCore`), a `\r` line only moves the progress bar and a
//! `\n` line goes to the output log. The percentage of a line in no known form is read as
//! `FormStatus.SetProgressAsync` reads it.

use crate::askpass::Prompt;

/// A line longer than this is cut, so output without line ends cannot grow without bound.
const MAX_LINE: usize = 64 << 10;

/// One event of a running remote operation.
#[derive(Debug)]
pub enum ProgressEvent {
    /// State for a progress bar. Not part of the output log: a phase's last line also arrives as
    /// [`Line`](Self::Line).
    Phase {
        /// `Receiving objects`, `remote: Counting objects`, `Rebasing`, ... For a transient line
        /// in no known form, the whole line.
        name: String,
        /// 0 to 100.
        percent: Option<u8>,
        /// Items done.
        done: Option<u64>,
        /// Items in total.
        total: Option<u64>,
    },
    /// A finished line for the output log, without its line end. May be empty.
    Line(String),
    /// git or ssh wants a password, passphrase, user name or yes/no. The operation waits until
    /// [`Prompt::reply`] is answered, cancelled or dropped.
    Prompt(Prompt),
}

/// Splits one output stream of git into [`ProgressEvent`]s, however it is cut into chunks.
#[derive(Debug, Default)]
pub struct ProgressParser {
    line: Vec<u8>,
    /// The line a `\r` just ended: it was a whole line if a `\n` follows.
    after_cr: Option<String>,
}

impl ProgressParser {
    /// A parser at the start of a stream.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds the next bytes of the stream.
    pub fn push(&mut self, bytes: &[u8], emit: &mut dyn FnMut(ProgressEvent)) {
        for &byte in bytes {
            match byte {
                b'\n' => {
                    let after_cr = self.after_cr.take();
                    if self.line.is_empty() {
                        emit(ProgressEvent::Line(after_cr.unwrap_or_default()));
                    } else {
                        let line = self.take_line();
                        if let Some(phase) = parse_phase(&line, false) {
                            emit(phase);
                        }
                        emit(ProgressEvent::Line(line));
                    }
                }
                b'\r' => {
                    if !self.line.is_empty() {
                        let line = self.take_line();
                        emit(
                            parse_phase(&line, true).unwrap_or_else(|| ProgressEvent::Phase {
                                name: line.clone(),
                                percent: ge_percent(&line),
                                done: None,
                                total: None,
                            }),
                        );
                        self.after_cr = Some(line);
                    }
                }
                _ => {
                    self.after_cr = None;
                    self.line.push(byte);
                    if self.line.len() >= MAX_LINE {
                        let line = self.take_line();
                        emit(ProgressEvent::Line(line));
                    }
                }
            }
        }
    }

    /// The end of the stream: a last line without a line end.
    pub fn finish(&mut self, emit: &mut dyn FnMut(ProgressEvent)) {
        self.after_cr = None;
        if !self.line.is_empty() {
            let line = self.take_line();
            emit(ProgressEvent::Line(line));
        }
    }

    fn take_line(&mut self) -> String {
        // ESC [ K ("erase to the end of the line") is what git puts after sideband lines on a
        // terminal; otherwise it pads them with spaces.
        let line = String::from_utf8_lossy(&self.line).replace("\u{1b}[K", "");
        self.line.clear();
        line.trim_end().to_owned()
    }
}

/// `450/1000`.
fn parse_counts(text: &str) -> Option<(u64, u64)> {
    let (done, total) = text.split_once('/')?;
    Some((done.parse().ok()?, total.parse().ok()?))
}

/// The known forms: `name:  45% (450/1000)...`, `name objects: 5, done.` and `Rebasing (1/2)`.
fn parse_phase(line: &str, transient: bool) -> Option<ProgressEvent> {
    let body = line.strip_prefix("remote: ").unwrap_or(line);
    let phase = |label: &str, percent, done, total| {
        let prefix = &line[..line.len() - body.len()];
        Some(ProgressEvent::Phase {
            name: format!("{prefix}{label}"),
            percent,
            done,
            total,
        })
    };

    // `rebase` counts commits without a percentage, and only in transient lines.
    if transient
        && let Some((name, rest)) = body.split_once(" (")
        && !name.contains([' ', ':'])
        && let Some((done, total)) = rest.strip_suffix(')').and_then(parse_counts)
    {
        return phase(name, None, Some(done), Some(total));
    }

    let (name, rest) = body.split_once(": ")?;
    let rest = rest.trim_start();
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, tail) = rest.split_at(digits);
    if let Some(tail) = tail.strip_prefix('%') {
        if !(tail.is_empty() || tail.starts_with(" (")) {
            return None;
        }
        let percent = number.parse::<u64>().ok()?.min(100) as u8;
        let counts = tail
            .strip_prefix(" (")
            .and_then(|t| t.split_once(')'))
            .and_then(|(counts, _)| parse_counts(counts));
        return phase(
            name,
            Some(percent),
            counts.map(|c| c.0),
            counts.map(|c| c.1),
        );
    }
    // `Enumerating objects: 5, done.` counts without knowing the total.
    if name.ends_with("objects") && (tail.is_empty() || tail.starts_with(", ")) {
        return phase(name, None, Some(number.parse().ok()?), None);
    }
    None
}

/// `FormStatus.SetProgressAsync`: the number in the three characters before the last `%`.
fn ge_percent(text: &str) -> Option<u8> {
    let index = text.rfind('%')?;
    if index <= 4 {
        return None;
    }
    let number: u32 = text.get(index - 3..index)?.trim().parse().ok()?;
    Some(number.min(100) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Events as short strings: `P name|percent|done/total` and `L line`.
    fn show(event: ProgressEvent) -> String {
        let opt = |v: Option<u64>| v.map_or("-".to_owned(), |v| v.to_string());
        match event {
            ProgressEvent::Phase {
                name,
                percent,
                done,
                total,
            } => format!(
                "P {name}|{}|{}/{}",
                opt(percent.map(u64::from)),
                opt(done),
                opt(total)
            ),
            ProgressEvent::Line(line) => format!("L {line}"),
            ProgressEvent::Prompt(p) => format!("? {}", p.text),
        }
    }

    fn parse(chunks: &[&[u8]]) -> Vec<String> {
        let mut parser = ProgressParser::new();
        let mut events = Vec::new();
        for chunk in chunks {
            parser.push(chunk, &mut |e| events.push(show(e)));
        }
        parser.finish(&mut |e| events.push(show(e)));
        events
    }

    /// The output of a clone over the smart protocol.
    const CAPTURED: &[u8] = b"remote: Enumerating objects: 5, done.        \n\
        remote: Counting objects:  20% (1/5)        \r\
        remote: Counting objects: 100% (5/5), done.        \n\
        remote: Total 5 (delta 0), reused 0 (delta 0), pack-reused 0        \n\
        Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s\r\
        Receiving objects: 100% (1000/1000), 2.64 MiB | 2.00 MiB/s, done.\n\
        Resolving deltas: 100% (10/10), done.\n\
        From /tmp/x\n\
        \x20  1a2b3c4..5d6e7f8  main       -> origin/main\n";

    #[test]
    fn captured_output() {
        assert_eq!(
            parse(&[CAPTURED]),
            [
                "P remote: Enumerating objects|-|5/-",
                "L remote: Enumerating objects: 5, done.",
                "P remote: Counting objects|20|1/5",
                "P remote: Counting objects|100|5/5",
                "L remote: Counting objects: 100% (5/5), done.",
                "L remote: Total 5 (delta 0), reused 0 (delta 0), pack-reused 0",
                "P Receiving objects|45|450/1000",
                "P Receiving objects|100|1000/1000",
                "L Receiving objects: 100% (1000/1000), 2.64 MiB | 2.00 MiB/s, done.",
                "P Resolving deltas|100|10/10",
                "L Resolving deltas: 100% (10/10), done.",
                "L From /tmp/x",
                "L    1a2b3c4..5d6e7f8  main       -> origin/main",
            ]
        );
    }

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let bytes: Vec<&[u8]> = CAPTURED.chunks(1).collect();
        assert_eq!(parse(&bytes), parse(&[CAPTURED]));
    }

    #[test]
    fn writing_compressing_and_rebasing() {
        assert_eq!(
            parse(&[
                b"Writing objects:  66% (2/3)\rCompressing objects: 100% (2/2), done.\n\
                      Rebasing (1/2)\rUpdating files:  50% (1/2)\r"
            ]),
            [
                "P Writing objects|66|2/3",
                "P Compressing objects|100|2/2",
                "L Compressing objects: 100% (2/2), done.",
                "P Rebasing|-|1/2",
                "P Updating files|50|1/2",
            ]
        );
    }

    /// `ProcessDialogTests` of GE: the progress dialog reads 40 from this line.
    #[test]
    fn ge_percentage_case() {
        assert_eq!(
            parse(&[b"Receiving objects:  40% (4/10)\r"]),
            ["P Receiving objects|40|4/10"]
        );
        assert_eq!(ge_percent("Receiving objects:  40% (4/10)"), Some(40));
        assert_eq!(ge_percent("loading 100%"), Some(100));
        // `index > 4` and three characters that must be a number.
        assert_eq!(ge_percent(" 40%"), None);
        assert_eq!(ge_percent("done: x%"), None);
    }

    #[test]
    fn line_ends_and_escapes() {
        // CR LF is one line end; ESC [ K is removed; an unterminated line arrives at the end.
        assert_eq!(
            parse(&[b"hook: a\r", b"\n\nremote: b\x1b[K\nlast"]),
            [
                "P hook: a|-|-/-",
                "L hook: a",
                "L ",
                "L remote: b",
                "L last"
            ]
        );
        // A transient line in an unknown form is not logged.
        assert_eq!(
            parse(&[b"uploading  7% of it\r"]),
            ["P uploading  7% of it|7|-/-"]
        );
    }

    #[test]
    fn ordinary_lines_are_not_progress() {
        for line in [
            "warning: 3 files were skipped",
            "error: 50%off is not a ref",
            "hint: (use it)",
            "Successfully rebased and updated refs/heads/main.",
        ] {
            assert!(parse_phase(line, false).is_none(), "{line}");
        }
    }
}

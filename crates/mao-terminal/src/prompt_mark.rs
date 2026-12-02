//! Clean prompt redraw on resize (`docs/specs/prompt-resize.md`).
//!
//! `alacritty_terminal` keeps no per-row prompt marks, and its I/O thread holds
//! the `Term` lock while parsing, so we can't note where a prompt starts when
//! `OSC 133;A` goes by. Instead the output is rewritten on its way to the
//! parser: a `133;A;redraw=1` becomes an OSC 8 hyperlink to `mao:<id>`, and the
//! next `133;C` (or `133;A` without `redraw=1`) closes it. Every cell the shell
//! prints at that prompt carries the link, through reflow and scrolling. On
//! resize, [`erase_prompt`] blanks those cells so the reflow can't break the
//! prompt; the shell redraws it at the new width.
//!
//! Alacritty ignores OSC 133 anyway (we scan it before, in `osc.rs`), so the
//! rewrite is done in place, never longer than the original: the stream is
//! never delayed except for a partial `ESC ] 133;…` at the end of a read.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Cell;

const MARK: &[u8] = b"\x1b]133;";
/// Longest `133` sequence we hold back to rewrite once complete.
const MAX_HOLD: usize = 64;
const URI_PREFIX: &str = "mao:";
/// Rows walked up from the cursor looking for the prompt.
const MAX_PROMPT_ROWS: usize = 256;

/// The prompt being marked, shared with [`crate::Terminal`]: its id, or 0 when
/// the shell is not at a prompt that redraws itself.
pub(crate) type PromptId = Arc<AtomicU32>;

#[derive(Debug)]
pub(crate) struct PromptMarker {
    /// Start of a `133` sequence cut by the end of the last read.
    held: Vec<u8>,
    next_id: u32,
    /// A link is open in the stream (we must close it).
    open: bool,
    current: PromptId,
}

impl PromptMarker {
    pub(crate) fn new(current: PromptId) -> Self {
        Self {
            held: Vec::new(),
            next_id: 0,
            open: false,
            current,
        }
    }

    /// Bytes held back from the previous read, to go first in this one.
    pub(crate) fn take_held(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }

    /// Puts bytes back to be held (the read that should carry them failed).
    pub(crate) fn hold(&mut self, bytes: Vec<u8>) {
        self.held = bytes;
    }

    /// Rewrites the `133` marks in `buf` in place. Returns how many bytes to
    /// pass on; the rest (a cut `133` sequence) is held for the next read.
    pub(crate) fn rewrite(&mut self, buf: &mut [u8]) -> usize {
        let mut i = 0;
        while let Some(off) = buf[i..].iter().position(|&b| b == 0x1b) {
            let start = i + off;
            let rest = &buf[start..];
            if rest.len() < MARK.len() {
                // `ESC ]1…` cut short: wait for the rest. A lone ESC passes
                // (it may be all there is).
                if rest.len() >= 2 && MARK.starts_with(rest) {
                    return self.hold_from(buf, start);
                }
                return buf.len();
            }
            if !rest.starts_with(MARK) {
                i = start + 1;
                continue;
            }
            let body_start = start + MARK.len();
            match terminator(&buf[body_start..]) {
                Some((body_len, term_len)) => {
                    let end = body_start + body_len + term_len;
                    let body = buf[body_start..body_start + body_len].to_vec();
                    let term = buf[end - term_len..end].to_vec();
                    if let Some(new) = self.replacement(&body, &term, end - start) {
                        buf[start..end].copy_from_slice(&new);
                    }
                    i = end;
                }
                None if buf.len() - start < MAX_HOLD => return self.hold_from(buf, start),
                None => i = start + 1,
            }
        }
        buf.len()
    }

    fn hold_from(&mut self, buf: &[u8], start: usize) -> usize {
        self.held = buf[start..].to_vec();
        start
    }

    /// What `133;<body>` becomes (exactly `len` bytes), if anything.
    fn replacement(&mut self, body: &[u8], term: &[u8], len: usize) -> Option<Vec<u8>> {
        let mut parts = body.split(|&b| b == b';');
        match parts.next()? {
            b"A" if parts.any(|p| p == b"redraw=1") => {
                self.next_id = self.next_id % 999_999 + 1;
                let id = self.next_id;
                let out = open_link(id, term, len)?;
                self.current.store(id, Ordering::Release);
                self.open = true;
                Some(out)
            }
            b"A" | b"C" => {
                self.current.store(0, Ordering::Release);
                if !self.open {
                    return None;
                }
                let out = close_link(term, len)?;
                self.open = false;
                Some(out)
            }
            _ => None,
        }
    }
}

/// Length of the body and of its terminator (BEL or ST), if complete.
fn terminator(bytes: &[u8]) -> Option<(usize, usize)> {
    let at = bytes.iter().position(|&b| b == 0x07 || b == 0x1b)?;
    if bytes[at] == 0x07 {
        return Some((at, 1));
    }
    (bytes.get(at + 1) == Some(&b'\\')).then_some((at, 2))
}

/// `OSC 8 ;; mao:<id>___ <term>`, padded to `len` bytes.
fn open_link(id: u32, term: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut out = format!("\x1b]8;;{URI_PREFIX}{id}").into_bytes();
    let pad = len.checked_sub(out.len() + term.len())?;
    out.extend(std::iter::repeat_n(b'_', pad));
    out.extend_from_slice(term);
    Some(out)
}

/// `OSC 8 ; xx ; <term>` (empty URI = end of link), padded to `len` bytes.
fn close_link(term: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut out = b"\x1b]8;".to_vec();
    let pad = len.checked_sub(out.len() + 1 + term.len())?;
    out.extend(std::iter::repeat_n(b'x', pad));
    out.push(b';');
    out.extend_from_slice(term);
    Some(out)
}

/// Blanks the rows of prompt `id`, from its topmost row to the bottom of the
/// screen, without moving the cursor: the shell moves up by the rows it drew,
/// which empty rows keep through the reflow. Returns whether anything changed.
pub(crate) fn erase_prompt<T>(term: &mut Term<T>, id: u32) -> bool {
    let uri = format!("{URI_PREFIX}{id}");
    let grid = term.grid_mut();
    let cols = grid.columns();
    let bottom = grid.screen_lines() as i32 - 1;
    let topmost = grid.topmost_line().0;
    let is_ours = |cell: &Cell| {
        cell.hyperlink()
            .is_some_and(|h| h.uri().trim_end_matches('_') == uri)
    };

    let mut top = None;
    let mut line = grid.cursor.point.line.0;
    let mut walked = 0;
    while line >= topmost && walked < MAX_PROMPT_ROWS {
        let row = &grid[Line(line)];
        let mut ours = false;
        let mut blank = true;
        for c in 0..cols {
            let cell = &row[Column(c)];
            if is_ours(cell) {
                ours = true;
                break;
            }
            blank &= cell.c == ' ' || cell.c == '\0';
        }
        if ours {
            top = Some(line);
        } else if !blank {
            break;
        }
        line -= 1;
        walked += 1;
    }
    let Some(top) = top else {
        return false;
    };
    for line in top..=bottom {
        let row = &mut grid[Line(line)];
        for c in 0..cols {
            row[Column(c)] = Cell::default();
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker() -> (PromptMarker, PromptId) {
        let id = PromptId::default();
        (PromptMarker::new(Arc::clone(&id)), id)
    }

    fn run(m: &mut PromptMarker, chunk: &[u8]) -> Vec<u8> {
        let mut data = m.take_held();
        data.extend_from_slice(chunk);
        let n = m.rewrite(&mut data);
        data.truncate(n);
        data
    }

    #[test]
    fn redraw_prompt_becomes_a_link_until_the_command_starts() {
        let (mut m, id) = marker();
        let input = b"\x1b]133;A;redraw=1\x07% ls\x1b]133;C\x1b\\out";
        let out = run(&mut m, input);
        assert_eq!(out.len(), input.len(), "never longer or shorter");
        assert_eq!(
            out,
            b"\x1b]8;;mao:1______\x07% ls\x1b]8;xx;\x1b\\out".to_vec()
        );
        assert_eq!(id.load(Ordering::Acquire), 0, "closed at C");
    }

    #[test]
    fn prompt_id_is_published_while_at_the_prompt() {
        let (mut m, id) = marker();
        run(&mut m, b"\x1b]133;A;redraw=1\x07% ");
        assert_eq!(id.load(Ordering::Acquire), 1);
        run(&mut m, b"\x1b]133;B\x07");
        assert_eq!(id.load(Ordering::Acquire), 1, "B keeps it");
        run(&mut m, b"\x1b]133;D;0\x07\x1b]133;A;redraw=1\x07");
        assert_eq!(id.load(Ordering::Acquire), 2, "a new prompt, a new id");
    }

    #[test]
    fn plain_prompt_marks_pass_untouched() {
        let (mut m, id) = marker();
        let input = b"\x1b]133;A\x07PS> \x1b]133;B\x07\x1b]133;C\x07";
        assert_eq!(run(&mut m, input), input.to_vec());
        assert_eq!(id.load(Ordering::Acquire), 0);
    }

    #[test]
    fn plain_prompt_closes_an_open_link() {
        let (mut m, id) = marker();
        run(&mut m, b"\x1b]133;A;redraw=1\x07");
        // Back from ssh to a local bash: its A has no redraw.
        let out = run(&mut m, b"\x1b]133;A\x07$ ");
        assert_eq!(out, b"\x1b]8;xx;\x07$ ".to_vec());
        assert_eq!(id.load(Ordering::Acquire), 0);
    }

    #[test]
    fn cut_mark_is_held_until_complete() {
        let (mut m, id) = marker();
        assert_eq!(run(&mut m, b"abc\x1b]13"), b"abc".to_vec());
        assert_eq!(run(&mut m, b"3;A;redr"), b"".to_vec());
        let out = run(&mut m, b"aw=1\x07%");
        assert!(out.starts_with(b"\x1b]8;;mao:1"), "{out:?}");
        assert!(out.ends_with(b"\x07%"));
        assert_eq!(id.load(Ordering::Acquire), 1);
    }

    #[test]
    fn other_sequences_and_lone_esc_pass() {
        let (mut m, _) = marker();
        let input = b"\x1b[31mred\x1b]0;title\x07\x1b]8;;http://x\x1b\\";
        assert_eq!(run(&mut m, input), input.to_vec());
        assert_eq!(run(&mut m, b"key\x1b"), b"key\x1b".to_vec());
        assert_eq!(
            run(&mut m, b"\x1b]7;file:///tmp"),
            b"\x1b]7;file:///tmp".to_vec()
        );
    }

    /// A real `Term` fed with the rewritten stream, as the I/O thread does.
    fn term_with(stream: &[&[u8]]) -> Term<alacritty_terminal::event::VoidListener> {
        let size = crate::GridSize {
            cols: 20,
            rows: 6,
            cell_width: 8,
            cell_height: 16,
        };
        let mut term = Term::new(
            alacritty_terminal::term::Config::default(),
            &size,
            alacritty_terminal::event::VoidListener,
        );
        let (mut m, _) = marker();
        let mut parser: alacritty_terminal::vte::ansi::Processor =
            alacritty_terminal::vte::ansi::Processor::new();
        for chunk in stream {
            let out = run(&mut m, chunk);
            parser.advance(&mut term, &out);
        }
        term
    }

    fn text(term: &Term<alacritty_terminal::event::VoidListener>, line: i32) -> String {
        let row = &term.grid()[Line(line)];
        (0..term.grid().columns())
            .map(|c| row[Column(c)].c)
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn erases_the_last_prompt_and_keeps_output_and_cursor() {
        let mut term = term_with(&[
            b"\x1b]133;A;redraw=1\x07old % ls\r\n\x1b]133;C\x07file\r\n",
            // Two-line prompt with a blank line inside, and typed text.
            b"\x1b]133;A;redraw=1\x07~/src  main\r\n\r\n\x1b[1m%\x1b[0m git",
        ]);
        let cursor = term.grid().cursor.point;
        assert!(erase_prompt(&mut term, 2));
        assert_eq!(text(&term, 0), "old % ls", "earlier prompt kept");
        assert_eq!(text(&term, 1), "file", "command output kept");
        for line in 2..6 {
            assert_eq!(text(&term, line), "", "line {line} erased");
        }
        assert_eq!(term.grid().cursor.point, cursor, "cursor not moved");
        assert!(!erase_prompt(&mut term, 2), "nothing left to erase");
    }

    #[test]
    fn running_command_output_is_not_marked() {
        // After C the id is 0 and `Terminal::resize` doesn't call this; even
        // if it did, unmarked output under the prompt stops the walk.
        let mut term = term_with(&[b"\x1b]133;A;redraw=1\x07% top\x1b]133;C\x07\r\nload 1.0"]);
        assert!(!erase_prompt(&mut term, 1));
        assert_eq!(text(&term, 0), "% top");
        assert_eq!(text(&term, 1), "load 1.0");
        // A prompt id that isn't on screen erases nothing.
        let mut term = term_with(&[b"plain output\r\n$ "]);
        assert!(!erase_prompt(&mut term, 1));
        assert_eq!(text(&term, 0), "plain output");
    }

    #[test]
    fn largest_id_still_fits_the_mark() {
        let (mut m, id) = marker();
        m.next_id = 999_998;
        // `133;A;redraw=1` with BEL is 17 bytes; "\e]8;;mao:999999\a" is 16.
        let out = run(&mut m, b"\x1b]133;A;redraw=1\x07");
        assert_eq!(out.len(), 17);
        assert_eq!(id.load(Ordering::Acquire), 999_999);
    }
}

//! Editing a text document: the buffer (raw lines with their own line endings,
//! so untouched lines are saved byte for byte), caret and selection, the
//! editing commands, and undo/redo. Pure logic, no UI.
//! See `docs/specs/document-editing.md`.

use crate::text::{self, Encoding};

/// How a line ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
    /// The last line (no newline after it).
    None,
}

impl Eol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
            Self::None => "",
        }
    }
}

/// A position: line and byte offset in its raw text (a char boundary).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub byte: usize,
}

impl Pos {
    pub fn new(line: usize, byte: usize) -> Self {
        Self { line, byte }
    }
}

/// The caret (`head`) and the other end of the selection (`anchor`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cursor {
    pub anchor: Pos,
    pub head: Pos,
}

impl Cursor {
    pub fn at(pos: Pos) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    /// (start, end) in document order.
    pub fn range(&self) -> (Pos, Pos) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// Lines `start..start + removed` were replaced by `inserted` lines (the view
/// updates only those).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Splice {
    pub start: usize,
    pub removed: usize,
    pub inserted: usize,
}

/// Indentation style of the file (detected; used by Tab and Enter).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indent {
    Tabs,
    Spaces(usize),
}

impl Indent {
    pub fn label(self) -> String {
        match self {
            Self::Tabs => "Tabs".into(),
            Self::Spaces(n) => format!("Spaces: {n}"),
        }
    }
}

/// One replacement, as raw text with real line endings (exact undo).
#[derive(Debug, Clone)]
struct Change {
    at: Pos,
    removed: String,
    inserted: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Typing,
    Deleting,
    Other,
}

/// What one undo step reverts.
#[derive(Debug, Clone)]
struct Group {
    id: u64,
    kind: Kind,
    changes: Vec<Change>,
    before: Cursor,
    after: Cursor,
}

pub struct Buffer {
    lines: Vec<String>,
    eols: Vec<Eol>,
    pub encoding: Encoding,
    /// Line ending for new lines (the file's most common one).
    pub eol: Eol,
    pub indent: Indent,
    pub cursor: Cursor,
    /// Display column kept while moving up/down through shorter lines.
    preferred_col: Option<usize>,
    undo: Vec<Group>,
    redo: Vec<Group>,
    /// Id of the last applied group (0 = as loaded), and at the last save.
    state: u64,
    saved: u64,
    next_id: u64,
    /// The last undo group may absorb the next change (typing bursts).
    open_group: bool,
    splices: Vec<Splice>,
    version: u64,
}

impl Buffer {
    pub fn new(text: &str, encoding: Encoding) -> Self {
        let mut lines = Vec::new();
        let mut eols = Vec::new();
        let mut rest = text;
        while let Some(i) = rest.find('\n') {
            let line = &rest[..i];
            match line.strip_suffix('\r') {
                Some(l) => {
                    lines.push(l.to_owned());
                    eols.push(Eol::Crlf);
                }
                None => {
                    lines.push(line.to_owned());
                    eols.push(Eol::Lf);
                }
            }
            rest = &rest[i + 1..];
        }
        lines.push(rest.to_owned());
        eols.push(Eol::None);
        let crlf = eols.iter().filter(|e| **e == Eol::Crlf).count();
        let lf = eols.iter().filter(|e| **e == Eol::Lf).count();
        let eol = if crlf > lf {
            Eol::Crlf
        } else if lf == 0 && cfg!(windows) {
            // A new or one-line file: the platform's convention.
            Eol::Crlf
        } else {
            Eol::Lf
        };
        let indent = detect_indent(&lines);
        Self {
            lines,
            eols,
            encoding,
            eol,
            indent,
            cursor: Cursor::default(),
            preferred_col: None,
            undo: Vec::new(),
            redo: Vec::new(),
            state: 0,
            saved: 0,
            next_id: 1,
            open_group: false,
            splices: Vec::new(),
            version: 0,
        }
    }

    // ---- reading ----

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", String::as_str)
    }

    /// The whole text, as it will be saved (before encoding).
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.lines.iter().map(|l| l.len() + 2).sum());
        for (line, eol) in self.lines.iter().zip(&self.eols) {
            out.push_str(line);
            out.push_str(eol.as_str());
        }
        out
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.encoding.encode(&self.text())
    }

    /// Raw text between two positions, with real line endings.
    fn text_range(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][a.byte..b.byte].to_owned();
        }
        let mut out = String::new();
        out.push_str(&self.lines[a.line][a.byte..]);
        out.push_str(self.eols[a.line].as_str());
        for i in a.line + 1..b.line {
            out.push_str(&self.lines[i]);
            out.push_str(self.eols[i].as_str());
        }
        out.push_str(&self.lines[b.line][..b.byte]);
        out
    }

    /// The selection with `\n` line breaks (for the clipboard).
    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.cursor.range();
        (a != b).then(|| self.text_range(a, b).replace("\r\n", "\n"))
    }

    pub fn is_dirty(&self) -> bool {
        self.state != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.state;
    }

    /// Identifies the current undo state (for [`Self::mark_saved_at`]).
    pub fn state_id(&self) -> u64 {
        self.state
    }

    /// A save of state `state` finished (the text may have changed since).
    pub fn mark_saved_at(&mut self, state: u64) {
        self.saved = state;
    }

    /// Changes every time the text changes (also on undo/redo).
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Which lines changed since the last call.
    pub fn take_splices(&mut self) -> Vec<Splice> {
        std::mem::take(&mut self.splices)
    }

    pub fn eol_label(&self) -> &'static str {
        match self.eol {
            Eol::Crlf => "CRLF",
            _ => "LF",
        }
    }

    // ---- low level ----

    fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        let s = &self.lines[line];
        let mut byte = p.byte.min(s.len());
        while !s.is_char_boundary(byte) {
            byte -= 1;
        }
        Pos { line, byte }
    }

    /// Where `text` ends when inserted at `at`.
    fn end_of(at: Pos, text: &str) -> Pos {
        match text.rfind('\n') {
            None => Pos::new(at.line, at.byte + text.len()),
            Some(i) => Pos::new(at.line + text.matches('\n').count(), text.len() - i - 1),
        }
    }

    /// Replaces `start..end` with `text` (raw, with its own line endings).
    /// No undo bookkeeping. Returns the end of the inserted text.
    fn splice(&mut self, start: Pos, end: Pos, text: &str) -> Pos {
        let prefix = self.lines[start.line][..start.byte].to_owned();
        let suffix = self.lines[end.line][end.byte..].to_owned();
        let tail = self.eols[end.line];
        let segments: Vec<&str> = text.split('\n').collect();
        let n = segments.len();
        let mut lines = Vec::with_capacity(n);
        let mut eols = Vec::with_capacity(n);
        let mut caret = start;
        for (i, seg) in segments.into_iter().enumerate() {
            let last = i + 1 == n;
            let (body, eol) = if last {
                (seg, tail)
            } else {
                match seg.strip_suffix('\r') {
                    Some(b) => (b, Eol::Crlf),
                    None => (seg, Eol::Lf),
                }
            };
            let mut line = if i == 0 {
                prefix.clone()
            } else {
                String::new()
            };
            line.push_str(body);
            if last {
                caret = Pos::new(start.line + i, line.len());
                line.push_str(&suffix);
            }
            lines.push(line);
            eols.push(eol);
        }
        self.lines.splice(start.line..=end.line, lines);
        self.eols.splice(start.line..=end.line, eols);
        self.splices.push(Splice {
            start: start.line,
            removed: end.line - start.line + 1,
            inserted: n,
        });
        self.version += 1;
        caret
    }

    /// Replaces `start..end` with `text`, recording it for undo.
    fn edit(&mut self, start: Pos, end: Pos, text: &str, kind: Kind) -> Pos {
        let before = self.cursor;
        let removed = self.text_range(start, end);
        let caret = self.splice(start, end, text);
        let change = Change {
            at: start,
            removed,
            inserted: text.to_owned(),
        };
        let after = Cursor::at(caret);
        let id = self.next_id;
        self.next_id += 1;
        match self.undo.last_mut() {
            Some(g) if self.open_group && kind != Kind::Other && g.kind == kind => {
                g.changes.push(change);
                g.after = after;
                g.id = id;
            }
            _ => self.undo.push(Group {
                id,
                kind,
                changes: vec![change],
                before,
                after,
            }),
        }
        self.state = id;
        self.redo.clear();
        self.open_group = kind != Kind::Other;
        self.cursor = after;
        self.preferred_col = None;
        caret
    }

    /// Several edits as one undo step (`f` calls `self.edit`).
    fn grouped(&mut self, f: impl FnOnce(&mut Self)) {
        let before = self.cursor;
        let depth = self.undo.len();
        self.open_group = false;
        f(self);
        if self.undo.len() > depth + 1 {
            let mut merged: Vec<Change> = Vec::new();
            for g in self.undo.drain(depth..) {
                merged.extend(g.changes);
            }
            let id = self.next_id;
            self.next_id += 1;
            self.undo.push(Group {
                id,
                kind: Kind::Other,
                changes: merged,
                before,
                after: self.cursor,
            });
            self.state = id;
        } else if self.undo.len() == depth + 1
            && let Some(g) = self.undo.last_mut()
        {
            g.before = before;
            g.after = self.cursor;
        }
        self.open_group = false;
    }

    pub fn undo(&mut self) -> bool {
        let Some(g) = self.undo.pop() else {
            return false;
        };
        for c in g.changes.iter().rev() {
            let end = Self::end_of(c.at, &c.inserted);
            self.splice(c.at, end, &c.removed);
        }
        self.state = self.undo.last().map_or(0, |g| g.id);
        self.cursor = g.before;
        self.redo.push(g);
        self.open_group = false;
        self.preferred_col = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(g) = self.redo.pop() else {
            return false;
        };
        for c in &g.changes {
            let end = Self::end_of(c.at, &c.removed);
            self.splice(c.at, end, &c.inserted);
        }
        self.state = g.id;
        self.cursor = g.after;
        self.undo.push(g);
        self.open_group = false;
        self.preferred_col = None;
        true
    }

    /// The next change starts a new undo step.
    pub fn break_group(&mut self) {
        self.open_group = false;
    }

    // ---- editing commands ----

    /// `\r\n`, `\r` and `\n` → the file's line ending.
    fn normalize(&self, text: &str) -> String {
        let unified = text.replace("\r\n", "\n").replace('\r', "\n");
        match self.eol {
            Eol::Crlf => unified.replace('\n', "\r\n"),
            _ => unified,
        }
    }

    /// Replaces the selection with `text` (typed or pasted).
    pub fn insert(&mut self, text: &str) {
        let text = self.normalize(text);
        let (a, b) = self.cursor.range();
        let kind = if a == b && text.chars().count() == 1 && !text.contains('\n') {
            Kind::Typing
        } else {
            Kind::Other
        };
        self.edit(a, b, &text, kind);
    }

    /// Types one character (words are separate undo steps).
    pub fn type_char(&mut self, c: char) {
        let (a, _) = self.cursor.range();
        let prev = self.lines[a.line][..a.byte].chars().next_back();
        if c.is_whitespace() && prev.is_some_and(|p| !p.is_whitespace()) {
            self.open_group = false;
        }
        self.insert(c.encode_utf8(&mut [0; 4]));
    }

    /// Enter: a new line keeping the current line's indentation.
    pub fn newline(&mut self) {
        let (a, b) = self.cursor.range();
        let line = &self.lines[a.line];
        let indent_end = line.len() - line.trim_start_matches([' ', '\t']).len();
        let indent = line[..indent_end.min(a.byte)].to_owned();
        let text = format!("{}{indent}", self.eol.as_str());
        self.edit(a, b, &text, Kind::Other);
    }

    pub fn backspace(&mut self) {
        let (a, b) = self.cursor.range();
        if a != b {
            self.edit(a, b, "", Kind::Other);
            return;
        }
        let start = self.prev_pos(a);
        if start != a {
            self.edit(start, a, "", Kind::Deleting);
        }
    }

    pub fn delete(&mut self) {
        let (a, b) = self.cursor.range();
        if a != b {
            self.edit(a, b, "", Kind::Other);
            return;
        }
        let end = self.next_pos(a);
        if end != a {
            self.edit(a, end, "", Kind::Deleting);
        }
    }

    pub fn delete_word_back(&mut self) {
        if self.cursor.is_empty() {
            self.cursor.anchor = self.word_left(self.cursor.head);
        }
        let (a, b) = self.cursor.range();
        self.edit(a, b, "", Kind::Other);
    }

    pub fn delete_word_forward(&mut self) {
        if self.cursor.is_empty() {
            self.cursor.anchor = self.word_right(self.cursor.head);
        }
        let (a, b) = self.cursor.range();
        self.edit(a, b, "", Kind::Other);
    }

    fn indent_unit(&self) -> String {
        match self.indent {
            Indent::Tabs => "\t".into(),
            Indent::Spaces(n) => " ".repeat(n),
        }
    }

    /// Lines the selection touches (a selection ending at column 0 doesn't
    /// include that line).
    fn selected_lines(&self) -> (usize, usize) {
        let (a, b) = self.cursor.range();
        let last = if b.line > a.line && b.byte == 0 {
            b.line - 1
        } else {
            b.line
        };
        (a.line, last)
    }

    /// Tab: indents the selected lines, or inserts indentation at the caret.
    pub fn indent(&mut self) {
        let (a, b) = self.cursor.range();
        if a.line == b.line {
            let text = match self.indent {
                Indent::Tabs => "\t".to_owned(),
                Indent::Spaces(n) => {
                    let col = text::display_col(&self.lines[a.line], a.byte);
                    " ".repeat(n - col % n)
                }
            };
            self.edit(a, b, &text, Kind::Other);
            return;
        }
        let (first, last) = self.selected_lines();
        let unit = self.indent_unit();
        let (anchor, head) = (self.cursor.anchor, self.cursor.head);
        self.grouped(|buf| {
            for line in first..=last {
                if !buf.lines[line].is_empty() {
                    buf.edit(Pos::new(line, 0), Pos::new(line, 0), &unit, Kind::Other);
                }
            }
        });
        let shift = |p: Pos, lines: &[String]| {
            if p.line >= first && p.line <= last && !lines[p.line].is_empty() && p.byte > 0 {
                Pos::new(p.line, p.byte + unit.len())
            } else {
                p
            }
        };
        self.cursor = Cursor {
            anchor: shift(anchor, &self.lines),
            head: shift(head, &self.lines),
        };
    }

    /// Shift+Tab: removes one level of indentation from the selected lines.
    pub fn outdent(&mut self) {
        let (first, last) = self.selected_lines();
        let width = match self.indent {
            Indent::Tabs => 1,
            Indent::Spaces(n) => n,
        };
        let (mut anchor, mut head) = (self.cursor.anchor, self.cursor.head);
        self.grouped(|buf| {
            for line in first..=last {
                let s = &buf.lines[line];
                let n = if s.starts_with('\t') {
                    1
                } else {
                    s.len() - s.trim_start_matches(' ').len()
                }
                .min(width);
                if n > 0 {
                    buf.edit(Pos::new(line, 0), Pos::new(line, n), "", Kind::Other);
                    for p in [&mut anchor, &mut head] {
                        if p.line == line {
                            p.byte = p.byte.saturating_sub(n);
                        }
                    }
                }
            }
        });
        self.cursor = Cursor { anchor, head };
    }

    /// Duplicates the selected lines below them.
    pub fn duplicate_lines(&mut self) {
        let (first, last) = self.selected_lines();
        let block = self.text_range(Pos::new(first, 0), Pos::new(last, self.lines[last].len()));
        let cursor = self.cursor;
        let at = Pos::new(last, self.lines[last].len());
        let text = format!("{}{block}", self.eol.as_str());
        self.edit(at, at, &text, Kind::Other);
        let down = last - first + 1;
        let move_down = |p: Pos| Pos::new(p.line + down, p.byte);
        self.cursor = Cursor {
            anchor: move_down(cursor.anchor),
            head: move_down(cursor.head),
        };
    }

    /// Alt+↑/↓: moves the selected lines one line up or down.
    pub fn move_lines(&mut self, down: bool) {
        let (first, last) = self.selected_lines();
        if (down && last + 1 >= self.lines.len()) || (!down && first == 0) {
            return;
        }
        let cursor = self.cursor;
        let (other, a, b) = if down {
            (last + 1, first, last + 1)
        } else {
            (first - 1, first - 1, last)
        };
        // Rebuild lines a..=b with the block and the other line swapped,
        // keeping each line's own ending.
        let mut order: Vec<usize> = (first..=last).collect();
        if down {
            order.insert(0, other);
        } else {
            order.push(other);
        }
        let eols: Vec<Eol> = (a..=b).map(|i| self.eols[i]).collect();
        let mut text = String::new();
        for (k, &i) in order.iter().enumerate() {
            text.push_str(&self.lines[i]);
            if k + 1 < order.len() {
                // The last line keeps the range's tail ending (splice does it).
                let e = match eols[k] {
                    Eol::None => self.eol,
                    e => e,
                };
                text.push_str(e.as_str());
            }
        }
        let end = Pos::new(b, self.lines[b].len());
        self.edit(Pos::new(a, 0), end, &text, Kind::Other);
        let shift = |p: Pos| {
            if down {
                Pos::new(p.line + 1, p.byte)
            } else {
                Pos::new(p.line - 1, p.byte)
            }
        };
        self.cursor = Cursor {
            anchor: shift(cursor.anchor),
            head: shift(cursor.head),
        };
    }

    // ---- movement ----

    fn prev_pos(&self, p: Pos) -> Pos {
        if p.byte > 0 {
            let s = &self.lines[p.line];
            let len = s[..p.byte].chars().next_back().map_or(1, char::len_utf8);
            Pos::new(p.line, p.byte - len)
        } else if p.line > 0 {
            Pos::new(p.line - 1, self.lines[p.line - 1].len())
        } else {
            p
        }
    }

    fn next_pos(&self, p: Pos) -> Pos {
        let s = &self.lines[p.line];
        if p.byte < s.len() {
            let len = s[p.byte..].chars().next().map_or(1, char::len_utf8);
            Pos::new(p.line, p.byte + len)
        } else if p.line + 1 < self.lines.len() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        }
    }

    fn word_left(&self, p: Pos) -> Pos {
        if p.byte == 0 {
            return self.prev_pos(p);
        }
        let s = &self.lines[p.line][..p.byte];
        let mut chars = s.char_indices().rev().peekable();
        let mut at = p.byte;
        while let Some(&(i, c)) = chars.peek() {
            if !c.is_whitespace() {
                break;
            }
            at = i;
            chars.next();
        }
        if let Some(&(_, c)) = chars.peek() {
            let class = char_class(c);
            while let Some(&(i, c)) = chars.peek() {
                if char_class(c) != class {
                    break;
                }
                at = i;
                chars.next();
            }
        }
        Pos::new(p.line, at)
    }

    fn word_right(&self, p: Pos) -> Pos {
        let s = &self.lines[p.line];
        if p.byte >= s.len() {
            return self.next_pos(p);
        }
        let mut chars = s[p.byte..].char_indices().peekable();
        let mut at = s.len() - p.byte;
        if let Some(&(_, c)) = chars.peek() {
            let class = char_class(c);
            if class != CharClass::Space {
                while let Some(&(_, c)) = chars.peek() {
                    if char_class(c) != class {
                        break;
                    }
                    chars.next();
                }
            }
        }
        while let Some(&(i, c)) = chars.peek() {
            if !c.is_whitespace() {
                at = i;
                break;
            }
            chars.next();
        }
        if chars.peek().is_none() {
            at = s.len() - p.byte;
        }
        Pos::new(p.line, p.byte + at)
    }

    fn place(&mut self, head: Pos, extend: bool) {
        let head = self.clamp(head);
        self.cursor = if extend {
            Cursor {
                anchor: self.cursor.anchor,
                head,
            }
        } else {
            Cursor::at(head)
        };
        self.open_group = false;
    }

    pub fn left(&mut self, extend: bool) {
        let (a, _) = self.cursor.range();
        let to = if !extend && !self.cursor.is_empty() {
            a
        } else {
            self.prev_pos(self.cursor.head)
        };
        self.place(to, extend);
        self.preferred_col = None;
    }

    pub fn right(&mut self, extend: bool) {
        let (_, b) = self.cursor.range();
        let to = if !extend && !self.cursor.is_empty() {
            b
        } else {
            self.next_pos(self.cursor.head)
        };
        self.place(to, extend);
        self.preferred_col = None;
    }

    pub fn word_left_move(&mut self, extend: bool) {
        self.place(self.word_left(self.cursor.head), extend);
        self.preferred_col = None;
    }

    pub fn word_right_move(&mut self, extend: bool) {
        self.place(self.word_right(self.cursor.head), extend);
        self.preferred_col = None;
    }

    /// Home: first non-blank character, or column 0 if already there.
    pub fn home(&mut self, extend: bool) {
        let h = self.cursor.head;
        let s = &self.lines[h.line];
        let first = s.len() - s.trim_start_matches([' ', '\t']).len();
        let to = if h.byte == first { 0 } else { first };
        self.place(Pos::new(h.line, to), extend);
        self.preferred_col = None;
    }

    pub fn end(&mut self, extend: bool) {
        let h = self.cursor.head;
        self.place(Pos::new(h.line, self.lines[h.line].len()), extend);
        self.preferred_col = None;
    }

    /// Up/down by `lines` (negative = up), keeping the display column.
    pub fn vertical(&mut self, lines: isize, extend: bool) {
        let h = self.cursor.head;
        let col = *self
            .preferred_col
            .get_or_insert_with(|| text::display_col(&self.lines[h.line], h.byte));
        let target = (h.line as isize + lines).clamp(0, self.lines.len() as isize - 1) as usize;
        let to = if target == h.line {
            // Past the first/last line: to its start/end.
            if lines < 0 {
                Pos::new(target, 0)
            } else {
                Pos::new(target, self.lines[target].len())
            }
        } else {
            Pos::new(target, text::byte_at_display_col(&self.lines[target], col))
        };
        let keep = self.preferred_col;
        self.place(to, extend);
        self.preferred_col = keep;
    }

    pub fn doc_start(&mut self, extend: bool) {
        self.place(Pos::default(), extend);
        self.preferred_col = None;
    }

    pub fn doc_end(&mut self, extend: bool) {
        let last = self.lines.len() - 1;
        self.place(Pos::new(last, self.lines[last].len()), extend);
        self.preferred_col = None;
    }

    pub fn select_all(&mut self) {
        let last = self.lines.len() - 1;
        self.cursor = Cursor {
            anchor: Pos::default(),
            head: Pos::new(last, self.lines[last].len()),
        };
        self.open_group = false;
    }

    /// Click (or Shift+click / drag with `extend`).
    pub fn set_cursor(&mut self, pos: Pos, extend: bool) {
        self.place(pos, extend);
        self.preferred_col = None;
    }

    /// Double click: the word (or run of spaces/punctuation) at `pos`.
    pub fn select_word(&mut self, pos: Pos) {
        let pos = self.clamp(pos);
        let s = &self.lines[pos.line];
        let Some(c) = s[pos.byte..]
            .chars()
            .next()
            .or_else(|| s.chars().next_back())
        else {
            self.cursor = Cursor::at(pos);
            return;
        };
        let class = char_class(c);
        let start = s[..pos.byte]
            .char_indices()
            .rev()
            .take_while(|(_, c)| char_class(*c) == class)
            .last()
            .map_or(pos.byte, |(i, _)| i);
        let end = s[pos.byte..]
            .char_indices()
            .find(|(_, c)| char_class(*c) != class)
            .map_or(s.len(), |(i, _)| pos.byte + i);
        self.cursor = Cursor {
            anchor: Pos::new(pos.line, start),
            head: Pos::new(pos.line, end),
        };
        self.open_group = false;
    }

    /// Triple click: the whole line (with its line break).
    pub fn select_line(&mut self, line: usize) {
        let line = line.min(self.lines.len() - 1);
        let end = if line + 1 < self.lines.len() {
            Pos::new(line + 1, 0)
        } else {
            Pos::new(line, self.lines[line].len())
        };
        self.cursor = Cursor {
            anchor: Pos::new(line, 0),
            head: end,
        };
        self.open_group = false;
    }

    // ---- find & replace ----

    /// Every match of `query` (ASCII case-insensitive), in document order.
    pub fn find_all(&self, query: &str) -> Vec<(Pos, Pos)> {
        let mut out = Vec::new();
        if query.is_empty() || query.contains('\n') {
            return out;
        }
        let q = query.to_ascii_lowercase();
        for (i, line) in self.lines.iter().enumerate() {
            let hay = line.to_ascii_lowercase();
            let mut from = 0;
            while let Some(at) = hay[from..].find(&q) {
                let start = from + at;
                out.push((Pos::new(i, start), Pos::new(i, start + q.len())));
                from = start + q.len();
            }
        }
        out
    }

    /// Replaces every match; one undo step. Returns how many.
    pub fn replace_all(&mut self, query: &str, with: &str) -> usize {
        let matches = self.find_all(query);
        if matches.is_empty() {
            return 0;
        }
        let with = self.normalize(with);
        self.grouped(|buf| {
            // From the end, so earlier positions stay valid.
            for &(a, b) in matches.iter().rev() {
                buf.edit(a, b, &with, Kind::Other);
            }
        });
        matches.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Space,
    Punct,
}

fn char_class(c: char) -> CharClass {
    if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else if c.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Punct
    }
}

/// Tabs if most indented lines start with one; else the most common step
/// between indentation levels (2, 4 or 8), 4 by default.
fn detect_indent(lines: &[String]) -> Indent {
    let (mut tabs, mut spaces) = (0, 0);
    let mut steps = [0usize; 9];
    let mut prev = 0usize;
    for line in lines.iter().take(10_000) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        if n > 0 {
            spaces += 1;
        }
        let step = n.abs_diff(prev);
        if (1..=8).contains(&step) {
            steps[step] += 1;
        }
        prev = n;
    }
    if tabs > spaces {
        return Indent::Tabs;
    }
    let best = [2usize, 4, 8]
        .into_iter()
        .max_by_key(|&n| (steps[n], n == 4))
        .unwrap_or(4);
    Indent::Spaces(if steps[best] == 0 { 4 } else { best })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(text: &str) -> Buffer {
        Buffer::new(text, Encoding::Utf8)
    }

    #[test]
    fn round_trips_mixed_line_endings_byte_for_byte() {
        for text in ["", "a", "a\n", "a\r\nb\nc", "x\r\n\r\n", "lone\rcr\n"] {
            assert_eq!(buf(text).text(), text);
        }
    }

    #[test]
    fn typing_and_newline_keep_indent_and_eol() {
        let mut b = buf("fn a() {\r\n    x\r\n}");
        assert_eq!(b.eol, Eol::Crlf);
        b.set_cursor(Pos::new(1, 5), false);
        b.newline();
        for c in "y".chars() {
            b.type_char(c);
        }
        assert_eq!(b.text(), "fn a() {\r\n    x\r\n    y\r\n}");
        assert_eq!(b.cursor.head, Pos::new(2, 5));
    }

    #[test]
    fn undo_redo_restore_exact_text_and_dirty_state() {
        let mut b = buf("one\ntwo\n");
        b.set_cursor(Pos::new(0, 3), false);
        for c in " more words".chars() {
            b.type_char(c);
        }
        assert!(b.is_dirty());
        assert_eq!(b.text(), "one more words\ntwo\n");
        // Words are separate steps.
        b.undo();
        assert_eq!(b.text(), "one more\ntwo\n");
        b.undo();
        assert_eq!(b.text(), "one\ntwo\n");
        assert!(!b.is_dirty());
        assert_eq!(b.cursor.head, Pos::new(0, 3));
        b.redo();
        b.redo();
        assert_eq!(b.text(), "one more words\ntwo\n");
        b.mark_saved();
        assert!(!b.is_dirty());
        b.undo();
        assert!(b.is_dirty());
        b.redo();
        assert!(!b.is_dirty());
    }

    #[test]
    fn typing_into_a_saved_group_makes_it_dirty() {
        let mut b = buf("");
        b.type_char('a');
        b.mark_saved();
        b.type_char('b');
        assert!(b.is_dirty());
        b.undo();
        assert_eq!(b.text(), "");
    }

    #[test]
    fn backspace_and_delete_join_lines() {
        let mut b = buf("ab\r\ncd");
        b.set_cursor(Pos::new(1, 0), false);
        b.backspace();
        assert_eq!(b.text(), "abcd");
        b.undo();
        assert_eq!(b.text(), "ab\r\ncd");
        b.set_cursor(Pos::new(0, 2), false);
        b.delete();
        assert_eq!(b.text(), "abcd");
        b.set_cursor(Pos::new(0, 4), false);
        b.backspace();
        b.backspace();
        assert_eq!(b.text(), "ab");
        // One undo step for the run of backspaces.
        b.undo();
        assert_eq!(b.text(), "abcd");
    }

    #[test]
    fn paste_normalizes_line_endings() {
        let mut b = buf("a\r\nb");
        b.set_cursor(Pos::new(0, 1), false);
        b.insert("x\ny\r\nz");
        assert_eq!(b.text(), "ax\r\ny\r\nz\r\nb");
        assert_eq!(b.cursor.head, Pos::new(2, 1));
        b.undo();
        assert_eq!(b.text(), "a\r\nb");
    }

    #[test]
    fn selection_replace_and_copy() {
        let mut b = buf("hello\r\nworld");
        b.set_cursor(Pos::new(0, 3), false);
        b.set_cursor(Pos::new(1, 2), true);
        assert_eq!(b.selected_text().as_deref(), Some("lo\nwo"));
        b.type_char('X');
        assert_eq!(b.text(), "helXrld");
    }

    #[test]
    fn word_moves_and_deletes() {
        let mut b = buf("let foo_bar = baz(1);");
        b.word_right_move(false);
        assert_eq!(b.cursor.head.byte, 4);
        b.word_right_move(false);
        assert_eq!(b.cursor.head.byte, 12);
        b.end(false);
        b.word_left_move(false);
        assert_eq!(b.cursor.head.byte, 19);
        b.word_left_move(false);
        assert_eq!(b.cursor.head.byte, 18);
        b.set_cursor(Pos::new(0, 11), false);
        b.delete_word_back();
        assert_eq!(b.text(), "let  = baz(1);");
    }

    #[test]
    fn home_is_smart_and_vertical_keeps_column() {
        let mut b = buf("    indented\nab\nlonger line");
        b.set_cursor(Pos::new(0, 8), false);
        b.home(false);
        assert_eq!(b.cursor.head.byte, 4);
        b.home(false);
        assert_eq!(b.cursor.head.byte, 0);
        b.set_cursor(Pos::new(0, 9), false);
        b.vertical(1, false);
        assert_eq!(b.cursor.head, Pos::new(1, 2));
        b.vertical(1, false);
        assert_eq!(b.cursor.head, Pos::new(2, 9));
        b.vertical(1, false);
        assert_eq!(b.cursor.head, Pos::new(2, 11));
    }

    #[test]
    fn indent_and_outdent_lines() {
        let mut b = buf("a\n\nb\n");
        assert_eq!(b.indent, Indent::Spaces(4));
        b.set_cursor(Pos::new(0, 0), false);
        b.set_cursor(Pos::new(2, 1), true);
        b.indent();
        assert_eq!(b.text(), "    a\n\n    b\n");
        b.outdent();
        assert_eq!(b.text(), "a\n\nb\n");
        b.undo();
        assert_eq!(b.text(), "    a\n\n    b\n");
        b.undo();
        assert_eq!(b.text(), "a\n\nb\n");
        // Tab at the caret pads to the next stop.
        b.set_cursor(Pos::new(0, 1), false);
        b.indent();
        assert_eq!(b.line(0), "a   ");
    }

    #[test]
    fn detects_indentation() {
        assert_eq!(detect_indent(&["a".into(), "\tb".into()]), Indent::Tabs);
        let two: Vec<String> = ["{", "  a", "  {", "    b", "  }", "}"]
            .iter()
            .map(|s| (*s).into())
            .collect();
        assert_eq!(detect_indent(&two), Indent::Spaces(2));
    }

    #[test]
    fn duplicate_and_move_lines_keep_endings() {
        let mut b = buf("one\r\ntwo\r\nthree");
        b.set_cursor(Pos::new(0, 1), false);
        b.duplicate_lines();
        assert_eq!(b.text(), "one\r\none\r\ntwo\r\nthree");
        assert_eq!(b.cursor.head, Pos::new(1, 1));
        b.set_cursor(Pos::new(3, 0), false);
        b.move_lines(false);
        assert_eq!(b.text(), "one\r\none\r\nthree\r\ntwo");
        assert_eq!(b.cursor.head, Pos::new(2, 0));
        b.move_lines(true);
        assert_eq!(b.text(), "one\r\none\r\ntwo\r\nthree");
        b.undo();
        b.undo();
        b.undo();
        assert_eq!(b.text(), "one\r\ntwo\r\nthree");
    }

    #[test]
    fn find_and_replace_all() {
        let mut b = buf("Foo foo\nbar FOO");
        assert_eq!(b.find_all("foo").len(), 3);
        assert_eq!(b.replace_all("foo", "x"), 3);
        assert_eq!(b.text(), "x x\nbar x");
        b.undo();
        assert_eq!(b.text(), "Foo foo\nbar FOO");
    }

    #[test]
    fn splices_describe_changed_lines() {
        let mut b = buf("a\nb\nc");
        b.take_splices();
        b.set_cursor(Pos::new(1, 1), false);
        b.insert("x\ny");
        assert_eq!(
            b.take_splices(),
            [Splice {
                start: 1,
                removed: 1,
                inserted: 2
            }]
        );
        let v = b.version();
        b.undo();
        assert!(b.version() > v);
    }

    #[test]
    fn select_word_and_line() {
        let mut b = buf("call(foo_bar, 2)\nnext");
        b.select_word(Pos::new(0, 7));
        assert_eq!(b.selected_text().as_deref(), Some("foo_bar"));
        b.select_line(0);
        assert_eq!(b.selected_text().as_deref(), Some("call(foo_bar, 2)\n"));
    }

    #[test]
    fn utf16_saves_back_identically() {
        let bytes = b"\xFF\xFEh\x00i\x00\r\x00\n\x00".to_vec();
        let d = text::decode(&bytes).unwrap();
        let b = Buffer::new(&d.text, d.encoding);
        assert_eq!(b.to_bytes(), bytes);
    }
}

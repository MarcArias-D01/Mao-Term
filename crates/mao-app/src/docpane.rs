//! A document pane: shows a file loaded by `mao-docs` (Markdown, code, text,
//! images) next to the terminals, and edits text files.
//! See `docs/specs/document-viewer.md` and `docs/specs/document-editing.md`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mao_docs::edit::{self, Buffer};
use mao_docs::layout::{self, Row};
use mao_docs::model::char_width;
use mao_docs::{Content, Document, Kind, Line, Source, Style, StyledText, TextDoc, text};
use mao_render::{
    CellMetrics, CellStyle, Cursor, CursorShape, GridCell, ImageData, ImageDraw, Renderer, Rgb8,
};
use mao_ui::{PaneId, Rect};

/// Colors of the text view.
#[derive(Debug, Clone, Copy)]
pub struct DocColors {
    pub fg: Rgb8,
    pub bg: Rgb8,
    pub muted: Rgb8,
    pub selection: Rgb8,
    pub matched: Rgb8,
    pub current: Rgb8,
}

/// Buttons in a document pane's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocButton {
    /// Markdown: the rendered view (segmented with `Source`).
    Preview,
    /// Markdown: the source.
    Source,
    Wrap,
    /// Image: fit to the pane.
    Fit,
    /// Open with the system's default app.
    External,
    /// Close the document pane.
    Close,
}

/// How a header button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// Part of a segmented choice (selected = filled).
    Segment,
    /// On/off switch (shows a check when on).
    Toggle,
    /// Plain action.
    Action,
}

/// A position in the text: line and byte offset in its content.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub byte: usize,
}

#[derive(Debug, Default)]
pub struct Search {
    pub query: String,
    /// (line, start byte, end byte) in the shown text, in document order.
    pub matches: Vec<(usize, usize, usize)>,
    pub current: usize,
    /// Replacement text (find & replace mode), and whether keys edit it.
    pub replace: Option<String>,
    pub in_replace: bool,
}

/// An editing command (keys are mapped to these by the app).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditCmd {
    Type(String),
    Paste(String),
    Newline,
    Backspace,
    Delete,
    DeleteWordBack,
    DeleteWordForward,
    Indent,
    Outdent,
    /// Movement; `true` extends the selection.
    Left(bool),
    Right(bool),
    WordLeft(bool),
    WordRight(bool),
    Up(bool),
    Down(bool),
    PageUp(bool),
    PageDown(bool),
    Home(bool),
    End(bool),
    DocStart(bool),
    DocEnd(bool),
    SelectAll,
    Undo,
    Redo,
    DuplicateLines,
    MoveLinesUp,
    MoveLinesDown,
    /// Returns the selection and deletes it.
    Cut,
    /// Collapses the selection (Esc).
    Collapse,
}

/// Highlighting of edited text is requested this long after the last edit.
const HIGHLIGHT_DELAY: Duration = Duration::from_millis(120);
/// Larger texts are never re-highlighted (as when loading).
const HIGHLIGHT_LIMIT: usize = 4 * 1024 * 1024;
const MULTI_CLICK: Duration = Duration::from_millis(400);

const ZOOM_STEP: f32 = 1.25;
const MIN_ZOOM: f32 = 0.02;
const MAX_ZOOM: f32 = 64.0;

pub struct DocPane {
    pub id: PaneId,
    pub path: PathBuf,
    pub doc: Option<Arc<Document>>,
    pub rect: Rect,
    pub header: Rect,
    pub body: Rect,
    /// Grid origin and size inside the body.
    pub origin: (f32, f32),
    pub cols: usize,
    pub rows: usize,
    cell: CellMetrics,
    /// Markdown: show the source instead of the rendered view.
    pub source: bool,
    pub wrap: bool,
    layout: Vec<Row>,
    layout_key: Option<(usize, bool, bool)>,
    /// First visible row, and first visible column when not wrapping.
    pub scroll: usize,
    pub hscroll: usize,
    /// Image zoom (`None` = fit to the pane) and pan offset in pixels.
    pub zoom: Option<f32>,
    pub pan: (f32, f32),
    /// The image is on the GPU.
    image_ready: bool,
    /// (anchor, head) of the selection.
    pub selection: Option<(Pos, Pos)>,
    selecting: bool,
    /// Image drag: pointer and pan at press time.
    panning: Option<((f32, f32), (f32, f32))>,
    pub search: Option<Search>,
    /// The grid must be redrawn.
    pub dirty: bool,
    /// The editable text (text files that decoded losslessly).
    pub editor: Option<Buffer>,
    /// The editor's lines as shown (styled), while the editor is in use.
    view: Option<TextDoc>,
    /// The file as last read or saved (to tell our own saves from others').
    disk: Option<Arc<Source>>,
    /// The file changed on disk while there were unsaved edits.
    pub conflict: bool,
    /// The caret is shown and keys edit (after a click in the text).
    pub editing: bool,
    /// When to ask for highlighting of the edited text.
    highlight_due: Option<Instant>,
    /// (edit version, undo state) of the save in flight.
    saving: Option<(u64, u64)>,
    pub save_error: Option<String>,
    /// Last click: time, position and count (double/triple click).
    last_click: Option<(Instant, edit::Pos, u8)>,
    /// Close the pane once the save in flight succeeds.
    pub close_when_saved: bool,
    /// A server file (`host:path`) shown from a local copy; saved back to
    /// the server (docs/specs/remote-editing.md).
    pub remote: Option<String>,
    /// Why a server file can't be edited (no permission, cut at the limit);
    /// `None` = editable.
    pub remote_lock: Option<&'static str>,
}

impl DocPane {
    pub fn new(id: PaneId, path: PathBuf) -> Self {
        Self {
            id,
            path,
            doc: None,
            rect: Rect::default(),
            header: Rect::default(),
            body: Rect::default(),
            origin: (0.0, 0.0),
            cols: 1,
            rows: 1,
            cell: CellMetrics {
                width: 1.0,
                height: 1.0,
            },
            source: false,
            wrap: true,
            layout: Vec::new(),
            layout_key: None,
            scroll: 0,
            hscroll: 0,
            zoom: None,
            pan: (0.0, 0.0),
            image_ready: false,
            selection: None,
            selecting: false,
            panning: None,
            search: None,
            dirty: true,
            editor: None,
            view: None,
            disk: None,
            conflict: false,
            editing: false,
            highlight_due: None,
            saving: None,
            save_error: None,
            last_click: None,
            close_when_saved: false,
            remote: None,
            remote_lock: None,
        }
    }

    /// Shows another file in this pane (state is reset).
    pub fn replace_path(&mut self, path: PathBuf) {
        let (id, rect) = (self.id, self.rect);
        let (header, body, origin, cols, rows, cell) = (
            self.header,
            self.body,
            self.origin,
            self.cols,
            self.rows,
            self.cell,
        );
        *self = Self::new(id, path);
        self.rect = rect;
        self.header = header;
        self.body = body;
        self.origin = origin;
        self.cols = cols;
        self.rows = rows;
        self.cell = cell;
    }

    pub fn name(&self) -> String {
        if let Some(remote) = &self.remote {
            let file = remote.rsplit('/').next().unwrap_or(remote);
            let host = remote.split(':').next().unwrap_or("");
            let dot = if self.is_modified() { "● " } else { "" };
            return format!("{dot}⇄ {host} · {file}");
        }
        let name = self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if self.is_modified() {
            format!("● {name}")
        } else {
            name
        }
    }

    /// Unsaved edits.
    pub fn is_modified(&self) -> bool {
        self.editor.as_ref().is_some_and(Buffer::is_dirty)
    }

    /// The editor applies to what is on screen (Markdown: only its source).
    pub fn editable_view(&self) -> bool {
        self.remote_lock.is_none() && self.editor.is_some() && (!self.is_markdown() || self.source)
    }

    /// A save is under way.
    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// The server of a server file.
    fn remote_host(&self) -> Option<&str> {
        self.remote
            .as_deref()
            .map(|r| r.split(':').next().unwrap_or(r))
    }

    /// A (re)loaded version of the document arrived.
    pub fn set_document(&mut self, doc: Arc<Document>) {
        // Highlighting of edited text: only the one made for the current text.
        if let Some(version) = doc.edit_version {
            if self.editor.as_ref().is_some_and(|e| e.version() == version) {
                self.doc = Some(doc);
                self.rebuild_view();
                self.dirty = true;
            }
            return;
        }
        self.take_disk_version(&doc);
        let at_bottom = self.doc.is_some() && self.scroll > 0 && self.scroll >= self.max_scroll();
        self.doc = Some(doc);
        self.layout_key = None;
        self.image_ready = false;
        self.selection = None;
        self.rebuild_view();
        self.ensure_layout();
        self.scroll = if at_bottom {
            // Following the end of a growing file (logs).
            self.max_scroll()
        } else {
            self.scroll.min(self.max_scroll())
        };
        self.refresh_search();
        self.dirty = true;
    }

    pub fn is_markdown(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.kind == Kind::Markdown)
    }

    /// Updates the editor for a version of the file read from disk: our own
    /// save coming back, an outside change (taken if there are no unsaved
    /// edits, else flagged as a conflict), or the first load.
    fn take_disk_version(&mut self, doc: &Document) {
        let Some(src) = doc.source.clone().filter(|s| s.editable) else {
            self.editor = None;
            self.view = None;
            self.editing = false;
            self.disk = None;
            return;
        };
        let changed = self.disk.as_ref().is_none_or(|d| d.text != src.text);
        match self.editor.as_mut() {
            Some(ed) if changed => {
                if src.text == ed.text() {
                    // Disk caught up with the buffer (our save).
                    self.conflict = false;
                } else if ed.is_dirty() {
                    self.conflict = true;
                } else {
                    let caret = ed.cursor.head;
                    *ed = Buffer::new(&src.text, src.encoding);
                    ed.set_cursor(caret, false);
                    self.conflict = false;
                }
            }
            Some(_) => {}
            None => self.editor = Some(Buffer::new(&src.text, src.encoding)),
        }
        self.disk = Some(src);
    }

    /// Builds the shown lines from the editor, styled from the loaded
    /// document where the text matches (restyled where it doesn't).
    fn rebuild_view(&mut self) {
        let Some(ed) = self.editor.as_ref() else {
            self.view = None;
            return;
        };
        let source_doc = match &self.doc.as_ref().map(|d| &d.content) {
            Some(Content::Markdown { source, .. }) => Some(source),
            Some(Content::Text(t)) => Some(t),
            _ => None,
        };
        let lines = (0..ed.line_count())
            .map(|i| {
                let shown = text::clean_line(ed.line(i));
                let content = match source_doc.and_then(|d| d.lines.get(i)) {
                    Some(l) if l.content.text == shown => l.content.clone(),
                    Some(l) => l.content.restyle(&shown),
                    None => StyledText::plain(shown),
                };
                Line::new(content)
            })
            .collect();
        self.view = Some(TextDoc {
            lines,
            gutter: true,
        });
        self.layout_key = None;
        self.ensure_layout();
        self.scroll = self.scroll.min(self.max_scroll());
    }

    pub fn text(&self) -> Option<&TextDoc> {
        if self.editable_view()
            && let Some(view) = &self.view
        {
            return Some(view);
        }
        match &self.doc.as_ref()?.content {
            Content::Markdown { rendered, source } => {
                Some(if self.source { source } else { rendered })
            }
            Content::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn image(&self) -> Option<&mao_docs::Image> {
        match &self.doc.as_ref()?.content {
            Content::Image(img) => Some(img),
            _ => None,
        }
    }

    pub fn message(&self) -> Option<&str> {
        match &self.doc.as_ref()?.content {
            Content::Message(m) => Some(m),
            _ => None,
        }
    }

    /// Places the pane: a header bar of `header_h` pixels, then the body.
    pub fn set_rect(&mut self, rect: Rect, header_h: f32, pad: f32, cell: CellMetrics) {
        self.rect = rect;
        self.header = Rect::new(rect.x, rect.y, rect.w, header_h.min(rect.h));
        self.body = Rect::new(
            rect.x,
            rect.y + self.header.h,
            rect.w,
            (rect.h - self.header.h).max(0.0),
        );
        self.origin = (
            (self.body.x + pad).round(),
            (self.body.y + pad / 2.0).round(),
        );
        self.cols = (((self.body.w - 2.0 * pad) / cell.width).floor().max(2.0)) as usize;
        self.rows = (((self.body.h - pad) / cell.height).floor().max(1.0)) as usize;
        self.cell = cell;
        self.ensure_layout();
        self.scroll = self.scroll.min(self.max_scroll());
        self.dirty = true;
    }

    /// Cells used by line numbers (or the left margin).
    fn gutter(&self) -> usize {
        match self.text() {
            Some(t) if t.gutter => t.lines.len().max(1).to_string().len() + 2,
            _ => 1,
        }
    }

    fn text_cols(&self) -> usize {
        self.cols.saturating_sub(self.gutter()).max(1)
    }

    fn ensure_layout(&mut self) {
        let key = (self.text_cols(), self.wrap, self.source);
        if self.layout_key == Some(key) {
            return;
        }
        self.layout = match self.text() {
            Some(t) => layout::layout(t, key.0, self.wrap),
            None => Vec::new(),
        };
        self.layout_key = Some(key);
    }

    pub fn total_rows(&self) -> usize {
        self.layout.len()
    }

    pub fn max_scroll(&self) -> usize {
        self.layout.len().saturating_sub(self.rows)
    }

    pub fn scroll_by(&mut self, delta: isize) {
        let next = (self.scroll as isize + delta).clamp(0, self.max_scroll() as isize) as usize;
        if next != self.scroll {
            self.scroll = next;
            self.dirty = true;
        }
    }

    pub fn scroll_columns(&mut self, delta: isize) {
        if self.wrap {
            return;
        }
        let next = (self.hscroll as isize + delta).max(0) as usize;
        if next != self.hscroll {
            self.hscroll = next;
            self.dirty = true;
        }
    }

    pub fn toggle_wrap(&mut self) {
        self.wrap = !self.wrap;
        self.hscroll = 0;
        self.relayout_keeping_top();
    }

    pub fn toggle_source(&mut self) {
        // (Allowed while loading: applies once the Markdown arrives.)
        if self.doc.is_none() || self.is_markdown() {
            self.source = !self.source;
            self.selection = None;
            self.scroll = 0;
            self.layout_key = None;
            self.ensure_layout();
            self.refresh_search();
            self.dirty = true;
        }
    }

    /// Re-wraps, keeping the first visible line at the top.
    fn relayout_keeping_top(&mut self) {
        let top = self.layout.get(self.scroll).map(|r| Pos {
            line: r.line as usize,
            byte: r.start as usize,
        });
        self.ensure_layout();
        if let Some(top) = top {
            self.scroll = self.row_of(top).min(self.max_scroll());
        }
        self.dirty = true;
    }

    /// Index of the row showing `pos`.
    fn row_of(&self, pos: Pos) -> usize {
        let i = self.layout.partition_point(|r| {
            (r.line as usize) < pos.line
                || (r.line as usize == pos.line && (r.end as usize) <= pos.byte)
        });
        // The end of a line belongs to its last row, not to the next line.
        let overshot = self
            .layout
            .get(i)
            .is_none_or(|r| r.line as usize != pos.line);
        let back = i > 0 && overshot && self.layout[i - 1].line as usize == pos.line;
        (if back { i - 1 } else { i }).min(self.layout.len().saturating_sub(1))
    }

    // ---- drawing ----

    /// Uploads a newly loaded image to the GPU.
    pub fn upload_image(&mut self, renderer: &mut Renderer) {
        if self.image_ready {
            return;
        }
        if let Some(img) = self.image() {
            let levels: Vec<ImageData<'_>> = img
                .levels
                .iter()
                .map(|l| ImageData {
                    width: l.width,
                    height: l.height,
                    rgba: &l.rgba,
                })
                .collect();
            renderer.set_image(self.id, &levels);
            self.image_ready = true;
        }
    }

    /// Scale that fits the image in the body (never enlarging bitmaps).
    fn fit_zoom(&self) -> f32 {
        let Some(img) = self.image() else {
            return 1.0;
        };
        let (w, h) = (img.natural.0.max(1) as f32, img.natural.1.max(1) as f32);
        let pad = 16.0;
        let s = ((self.body.w - 2.0 * pad) / w).min((self.body.h - 2.0 * pad) / h);
        let svg = self.doc.as_ref().is_some_and(|d| d.kind == Kind::Svg);
        if svg { s } else { s.min(1.0) }.max(MIN_ZOOM)
    }

    pub fn effective_zoom(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fit_zoom())
    }

    pub fn zoom_by(&mut self, factor: f32) {
        let z = (self.effective_zoom() * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pan = (self.pan.0 * factor, self.pan.1 * factor);
        self.zoom = Some(z);
    }

    pub fn zoom_in(&mut self) {
        self.zoom_by(ZOOM_STEP);
    }

    pub fn zoom_out(&mut self) {
        self.zoom_by(1.0 / ZOOM_STEP);
    }

    pub fn zoom_fit(&mut self) {
        self.zoom = None;
        self.pan = (0.0, 0.0);
    }

    pub fn zoom_actual(&mut self) {
        self.zoom = Some(1.0);
        self.pan = (0.0, 0.0);
    }

    pub fn image_draw(&self) -> Option<ImageDraw> {
        let img = self.image()?;
        if !self.image_ready {
            return None;
        }
        let z = self.effective_zoom();
        let (w, h) = (img.natural.0 as f32 * z, img.natural.1 as f32 * z);
        let x = self.body.x + (self.body.w - w) / 2.0 + self.pan.0;
        let y = self.body.y + (self.body.h - h) / 2.0 + self.pan.1;
        Some(ImageDraw {
            id: self.id,
            dest: [x.round(), y.round(), w.round().max(1.0), h.round().max(1.0)],
            clip: [self.body.x, self.body.y, self.body.w, self.body.h],
        })
    }

    /// Draws the visible rows into grid `self.id` (only when something changed).
    pub fn render(&mut self, renderer: &mut Renderer, colors: &DocColors, buf: &mut Vec<GridCell>) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.ensure_layout();
        for r in 0..self.rows {
            self.row_cells(self.scroll + r, colors, buf);
            renderer.set_row(self.id, r, buf.drain(..));
        }
        renderer.set_cursor(self.id, self.caret(colors));
    }

    /// Where to draw the caret (a beam), if editing and on screen.
    fn caret(&self, colors: &DocColors) -> Option<Cursor> {
        if !self.editing || !self.editable_view() {
            return None;
        }
        let head = self.editor.as_ref()?.cursor.head;
        let pos = self.shown_pos(head);
        let index = self.row_of(pos);
        let row = self.layout.get(index)?;
        if index < self.scroll || index >= self.scroll + self.rows {
            return None;
        }
        let line = &self.text()?.lines[pos.line];
        let mut col =
            width_of(&line.content.text[row.start as usize..pos.byte.max(row.start as usize)]);
        if row.cont {
            col += line.cont.width();
        }
        if !self.wrap {
            col = col.checked_sub(self.hscroll)?;
        }
        let col = self.gutter() + col;
        (col < self.cols).then_some(Cursor {
            row: index - self.scroll,
            col,
            shape: CursorShape::Beam,
            color: colors.fg,
            wide: false,
        })
    }

    fn row_cells(&self, index: usize, colors: &DocColors, out: &mut Vec<GridCell>) {
        out.clear();
        let cols = self.cols;
        let blank = GridCell {
            ch: ' ',
            fg: colors.fg,
            bg: colors.bg,
            style: CellStyle::default(),
        };
        let (Some(text), Some(row)) = (self.text(), self.layout.get(index)) else {
            out.resize(cols, blank);
            return;
        };
        let line_no = row.line as usize;
        let line = &text.lines[line_no];
        let fill = line.fill.unwrap_or(colors.bg);

        // Gutter: line numbers or a margin.
        let gutter = self.gutter();
        let label = if text.gutter && !row.cont {
            format!("{:>w$} ", line_no + 1, w = gutter - 1)
        } else {
            " ".repeat(gutter)
        };
        out.extend(label.chars().map(|ch| GridCell {
            ch,
            fg: colors.muted,
            ..blank
        }));

        let (sel_start, sel_end) = match self.current_selection() {
            Some((a, b)) if a != b => (a.min(b), a.max(b)),
            _ => (Pos::default(), Pos::default()),
        };
        let matches: &[(usize, usize, usize)] = self.search.as_ref().map_or(&[], |s| {
            let from = s.matches.partition_point(|m| m.0 < line_no);
            let to = s.matches.partition_point(|m| m.0 <= line_no);
            &s.matches[from..to]
        });
        let current = self
            .search
            .as_ref()
            .and_then(|s| s.matches.get(s.current))
            .copied();

        let skip = if self.wrap { 0 } else { self.hscroll };
        let mut vx = 0usize;
        let mut emit = |out: &mut Vec<GridCell>, ch: char, style: Style, bg: Option<Rgb8>| {
            let w = char_width(ch);
            if w == 0 {
                return;
            }
            if vx < skip {
                vx += w;
                return;
            }
            vx += w;
            if out.len() + w > cols {
                return;
            }
            let cell = GridCell {
                ch,
                fg: style.fg.unwrap_or(colors.fg),
                bg: bg.or(style.bg).unwrap_or(fill),
                style: CellStyle {
                    bold: style.bold,
                    italic: style.italic,
                    underline: style.underline,
                    strikeout: style.strike,
                    spacer: false,
                },
            };
            out.push(cell);
            if w == 2 {
                out.push(GridCell {
                    ch: ' ',
                    style: CellStyle {
                        spacer: true,
                        ..CellStyle::default()
                    },
                    ..cell
                });
            }
        };

        if row.cont {
            for (b, ch) in line.cont.text.char_indices() {
                emit(out, ch, line.cont.style_at(b), None);
            }
        }
        let content = &line.content;
        let mut last = (' ', Style::default());
        for (off, ch) in content.text[row.start as usize..row.end as usize].char_indices() {
            let byte = row.start as usize + off;
            let style = content.style_at(byte);
            let pos = Pos {
                line: line_no,
                byte,
            };
            let bg = if pos >= sel_start && pos < sel_end {
                Some(colors.selection)
            } else {
                matches.iter().find(|m| byte >= m.1 && byte < m.2).map(|m| {
                    if Some(*m) == current {
                        colors.current
                    } else {
                        colors.matched
                    }
                })
            };
            emit(out, ch, style, bg);
            last = (ch, style);
        }
        if line.rule {
            while out.len() < cols {
                let before = out.len();
                emit(out, last.0, last.1, None);
                if out.len() == before {
                    break;
                }
            }
        }
        let filler = GridCell { bg: fill, ..blank };
        out.resize(cols, filler);
        out.truncate(cols);
    }

    // ---- header ----

    /// Header buttons with their labels and whether they are "on".
    pub fn buttons(
        &self,
        px: impl Fn(f32) -> f32,
        text_size: f32,
    ) -> Vec<(DocButton, Rect, &'static str, bool, ButtonKind)> {
        use ButtonKind::*;
        let mut list: Vec<(DocButton, &'static str, bool, ButtonKind)> = Vec::new();
        if self.is_markdown() {
            list.push((DocButton::Preview, "Preview", !self.source, Segment));
            list.push((DocButton::Source, "Source", self.source, Segment));
        }
        if self.text().is_some() {
            list.push((
                DocButton::Wrap,
                if self.wrap { "✓ Wrap" } else { "Wrap" },
                self.wrap,
                Toggle,
            ));
        }
        if self.image().is_some() {
            list.push((
                DocButton::Fit,
                if self.zoom.is_none() {
                    "✓ Fit"
                } else {
                    "Fit"
                },
                self.zoom.is_none(),
                Toggle,
            ));
        }
        list.push((DocButton::External, "Default app ↗", false, Action));
        list.push((DocButton::Close, "×", false, Action));
        let h = (self.header.h - px(8.0)).max(1.0);
        let mut right = self.header.right() - px(6.0);
        let mut out = Vec::new();
        let mut prev: Option<ButtonKind> = None;
        for (b, label, on, kind) in list.into_iter().rev() {
            // Segments touch each other; other buttons are spaced.
            if let Some(p) = prev {
                right -= if p == Segment && kind == Segment {
                    0.0
                } else {
                    px(8.0)
                };
            }
            let w = if b == DocButton::Close {
                h
            } else {
                (label.chars().count() as f32 * text_size * 0.58 + px(16.0)).round()
            };
            let r = Rect::new(right - w, self.header.y + (self.header.h - h) / 2.0, w, h);
            if r.x < self.header.x + self.header.w * 0.3 && b != DocButton::Close {
                break;
            }
            out.push((b, r, label, on, kind));
            right -= w;
            prev = Some(kind);
        }
        out.reverse();
        out
    }

    /// One-line description: kind · size · lines / zoom.
    pub fn info(&self) -> String {
        let Some(doc) = &self.doc else {
            return "Loading…".into();
        };
        let mut parts = vec![doc.kind.label().to_owned(), mao_docs::human_size(doc.size)];
        if let Some(t) = self.text() {
            parts.push(format!("{} lines", t.lines.len()));
        }
        if let Some(img) = self.image() {
            parts.push(format!("{}×{}", img.natural.0, img.natural.1));
            parts.push(format!("{:.0}%", self.effective_zoom() * 100.0));
        }
        if doc.truncated {
            parts.push("truncated".into());
        }
        if doc.pending_highlight {
            parts.push("highlighting…".into());
        }
        if let Some(ed) = self.editor.as_ref().filter(|_| self.editable_view()) {
            if let Some(remote) = &self.remote {
                parts.push(remote.clone());
                if self.saving.is_some() {
                    parts.push(format!("Saving to {}…", self.remote_host().unwrap_or("")));
                }
            }
            if self.editing {
                let h = ed.cursor.head;
                let col = text::display_col(ed.line(h.line), h.byte) + 1;
                parts.push(format!("Ln {}, Col {col}", h.line + 1));
            }
            parts.push(ed.indent.label());
            parts.push(ed.eol_label().into());
            parts.push(ed.encoding.label().into());
        } else if let Some(remote) = &self.remote {
            parts.push(match self.remote_lock {
                Some(why) => format!("{remote} (read-only: {why})"),
                None => format!("{remote} (read-only)"),
            });
        } else if self.text().is_some() && doc.source.is_some() {
            parts.push("read-only".into());
        }
        parts.join("  ·  ")
    }

    /// A warning for the header (conflict or failed save), if any.
    pub fn alert(&self) -> Option<String> {
        if let Some(e) = &self.save_error {
            return Some(match self.remote_host() {
                Some(host) => format!("Not saved on {host}: {e}"),
                None => format!("Not saved: {e}"),
            });
        }
        self.conflict.then(|| match self.remote_host() {
            Some(host) => format!("Changed on {host} — F5 reloads it, Ctrl+S overwrites it"),
            None => "Changed on disk — F5 reloads it, Ctrl+S keeps yours".to_owned(),
        })
    }

    // ---- editing ----

    /// Display position (line, byte in the shown text) of a raw position.
    fn shown_pos(&self, p: edit::Pos) -> Pos {
        let raw = self.editor.as_ref().map_or("", |e| e.line(p.line));
        Pos {
            line: p.line,
            byte: text::display_offset(raw, p.byte),
        }
    }

    /// Raw position of a display position.
    fn raw_pos(&self, p: Pos) -> edit::Pos {
        let raw = self.editor.as_ref().map_or("", |e| e.line(p.line));
        edit::Pos::new(p.line, text::raw_offset(raw, p.byte))
    }

    /// Runs an editing command. Returns the cut text for [`EditCmd::Cut`].
    pub fn edit(&mut self, cmd: EditCmd) -> Option<String> {
        if !self.editable_view() {
            return None;
        }
        let page = self.rows.saturating_sub(1).max(1) as isize;
        let ed = self.editor.as_mut()?;
        let mut cut = None;
        match cmd {
            EditCmd::Type(t) => {
                let mut chars = t.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => ed.type_char(c),
                    _ => ed.insert(&t),
                }
            }
            EditCmd::Paste(t) => {
                ed.break_group();
                ed.insert(&t);
                ed.break_group();
            }
            EditCmd::Newline => ed.newline(),
            EditCmd::Backspace => ed.backspace(),
            EditCmd::Delete => ed.delete(),
            EditCmd::DeleteWordBack => ed.delete_word_back(),
            EditCmd::DeleteWordForward => ed.delete_word_forward(),
            EditCmd::Indent => ed.indent(),
            EditCmd::Outdent => ed.outdent(),
            EditCmd::Left(x) => ed.left(x),
            EditCmd::Right(x) => ed.right(x),
            EditCmd::WordLeft(x) => ed.word_left_move(x),
            EditCmd::WordRight(x) => ed.word_right_move(x),
            EditCmd::Up(x) => ed.vertical(-1, x),
            EditCmd::Down(x) => ed.vertical(1, x),
            EditCmd::PageUp(x) => ed.vertical(-page, x),
            EditCmd::PageDown(x) => ed.vertical(page, x),
            EditCmd::Home(x) => ed.home(x),
            EditCmd::End(x) => ed.end(x),
            EditCmd::DocStart(x) => ed.doc_start(x),
            EditCmd::DocEnd(x) => ed.doc_end(x),
            EditCmd::SelectAll => ed.select_all(),
            EditCmd::Undo => {
                ed.undo();
            }
            EditCmd::Redo => {
                ed.redo();
            }
            EditCmd::DuplicateLines => ed.duplicate_lines(),
            EditCmd::MoveLinesUp => ed.move_lines(false),
            EditCmd::MoveLinesDown => ed.move_lines(true),
            EditCmd::Cut => {
                cut = ed.selected_text();
                if cut.is_some() {
                    ed.backspace();
                }
            }
            EditCmd::Collapse => {
                let head = ed.cursor.head;
                ed.set_cursor(head, false);
            }
        }
        self.editing = true;
        self.after_edit();
        cut
    }

    /// Brings the view up to date with the editor: re-wraps only the lines
    /// that changed, schedules highlighting, keeps the caret in view.
    fn after_edit(&mut self) {
        let splices = self
            .editor
            .as_mut()
            .map(Buffer::take_splices)
            .unwrap_or_default();
        if !splices.is_empty() {
            self.highlight_due = Some(Instant::now() + HIGHLIGHT_DELAY);
            self.save_error = None;
            let gutter_before = self.gutter();
            for sp in splices {
                self.apply_splice(sp);
            }
            if self.gutter() != gutter_before {
                self.layout_key = None;
            }
            self.ensure_layout();
            self.refresh_search();
        }
        self.reveal_caret();
        self.dirty = true;
    }

    fn apply_splice(&mut self, sp: edit::Splice) {
        let cols = self.text_cols();
        let (Some(ed), Some(view)) = (self.editor.as_ref(), self.view.as_mut()) else {
            return;
        };
        let old_end = (sp.start + sp.removed).min(view.lines.len());
        let template = |k: usize| {
            view.lines
                .get((sp.start + k).min(old_end.saturating_sub(1)))
                .map(|l| l.content.clone())
        };
        let new_lines: Vec<Line> = (0..sp.inserted)
            .map(|k| {
                let shown = text::clean_line(ed.line(sp.start + k));
                Line::new(match template(k) {
                    Some(old) if old.text == shown => old,
                    Some(old) => old.restyle(&shown),
                    None => StyledText::plain(shown),
                })
            })
            .collect();
        view.lines.splice(sp.start..old_end, new_lines);
        if self.layout_key.is_none() {
            return;
        }
        let from = self
            .layout
            .partition_point(|r| (r.line as usize) < sp.start);
        let to = self.layout.partition_point(|r| (r.line as usize) < old_end);
        let rows = layout::layout_lines(view, sp.start..sp.start + sp.inserted, cols, self.wrap);
        let added = rows.len();
        self.layout.splice(from..to, rows);
        let delta = sp.inserted as i64 - (old_end - sp.start) as i64;
        if delta != 0 {
            for r in &mut self.layout[from + added..] {
                r.line = (r.line as i64 + delta) as u32;
            }
        }
    }

    /// Scrolls so the caret is on screen.
    fn reveal_caret(&mut self) {
        let Some(head) = self.editor.as_ref().map(|e| e.cursor.head) else {
            return;
        };
        let pos = self.shown_pos(head);
        let row = self.row_of(pos);
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + self.rows {
            self.scroll = (row + 1 - self.rows).min(self.max_scroll());
        }
        if !self.wrap {
            let col = self.text().map_or(0, |t| {
                t.lines.get(pos.line).map_or(0, |l| {
                    width_of(&l.content.text[..pos.byte.min(l.content.text.len())])
                })
            });
            let visible = self.text_cols();
            if col < self.hscroll {
                self.hscroll = col.saturating_sub(4);
            } else if col >= self.hscroll + visible {
                self.hscroll = col + 4 - visible.min(col + 4);
            }
        }
    }

    /// Text to highlight, once the edits have paused (see `HIGHLIGHT_DELAY`).
    pub fn highlight_request(&mut self, now: Instant) -> Option<(PathBuf, Arc<Source>, u64)> {
        if self.highlight_due.is_none_or(|t| t > now) {
            return None;
        }
        self.highlight_due = None;
        let ed = self.editor.as_ref()?;
        let text = ed.text();
        if text.len() > HIGHLIGHT_LIMIT {
            return None;
        }
        let source = Arc::new(Source {
            text,
            encoding: ed.encoding,
            editable: true,
        });
        Some((self.path.clone(), source, ed.version()))
    }

    /// When the next highlight request is due (for the event loop's timer).
    pub fn highlight_due(&self) -> Option<Instant> {
        self.highlight_due
    }

    /// Bytes to write for Ctrl+S, and the version they are (the pane remembers
    /// it until [`Self::on_saved`]).
    pub fn save_request(&mut self) -> Option<(PathBuf, Vec<u8>, u64)> {
        let ed = self.editor.as_ref()?;
        self.saving = Some((ed.version(), ed.state_id()));
        Some((self.path.clone(), ed.to_bytes(), ed.version()))
    }

    pub fn on_saved(&mut self, version: u64, result: Result<(), String>) {
        let Some((saved_version, state)) = self.saving.take_if(|(v, _)| *v == version) else {
            return;
        };
        match result {
            Ok(()) => {
                self.save_error = None;
                self.conflict = false;
                if let Some(ed) = self.editor.as_mut() {
                    ed.mark_saved_at(state);
                    // What is on disk now (so our own save isn't seen as an
                    // outside change when the watcher reloads it).
                    if ed.version() == saved_version {
                        self.disk = Some(Arc::new(Source {
                            text: ed.text(),
                            encoding: ed.encoding,
                            editable: true,
                        }));
                    }
                }
            }
            Err(e) => {
                self.save_error = Some(e);
                self.close_when_saved = false;
            }
        }
        self.dirty = true;
    }

    /// A server file's save found it changed on the server since it was read:
    /// nothing was written; the edits stay (Ctrl+S again overwrites).
    pub fn on_conflict(&mut self, version: u64) {
        if self.saving.take_if(|(v, _)| *v == version).is_some() {
            self.conflict = true;
            self.save_error = None;
            self.close_when_saved = false;
            self.dirty = true;
        }
    }

    /// Throws the edits away and shows the file as on disk (F5 on a conflict).
    pub fn discard_edits(&mut self) {
        if let Some(src) = self.disk.clone()
            && let Some(ed) = self.editor.as_mut()
        {
            let caret = ed.cursor.head;
            *ed = Buffer::new(&src.text, src.encoding);
            ed.set_cursor(caret, false);
        }
        self.conflict = false;
        self.save_error = None;
        self.rebuild_view();
        self.dirty = true;
    }

    // ---- mouse & selection ----

    /// Text position under a pixel, clamped into the visible text.
    fn pos_at(&self, x: f32, y: f32) -> Option<Pos> {
        let text = self.text()?;
        if self.layout.is_empty() {
            return None;
        }
        let r = ((y - self.origin.1) / self.cell.height).floor().max(0.0) as usize;
        let index = (self.scroll + r).min(self.layout.len() - 1);
        let row = self.layout[index];
        let line = &text.lines[row.line as usize];
        let mut col = ((x - self.origin.0) / self.cell.width).floor().max(0.0) as usize;
        col = col.saturating_sub(self.gutter());
        if row.cont {
            col = col.saturating_sub(line.cont.width());
        }
        if !self.wrap {
            col += self.hscroll;
        }
        let byte = layout::byte_at_col(
            &line.content.text,
            row.start as usize,
            row.end as usize,
            col,
        );
        Some(Pos {
            line: row.line as usize,
            byte,
        })
    }

    /// Left button pressed in the body.
    pub fn press(&mut self, x: f32, y: f32, extend: bool) {
        if self.image().is_some() {
            self.panning = Some(((x, y), self.pan));
            return;
        }
        let Some(pos) = self.pos_at(x, y) else {
            return;
        };
        self.selecting = true;
        self.dirty = true;
        if self.editable_view() {
            let raw = self.raw_pos(pos);
            let now = Instant::now();
            let count = match self.last_click {
                Some((t, p, n)) if !extend && p == raw && now - t < MULTI_CLICK => n % 3 + 1,
                _ => 1,
            };
            self.last_click = Some((now, raw, count));
            if let Some(ed) = self.editor.as_mut() {
                match count {
                    2 => ed.select_word(raw),
                    3 => ed.select_line(raw.line),
                    _ => ed.set_cursor(raw, extend),
                }
            }
            self.editing = true;
            return;
        }
        self.selection = match (self.selection, extend) {
            (Some((anchor, _)), true) => Some((anchor, pos)),
            _ => Some((pos, pos)),
        };
    }

    /// Pointer moved with the button held. Returns whether to redraw.
    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        if let Some(((sx, sy), (px, py))) = self.panning {
            self.pan = (px + x - sx, py + y - sy);
            return true;
        }
        if !self.selecting {
            return false;
        }
        // Dragging past the edges scrolls.
        if y < self.body.y {
            self.scroll_by(-1);
        } else if y > self.body.bottom() {
            self.scroll_by(1);
        }
        if self.editable_view() {
            let Some(pos) = self.pos_at(x, y) else {
                return false;
            };
            let raw = self.raw_pos(pos);
            if let Some(ed) = self.editor.as_mut() {
                ed.set_cursor(raw, true);
            }
            self.dirty = true;
            return true;
        }
        if let (Some(pos), Some((anchor, _))) = (self.pos_at(x, y), self.selection) {
            self.selection = Some((anchor, pos));
            self.dirty = true;
            return true;
        }
        false
    }

    /// The selection in display positions (the editor's while editing).
    fn current_selection(&self) -> Option<(Pos, Pos)> {
        if self.editable_view() {
            let c = self.editor.as_ref()?.cursor;
            return Some((self.shown_pos(c.anchor), self.shown_pos(c.head)));
        }
        self.selection
    }

    pub fn release(&mut self) {
        self.selecting = false;
        self.panning = None;
    }

    pub fn has_capture(&self) -> bool {
        self.selecting || self.panning.is_some()
    }

    pub fn select_all(&mut self) {
        if self.editable_view() {
            self.edit(EditCmd::SelectAll);
            return;
        }
        if let Some(t) = self.text() {
            let last = t.lines.len().saturating_sub(1);
            let end = t.lines.last().map_or(0, |l| l.content.text.len());
            self.selection = Some((
                Pos::default(),
                Pos {
                    line: last,
                    byte: end,
                },
            ));
            self.dirty = true;
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        if self.editable_view() {
            return self.editor.as_ref()?.selected_text();
        }
        let (a, b) = self.selection?;
        let (start, end) = (a.min(b), a.max(b));
        if start == end {
            return None;
        }
        let text = self.text()?;
        let mut out = String::new();
        let last = end.line.min(text.lines.len().saturating_sub(1));
        for (line_no, line) in text
            .lines
            .iter()
            .enumerate()
            .take(last + 1)
            .skip(start.line)
        {
            let s = &line.content.text;
            let from = if line_no == start.line {
                start.byte.min(s.len())
            } else {
                0
            };
            let to = if line_no == end.line {
                end.byte.min(s.len())
            } else {
                s.len()
            };
            out.push_str(s.get(from..to).unwrap_or(""));
            if line_no != end.line {
                out.push('\n');
            }
        }
        Some(out)
    }

    pub fn clear_selection(&mut self) -> bool {
        if self.editable_view()
            && let Some(ed) = self.editor.as_mut()
            && !ed.cursor.is_empty()
        {
            self.edit(EditCmd::Collapse);
            return true;
        }
        if self.selection.take().is_some() {
            self.dirty = true;
            return true;
        }
        false
    }

    // ---- search ----

    pub fn start_search(&mut self) {
        if self.image().is_none() && self.search.is_none() {
            self.search = Some(Search::default());
        }
    }

    /// Find & replace (editable documents only), typing into the replacement.
    pub fn start_replace(&mut self) {
        // (While loading it is allowed: the editor comes with the text.)
        if self.doc.is_some() && !self.editable_view() {
            self.start_search();
            return;
        }
        let s = self.search.get_or_insert_with(Search::default);
        s.replace.get_or_insert_with(String::new);
        s.in_replace = !s.query.is_empty();
        self.dirty = true;
    }

    /// Tab in the bar: switch between the find and replace fields.
    pub fn toggle_search_field(&mut self) {
        if let Some(s) = self.search.as_mut()
            && s.replace.is_some()
        {
            s.in_replace = !s.in_replace;
        }
    }

    /// Edits the field that has the keys (query or replacement).
    pub fn search_type(&mut self, f: impl FnOnce(&mut String)) {
        match self.search.as_mut() {
            Some(s) if s.in_replace => {
                if let Some(r) = s.replace.as_mut() {
                    f(r);
                }
                self.dirty = true;
            }
            _ => self.search_edit(f),
        }
    }

    /// Replaces the current match and moves on to the next one.
    pub fn replace_current(&mut self) {
        let Some((query, with, current)) = self
            .search
            .as_ref()
            .and_then(|s| Some((s.query.clone(), s.replace.clone()?, s.current)))
        else {
            return;
        };
        if !self.editable_view() {
            return;
        }
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        let Some(&(a, b)) = ed.find_all(&query).get(current) else {
            return;
        };
        ed.set_cursor(a, false);
        ed.set_cursor(b, true);
        self.edit(EditCmd::Paste(with));
        // The next match now has this index (unless the replacement matches).
        self.reveal_current();
    }

    /// Replaces every match (one undo step). Returns how many.
    pub fn replace_all(&mut self) -> usize {
        let Some((query, with)) = self
            .search
            .as_ref()
            .and_then(|s| Some((s.query.clone(), s.replace.clone()?)))
        else {
            return 0;
        };
        if !self.editable_view() {
            return 0;
        }
        let n = self
            .editor
            .as_mut()
            .map_or(0, |ed| ed.replace_all(&query, &with));
        if n > 0 {
            self.editing = true;
            self.after_edit();
        }
        n
    }

    pub fn close_search(&mut self) {
        if self.search.take().is_some() {
            self.dirty = true;
        }
    }

    pub fn search_edit(&mut self, f: impl FnOnce(&mut String)) {
        if let Some(s) = self.search.as_mut() {
            f(&mut s.query);
            s.current = 0;
        }
        self.refresh_search();
        self.reveal_current();
    }

    /// Moves to the next (or previous) match.
    pub fn search_step(&mut self, forward: bool) {
        if let Some(s) = self.search.as_mut()
            && !s.matches.is_empty()
        {
            let n = s.matches.len();
            s.current = if forward {
                (s.current + 1) % n
            } else {
                (s.current + n - 1) % n
            };
        }
        self.reveal_current();
    }

    fn refresh_search(&mut self) {
        let Some(query) = self.search.as_ref().map(|s| s.query.to_ascii_lowercase()) else {
            return;
        };
        let mut matches = Vec::new();
        if self.editable_view()
            && let Some(ed) = self.editor.as_ref()
        {
            // On the raw text (what replace changes), shown where it is drawn.
            for (a, b) in ed.find_all(&query) {
                let (sa, sb) = (self.shown_pos(a), self.shown_pos(b));
                matches.push((sa.line, sa.byte, sb.byte));
            }
        } else if !query.is_empty()
            && let Some(text) = self.text()
        {
            for (i, line) in text.lines.iter().enumerate() {
                // ASCII case folding keeps byte offsets valid.
                let hay = line.content.text.to_ascii_lowercase();
                let mut from = 0;
                while let Some(at) = hay[from..].find(&query) {
                    let start = from + at;
                    matches.push((i, start, start + query.len()));
                    from = start + query.len().max(1);
                }
            }
        }
        if let Some(s) = self.search.as_mut() {
            s.current = s.current.min(matches.len().saturating_sub(1));
            s.matches = matches;
        }
        self.dirty = true;
    }

    fn reveal_current(&mut self) {
        let Some(&(line, byte, _)) = self.search.as_ref().and_then(|s| s.matches.get(s.current))
        else {
            return;
        };
        let row = self.row_of(Pos { line, byte });
        if row < self.scroll || row >= self.scroll + self.rows {
            self.scroll = row.saturating_sub(self.rows / 3).min(self.max_scroll());
        }
        if !self.wrap {
            let col = self.text().map_or(0, |t| {
                t.lines[line].content.text[..byte]
                    .chars()
                    .map(char_width)
                    .sum::<usize>()
            });
            let visible = self.text_cols();
            if col < self.hscroll || col >= self.hscroll + visible {
                self.hscroll = col.saturating_sub(visible / 3);
            }
        }
        self.dirty = true;
    }

    /// "3/12"-style search status.
    pub fn search_status(&self) -> Option<String> {
        let s = self.search.as_ref()?;
        Some(if s.query.is_empty() {
            String::new()
        } else if s.matches.is_empty() {
            "no results".into()
        } else {
            format!("{}/{}", s.current + 1, s.matches.len())
        })
    }
}

/// Display width (cells) of shown text.
fn width_of(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(lines: &[&str]) -> DocPane {
        let mut p = DocPane::new(1, PathBuf::from("a.txt"));
        p.set_document(Arc::new(Document {
            path: PathBuf::from("a.txt"),
            kind: Kind::Text,
            content: Content::Text(TextDoc {
                lines: lines
                    .iter()
                    .map(|l| Line::new(StyledText::plain(*l)))
                    .collect(),
                gutter: true,
            }),
            size: 0,
            truncated: false,
            pending_highlight: false,
            source: None,
            edit_version: None,
        }));
        p.set_rect(
            Rect::new(0.0, 0.0, 100.0, 60.0),
            10.0,
            0.0,
            CellMetrics {
                width: 10.0,
                height: 10.0,
            },
        );
        p
    }

    fn colors() -> DocColors {
        DocColors {
            fg: [200; 3],
            bg: [0; 3],
            muted: [100; 3],
            selection: [50; 3],
            matched: [60; 3],
            current: [70; 3],
        }
    }

    #[test]
    fn rows_have_line_numbers_and_wrap() {
        let p = pane(&["hello world", "x"]);
        // 10 cols, gutter 3 → 7 text columns.
        let mut buf = Vec::new();
        let text = |p: &DocPane, i, buf: &mut Vec<GridCell>| {
            p.row_cells(i, &colors(), buf);
            buf.iter().map(|c| c.ch).collect::<String>()
        };
        assert_eq!(text(&p, 0, &mut buf), " 1 hello  ");
        assert_eq!(text(&p, 1, &mut buf), "   world  ");
        assert_eq!(text(&p, 2, &mut buf), " 2 x      ");
        assert_eq!(buf.len(), 10);
    }

    #[test]
    fn selection_and_copy() {
        let mut p = pane(&["abc", "def"]);
        p.selection = Some((Pos { line: 0, byte: 1 }, Pos { line: 1, byte: 2 }));
        assert_eq!(p.selected_text().as_deref(), Some("bc\nde"));
        p.select_all();
        assert_eq!(p.selected_text().as_deref(), Some("abc\ndef"));
    }

    #[test]
    fn search_finds_and_steps() {
        let mut p = pane(&["Foo foo", "bar", "FOO"]);
        p.start_search();
        p.search_edit(|q| q.push_str("foo"));
        let s = p.search.as_ref().unwrap();
        assert_eq!(s.matches, [(0, 0, 3), (0, 4, 7), (2, 0, 3)]);
        p.search_step(false);
        assert_eq!(p.search.as_ref().unwrap().current, 2);
        assert_eq!(p.search_status().as_deref(), Some("3/3"));
    }

    /// A document as the loader makes it for `text` (editable).
    fn loaded(text: &str) -> Arc<Document> {
        let lines = mao_docs::text::lines(text);
        Arc::new(Document {
            path: PathBuf::from("a.txt"),
            kind: Kind::Text,
            content: Content::Text(mao_docs::text::plain_doc(&lines)),
            size: text.len() as u64,
            truncated: false,
            pending_highlight: false,
            source: Some(Arc::new(Source {
                text: text.to_owned(),
                encoding: mao_docs::Encoding::Utf8,
                editable: true,
            })),
            edit_version: None,
        })
    }

    #[test]
    fn server_files_edit_only_when_unlocked() {
        let mut p = editable("a\n");
        p.remote = Some("web1:/etc/app.conf".into());
        p.remote_lock = Some("no permission");
        assert!(!p.editable_view());
        p.remote_lock = None;
        assert!(p.editable_view());
        let (_, _, version) = p.save_request().expect("save request");
        assert!(p.is_saving());
        p.on_conflict(version);
        assert!(p.conflict && !p.is_saving());
        assert_eq!(
            p.alert().as_deref(),
            Some("Changed on web1 — F5 reloads it, Ctrl+S overwrites it")
        );
        let (_, _, version) = p.save_request().expect("save request");
        p.on_saved(version, Err("permission denied".into()));
        assert_eq!(
            p.alert().as_deref(),
            Some("Not saved on web1: permission denied")
        );
    }

    fn editable(text: &str) -> DocPane {
        let mut p = DocPane::new(1, PathBuf::from("a.txt"));
        p.set_document(loaded(text));
        p.set_rect(
            Rect::new(0.0, 0.0, 200.0, 60.0),
            10.0,
            0.0,
            CellMetrics {
                width: 10.0,
                height: 10.0,
            },
        );
        p
    }

    fn row(p: &DocPane, i: usize) -> String {
        let mut buf = Vec::new();
        p.row_cells(i, &colors(), &mut buf);
        buf.iter()
            .map(|c| c.ch)
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn click_then_type_edits_and_rewraps_only_what_changed() {
        let mut p = editable("one\r\n\ttwo\r\n");
        assert!(p.editable_view());
        // The final empty line is there to put the caret on.
        assert_eq!(p.text().map(|t| t.lines.len()), Some(3));
        // Click right after "one" (gutter is 3 cells: " 1 ").
        p.press(3.0 * 10.0 + 35.0, 10.0 + 5.0, false);
        p.release();
        assert!(p.editing);
        p.edit(EditCmd::Type("!".into()));
        p.edit(EditCmd::Newline);
        p.edit(EditCmd::Type("x".into()));
        assert_eq!(row(&p, 0), " 1 one!");
        assert_eq!(row(&p, 1), " 2 x");
        assert_eq!(row(&p, 2), " 3     two");
        assert!(p.is_modified());
        assert_eq!(p.name(), "● a.txt");
        // CRLF everywhere, the tab kept.
        let (_, bytes, _) = p.save_request().unwrap();
        assert_eq!(bytes, b"one!\r\nx\r\n\ttwo\r\n");
        // The caret beam sits after the "x".
        let caret = p.caret(&colors()).unwrap();
        assert_eq!((caret.row, caret.col), (1, 4));
        p.edit(EditCmd::Undo);
        p.edit(EditCmd::Undo);
        assert_eq!(row(&p, 1), " 2     two");
    }

    #[test]
    fn own_save_is_not_a_conflict_but_an_outside_change_is() {
        let mut p = editable("a\n");
        p.editing = true;
        p.edit(EditCmd::Type("b".into()));
        let (_, _, version) = p.save_request().unwrap();
        p.on_saved(version, Ok(()));
        assert!(!p.is_modified());
        // The watcher brings our own save back: nothing to do.
        p.set_document(loaded("ba\n"));
        assert!(!p.conflict);
        // Edited again, and someone else changes the file: conflict, edits kept.
        p.edit(EditCmd::Type("c".into()));
        p.set_document(loaded("other\n"));
        assert!(p.conflict);
        assert!(p.alert().is_some());
        let text = p.editor.as_ref().map(Buffer::text);
        assert_eq!(text.as_deref(), Some("bca\n"));
        // F5: take theirs.
        p.discard_edits();
        assert!(!p.conflict && !p.is_modified());
        assert_eq!(row(&p, 0), " 1 other");
    }

    #[test]
    fn clean_editor_follows_outside_changes() {
        let mut p = editable("a\n");
        p.set_document(loaded("a\nb\n"));
        assert!(!p.conflict);
        assert_eq!(row(&p, 1), " 2 b");
    }

    #[test]
    fn find_and_replace_on_the_raw_text() {
        let mut p = editable(
            "a	foo
Foo bar foo
",
        );
        p.start_replace();
        p.search_type(|q| q.push_str("foo"));
        assert_eq!(p.search.as_ref().map(|s| s.matches.len()), Some(3));
        // Shown positions: the tab is 3 cells wide after "a".
        assert_eq!(p.search.as_ref().map(|s| s.matches[0]), Some((0, 4, 7)));
        p.toggle_search_field();
        p.search_type(|r| r.push_str("baz"));
        p.replace_current();
        let text = |p: &DocPane| p.editor.as_ref().map(Buffer::text).unwrap_or_default();
        assert_eq!(
            text(&p),
            "a	baz
Foo bar foo
"
        );
        assert_eq!(p.search.as_ref().map(|s| s.matches.len()), Some(2));
        assert_eq!(p.replace_all(), 2);
        assert_eq!(
            text(&p),
            "a	baz
baz bar baz
"
        );
        p.edit(EditCmd::Undo);
        assert_eq!(
            text(&p),
            "a	baz
Foo bar foo
"
        );
    }

    #[test]
    fn lossy_or_truncated_files_are_read_only() {
        let mut p = DocPane::new(1, PathBuf::from("a.txt"));
        let mut doc = (*loaded("x\n")).clone();
        if let Some(src) = doc.source.as_mut() {
            Arc::make_mut(src).editable = false;
        }
        p.set_document(Arc::new(doc));
        assert!(!p.editable_view());
        assert!(p.edit(EditCmd::Type("y".into())).is_none());
        assert!(p.info().contains("read-only"));
    }

    /// `cargo test --release -p mao-app typing_in_a_big_file -- --ignored --nocapture`
    #[test]
    #[ignore = "timing; run in release"]
    fn typing_in_a_big_file() {
        let line = "2026-12-01T08:00:00Z INFO request handled in 12 ms path=/api/v1/items\n";
        let text = line.repeat(10 * 1024 * 1024 / line.len());
        let mut p = editable(&text);
        p.editing = true;
        if let Some(ed) = p.editor.as_mut() {
            ed.set_cursor(edit::Pos::new(70_000, 10), false);
        }
        let mut buf = Vec::new();
        let start = Instant::now();
        let n = 200;
        for i in 0..n {
            p.edit(if i % 20 == 19 {
                EditCmd::Newline
            } else {
                EditCmd::Type("x".into())
            });
            // What a frame draws.
            for r in 0..p.rows {
                p.row_cells(p.scroll + r, &colors(), &mut buf);
            }
        }
        let per_key = start.elapsed() / n;
        println!("{} MB: {per_key:?} per keystroke", text.len() / 1024 / 1024);
        assert!(per_key < Duration::from_millis(5), "{per_key:?}");
    }

    #[test]
    fn scrolling_is_clamped() {
        let mut p = pane(&["1", "2", "3", "4", "5", "6", "7", "8"]);
        // 5 rows visible.
        p.scroll_by(100);
        assert_eq!(p.scroll, 3);
        p.scroll_by(-100);
        assert_eq!(p.scroll, 0);
    }
}

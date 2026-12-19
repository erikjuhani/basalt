use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    fs::File,
    io::{self, Write},
    ops::Range,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use ratatui::{
    layout::{Position, Rect, Size},
    style::Color,
};
use ratatui_image::sliced::SignedPosition;

use basalt_core::obsidian::LinkRename;

use crate::{
    config::{ImageMaxHeight, LineNumbers, Symbols, Theme},
    image::ImageKey,
    motion::{self, Direction, TextObjectKind},
    note_editor::{
        ast::{self, ImageSource},
        cursor::{self, Cursor},
        editor, parser,
        rich_text::RichText,
        text_buffer::TextBuffer,
        viewport::Viewport,
        virtual_document::{ImageContext, ImageEntry, VirtualDocument},
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum EditMode {
    #[default]
    /// Shows the markdown exactly as written
    Source,
    // TODO:
    // /// Hides most of the markdown syntax
    // LivePreview
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum View {
    #[default]
    Read,
    Edit(EditMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMode {
    Char,
    Line,
}

/// `anchor` is the source byte offset where selection began; the moving end is
/// the cursor's current source offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub mode: SelectionMode,
}

/// An armed find (`f`/`F`/`t`/`T`) waiting for its target character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindKind {
    pub direction: Direction,
    pub till: bool,
}

/// The last completed find, replayed by `;` and `,`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FindMotion {
    target: char,
    kind: FindKind,
}

/// A keypress the editor is armed to consume next: the target of a find, the
/// object of a text object, or the replacement of `r`. At most one is armed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Find(FindKind),
    TextObject(TextObjectKind),
    Replace,
}

/// A pending vim operator awaiting a motion (or a doubled key for linewise).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Change,
    Yank,
}

/// The unnamed register: text captured by `d`/`c`/`y`/`x`, pasted by `p`/`P`.
#[derive(Clone, Debug, Default)]
pub struct Register {
    pub text: String,
    pub linewise: bool,
}

/// A full-content undo point.
#[derive(Clone, Debug)]
struct Snapshot {
    content: String,
    offset: usize,
}

const YANK_FLASH_DURATION: Duration = Duration::from_millis(150);

#[derive(Clone, Debug)]
struct YankFlash {
    range: Range<usize>,
    started: Instant,
}

impl fmt::Display for View {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            View::Read => write!(f, "READ"),
            View::Edit(..) => write!(f, "EDIT"),
        }
    }
}

/// The editor's current mode, shown as the status-bar indicator.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    Insert,
    Normal,
    Visual,
    VisualLine,
    Edit,
    #[default]
    Read,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Insert => "INSERT",
            Mode::Normal => "NORMAL",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
            Mode::Edit => "EDIT",
            Mode::Read => "READ",
        }
    }

    /// Indicator colour for the mode, from the active theme.
    pub fn color(self, theme: &Theme) -> Color {
        match self {
            Mode::Insert | Mode::Edit => theme.mode_insert,
            Mode::Normal => theme.mode_normal,
            Mode::Visual | Mode::VisualLine => theme.accent,
            Mode::Read => theme.mode_read,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImageOverlay {
    pub key: ImageKey,
    pub size: Size,
    pub position: SignedPosition,
}

#[derive(Clone, Debug)]
pub struct ImageOverlays {
    pub clip: Rect,
    pub overlays: Vec<ImageOverlay>,
}

#[derive(Clone, Debug, Default)]
pub struct NoteEditorState<'a> {
    // FIXME: Use Rope instead of String for O(log n) instead of O(n).
    pub content: String,
    pub view: View,
    pub cursor: Cursor,
    pub ast_nodes: Vec<ast::Node>,
    pub virtual_document: VirtualDocument<'a>,
    pub symbols: Symbols,
    theme: Theme,
    filepath: PathBuf,
    filename: String,
    active: bool,
    insert_mode: bool,
    vim_mode: bool,
    line_numbers: LineNumbers,
    editor_enabled: bool,
    modified: bool,
    autosaved_buffer: Option<String>,
    viewport: Viewport,
    selection: Option<Selection>,
    yank_flash: Option<YankFlash>,
    pending_count: Option<usize>,
    pending: Option<Pending>,
    last_find: Option<FindMotion>,
    pending_operator: Option<Operator>,
    register: Register,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    text_buffer: Option<TextBuffer>,
    /// Which block is currently in raw/edit mode. Stored explicitly so
    /// the layout always matches the text_buffer, even when the cursor
    /// position would temporarily resolve to a different block.
    editing_block: Option<usize>,
    pub(crate) terminal_cursor: Option<Position>,
    image_context: ImageContext,
}

impl<'a> NoteEditorState<'a> {
    pub fn new(content: &str, filename: &str, filepath: &Path, symbols: &Symbols) -> Self {
        let ast_nodes = parser::from_str(content);
        let content = content.to_string();
        Self {
            text_buffer: None,
            content,
            view: View::Read,
            cursor: Cursor::default(),
            viewport: Viewport::default(),
            symbols: symbols.clone(),
            theme: Theme::default(),
            virtual_document: VirtualDocument::new(symbols),
            filename: filename.to_string(),
            filepath: filepath.to_path_buf(),
            ast_nodes,
            active: false,
            insert_mode: false,
            vim_mode: false,
            line_numbers: LineNumbers::default(),
            editor_enabled: false,
            modified: false,
            autosaved_buffer: None,
            selection: None,
            yank_flash: None,
            pending_count: None,
            pending: None,
            last_find: None,
            pending_operator: None,
            register: Register::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            editing_block: None,
            terminal_cursor: None,
            image_context: ImageContext::default(),
        }
    }

    pub fn set_image_meta(&mut self, font_size: Size, max_height: ImageMaxHeight) {
        self.image_context.set_meta(font_size, max_height);
    }

    pub fn set_image_entries(&mut self, entries: HashMap<ImageSource, ImageEntry>) {
        self.image_context.set_entries(entries);
    }

    /// `area` is the editor's outer, bordered area.
    pub fn image_overlays(&self, area: Rect) -> ImageOverlays {
        let clip = editor::text_area(self, area);
        let meta_len = self.virtual_document.meta().len() as i32;
        let scroll = self.viewport.area().y as i32;

        let overlays = self
            .virtual_document
            .image_placements()
            .iter()
            .filter_map(|placement| {
                let top = meta_len + placement.doc_line as i32 - scroll;
                let bottom = top + placement.mark.size.height as i32;
                if bottom <= 0 || top >= clip.height as i32 {
                    return None;
                }
                let width = placement.mark.size.width.min(clip.width);
                (width > 0).then(|| ImageOverlay {
                    key: placement.mark.key.clone(),
                    size: Size::new(width, placement.mark.size.height),
                    position: SignedPosition::from((0, top as i16)),
                })
            })
            .collect();

        ImageOverlays { clip, overlays }
    }

    pub fn viewport(&self) -> &Viewport {
        &self.viewport
    }

    pub fn link_sources(&self) -> Vec<Range<usize>> {
        self.ast_nodes
            .iter()
            .flat_map(ast::Node::link_sources)
            .collect()
    }

    pub fn selected_link(&self) -> Option<Range<usize>> {
        if self.is_editing() {
            return None;
        }
        let offset = self.cursor.source_offset();
        self.link_sources()
            .into_iter()
            .find(|link| link.contains(&offset))
    }

    pub fn read_link_offset(&self) -> Option<usize> {
        if self.is_editing() {
            return None;
        }
        let offset = self.cursor.source_offset();
        let line_start = self.content[..offset]
            .rfind('\n')
            .map_or(0, |index| index + 1);
        let line_end = self.content[offset..]
            .find('\n')
            .map_or(self.content.len(), |index| offset + index);
        let links = self.link_sources();
        links
            .iter()
            .find(|link| link.contains(&offset))
            .or_else(|| {
                links
                    .iter()
                    .find(|link| (line_start..line_end).contains(&link.start))
            })
            .map(|link| link.start)
    }

    pub fn jump_to_link(&mut self, forward: bool) {
        let offset = self.cursor.source_offset();
        let links = self.link_sources();
        let target = match forward {
            true => links.iter().find(|link| link.start > offset),
            false => links.iter().rev().find(|link| link.start < offset),
        };
        if let Some(link) = target {
            self.jump_to_offset(link.start);
        }
    }

    pub fn is_editing(&self) -> bool {
        matches!(self.view, View::Edit(..))
    }

    pub fn insert_mode(&self) -> bool {
        self.insert_mode
    }

    pub fn set_insert_mode(&mut self, mode: bool) {
        self.insert_mode = mode;
    }

    pub fn vim_mode(&self) -> bool {
        self.vim_mode
    }

    /// The current editor mode for the status-bar indicator.
    pub fn mode(&self) -> Mode {
        match self.view {
            View::Edit(..) if self.vim_mode && self.insert_mode => Mode::Insert,
            View::Edit(..) if self.vim_mode && self.is_selecting() => {
                match self.selection().map(|selection| selection.mode) {
                    Some(SelectionMode::Line) => Mode::VisualLine,
                    _ => Mode::Visual,
                }
            }
            View::Edit(..) if self.vim_mode => Mode::Normal,
            View::Edit(..) => Mode::Edit,
            View::Read => Mode::Read,
        }
    }

    pub fn set_vim_mode(&mut self, mode: bool) {
        self.vim_mode = mode;
    }

    pub fn line_numbers(&self) -> LineNumbers {
        self.line_numbers
    }

    pub fn set_line_numbers(&mut self, line_numbers: LineNumbers) {
        self.line_numbers = line_numbers;
    }

    pub fn gutter_width(&self) -> u16 {
        if !self.is_editing() || self.line_numbers == LineNumbers::Off {
            return 0;
        }
        let content = self.live_content();
        let source_lines = content.bytes().filter(|&byte| byte == b'\n').count() + 1;
        let digits = source_lines.to_string().len().max(2) as u16;
        match self.line_numbers {
            LineNumbers::Both => 2 * digits + 2,
            _ => digits + 1,
        }
    }

    pub fn editor_enabled(&self) -> bool {
        self.editor_enabled
    }

    pub fn set_editor_enabled(&mut self, enabled: bool) {
        self.editor_enabled = enabled;
    }

    pub fn set_wrap(&mut self, wrap: bool) {
        self.virtual_document.set_wrap(wrap);
    }

    pub fn text_buffer(&self) -> Option<&TextBuffer> {
        self.text_buffer.as_ref()
    }

    pub fn editing_block(&self) -> Option<usize> {
        self.editing_block
    }

    pub fn filepath(&self) -> &Path {
        &self.filepath
    }

    pub fn cursor_line(&self) -> (usize, &str, &str) {
        let (start, text) = match &self.text_buffer {
            Some(buffer) => (buffer.source_range.start, buffer.content.as_str()),
            None => (0, self.content.as_str()),
        };
        let cursor = self
            .cursor
            .source_offset()
            .saturating_sub(start)
            .min(text.len());
        let cursor = text.floor_char_boundary(cursor);
        let line_start = text[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let line_end = text[cursor..].find('\n').map_or(text.len(), |i| cursor + i);
        (
            start + line_start,
            &text[line_start..cursor],
            &text[cursor..line_end],
        )
    }

    fn block_source_range(&self, block_idx: usize) -> Option<Range<usize>> {
        let content = self.live_content();
        let node = self.ast_nodes.get(block_idx)?;
        let start = match block_idx {
            0 => 0,
            _ => motion::line_start(&content, node.source_range().start),
        };
        let end = self
            .ast_nodes
            .get(block_idx + 1)
            .map_or(content.len(), |next| {
                motion::line_start(&content, next.source_range().start)
            })
            .max(node.source_range().end);
        Some(start..end)
    }

    fn block_index_for_offset(&self, offset: usize) -> Option<usize> {
        let content = self.live_content();
        (!self.ast_nodes.is_empty()).then(|| {
            self.ast_nodes
                .iter()
                .rposition(|node| motion::line_start(&content, node.source_range().start) <= offset)
                .unwrap_or(0)
        })
    }

    pub fn enter_insert(&mut self, block_idx: usize) {
        self.close_text_buffer();

        self.editing_block = Some(block_idx);
        if let Some(source_range) = self.block_source_range(block_idx) {
            if let Some(content) = self.content.get(source_range.clone()) {
                self.text_buffer = Some(TextBuffer::new(content, source_range));
            }
        } else if self.content.is_empty() {
            // Only create an empty node for genuinely empty files, not when
            // blocks haven't been laid out yet.
            let empty_node = ast::Node::Paragraph {
                text: RichText::empty(),
                source_range: 0..0,
            };
            self.text_buffer = Some(TextBuffer::new("", empty_node.source_range().clone()));
            self.ast_nodes.push(empty_node);
        }
    }

    fn edit_block_at(&mut self, offset: usize) {
        self.close_text_buffer();
        self.enter_insert(self.block_index_for_offset(offset).unwrap_or_default());
    }

    fn close_text_buffer(&mut self) {
        self.commit_text_buffer();
        self.text_buffer = None;
    }

    pub fn exit_insert(&mut self) {
        if matches!(self.view, View::Read) {
            return;
        }

        self.close_text_buffer();
        self.editing_block = None;
    }

    /// Write the current text_buffer back to self.content if it was modified,
    /// re-parse AST nodes. Returns Some if content changed.
    pub fn commit_text_buffer(&mut self) -> Option<()> {
        let autosaved = self.autosaved_buffer.take();
        let buffer = self.text_buffer()?;
        if buffer.modified {
            let new_content = buffer.write(&self.content);
            let changed = self.content != new_content;
            let on_disk = autosaved.is_some_and(|saved| saved == buffer.content);
            self.content = new_content;
            self.ast_nodes = parser::from_str(&self.content);
            self.modified = (self.modified || changed) && !on_disk;
            Some(())
        } else {
            None
        }
    }

    pub fn set_filename(&mut self, name: &str) {
        self.filename = name.to_string();
    }

    pub fn set_filepath(&mut self, path: &Path) {
        self.filepath = path.to_path_buf();
    }

    pub fn insert_char(&mut self, c: char) {
        if let Some(buffer) = &mut self.text_buffer {
            let source_pos = self.cursor.source_offset();
            buffer.insert_char(c, source_pos);

            // Shift source ranges of all nodes after the insertion point by the character's byte length
            let char_byte_len = c.len_utf8();
            self.shift_source_ranges(source_pos, char_byte_len as isize);

            // Move the cursor to the inserted character before laying out so the
            // active (raw) line tracks the cursor's new position.
            self.cursor.update(
                cursor::Message::Jump(source_pos + char_byte_len),
                self.virtual_document.lines(),
                &self.text_buffer,
            );

            self.update_layout();

            self.ensure_cursor_visible();
        }
    }

    pub fn delete_char(&mut self) -> Option<()> {
        // Comments for my own sanity :)
        // 1. Check if we have a text buffer return if not
        let buffer = self.text_buffer()?;

        // 2. Check if we are at the start of range, which means we need to merge with previous
        //    block
        let at_buffer_start = buffer.source_range.start == self.cursor.source_offset();

        // 3. Get previous and current block idx
        let previous_block_idx = self.previous_block_idx();
        let current_block_idx = self.current_block_idx();

        let should_merge = at_buffer_start && previous_block_idx < current_block_idx;

        if should_merge {
            let prev_start = self.ast_nodes.get(previous_block_idx)?.source_range().start;
            let buffer_start = self.text_buffer.as_ref()?.source_range.start;

            let prefix = self.content.get(prev_start..buffer_start)?;
            // 4. Extend the current text buffer to contain the prev node
            self.text_buffer
                .as_mut()?
                .insert_at_start(prev_start, prefix);
            // 5. Set the previous block as the current editing block
            self.editing_block = Some(previous_block_idx);
            // 6. Delete current ast node
            self.ast_nodes.remove(current_block_idx);
        }

        // 7. Get the buffer again since it might have been updated
        let buffer = self.text_buffer.as_mut()?;

        let source_pos = self.cursor.source_offset();
        let deleted_char_byte_len = buffer.delete_char(source_pos)?;

        // The removed byte sits just before the cursor; shift from there (not the
        // cursor) so a node boundary ending at the cursor shrinks with it.
        let deleted_at = source_pos.saturating_sub(deleted_char_byte_len);
        self.shift_source_ranges(deleted_at, -(deleted_char_byte_len as isize));

        // Position the cursor where the deleted character was before laying out
        // so the active (raw) line tracks the cursor's new position.
        self.cursor.update(
            cursor::Message::Jump(deleted_at),
            self.virtual_document.lines(),
            &self.text_buffer,
        );

        self.update_layout();

        self.ensure_cursor_visible();

        Some(())
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn previous_block_idx(&self) -> usize {
        let prev_line = self.cursor.virtual_row().saturating_sub(1);
        self.virtual_document.line_to_block_idx(prev_line)
    }

    pub fn current_block_idx(&self) -> usize {
        let current_line = self.cursor.virtual_row();
        self.virtual_document.line_to_block_idx(current_line)
    }

    pub fn top_block_idx(&self) -> usize {
        let top_line =
            usize::from(self.viewport.top()).saturating_sub(self.virtual_document.meta().len());
        self.virtual_document.line_to_block_idx(top_line)
    }

    pub fn set_view(&mut self, view: View) {
        let block_idx = self.current_block_idx();

        self.view = view;

        use cursor::Message::*;

        match self.view {
            View::Read => {
                self.exit_insert();
                self.update_layout();
                self.cursor.update(
                    SwitchMode(cursor::CursorMode::Read),
                    self.virtual_document.lines(),
                    &None,
                );
                // Read mode never pans horizontally; reset so its width-sized
                // fills (code backgrounds, rules) line up with the viewport.
                self.ensure_cursor_visible();
            }
            View::Edit(..) => {
                self.enter_insert(block_idx);
                self.update_layout();
                self.cursor.update(
                    SwitchMode(cursor::CursorMode::Edit),
                    self.virtual_document.lines(),
                    &self.text_buffer,
                );
            }
        }

        // The viewport has no size yet when a note opens.
        if self.viewport.area().height > 0 {
            self.ensure_cursor_visible();
        }
    }

    fn relayout(&mut self, size: Size, cursor_offset: usize) {
        self.image_context.set_viewport_height(size.height);
        self.virtual_document.layout(
            &self.filename,
            &self.content,
            &self.view,
            self.editing_block,
            cursor_offset,
            &self.ast_nodes,
            size.width.into(),
            self.viewport.left().into(),
            self.text_buffer.clone(),
            &self.image_context,
        );
    }

    pub fn resize_viewport(&mut self, size: Size) {
        if self.viewport.size_changed(size) {
            use cursor::Message::*;

            self.relayout(size, self.cursor.source_offset());

            self.viewport.resize(size);

            self.cursor.update(
                Jump(self.cursor.source_offset()),
                self.virtual_document.lines(),
                &self.text_buffer,
            );

            self.ensure_cursor_visible();
        }
    }

    /// Cursor row in viewport coordinates: its virtual row offset past the meta lines.
    fn cursor_screen_row(&self) -> i32 {
        (self.cursor.virtual_row() + self.virtual_document.meta().len()) as i32
    }

    /// Ensures the cursor is visible within the viewport by scrolling if necessary.
    /// This method should be called after any operation that might cause the cursor
    /// to move outside the visible area (e.g., resize, cursor movement).
    fn ensure_cursor_visible(&mut self) {
        let cursor_row = self.cursor_screen_row();
        let cursor_column = self.cursor.virtual_column() as i32;

        let vertical = if cursor_row < self.viewport.top() as i32 {
            cursor_row - self.viewport.top() as i32
        } else if cursor_row >= self.viewport.bottom() as i32 {
            cursor_row - self.viewport.bottom() as i32 + 1
        } else {
            0
        };

        let line_width = self
            .virtual_document
            .lines()
            .get(self.cursor.virtual_row())
            .map(|line| {
                line.virtual_spans()
                    .iter()
                    .map(|span| span.width())
                    .sum::<usize>()
            })
            .unwrap_or(0);

        let horizontal = if line_width <= self.viewport.width as usize {
            -(self.viewport.left() as i32)
        } else if cursor_column < self.viewport.left() as i32 {
            cursor_column - self.viewport.left() as i32
        } else if cursor_column >= self.viewport.right() as i32 {
            cursor_column - self.viewport.right() as i32 + 1
        } else {
            0
        };

        if (vertical, horizontal) != (0, 0) {
            self.viewport.scroll_by((vertical, horizontal));
        }
    }

    /// Clamped so the last line never rises above the viewport bottom, leaving no
    /// blank tail when the cursor is near the end of the document.
    fn scroll_cursor_to_top(&mut self) {
        let cursor_row = self.cursor_screen_row();
        let max_top = self.max_scroll_top() as i32;
        let vertical = cursor_row.min(max_top) - self.viewport.top() as i32;
        let horizontal = -(self.viewport.left() as i32);

        if (vertical, horizontal) != (0, 0) {
            self.viewport.scroll_by((vertical, horizontal));
        }
    }

    pub fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// Swaps the colour theme and re-lays out so the new colours take effect.
    pub fn set_theme(&mut self, theme: &Theme) {
        self.theme = *theme;
        self.virtual_document.set_theme(theme);
        self.update_layout();
    }

    pub fn modified(&self) -> bool {
        match (self.text_buffer(), &self.autosaved_buffer) {
            (Some(buffer), Some(saved)) if buffer.modified => buffer.content != *saved,
            (buffer, _) => self.modified || buffer.is_some_and(|buffer| buffer.modified),
        }
    }

    pub fn selection(&self) -> Option<Selection> {
        self.selection
    }

    pub fn is_selecting(&self) -> bool {
        self.selection.is_some()
    }

    /// Enters visual selection in `mode`, or exits if that mode is already active.
    pub fn toggle_selection(&mut self, mode: SelectionMode) {
        self.selection = match self.selection {
            Some(selection) if selection.mode == mode => None,
            _ => Some(Selection {
                anchor: self.cursor.source_offset(),
                mode,
            }),
        };
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn has_pending_count(&self) -> bool {
        self.pending_count.is_some()
    }

    pub fn push_count_digit(&mut self, digit: u8) {
        self.pending_count = Some(
            self.pending_count
                .unwrap_or(0)
                .saturating_mul(10)
                .saturating_add(digit as usize),
        );
    }

    /// Consumes the pending count. `None` means no explicit count was given.
    pub fn take_count(&mut self) -> Option<usize> {
        self.pending_count.take()
    }

    pub fn reset_count(&mut self) {
        self.pending_count = None;
    }

    pub fn awaiting_find_target(&self) -> bool {
        matches!(self.pending, Some(Pending::Find(_)))
    }

    pub fn arm_find(&mut self, direction: Direction, till: bool) {
        self.pending = Some(Pending::Find(FindKind { direction, till }));
    }

    pub fn clear_pending_find(&mut self) {
        if self.awaiting_find_target() {
            self.pending = None;
        }
    }

    pub fn take_pending_find(&mut self) -> Option<FindKind> {
        match self.pending {
            Some(Pending::Find(kind)) => {
                self.pending = None;
                Some(kind)
            }
            _ => None,
        }
    }

    /// Records a completed find so `;` and `,` can replay it.
    pub fn remember_find(&mut self, target: char, kind: FindKind) {
        self.last_find = Some(FindMotion { target, kind });
    }

    pub fn last_find(&self) -> Option<(char, FindKind)> {
        self.last_find.map(|find| (find.target, find.kind))
    }

    pub fn awaiting_text_object(&self) -> bool {
        matches!(self.pending, Some(Pending::TextObject(_)))
    }

    pub fn arm_text_object(&mut self, kind: TextObjectKind) {
        self.pending = Some(Pending::TextObject(kind));
    }

    pub fn take_text_object(&mut self) -> Option<TextObjectKind> {
        match self.pending {
            Some(Pending::TextObject(kind)) => {
                self.pending = None;
                Some(kind)
            }
            _ => None,
        }
    }

    pub fn clear_pending_text_object(&mut self) {
        if self.awaiting_text_object() {
            self.pending = None;
        }
    }

    pub fn awaiting_replace(&self) -> bool {
        matches!(self.pending, Some(Pending::Replace))
    }

    pub fn arm_replace(&mut self) {
        self.pending = Some(Pending::Replace);
    }

    pub fn clear_pending_replace(&mut self) {
        if self.awaiting_replace() {
            self.pending = None;
        }
    }

    pub fn pending_operator(&self) -> Option<Operator> {
        self.pending_operator
    }

    /// A short hint of the in-flight command (e.g. `3d`) for the mode indicator.
    pub fn pending_hint(&self) -> String {
        let count = self
            .pending_count
            .map(|c| c.to_string())
            .unwrap_or_default();
        let operator = match self.pending_operator {
            Some(Operator::Delete) => "d",
            Some(Operator::Change) => "c",
            Some(Operator::Yank) => "y",
            None => "",
        };
        format!("{count}{operator}")
    }

    pub fn set_operator(&mut self, operator: Operator) {
        self.pending_operator = Some(operator);
    }

    pub fn take_operator(&mut self) -> Option<Operator> {
        self.pending_operator.take()
    }

    pub fn clear_operator(&mut self) {
        self.pending_operator = None;
    }

    pub fn register(&self) -> &Register {
        &self.register
    }

    pub fn set_register(&mut self, text: String, linewise: bool) {
        self.register = Register { text, linewise };
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            content: self.content.clone(),
            offset: self.cursor.source_offset(),
        }
    }

    /// Records the current content as an undo point, discarding the redo stack.
    pub fn mark_undo_point(&mut self) {
        self.undo_stack.push(self.snapshot());
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        match self.undo_stack.pop() {
            Some(previous) => {
                self.redo_stack.push(self.snapshot());
                self.restore(previous);
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.redo_stack.pop() {
            Some(next) => {
                self.undo_stack.push(self.snapshot());
                self.restore(next);
                true
            }
            None => false,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.content = snapshot.content;
        self.ast_nodes = parser::from_str(&self.content);
        self.modified = true;
        self.text_buffer = None;
        self.autosaved_buffer = None;
        self.editing_block = None;
        self.jump_to_offset(snapshot.offset.min(self.content.len()));
    }

    /// Points the wiki links to a renamed note or directory at its new name. The note keeps its
    /// modified state, since the link worker makes the same change to the file on disk.
    pub fn rewrite_links(&mut self, rename: &LinkRename) {
        let content = self.live_content();
        let updated = rename.apply(&content);
        if updated == content {
            return;
        }
        let modified = self.modified();
        let offset = self.cursor.source_offset();
        self.content = updated;
        self.ast_nodes = parser::from_str(&self.content);
        self.modified = modified;
        self.text_buffer = None;
        self.autosaved_buffer = None;
        self.editing_block = None;
        self.jump_to_offset(offset.min(self.content.len()));
    }

    /// Replaces `range` with `replacement`, re-parses, and leaves the cursor at
    /// the edit site. Records an undo point first.
    pub fn splice(&mut self, range: Range<usize>, replacement: &str) {
        self.commit_text_buffer();
        self.mark_undo_point();
        self.content.replace_range(range.clone(), replacement);
        self.ast_nodes = parser::from_str(&self.content);
        self.modified = true;
        self.text_buffer = None;
        self.editing_block = None;
        let target = (range.start + replacement.len()).min(self.content.len());
        self.jump_to_offset(target);
    }

    /// Pastes the register at (or after) the cursor. Linewise registers land on
    /// their own line below (`p`) or above (`P`).
    pub fn paste(&mut self, after: bool) {
        if self.register.text.is_empty() {
            return;
        }
        let cursor = self.cursor.source_offset();

        if self.register.linewise {
            let insert_at = if after {
                self.content[cursor..]
                    .find('\n')
                    .map_or(self.content.len(), |i| cursor + i + 1)
            } else {
                self.content[..cursor].rfind('\n').map_or(0, |i| i + 1)
            };
            let mut text = self.register.text.clone();
            if !text.ends_with('\n') {
                text.push('\n');
            }
            self.splice(insert_at..insert_at, &text);
            let landing = self.content[insert_at..]
                .char_indices()
                .find(|&(_, c)| !c.is_whitespace())
                .map_or(insert_at, |(i, _)| insert_at + i);
            self.jump_to_offset(landing);
        } else {
            let char_len = self.content[cursor..]
                .chars()
                .next()
                .map_or(0, char::len_utf8);
            let insert_at = if after { cursor + char_len } else { cursor };
            let text = self.register.text.clone();
            self.splice(insert_at..insert_at, &text);
        }
    }

    /// Source content as currently displayed, accounting for unsaved edits.
    pub(crate) fn live_content(&self) -> Cow<'_, str> {
        self.text_buffer
            .as_ref()
            .filter(|buffer| buffer.modified)
            .map(|buffer| Cow::Owned(buffer.write(&self.content)))
            .unwrap_or(Cow::Borrowed(&self.content))
    }

    /// Source byte range from anchor to cursor. Charwise includes the character
    /// under the cursor; linewise rounds out to whole lines.
    pub fn selection_range(&self) -> Option<Range<usize>> {
        let selection = self.selection?;
        let content = self.live_content();
        let cursor = self.cursor.source_offset().min(content.len());
        let anchor = selection.anchor.min(content.len());
        let (lo, hi) = (anchor.min(cursor), anchor.max(cursor));

        let range = match selection.mode {
            SelectionMode::Char => {
                let end = hi + content[hi..].chars().next().map_or(0, char::len_utf8);
                lo..end
            }
            SelectionMode::Line => {
                let start = content[..lo].rfind('\n').map_or(0, |i| i + 1);
                let end = content[hi..]
                    .find('\n')
                    .map_or(content.len(), |i| hi + i + 1);
                start..end
            }
        };

        Some(range)
    }

    pub fn line_highlight_range(&self) -> Range<usize> {
        let content = self.live_content();
        let cursor = self.cursor.source_offset().min(content.len());
        let start = content[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let end = content[cursor..]
            .find('\n')
            .map_or(content.len(), |i| cursor + i);
        start..end
    }

    pub fn selected_text(&self) -> Option<String> {
        let range = self.selection_range()?;
        self.live_content().get(range).map(str::to_string)
    }

    /// Flashes `range` to acknowledge a yank. The highlight fades on its own
    /// after [`YANK_FLASH_DURATION`].
    pub fn flash_yank(&mut self, range: Range<usize>) {
        self.yank_flash = Some(YankFlash {
            range,
            started: Instant::now(),
        });
    }

    /// The range to flash right now, or `None` once the flash has elapsed.
    pub fn yank_flash_range(&self) -> Option<Range<usize>> {
        self.yank_flash
            .as_ref()
            .filter(|flash| flash.started.elapsed() < YANK_FLASH_DURATION)
            .map(|flash| flash.range.clone())
    }

    pub fn cursor_left(&mut self, amount: usize) {
        use cursor::Message::*;

        let prev_block_idx = self.current_block_idx();
        self.cursor.update(
            MoveLeft(amount),
            self.virtual_document.lines(),
            &self.text_buffer,
        );

        self.relayout_on_block_change(prev_block_idx);
        self.ensure_cursor_visible();
    }

    pub fn cursor_right(&mut self, amount: usize) {
        use cursor::Message::*;

        let prev_block_idx = self.current_block_idx();
        self.cursor.update(
            MoveRight(amount),
            self.virtual_document.lines(),
            &self.text_buffer,
        );

        self.relayout_on_block_change(prev_block_idx);
        self.ensure_cursor_visible();
    }

    pub fn cursor_to_end(&mut self) {
        let last_block = self.virtual_document.block_ranges().len().saturating_sub(1);
        self.cursor_jump(last_block);
        // After jumping to the last block (which lands on its first line),
        // move down to reach the actual last line within that block.
        self.cursor_down(usize::MAX);
    }

    pub fn cursor_jump(&mut self, idx: usize) {
        let prev_block_idx = self.current_block_idx();

        if let Some(block) = self.virtual_document.block_ranges().get(idx) {
            self.cursor.update(
                cursor::Message::Jump(block.start),
                self.virtual_document.lines(),
                &self.text_buffer,
            );
        }

        self.relayout_on_block_change(prev_block_idx);
        self.scroll_cursor_to_top();
    }

    /// Move the cursor to an arbitrary source byte offset, switching the active
    /// block (and its text buffer) when the target lies in another block. Unlike
    /// [`Self::relayout_on_block_change`] this preserves a precise mid-block
    /// target, so it is the primitive every vim motion moves through.
    pub fn jump_to_offset(&mut self, offset: usize) {
        let offset = cursor::snap_to_char_boundary(&self.live_content(), offset);

        if matches!(self.view, View::Edit(..))
            && self.block_index_for_offset(offset) != self.editing_block
        {
            self.edit_block_at(offset);
        }

        self.cursor.update(
            cursor::Message::Jump(offset),
            self.virtual_document.lines(),
            &self.text_buffer,
        );
        self.update_layout();
        self.ensure_cursor_visible();
    }

    /// Moves the cursor to a 0-based source line and byte column. A line past
    /// the end lands at the end of the content.
    pub fn jump_to_line(&mut self, line: usize, column: usize) {
        let line_start: usize = self
            .content
            .split_inclusive('\n')
            .take(line)
            .map(str::len)
            .sum();
        self.jump_to_offset(line_start + column);
    }

    pub fn update_layout(&mut self) {
        use cursor::Message::*;

        // Deferred initialization: if Edit mode was set before the viewport was
        // sized (e.g. vim_mode at note open), initialize the text buffer now that
        // the virtual document has been laid out.
        //
        // When re-entering insert mode after an exit_insert (e.g. ESC then `i`
        // again in vim mode), the virtual_document still reflects the layout
        // from before commit_text_buffer re-parsed `ast_nodes`, so
        // `current_block_idx` derived from `cursor.virtual_row` would point at
        // a stale block. Instead pick the block whose source range contains
        // the cursor's source offset, so the new buffer starts where the
        // cursor actually is.
        if matches!(self.view, View::Edit(..)) && self.text_buffer.is_none() {
            let offset = self.cursor.source_offset();
            let block_idx = self
                .block_index_for_offset(offset)
                .unwrap_or_else(|| self.current_block_idx());
            self.enter_insert(block_idx);
            self.cursor.update(
                SwitchMode(cursor::CursorMode::Edit),
                self.virtual_document.lines(),
                &self.text_buffer,
            );
        }

        self.virtual_document
            .set_selected_link(self.selected_link());
        self.relayout(self.viewport.area().as_size(), self.cursor.source_offset());

        self.cursor.update(
            Jump(self.cursor.source_offset()),
            self.virtual_document.lines(),
            &self.text_buffer,
        );
    }

    fn move_up(&mut self, amount: usize, movement: cursor::LineMovement) {
        let prev_block_idx = self.current_block_idx();
        let prev_row = self.cursor.virtual_row();

        self.cursor.update(
            cursor::Message::MoveUp(amount, movement),
            self.virtual_document.lines(),
            &self.text_buffer,
        );
        let consumed = prev_row.saturating_sub(self.cursor.virtual_row());
        self.viewport.scroll_up(amount.saturating_sub(consumed));

        self.relayout_on_block_change(prev_block_idx);
        self.ensure_cursor_visible();
    }

    fn move_down(&mut self, amount: usize, movement: cursor::LineMovement) {
        let prev_block_idx = self.current_block_idx();
        let prev_row = self.cursor.virtual_row();

        self.cursor.update(
            cursor::Message::MoveDown(amount, movement),
            self.virtual_document.lines(),
            &self.text_buffer,
        );
        let consumed = self.cursor.virtual_row().saturating_sub(prev_row);

        self.relayout_on_block_change(prev_block_idx);

        // A trailing image reserves rows below the last cursor stop. Scroll on to
        // reveal them without letting the cursor clamp drag the viewport back.
        if consumed > 0 {
            self.ensure_cursor_visible();
        }
        self.viewport
            .scroll_down(amount.saturating_sub(consumed), self.max_scroll_top());
    }

    fn max_scroll_top(&self) -> usize {
        self.virtual_document
            .height()
            .saturating_sub(self.viewport.height as usize)
    }

    pub fn cursor_up(&mut self, amount: usize) {
        self.move_up(amount, cursor::LineMovement::Logical);
    }

    pub fn cursor_down(&mut self, amount: usize) {
        self.move_down(amount, cursor::LineMovement::Logical);
    }

    pub fn cursor_up_screen(&mut self, amount: usize) {
        self.move_up(amount, cursor::LineMovement::Visual);
    }

    pub fn cursor_down_screen(&mut self, amount: usize) {
        self.move_down(amount, cursor::LineMovement::Visual);
    }

    /// Re-layout while editing so the raw (source) line tracks the cursor.
    ///
    /// Within a block only the cursor's line is shown raw, so any move that
    /// lands on a different line re-runs the layout. Crossing a block boundary
    /// additionally switches the text_buffer to the new block.
    ///
    /// After re-layout the source offset from the old layout may not
    /// correspond to the same logical position (e.g. code-block visual
    /// vs raw source ranges differ).  We determine whether the cursor
    /// entered the block from above or below by comparing block indices
    /// and whether the jump crossed more than one block (multi-block
    /// jumps like gg/G always go to the entry edge).
    fn relayout_on_block_change(&mut self, prev_block_idx: usize) {
        if !matches!(self.view, View::Edit(..)) {
            return;
        }

        let target_block_idx = self.current_block_idx();
        if target_block_idx == prev_block_idx {
            self.update_layout();
            return;
        }

        let adjacent = prev_block_idx.abs_diff(target_block_idx) == 1;
        let moved_up = target_block_idx < prev_block_idx;
        let use_end = adjacent && moved_up;

        let target_offset = self.block_source_range(target_block_idx).map(|range| {
            if use_end {
                range.end.saturating_sub(1).max(range.start)
            } else {
                range.start
            }
        });

        self.edit_block_at(target_offset.unwrap_or_else(|| self.cursor.source_offset()));

        self.relayout(
            self.viewport.area().as_size(),
            target_offset.unwrap_or_else(|| self.cursor.source_offset()),
        );

        if let Some(offset) = target_offset {
            self.cursor.update(
                cursor::Message::Jump(offset),
                self.virtual_document.lines(),
                &self.text_buffer,
            );
        }
    }

    pub fn save_to_file(&mut self) -> io::Result<()> {
        if self.modified() {
            let mut file = File::create(&self.filepath)?;
            file.write_all(self.content.as_bytes())?;
            self.modified = false;
            self.autosaved_buffer = None;
        }
        Ok(())
    }

    pub fn autosave(&mut self) -> io::Result<bool> {
        if !self.modified() {
            return Ok(false);
        }
        File::create(&self.filepath)?.write_all(self.live_content().as_bytes())?;
        match self.text_buffer().filter(|buffer| buffer.modified) {
            Some(buffer) => self.autosaved_buffer = Some(buffer.content.clone()),
            None => self.modified = false,
        }
        Ok(true)
    }

    /// The shift amount can be positive (insertion) or negative (deletion).
    fn shift_source_ranges(&mut self, offset: usize, shift: isize) {
        self.ast_nodes
            .iter_mut()
            .for_each(|node| shift_node(node, offset, shift));
    }
}

/// Shifts source ranges of top-level AST nodes and any nested children.
///
/// This function is a helper function intended to shift the source ranges when editing the
/// document. After exiting the edit mode, the source ranges are calculated by the parser, so
/// we don't have to be precise here.
fn shift_node(node: &mut ast::Node, offset: usize, shift: isize) {
    let shift_value = |v: usize| v.checked_add_signed(shift).unwrap_or(0);
    let range = node.source_range();

    if range.end <= offset {
        return;
    }

    let shifted_range = if range.start > offset {
        shift_value(range.start)..shift_value(range.end)
    } else {
        range.start..shift_value(range.end)
    };
    node.set_source_range(shifted_range);

    if let Some(children) = node.children_as_mut() {
        children
            .iter_mut()
            .for_each(|child| shift_node(child, offset, shift));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Size;
    use std::path::Path;

    fn insert_editor(path: &Path, content: &str) -> NoteEditorState<'static> {
        let mut state = NoteEditorState::new(content, "note", path, &Symbols::unicode());
        state.set_editor_enabled(true);
        state.resize_viewport(Size::new(40, 10));
        state.set_view(View::Edit(EditMode::Source));
        state.set_insert_mode(true);
        state
    }

    #[test]
    fn autosave_skips_unmodified_note() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        let mut state = insert_editor(&path, "hello\n");

        assert!(!state.autosave().unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn autosave_writes_uncommitted_insert_edits_and_stays_in_insert_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        let mut state = insert_editor(&path, "hello\n");
        state.insert_char('X');

        assert!(state.autosave().unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Xhello\n");
        assert!(state.insert_mode());
        assert!(!state.modified());
        assert!(!state.autosave().unwrap());

        state.insert_char('Y');
        assert!(state.modified());
        assert!(state.autosave().unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "XYhello\n");

        state.exit_insert();
        assert!(!state.modified());
        assert_eq!(state.content, "XYhello\n");
    }

    #[test]
    fn autosave_clears_modified_outside_insert_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        let mut state = insert_editor(&path, "hello\n");
        state.insert_char('X');
        state.exit_insert();
        assert!(state.modified());

        assert!(state.autosave().unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Xhello\n");
        assert!(!state.modified());
    }

    fn assert_cursor_visible(state: &NoteEditorState, context: &str) {
        let cursor_screen_row = state.cursor_screen_row();
        let top = state.viewport().top() as i32;
        let bottom = state.viewport().bottom() as i32;
        assert!(
            cursor_screen_row >= top && cursor_screen_row < bottom,
            "{context}: cursor screen row {cursor_screen_row} outside viewport [{top}, {bottom})",
        );

        let cursor_column = state.cursor.virtual_column() as i32;
        let left = state.viewport().left() as i32;
        let right = state.viewport().right() as i32;
        assert!(
            cursor_column >= left && cursor_column < right,
            "{context}: cursor column {cursor_column} outside viewport [{left}, {right})",
        );
    }

    fn line_texts(state: &NoteEditorState) -> Vec<String> {
        state
            .virtual_document
            .lines()
            .iter()
            .map(|line| {
                line.clone()
                    .spans()
                    .iter()
                    .map(|span| span.content.to_string())
                    .collect()
            })
            .collect()
    }

    /// Editing a block quote shows raw `>` markers line by line: the cursor's
    /// line is raw, the rest keep the rendered `┃` marker (read mode renders all
    /// lines with `┃`). Ref: issue #486.
    #[test]
    fn test_block_quote_raw_marker_line_by_line() {
        let mut state = NoteEditorState::new(
            "> quote line one\n> quote line two\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 14));

        let read = line_texts(&state);
        assert!(
            read.iter().any(|line| line.contains("┃ quote line one")),
            "read mode renders the quote marker, got {read:?}",
        );

        state.set_view(View::Edit(EditMode::Source));
        let edit = line_texts(&state);
        // Cursor on the first line: it is raw, the second stays rendered.
        assert!(
            edit.iter().any(|line| line.contains("> quote line one")),
            "cursor line shows the raw marker, got {edit:?}",
        );
        assert!(
            edit.iter().any(|line| line.contains("┃ quote line two")),
            "non-cursor line keeps the rendered marker, got {edit:?}",
        );

        // Move to the second line: now it is the raw one.
        state.cursor_down(1);
        let edit = line_texts(&state);
        assert!(
            edit.iter().any(|line| line.contains("┃ quote line one")),
            "first line now rendered, got {edit:?}",
        );
        assert!(
            edit.iter().any(|line| line.contains("> quote line two")),
            "second line now raw, got {edit:?}",
        );
    }

    /// A callout (`> [!NOTE]`) renders an icon + label header above its body in
    /// read mode, accented in the kind's colour. Ref: #79.
    #[test]
    fn test_callout_renders_icon_and_label() {
        use ratatui::style::Color;

        let mut state = NoteEditorState::new(
            "> [!warning]\n> Mind the gap.\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 14));

        let read = line_texts(&state);
        assert!(
            read.iter().any(|line| line.contains("⚠ Warning")),
            "callout header shows the icon and label, got {read:?}",
        );
        assert!(
            read.iter().any(|line| line.contains("Mind the gap.")),
            "callout body follows the header, got {read:?}",
        );

        let header_colored = state
            .virtual_document
            .lines()
            .iter()
            .flat_map(|line| line.clone().spans())
            .any(|span| span.content.contains("Warning") && span.style.fg == Some(Color::Yellow));
        assert!(header_colored, "warning callout header is yellow");
    }

    /// Obsidian's titled/foldable callouts (`[!note]- Title`), which pulldown
    /// does not recognise, render with the custom title and drop the raw marker
    /// line from the body. Ref: #79.
    #[test]
    fn test_obsidian_callout_with_title() {
        let mut state = NoteEditorState::new(
            "> [!note]- A word on moving your vault folder\n> Body text.\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(60, 14));

        let read = line_texts(&state);
        assert!(
            read.iter()
                .any(|line| line.contains("✎ A word on moving your vault folder")),
            "callout header shows the custom title, got {read:?}",
        );
        assert!(
            read.iter().any(|line| line.contains("Body text.")),
            "callout body follows the header, got {read:?}",
        );
        assert!(
            !read.iter().any(|line| line.contains("[!note]")),
            "raw marker line must not leak into the body, got {read:?}",
        );
    }

    /// The full Obsidian type set is supported, including aliases (`summary` is
    /// an alias of `abstract`) and types beyond GitHub's five. Ref: #79.
    #[test]
    fn test_obsidian_callout_aliases_and_types() {
        let mut state = NoteEditorState::new(
            "> [!summary] Overview\n> Body.\n\n> [!bug]\n> Squashed.\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(60, 20));

        let read = line_texts(&state);
        assert!(
            read.iter().any(|line| line.contains("▤ Overview")),
            "summary alias renders as an abstract callout, got {read:?}",
        );
        assert!(
            read.iter().any(|line| line.contains("⊙ Bug")),
            "bug is a first-class Obsidian callout type, got {read:?}",
        );
    }

    /// While editing, a callout keeps its per-kind accent colour instead of
    /// falling back to the magenta plain-quote bar. Ref: #79.
    #[test]
    fn test_callout_keeps_color_when_editing() {
        use ratatui::style::Color;

        let mut state = NoteEditorState::new(
            "> [!warning]\n> Mind the gap.\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 14));
        state.set_view(View::Edit(EditMode::Source));

        let bars: Vec<_> = state
            .virtual_document
            .lines()
            .iter()
            .flat_map(|line| line.clone().spans())
            .filter(|span| span.content.contains('▌') || span.content.contains('>'))
            .collect();
        assert!(!bars.is_empty(), "callout bars/markers should be present");
        assert!(
            bars.iter().all(|span| span.style.fg == Some(Color::Yellow)),
            "callout keeps its yellow accent while editing, got {bars:?}",
        );
    }

    /// The block-quote markers are coloured even on the raw cursor line — and
    /// every nesting level, not just the first. Ref: #486.
    #[test]
    fn test_block_quote_cursor_marker_is_colored() {
        use ratatui::style::Color;

        let mut state = NoteEditorState::new(
            "> > deep\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 8));
        state.set_view(View::Edit(EditMode::Source)); // cursor on the quote line

        let markers: Vec<_> = state
            .virtual_document
            .lines()
            .iter()
            .flat_map(|line| line.clone().spans())
            .filter(|span| span.content.contains('>'))
            .collect();
        assert!(!markers.is_empty(), "quote markers should be present");
        assert!(
            markers
                .iter()
                .all(|span| span.style.fg == Some(Color::Magenta)),
            "every `>` marker (all nesting levels) should be coloured",
        );
    }

    /// Lines inside a fenced code block are rendered literally while editing —
    /// never decorated as markdown (list bullets, headings, etc.). Ref: #486.
    #[test]
    fn test_code_block_content_not_decorated_when_editing() {
        let mut state = NoteEditorState::new(
            "```\n- not a list\n# not a heading\n```\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 10));
        state.set_view(View::Edit(EditMode::Source));

        let lines = line_texts(&state);
        assert!(
            lines.iter().any(|line| line.contains("- not a list")),
            "code content stays literal, got {lines:?}",
        );
        assert!(
            !lines.iter().any(|line| line.contains('●')),
            "code content must not get a list bullet, got {lines:?}",
        );
        assert!(
            lines.iter().any(|line| line.contains("# not a heading")),
            "code content keeps its `#`, got {lines:?}",
        );
    }

    /// A heading keeps its rendered style and underline while editing; the `#`
    /// markers stay visible (and editable). Ref: issue #486.
    #[test]
    fn test_heading_keeps_underline_when_editing() {
        let mut state = NoteEditorState::new(
            "## Title\n\npara\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 10));
        state.set_view(View::Edit(EditMode::Source)); // cursor on the heading

        let lines = line_texts(&state);
        assert!(
            lines.iter().any(|line| line.contains("## Title")),
            "heading markers stay visible, got {lines:?}",
        );
        assert!(
            lines
                .iter()
                .any(|line| !line.is_empty() && line.chars().all(|c| c == '─')),
            "heading keeps its underline, got {lines:?}",
        );
    }

    /// When the active block's range swallows the blank lines before the next
    /// block (a list does this), those blanks must still render as editable
    /// lines instead of vanishing. Ref: issue #486.
    #[test]
    fn test_multiple_blank_lines_after_active_block_render() {
        // The list's source range includes the three trailing blank lines.
        let mut state = NoteEditorState::new(
            "- item one\n\n\n\npara2\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 14));
        state.set_view(View::Edit(EditMode::Source));

        let lines = line_texts(&state);
        let item = lines
            .iter()
            .position(|line| line.contains("item one"))
            .unwrap();
        let para = lines
            .iter()
            .position(|line| line.contains("para2"))
            .unwrap();
        assert_eq!(
            para - item,
            4,
            "expected three blank lines between the list and the paragraph, got {lines:?}",
        );
    }

    /// Merging a block into the previous one (delete at the buffer start) must
    /// keep the merged text visible — the active block renders from a fresh
    /// parse of the buffer, not the stale (pre-merge) AST. Ref: issue #486.
    #[test]
    fn test_merge_into_previous_block_keeps_text() {
        let mut state = NoteEditorState::new(
            "- item one\n\nsecond paragraph\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 12));
        state.set_view(View::Edit(EditMode::Source));

        // Down to the blank, then onto "second paragraph", then merge it up.
        state.cursor_down(1);
        state.cursor_down(1);
        assert_eq!(state.cursor.source_offset(), 12);
        state.delete_char();

        let lines = line_texts(&state);
        assert!(
            lines.iter().any(|line| line.contains("second paragraph")),
            "merged text must stay visible, got {lines:?}",
        );
        state.commit_text_buffer();
        assert_eq!(state.content, "- item one\nsecond paragraph\n");
    }

    #[test]
    fn test_cursor_reaches_empty_last_line() {
        let mut state = NoteEditorState::new(
            "first\nsecond\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 12));
        state.set_view(View::Edit(EditMode::Source));

        state.cursor_down(usize::MAX);

        assert_eq!(
            state.cursor.source_offset(),
            state.content.len(),
            "the cursor should rest at the start of the empty final line",
        );
        assert_eq!(
            state.cursor.virtual_row(),
            state.virtual_document.lines().len() - 1,
            "the empty final line should be its own, last navigable row",
        );
    }

    /// An empty list item (`- ` with no text) must still render its marker row
    /// instead of vanishing — otherwise splitting an item or adding a line looks
    /// like nothing happened. Ref: issue #486.
    #[test]
    fn test_empty_list_item_renders_marker() {
        let mut state = NoteEditorState::new(
            "- one\n- \n- three\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 12));
        state.set_view(View::Edit(EditMode::Source));

        // Cursor on "- one"; the empty middle item still occupies a row.
        let lines = line_texts(&state);
        assert!(
            lines.iter().any(|line| line == "● "),
            "empty item must render its marker, got {lines:?}",
        );
        assert!(lines.iter().any(|line| line.contains("three")), "{lines:?}");
    }

    /// On a tab-indented line the cursor column must line up with the displayed
    /// (tab-expanded) text: a tab is one byte but two columns. Ref: issue #486.
    #[test]
    fn test_cursor_column_aligns_on_tab_indented_line() {
        let mut state = NoteEditorState::new(
            "- a\n\t- b\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 12));
        state.set_view(View::Edit(EditMode::Source));
        state.cursor_down(1); // onto "\t- b" -> raw "  - b", cursor on 'b'

        // 'b' is byte offset 7; the tab (1 byte) renders as 2 columns, so 'b'
        // sits at display column 4, not 3.
        assert_eq!(state.cursor.source_offset(), 7);
        assert_eq!(state.cursor.virtual_column(), 4);

        // Stepping left onto the marker stays aligned with the display.
        state.cursor_left(2);
        assert_eq!(state.cursor.source_offset(), 5); // the '-'
        assert_eq!(state.cursor.virtual_column(), 2); // after the 2-col tab
    }

    /// A tab-indented nested list keeps its indentation when the list is the
    /// active (editing) block — raw tabs are expanded to spaces so the terminal
    /// doesn't collapse them. Ref: issue #486.
    #[test]
    fn test_tab_indented_nested_list_keeps_indentation_when_editing() {
        let mut state = NoteEditorState::new(
            "1. one\n2. two\n\t- nested\n\t\t- deep\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 12));
        state.set_view(View::Edit(EditMode::Source));
        // Onto the list (cursor on "1. one"); the nested items render decorated.
        let lines = line_texts(&state);
        assert!(lines.iter().any(|line| line == "  ○ nested"), "{lines:?}");
        assert!(lines.iter().any(|line| line == "    ◆ deep"), "{lines:?}");
    }

    /// A nested list renders cleanly while editing: the cursor's line is raw,
    /// deeper items keep their indentation and rendered bullet, and no spurious
    /// indent-only lines appear. Ref: issue #486.
    #[test]
    fn test_nested_list_renders_cleanly_when_editing() {
        let mut state = NoteEditorState::new(
            "- item one\n  - nested one\n  - nested two\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 12));
        state.set_view(View::Edit(EditMode::Source));

        let lines = line_texts(&state);
        // Cursor on item one: raw marker.
        assert_eq!(lines.first().map(String::as_str), Some("- item one"));
        // Nested items: indentation preserved, rendered bullet.
        assert!(
            lines.iter().any(|line| line == "  ○ nested one"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line == "  ○ nested two"),
            "{lines:?}"
        );
        // No stray indent-only line (the bug this redesign fixes).
        assert!(
            !lines
                .iter()
                .any(|line| !line.is_empty() && line.trim().is_empty()),
            "spurious whitespace line: {lines:?}",
        );
    }

    /// Reaching a list item via `jump_to_offset` (a vim motion) must not corrupt
    /// the markers of the other items — the gap-bridging in `jump_to_offset` only
    /// applies to whitespace, never a list bullet.
    #[test]
    fn test_jump_to_offset_to_list_keeps_markers() {
        let mut state = NoteEditorState::new(
            "# Title\n\n- alpha bravo\n- charlie delta\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.set_vim_mode(true);
        state.resize_viewport(Size::new(40, 12));
        state.set_view(View::Edit(EditMode::Source));

        let charlie = state.content.find("charlie").unwrap();
        state.jump_to_offset(charlie);

        let lines = line_texts(&state);
        assert!(
            lines.iter().any(|line| line == "- charlie delta"),
            "cursor line is raw: {lines:?}",
        );
        assert!(
            lines.iter().any(|line| line == "● alpha bravo"),
            "other item keeps its rendered bullet: {lines:?}",
        );
    }

    /// Deleting the blank line before a list item must pull the whole item up
    /// intact — its marker and text stay on one row. Ref: issue #486.
    #[test]
    fn test_delete_blank_before_item_keeps_item_intact() {
        let mut state = NoteEditorState::new(
            "- first\n\n- second item text\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(50, 12));
        state.set_view(View::Edit(EditMode::Source));

        // Onto the blank line between the items, then delete it.
        state.cursor_down(1);
        state.delete_char();

        let lines = line_texts(&state);
        assert!(
            lines.iter().any(|line| line.contains("second item text")),
            "item must stay intact on one row, got {lines:?}",
        );
        state.commit_text_buffer();
        assert_eq!(state.content, "- first\n- second item text\n");
    }

    /// A loose list (blank line between items) must render a single blank line
    /// between items even when the cursor is on an item rendered raw — the raw
    /// item's trailing blank and the list's empty-line preservation must not
    /// stack. The blank must stay editable (the cursor can land on it). Ref:
    /// issue #486.
    #[test]
    fn test_loose_list_blank_not_doubled_when_item_raw() {
        let mut state = NoteEditorState::new(
            "- a\n\n- b\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 12));
        state.set_view(View::Edit(EditMode::Source));

        // Cursor lands on item "a", which renders raw.
        let lines = line_texts(&state);
        let a = lines.iter().position(|line| line.contains("- a")).unwrap();
        let b = lines.iter().position(|line| line.contains("b")).unwrap();
        assert_eq!(
            b - a,
            2,
            "expected exactly one blank line between items, got {lines:?}",
        );

        // The blank between the items is reachable, so it can be edited away.
        state.cursor_down(1);
        assert_eq!(
            state.cursor.source_offset(),
            4,
            "cursor should land on the blank line between the items",
        );
        state.delete_char();
        state.commit_text_buffer();
        assert_eq!(state.content, "- a\n- b\n");
    }

    #[test]
    fn test_blank_line_between_paragraphs_is_reachable() {
        let mut state = NoteEditorState::new(
            "para one\n\npara two\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 12));
        state.set_view(View::Edit(EditMode::Source));

        state.cursor_down(1);
        assert_eq!(state.cursor.source_offset(), 9);
        assert_eq!(state.current_block_idx(), 0);

        state.cursor_down(1);
        assert_eq!(state.cursor.source_offset(), 10);
        assert_eq!(state.current_block_idx(), 1);

        state.cursor_up(1);
        assert_eq!(state.cursor.source_offset(), 9);
        assert_eq!(state.current_block_idx(), 0);

        state.delete_char();
        state.commit_text_buffer();
        assert_eq!(state.content, "para one\npara two\n");
    }

    /// Pressing Enter at the very start of a list item must insert a blank line
    /// and push the item down, not drop the item's text. Ref: issue #486.
    #[test]
    fn test_newline_at_start_of_list_item_preserves_text() {
        let mut state = NoteEditorState::new(
            "- hello world\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(40, 10));
        state.set_view(View::Edit(EditMode::Source));

        state.insert_char('\n');

        let lines = line_texts(&state);
        assert!(
            lines.iter().any(|line| line.contains("- hello world")),
            "item text must survive the newline, got {lines:?}",
        );
        // Cursor lands on the item, now on the second line, at its start.
        assert_eq!(state.cursor.source_offset(), 1);
        assert_eq!(state.cursor.virtual_row(), 1);
        assert_eq!(state.cursor.virtual_column(), 0);
    }

    #[test]
    fn test_viewport_scrolls_with_cursor_in_edit_mode() {
        let content = "# Title\n\nLine 1\n\nLine 2\n\nLine 3\n\nLine 4\n\nLine 5\n";

        let mut state =
            NoteEditorState::new(content, "test", Path::new("test.md"), &Symbols::unicode());
        state.resize_viewport(Size::new(40, 4));

        state.cursor_down(2);
        state.set_view(View::Edit(EditMode::Source));

        state.insert_char('\n');
        state.insert_char('\n');
        state.insert_char('\n');
        state.insert_char('\n');
        assert_cursor_visible(&state, "after insert_char");

        state.cursor_right(20);
        assert_cursor_visible(&state, "after cursor_right");

        state.cursor_left(20);
        assert_cursor_visible(&state, "after cursor_left");

        state.cursor_down(5);
        assert_cursor_visible(&state, "after cursor_down");

        state.cursor_up(5);
        assert_cursor_visible(&state, "after cursor_up");
    }

    #[test]
    fn test_jump_to_heading_scrolls_it_to_top() {
        // A heading below the viewport, jumped to from the outline, should land
        // on the first visible line so its content stays visible. Ref: issue #615.
        let filler = "\nparagraph\n".repeat(10);
        let content = format!("# Intro\n{filler}# Target\n{filler}");

        let mut state =
            NoteEditorState::new(&content, "test", Path::new("test.md"), &Symbols::unicode());
        state.resize_viewport(Size::new(40, 6));

        let target_offset = content.find("# Target").unwrap();
        let target_block = state
            .virtual_document
            .block_ranges()
            .iter()
            .position(|block| block.contains(&target_offset))
            .unwrap();

        state.cursor_jump(target_block);

        assert_eq!(
            state.cursor_screen_row(),
            state.viewport().top() as i32,
            "heading should sit at the top of the viewport",
        );
    }

    /// A highlighted code line is several content spans; the cursor must still
    /// walk it by source offset and its tokens must carry the theme colours.
    #[test]
    fn test_cursor_walks_highlighted_code_line_when_editing() {
        crate::note_editor::highlight::preload();
        let content = "```rust\nlet x = \"hi\";\n```\n";
        let mut state =
            NoteEditorState::new(content, "test", Path::new("test.md"), &Symbols::unicode());
        state.resize_viewport(Size::new(40, 10));
        state.set_view(View::Edit(EditMode::Source));

        let line_start = "```rust\n".len();
        state.cursor_down(1);
        assert_eq!(state.cursor.source_offset(), line_start);
        state.cursor_right(8);
        assert_eq!(
            state.cursor.source_offset(),
            line_start + 8,
            "the opening quote"
        );
        state.cursor_right(4);
        assert_eq!(
            state.cursor.source_offset(),
            line_start + 12,
            "the semicolon"
        );

        let theme = state.theme();
        let spans: Vec<_> = state
            .virtual_document
            .lines()
            .iter()
            .flat_map(|line| line.clone().spans())
            .collect();
        let color_of = |content: &str| {
            spans
                .iter()
                .find(|span| span.content == content)
                .unwrap_or_else(|| panic!("no span {content:?} in {spans:?}"))
                .style
                .fg
        };
        assert_eq!(color_of("let"), Some(theme.syntax.keyword));
        assert_eq!(color_of("\"hi\""), Some(theme.syntax.string));
        assert_eq!(color_of(" x = "), None);
    }

    #[test]
    fn test_viewport_scrolls_horizontally_on_long_code_line() {
        // Code-block lines are not wrapped, so a long one overflows the viewport
        // and the cursor must pan it horizontally to stay visible.
        let long = "x".repeat(100);
        let content = format!("```\n{long}\n```\n");

        let mut state =
            NoteEditorState::new(&content, "test", Path::new("test.md"), &Symbols::unicode());
        state.resize_viewport(Size::new(20, 10));
        state.set_view(View::Edit(EditMode::Source));

        // Land on the code line and walk to its end.
        state.cursor_down(1);
        assert_eq!(state.viewport().left(), 0, "no scroll at line start");

        state.cursor_right(80);
        let panned = state.viewport().left();
        assert!(panned > 0, "viewport should pan right to follow the cursor");
        assert_cursor_visible(&state, "after cursor_right on long line");

        state.cursor_left(80);
        assert!(
            state.viewport().left() < panned,
            "viewport should pan back toward the start",
        );
        assert_cursor_visible(&state, "after cursor_left on long line");
    }

    fn widest_line_in_range(state: &NoteEditorState, range: std::ops::Range<usize>) -> usize {
        state
            .virtual_document
            .lines()
            .iter()
            .filter(|line| {
                line.source_range()
                    .is_some_and(|r| range.contains(&r.start))
            })
            .map(|line| line.virtual_spans().iter().map(|span| span.width()).sum())
            .max()
            .expect("a line in the given source range")
    }

    #[test]
    fn test_code_background_extends_past_horizontal_scroll() {
        // The active code block has a short line and a long one. Panning right to
        // follow the long line must keep the short line's background reaching the
        // viewport's right edge (left + width), not stop at its own content.
        let content = format!("```\nshort\n{}\n```\n", "x".repeat(100));

        let mut state =
            NoteEditorState::new(&content, "", Path::new("test.md"), &Symbols::unicode());
        let width = 20;
        state.resize_viewport(Size::new(width, 10));
        state.set_view(View::Edit(EditMode::Source));

        // Step onto the long line and pan into it.
        state.cursor_down(2);
        state.cursor_right(80);
        state.update_layout(); // editor.rs re-lays out against the scroll each frame.

        let left = state.viewport().left() as usize;
        assert!(left > 0, "expected a horizontal scroll");

        let short_line_width = widest_line_in_range(&state, 4..10);
        assert!(
            short_line_width >= left + width as usize,
            "code background ({short_line_width}) must cover the viewport \
             ({left} + {width})",
        );
    }

    #[test]
    fn test_non_active_block_fills_extend_past_horizontal_scroll() {
        // Editing a long line in one block pans the whole viewport. The fills of
        // the *other* visible blocks must extend too, even though those blocks
        // are not the one being edited. Here a second, non-active code block.
        let long = "x".repeat(100);
        let content = format!("```\n{long}\n```\n\n```\nbbb\n```\n");
        // The second code block opens at the fence after the blank line.
        let second_block_start = content.find("\n\n").unwrap() + 2;

        let mut state =
            NoteEditorState::new(&content, "", Path::new("test.md"), &Symbols::unicode());
        let width = 20;
        state.resize_viewport(Size::new(width, 10));
        state.set_view(View::Edit(EditMode::Source));

        // Pan into the long line of the first (active) code block.
        state.cursor_down(1);
        state.cursor_right(80);
        state.update_layout();

        let left = state.viewport().left() as usize;
        assert!(left > 0, "expected a horizontal scroll");

        let non_active_width = widest_line_in_range(&state, second_block_start..content.len());
        assert!(
            non_active_width >= left + width as usize,
            "non-active code background ({non_active_width}) must cover the \
             viewport ({left} + {width})",
        );
    }

    fn edit_state(content: &str) -> NoteEditorState<'static> {
        let mut state =
            NoteEditorState::new(content, "test", Path::new("test.md"), &Symbols::unicode());
        state.resize_viewport(Size::new(40, 10));
        state.set_view(View::Edit(EditMode::Source));
        state
    }

    #[test]
    fn test_wrap_disabled_keeps_line_on_one_row_and_pans() {
        let content = "hello world foobar baz qux quux corge grault\n";
        let mut state =
            NoteEditorState::new(content, "test", Path::new("test.md"), &Symbols::unicode());
        state.set_wrap(false);
        state.resize_viewport(Size::new(12, 20));
        state.set_view(View::Edit(EditMode::Source));

        assert_eq!(state.viewport().left(), 0, "no scroll at line start");

        state.cursor_right(100);
        assert_eq!(
            state.cursor.virtual_row(),
            0,
            "with wrap off the line stays on a single row",
        );
        assert!(
            state.viewport().left() > 0,
            "with wrap off a long line pans horizontally to follow the cursor",
        );
        assert_cursor_visible(&state, "at the end of the unwrapped line");
    }

    #[test]
    fn test_typing_wrapping_paragraph_never_pans_horizontally() {
        let mut state =
            NoteEditorState::new("hello\n", "test", Path::new("test.md"), &Symbols::unicode());
        state.resize_viewport(Size::new(12, 20));
        state.set_view(View::Edit(EditMode::Source));
        state.cursor_right(100);

        for c in " world foobar".chars() {
            state.insert_char(c);
            assert_eq!(
                state.viewport().left(),
                0,
                "wrapped text must not pan; left stayed non-zero after typing {c:?}",
            );
        }

        assert!(
            state.cursor.virtual_row() > 0,
            "the word should have wrapped"
        );
        assert_cursor_visible(&state, "after the word wrapped");
    }

    #[test]
    fn test_charwise_selection_is_inclusive() {
        let mut state = edit_state("hello world\n");

        state.toggle_selection(SelectionMode::Char);
        state.cursor_right(4);

        assert_eq!(state.selected_text().as_deref(), Some("hello"));
    }

    #[test]
    fn test_charwise_selection_extends_backwards() {
        let mut state = edit_state("hello world\n");

        state.cursor_right(4);
        state.toggle_selection(SelectionMode::Char);
        state.cursor_left(4);

        assert_eq!(state.selected_text().as_deref(), Some("hello"));
    }

    #[test]
    fn test_linewise_selection_covers_whole_line() {
        let mut state = edit_state("line one\nline two\n");

        state.cursor_right(3);
        state.toggle_selection(SelectionMode::Line);

        assert_eq!(state.selected_text().as_deref(), Some("line one\n"));
    }

    #[test]
    fn test_toggle_same_mode_clears_selection() {
        let mut state = edit_state("hello\n");

        state.toggle_selection(SelectionMode::Char);
        assert!(state.is_selecting());

        state.toggle_selection(SelectionMode::Char);
        assert!(!state.is_selecting());
        assert_eq!(state.selection_range(), None);
    }

    #[test]
    fn test_moving_after_typing_across_renumbered_blocks() {
        let mut state = edit_state("# H\ntext\n> quote\n");

        state.insert_char('k');
        state.cursor_down(1);
        state.insert_char('k');
        state.cursor_down(1);
        state.cursor_down(1);
        state.cursor_right(1);

        state.commit_text_buffer();
        assert_eq!(state.content, "k# H\nktext\n> quote\n");
    }

    #[test]
    fn test_deleting_after_typing_across_renumbered_blocks() {
        let mut state = edit_state("# H\ntext\n> quote\n");

        state.cursor_down(1);
        state.delete_char();
        state.cursor_down(1);
        state.cursor_right(1);
        state.delete_char();
        state.insert_char('k');
        state.delete_char();
        state.cursor_up(1);
        state.cursor_down(1);
        state.cursor_down(1);
        state.delete_char();

        state.commit_text_buffer();
        assert_eq!(state.content, "# Htext\n quote");
    }

    #[test]
    fn test_moving_down_onto_a_short_code_line_stays_on_it() {
        let mut state = edit_state("```\nlong line here\n```\n| a |\n|---|\n");

        state.jump_to_offset(14);
        state.cursor_down(1);
        assert_eq!(state.cursor.source_offset(), 22);

        state.cursor_left(1);
        assert_eq!(state.cursor.source_offset(), 21);
    }

    fn read_view_line_starts(content: &str) -> Vec<usize> {
        let mut state =
            NoteEditorState::new(content, "test", Path::new("test.md"), &Symbols::unicode());
        state.resize_viewport(Size::new(40, 12));
        (1..content.lines().count())
            .map(|_| {
                state.cursor_down(1);
                state.cursor.source_offset()
            })
            .collect()
    }

    /// Block art that starts with four spaces parses as an indented code block,
    /// which has no fence line to skip and loses its indentation in the parsed
    /// text. Its rows must still map to their own source lines, or the cursor
    /// cannot move past the block.
    #[test]
    fn test_cursor_moves_through_block_art_in_an_indented_code_block() {
        let content = "# Art\n    ▄▄██▀█▀\n     ▀█▄  █\n  ██▄▀▄\n▀███▀\n";

        assert_eq!(
            read_view_line_starts(content),
            ["▄▄██", " ▀█▄", "██▄▀▄", "▀███▀"].map(|text| content.find(text).unwrap()),
        );
    }

    #[test]
    fn test_cursor_moves_through_indented_paragraph_lines() {
        let content = "# Art\n▄▄██▀█▀\n   ▀█▄  █\n  ██▄▀▄\n";

        assert_eq!(
            read_view_line_starts(content),
            ["▄▄██", "▀█▄", "██▄▀▄"].map(|text| content.find(text).unwrap()),
        );
    }
}

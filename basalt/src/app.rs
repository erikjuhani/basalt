use basalt_core::obsidian::{
    create_note, create_untitled_dir, create_untitled_note, FindNote, LinkRename, Note, Vault,
    VaultEntry,
};
use ratatui::{
    buffer::Buffer,
    crossterm::{
        cursor::{MoveTo, SetCursorStyle, Show},
        event::{self, Event, KeyCode, KeyEvent, KeyEventKind},
        execute, terminal,
    },
    layout::{Constraint, Flex, Layout, Position, Rect, Size},
    style::Style,
    text::Line,
    widgets::{Block, Paragraph, StatefulWidget, Widget},
    DefaultTerminal,
};
use ratatui_image::{
    picker::Picker,
    sliced::{SignedPosition, SlicedImage},
};
use tracing::{debug, error, info, warn};

use std::{
    cell::RefCell,
    collections::HashSet,
    fmt::Debug,
    fs,
    io::Result,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    command,
    completion::{self, CompletionState, Dropdown},
    config::{
        self, symbol::Symbols, Config, Keystroke, LineNumbers, NoteEditorMode, TabsSync, Theme,
    },
    debug_log::{self, DebugLogModal, DebugLogModalState, LogLevel},
    explorer::{self, Explorer, ExplorerState, Item, Visibility},
    header::Header,
    help_modal::{self, HelpModal, HelpModalState},
    image::{ImageKey, ImageStore},
    input::{self, Input, InputModalState},
    link_worker::LinkWorker,
    note_editor::{
        self, ast,
        editor::NoteEditor,
        state::{EditMode, ImageOverlay, ImageOverlays, Mode, NoteEditorState, View},
    },
    outline::{self, Outline, OutlineState},
    search::{self, SearchModal, SearchState},
    splash_modal::{self, SplashModal, SplashModalState},
    statusbar::{StatusBar, StatusBarState},
    stylized_text::{self, FontStyle},
    tabs::{Tab, TabEditor, Tabs},
    text_counts::{CharCount, WordCount},
    theme_selector_modal::{self, ThemeSelectorModal, ThemeSelectorModalState},
    toast::{self, Toast, TOAST_WIDTH},
    unsaved_modal::{self, PendingAction, UnsavedModal, UnsavedModalState},
    vault_selector_modal::{self, VaultSelectorModal, VaultSelectorModalState},
    vault_watcher::{Changes, VaultWatcher},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP_TEXT: &str = include_str!("./help.txt");

#[derive(Debug, Default, Clone, PartialEq)]
pub enum ScrollAmount {
    #[default]
    One,
    HalfPage,
}

pub fn calc_scroll_amount(scroll_amount: &ScrollAmount, height: usize) -> usize {
    match scroll_amount {
        ScrollAmount::One => 1,
        ScrollAmount::HalfPage => height / 2,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Workspace {
    #[default]
    Vault,
    File,
}

#[derive(Default, Clone)]
pub struct AppState<'a> {
    vault: Vault,
    workspace: Workspace,
    screen_size: Size,
    is_running: bool,
    pending_keys: Vec<Keystroke>,

    active_pane: ActivePane,
    theme: Theme,
    explorer: ExplorerState,
    tabs: Tabs<'a>,
    workspace_dirty: bool,
    autosave_deadline: Option<Instant>,
    pending_tab_hydration: bool,
    opener_failures: command::OpenerFailures,
    link_worker: Option<LinkWorker>,
    outline: OutlineState,
    toasts: Vec<Toast>,

    input_modal: InputModalState,
    splash_modal: SplashModalState<'a>,
    help_modal: HelpModalState,
    search: SearchState,
    completion: CompletionState,
    vault_selector_modal: VaultSelectorModalState<'a>,
    debug_log_modal: DebugLogModalState,
    theme_selector_modal: ThemeSelectorModalState,
    unsaved_modal: UnsavedModalState,
}

impl<'a> AppState<'a> {
    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    pub fn active_component(&self) -> ActivePane {
        // Ordered top-most first, matching the modal render (z) order so the
        // visually top modal is the one that receives input.
        if self.debug_log_modal.visible {
            return ActivePane::DebugLogModal;
        }

        if self.help_modal.visible {
            return ActivePane::HelpModal;
        }

        if self.theme_selector_modal.visible {
            return ActivePane::ThemeSelectorModal;
        }

        if self.search.visible {
            return ActivePane::SearchModal;
        }

        if self.vault_selector_modal.visible {
            return ActivePane::VaultSelectorModal;
        }

        if self.splash_modal.visible {
            return ActivePane::Splash;
        }

        self.active_pane
    }

    pub fn set_running(&self, is_running: bool) -> Self {
        Self {
            is_running,
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message<'a> {
    Quit,
    Exec(String),
    Spawn(String),
    FollowLink(note_editor::LinkTarget),
    CopyToClipboard(String),
    Resize(Size),
    SetActivePane(ActivePane),
    RefreshVault {
        rename: Option<(PathBuf, PathBuf)>,
        select: Option<PathBuf>,
    },
    RescanVault(Vec<VaultEntry>),
    CreateUntitledNote,
    CreateUntitledFolder,
    DeleteNote(Note),
    OpenVault(&'a Vault),
    SelectNote(SelectedNote),
    JumpToLine {
        line: usize,
        column: usize,
    },
    UpdateSelectedNoteContent((String, Option<Vec<ast::Node>>)),
    TabNext,
    TabPrevious,
    CloseTab,

    Batch(Vec<Message<'a>>),
    Toast(toast::Message),
    Input(input::Message),
    Search(search::Message),
    Completion(completion::Message),
    Splash(splash_modal::Message),
    Explorer(explorer::Message),
    NoteEditor(note_editor::Message),
    Outline(outline::Message),
    HelpModal(help_modal::Message),
    VaultSelectorModal(vault_selector_modal::Message),
    DebugLog(debug_log::Message),
    ThemeSelectorModal(theme_selector_modal::Message),
    UnsavedModal(unsaved_modal::Message),
    PreviewTheme(Theme),
    SaveTheme(String),
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum ActivePane {
    #[default]
    Splash,
    Explorer,
    NoteEditor,
    Outline,
    Input,
    HelpModal,
    SearchModal,
    VaultSelectorModal,
    DebugLogModal,
    ThemeSelectorModal,
}

impl From<ActivePane> for &str {
    fn from(value: ActivePane) -> Self {
        match value {
            ActivePane::Splash => "Splash",
            ActivePane::Explorer => "Explorer",
            ActivePane::NoteEditor => "Note Editor",
            ActivePane::Outline => "Outline",
            ActivePane::Input => "Input",
            ActivePane::HelpModal => "Help",
            ActivePane::SearchModal => "Search",
            ActivePane::VaultSelectorModal => "Vault Selector",
            ActivePane::DebugLogModal => "Debug Log",
            ActivePane::ThemeSelectorModal => "Theme Selector",
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct SelectedNote {
    name: String,
    path: PathBuf,
    content: String,
}

impl SelectedNote {
    pub fn new(name: &str, path: &Path, content: &str) -> Self {
        Self {
            name: name.to_string(),
            path: path.to_path_buf(),
            content: content.to_string(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn set_name(&mut self, name: &str) {
        self.name = name.to_string();
    }

    pub fn set_path(&mut self, path: &Path) {
        self.path = path.to_path_buf();
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn set_content(&mut self, content: &str) {
        content.clone_into(&mut self.content);
    }
}

impl From<Note> for SelectedNote {
    fn from(value: Note) -> Self {
        Self {
            name: value.name().to_string(),
            path: value.path().to_path_buf(),
            content: fs::read_to_string(value.path()).unwrap_or_default(),
        }
    }
}

impl From<&Note> for SelectedNote {
    fn from(value: &Note) -> Self {
        Self {
            name: value.name().to_string(),
            path: value.path().to_path_buf(),
            content: fs::read_to_string(value.path()).unwrap_or_default(),
        }
    }
}

fn help_text(version: &str) -> String {
    HELP_TEXT.replace("%version-notice", version)
}

/// Applies a colour theme to the app and every sub-state that caches it.
/// The note editor re-lays out so its baked-in span colours update.
fn apply_theme(state: &mut AppState, theme: Theme) {
    state.theme = theme;
    state.explorer.set_theme(&theme);
    state.outline.set_theme(&theme);
    state.tabs.set_theme(&theme);
}

/// Transmits at most one new image per frame. Returns whether one was held back.
fn render_note_images(
    area: Rect,
    buf: &mut Buffer,
    editor: &NoteEditorState,
    store: &mut ImageStore,
) -> bool {
    let ImageOverlays { clip, overlays } = editor.image_overlays(area);
    let mut transmitted = false;
    let mut deferred = false;
    for ImageOverlay {
        key,
        size,
        position,
    } in overlays
    {
        let shown = store.is_shown(&key, size);
        if !shown && transmitted {
            deferred = true;
            render_image_placeholder(clipped_rect(clip, size, position), buf, &key);
            continue;
        }
        match store.protocol_at(&key, size) {
            Some(protocol) => {
                SlicedImage::new(protocol, position).render(clip, buf);
                transmitted |= !shown;
            }
            None => render_image_placeholder(clipped_rect(clip, size, position), buf, &key),
        }
    }
    deferred
}

fn clipped_rect(clip: Rect, size: Size, position: SignedPosition) -> Rect {
    let top = position.y.max(0);
    let bottom = (position.y + size.height as i16).min(clip.height as i16);
    let height = (bottom - top).max(0) as u16;
    Rect {
        x: clip.x + position.x.max(0) as u16,
        y: clip.y + top as u16,
        width: size.width.min(clip.width),
        height,
    }
}

fn render_image_placeholder(area: Rect, buf: &mut Buffer, key: &ImageKey) {
    let label = match key {
        ImageKey::Path(path) => path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("image")
            .to_string(),
        ImageKey::Url(url) => url.clone(),
    };

    Paragraph::new(Line::from(format!("image: {label}")))
        .block(Block::bordered())
        .render(area, buf);
}

fn blit(dst: &mut Buffer, src: &Buffer) {
    dst.area
        .intersection(src.area)
        .positions()
        .for_each(|position| {
            if let (Some(cell), Some(slot)) = (src.cell(position), dst.cell_mut(position)) {
                *slot = cell.clone();
            }
        });
}

fn active_config_section<'a>(
    config: &'a Config,
    active: ActivePane,
) -> &'a config::ConfigSection<'a> {
    match active {
        ActivePane::Splash => &config.splash,
        ActivePane::Explorer => &config.explorer,
        ActivePane::Outline => &config.outline,
        ActivePane::HelpModal => &config.help_modal,
        ActivePane::VaultSelectorModal => &config.vault_selector_modal,
        ActivePane::ThemeSelectorModal => &config.theme_selector_modal,
        ActivePane::Input => &config.input_modal,
        ActivePane::NoteEditor => &config.note_editor,
        ActivePane::SearchModal => &config.search,
        ActivePane::DebugLogModal => &config.debug_log_modal,
    }
}

fn focused_cursor(state: &AppState) -> Option<Position> {
    match state.active_component() {
        ActivePane::NoteEditor => state
            .tabs
            .active_editor()
            .and_then(|editor| editor.terminal_cursor),
        ActivePane::Input => state.input_modal.terminal_cursor,
        _ => None,
    }
}

fn cursor_style(state: &AppState) -> SetCursorStyle {
    let inserting = match state.active_component() {
        ActivePane::NoteEditor => matches!(
            state.tabs.active_editor().map(NoteEditorState::mode),
            Some(Mode::Insert | Mode::Edit)
        ),
        ActivePane::Input => state.input_modal.is_editing(),
        _ => false,
    };
    if inserting {
        SetCursorStyle::SteadyBar
    } else {
        SetCursorStyle::SteadyBlock
    }
}

#[derive(Clone, Copy)]
struct EditorSettings {
    vim_mode: bool,
    line_numbers: LineNumbers,
    wrap: bool,
    default_note_editor_mode: NoteEditorMode,
}

impl From<&Config<'_>> for EditorSettings {
    fn from(config: &Config<'_>) -> Self {
        Self {
            vim_mode: config.vim_mode,
            line_numbers: config.line_numbers,
            wrap: config.wrap,
            default_note_editor_mode: config.default_note_editor_mode,
        }
    }
}

fn build_note_editor<'a>(
    content: &str,
    name: &str,
    path: &Path,
    symbols: &Symbols,
    settings: EditorSettings,
) -> NoteEditorState<'a> {
    let mut editor = NoteEditorState::new(content, name, path, symbols);
    editor.set_vim_mode(settings.vim_mode);
    editor.set_line_numbers(settings.line_numbers);
    editor.set_wrap(settings.wrap);
    editor.set_view(match settings.default_note_editor_mode {
        NoteEditorMode::Edit => View::Edit(EditMode::Source),
        NoteEditorMode::Read => View::Read,
    });
    editor
}

fn open_note(state: &mut AppState, config: &Config, selected_note: SelectedNote) {
    if state.tabs.open_or_focus(selected_note.path()) {
        hydrate_active_tab(state, config);
    } else {
        let editor = build_note_editor(
            &selected_note.content,
            &selected_note.name,
            selected_note.path(),
            &config.symbols,
            EditorSettings::from(config),
        );

        state.tabs.open(Tab {
            note: selected_note,
            editor: TabEditor::Loaded(Box::new(editor)),
        });
    }

    state.workspace_dirty = true;
}

fn record_autosaves(state: &mut AppState, results: impl IntoIterator<Item = Result<PathBuf>>) {
    for error in results.into_iter().filter_map(Result::err) {
        error!(?error, "failed to autosave note");
        state.toasts.push(Toast::error(
            "Failed to autosave note",
            Duration::from_secs(2),
        ));
    }
}

fn leaves_note(state: &AppState, message: &Message) -> bool {
    match message {
        Message::TabNext
        | Message::TabPrevious
        | Message::CloseTab
        | Message::Exec(_)
        | Message::Spawn(_) => true,
        Message::SelectNote(note) => state
            .tabs
            .active_note()
            .is_some_and(|active| active.path() != note.path()),
        Message::SetActivePane(pane) => {
            state.active_pane == ActivePane::NoteEditor && *pane != ActivePane::NoteEditor
        }
        _ => false,
    }
}

fn ensure_link_worker(state: &mut AppState) {
    let current = state.link_worker.as_ref().map(LinkWorker::vault);
    if current != Some(state.vault.path.as_path()) && state.vault.path.is_dir() {
        state.link_worker = Some(LinkWorker::spawn(&state.vault));
    }
}

fn autosave_on_leave(config: &Config, state: &mut AppState, message: &Message) {
    if !config.autosave {
        return;
    }
    let results = match message {
        Message::OpenVault(_) => state.tabs.autosave_all(),
        message if leaves_note(state, message) => {
            state.tabs.autosave_active().into_iter().collect()
        }
        _ => return,
    };
    record_autosaves(state, results);
}

fn schedule_idle_autosave(config: &Config, state: &mut AppState, now: Instant) {
    if config.autosave {
        state.autosave_deadline = Some(now + config.autosave_delay);
    }
}

fn autosave_when_idle(state: &mut AppState, now: Instant) {
    if state
        .autosave_deadline
        .is_some_and(|deadline| now >= deadline)
    {
        state.autosave_deadline = None;
        let results = state.tabs.autosave_all();
        record_autosaves(state, results);
    }
}

fn hydrate_active_tab(state: &mut AppState, config: &Config) {
    let theme = state.theme;
    let Some(tab) = state.tabs.active_tab_mut() else {
        return;
    };
    if !matches!(tab.editor, TabEditor::Pending) {
        return;
    }

    let content = fs::read_to_string(tab.note.path()).unwrap_or_default();
    tab.note.content.clone_from(&content);
    let mut editor = build_note_editor(
        &content,
        tab.note.name(),
        tab.note.path(),
        &config.symbols,
        EditorSettings::from(config),
    );
    editor.set_theme(&theme);
    tab.editor = TabEditor::Loaded(Box::new(editor));
}

fn seed_tabs_from_workspace(state: &mut AppState, vault: &Vault, entries: &[VaultEntry]) {
    let Some(workspace) = vault.workspace() else {
        return;
    };

    let mut seen = HashSet::new();
    for path in workspace.open_files() {
        let path = vault.path.join(path);
        let Some(note) = entries.find_note(&path) else {
            continue;
        };
        if seen.insert(note.path().to_path_buf()) {
            state
                .tabs
                .open_pending(SelectedNote::new(note.name(), note.path(), ""));
        }
    }

    let active_path = workspace.active_file().map(|path| vault.path.join(path));
    if let Some(active_path) = active_path {
        state.tabs.open_or_focus(&active_path);
    }
    state.pending_tab_hydration = state.tabs.pending_notes().next().is_some();
}

fn save_workspace(state: &AppState) {
    if state.vault.path.as_os_str().is_empty() {
        return;
    }

    let relative = |path: &Path| {
        path.strip_prefix(&state.vault.path)
            .ok()
            .map(Path::to_path_buf)
    };

    let open_files: Vec<PathBuf> = state
        .tabs
        .notes()
        .filter_map(|note| relative(note.path()))
        .collect();
    let open_files: Vec<&Path> = open_files.iter().map(PathBuf::as_path).collect();
    let active_file = state
        .tabs
        .active_note()
        .and_then(|note| relative(note.path()));

    if let Err(error) = state
        .vault
        .save_workspace(&open_files, active_file.as_deref())
    {
        warn!(?error, "failed to save workspace");
    }
}

fn rebuild_outline(state: &mut AppState, config: &Config) {
    let is_open = state.outline.is_open();
    let was_active = state.outline.active;
    state.outline = match state.tabs.active_editor() {
        Some(editor) => {
            let mut outline = OutlineState::new(
                &editor.ast_nodes,
                editor.current_block_idx(),
                is_open,
                &config.symbols,
            );
            outline.set_top_block(editor.top_block_idx());
            outline
        }
        None => OutlineState::new(&[], 0, is_open, &config.symbols),
    };
    state.outline.set_active(was_active);
    // A fresh OutlineState carries the default theme; re-apply the active one so
    // rebuilding (e.g. on a tab switch) doesn't revert it to the default look.
    state.outline.set_theme(&state.theme);
}

fn focus_active_editor(state: &mut AppState) {
    let focused = state.active_pane == ActivePane::NoteEditor;
    if let Some(editor) = state.tabs.active_editor_mut() {
        editor.set_active(focused);
    }
}

fn request_quit(state: &mut AppState) {
    match state.tabs.modified_count() {
        0 => state.is_running = false,
        count => state.unsaved_modal.open(PendingAction::Quit, count),
    }
}

fn request_close_tab(state: &mut AppState, config: &Config) {
    if state.tabs.active_modified() {
        state.unsaved_modal.open(PendingAction::CloseTab, 1);
    } else {
        close_tab(state, config);
    }
}

fn close_tab(state: &mut AppState, config: &Config) {
    state.tabs.close_active();
    hydrate_active_tab(state, config);
    focus_active_editor(state);
    sync_explorer_to_active_tab(state);
    rebuild_outline(state, config);
    state.workspace_dirty = true;
}

/// Moves a note to the vault's `.trash` folder and closes its tab. Unsaved changes are written
/// first, so that the trashed file is complete.
fn delete_note(state: &mut AppState, config: &Config, note: Note) {
    let path = note.path().to_path_buf();

    if let Err(error) = state.tabs.save_if_modified(&path) {
        error!(?error, "failed to save note before deleting it");
        state
            .toasts
            .push(Toast::error("Failed to save note", Duration::from_secs(2)));
        return;
    }

    if let Err(error) = state.vault.trash(VaultEntry::File(note)) {
        error!(?error, "failed to delete note");
        state.toasts.push(Toast::error(
            "Failed to delete note",
            Duration::from_secs(2),
        ));
        return;
    }

    info!(path = %path.display(), "moved note to trash");
    state.tabs.close(&path);
    hydrate_active_tab(state, config);
    focus_active_editor(state);
    rebuild_outline(state, config);
    state.workspace_dirty = true;

    state.explorer.refresh_entries(state.vault.entries());
    let active = state
        .tabs
        .active_note()
        .map(|note| note.path().to_path_buf());
    state.explorer.set_picked(active);
    state.toasts.push(Toast::success(
        "Note moved to trash",
        Duration::from_secs(2),
    ));
}

fn resolve_unsaved<'a>(
    state: &mut AppState,
    config: &Config,
    message: unsaved_modal::Message,
) -> Option<Message<'a>> {
    let action = state.unsaved_modal.action()?;
    match message {
        unsaved_modal::Message::Cancel => {
            state.unsaved_modal.take();
            return None;
        }
        unsaved_modal::Message::Discard => {}
        unsaved_modal::Message::Save => {
            let saved = match action {
                PendingAction::Quit => state.tabs.save_modified(),
                PendingAction::CloseTab => state.tabs.save_active(),
            };
            if let Err(error) = saved {
                error!(?error, "failed to save before {action:?}");
                return Some(Message::Toast(toast::Message::Create(toast::Toast::error(
                    "Failed to save file",
                    Duration::from_secs(2),
                ))));
            }
        }
    }
    state.unsaved_modal.take();
    match action {
        PendingAction::Quit => state.is_running = false,
        PendingAction::CloseTab => close_tab(state, config),
    }
    None
}

fn sync_explorer_to_active_tab(state: &mut AppState) {
    if let Some(path) = state
        .tabs
        .active_note()
        .map(|note| note.path().to_path_buf())
    {
        state.explorer.reveal_path(&path);
    }
}

/// Raw normal-mode keys that no static binding can express; `None` falls
/// through to the config keybindings.
fn normal_mode_raw_key(
    editor: &note_editor::state::NoteEditorState,
    key: &KeyEvent,
) -> Option<note_editor::Message> {
    let KeyCode::Char(character) = key.code else {
        return None;
    };
    if editor.awaiting_replace() {
        return Some(note_editor::Message::ReplaceTarget(character));
    }
    if editor.awaiting_text_object() {
        return Some(note_editor::Message::TextObjectTarget(character));
    }
    if editor.awaiting_find_target() {
        return Some(note_editor::Message::FindTarget(character));
    }
    match character.to_digit(10) {
        // A lone `0` is the line-start motion; only a count in progress claims it.
        Some(digit) if digit != 0 || editor.has_pending_count() => {
            Some(note_editor::Message::CountDigit(digit as u8))
        }
        _ => None,
    }
}

pub struct Startup<'a> {
    pub terminal: DefaultTerminal,
    pub vaults: Vec<&'a Vault>,
    pub initial_vault: Option<Vault>,
    pub initial_file: Option<PathBuf>,
    pub debug: bool,
    pub log_level: LogLevel,
    pub theme_override: Option<String>,
    pub obsidian_config_error: Option<String>,
    pub picker: Picker,
}

#[derive(Clone, PartialEq)]
struct FlushFrame {
    buffer: Buffer,
    cursor: Option<Position>,
    cursor_style: SetCursorStyle,
}

/// Writes frames on its own thread so an image transmit never stalls the main loop.
struct Flusher {
    busy: Arc<AtomicBool>,
    worker: Option<(Sender<FlushFrame>, JoinHandle<()>)>,
}

impl Flusher {
    fn spawn(terminal: Arc<Mutex<DefaultTerminal>>) -> Self {
        let busy = Arc::new(AtomicBool::new(false));
        let (frames, frame_rx) = mpsc::channel::<FlushFrame>();
        let thread_busy = Arc::clone(&busy);
        let handle = thread::spawn(move || {
            let mut last_frame: Option<FlushFrame> = None;
            while let Ok(frame) = frame_rx.recv() {
                if last_frame.as_ref() == Some(&frame) {
                    thread_busy.store(false, Ordering::Release);
                    continue;
                }
                last_frame = Some(frame.clone());
                let FlushFrame {
                    buffer,
                    cursor,
                    cursor_style,
                } = frame;
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    let mut terminal = terminal.lock().unwrap_or_else(|poison| poison.into_inner());
                    // Image escapes move the cursor, and ratatui shows it before moving it back.
                    let _ = terminal.hide_cursor();
                    let _ = terminal.draw(|frame| {
                        let target = frame.buffer_mut();
                        if target.area == buffer.area {
                            *target = buffer;
                        } else {
                            blit(target, &buffer);
                        }
                    });
                    if let Some(position) = cursor {
                        let _ = execute!(
                            terminal.backend_mut(),
                            MoveTo(position.x, position.y),
                            cursor_style,
                            Show
                        );
                    }
                }));
                thread_busy.store(false, Ordering::Release);
            }
        });
        Self {
            busy,
            worker: Some((frames, handle)),
        }
    }

    fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    fn send(&self, frame: FlushFrame) {
        if let Some((frames, _)) = &self.worker {
            self.busy.store(true, Ordering::Release);
            if frames.send(frame).is_err() {
                self.busy.store(false, Ordering::Release);
            }
        }
    }
}

impl Drop for Flusher {
    fn drop(&mut self) {
        if let Some((frames, handle)) = self.worker.take() {
            drop(frames);
            let _ = handle.join();
        }
    }
}

struct HydratedTab {
    path: PathBuf,
    content: String,
    editor: NoteEditorState<'static>,
}

pub struct App<'a> {
    state: AppState<'a>,
    config: Config<'a>,
    terminal: Arc<Mutex<DefaultTerminal>>,
    flusher: Flusher,
    images: RefCell<ImageStore>,
    vault_watcher: RefCell<Option<VaultWatcher>>,
    background_hydration: RefCell<Option<Receiver<HydratedTab>>>,
    vault_scan: RefCell<Option<VaultScan>>,
}

/// A vault walk running off the main thread. Only one runs at a time; changes that
/// arrive meanwhile set `dirty`, which starts one more walk once this one lands.
struct VaultScan {
    path: PathBuf,
    rx: Receiver<Vec<VaultEntry>>,
    dirty: bool,
}

impl VaultScan {
    fn spawn(vault: &Vault) -> Self {
        let (tx, rx) = mpsc::channel();
        let scanned = vault.clone();
        thread::spawn(move || {
            let _ = tx.send(scanned.entries());
        });
        Self {
            path: vault.path.clone(),
            rx,
            dirty: false,
        }
    }
}

impl<'a> App<'a> {
    pub fn new(
        state: AppState<'a>,
        config: Config<'a>,
        terminal: DefaultTerminal,
        picker: Picker,
    ) -> Self {
        let terminal = Arc::new(Mutex::new(terminal));
        Self {
            state,
            // TODO: Surface toast if read config returns error
            config,
            flusher: Flusher::spawn(Arc::clone(&terminal)),
            terminal,
            images: RefCell::new(ImageStore::new(picker)),
            vault_watcher: RefCell::new(None),
            background_hydration: RefCell::new(None),
            vault_scan: RefCell::new(None),
        }
    }

    fn ensure_watcher_for(&self, vault: &Vault) {
        let path = vault.path.as_path();
        let mut current = self.vault_watcher.borrow_mut();
        let needs_swap = match current.as_ref() {
            Some(watcher) => watcher.path() != path,
            None => !path.as_os_str().is_empty(),
        };
        if !needs_swap {
            return;
        }
        *current = if path.is_dir() {
            VaultWatcher::new(path, vault.filter()).ok()
        } else {
            None
        };
    }

    fn watcher_changes(&self) -> Changes {
        self.vault_watcher
            .borrow_mut()
            .as_mut()
            .map(VaultWatcher::drain)
            .unwrap_or_default()
    }

    fn request_vault_scan(&self, vault: &Vault) {
        let mut scan = self.vault_scan.borrow_mut();
        match scan.as_mut() {
            Some(scan) if scan.path == vault.path => scan.dirty = true,
            _ => *scan = Some(VaultScan::spawn(vault)),
        }
    }

    /// Returns the entries of a finished walk, unless the vault was switched while it ran.
    fn poll_vault_scan(&self, vault: &Vault) -> Option<Vec<VaultEntry>> {
        let mut slot = self.vault_scan.borrow_mut();
        let entries = match slot.as_ref()?.rx.try_recv() {
            Ok(entries) => entries,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                *slot = None;
                return None;
            }
        };

        let scan = slot.take()?;
        if scan.path != vault.path {
            return None;
        }
        if scan.dirty {
            *slot = Some(VaultScan::spawn(vault));
        }
        Some(entries)
    }

    fn ensure_background_hydration(&self, state: &mut AppState<'a>, config: &Config<'a>) {
        if !state.pending_tab_hydration {
            return;
        }
        state.pending_tab_hydration = false;

        let mut pending: Vec<(PathBuf, String)> = state
            .tabs
            .pending_notes()
            .map(|note| (note.path().to_path_buf(), note.name().to_string()))
            .collect();
        if pending.is_empty() {
            return;
        }

        // The active tab is the only one visible right away, so it hydrates first.
        if let Some(active_path) = state.tabs.active_note().map(SelectedNote::path) {
            if let Some(index) = pending.iter().position(|(path, _)| path == active_path) {
                pending.swap(0, index);
            }
        }

        let symbols = config.symbols.clone();
        let settings = EditorSettings::from(config);
        let theme = state.theme;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for (path, name) in pending {
                let content = fs::read_to_string(&path).unwrap_or_default();
                let mut editor = build_note_editor(&content, &name, &path, &symbols, settings);
                editor.set_theme(&theme);
                if tx
                    .send(HydratedTab {
                        path,
                        content,
                        editor,
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        *self.background_hydration.borrow_mut() = Some(rx);
    }

    fn apply_background_hydration(&self, state: &mut AppState<'a>) {
        let receiver = self.background_hydration.borrow();
        let Some(rx) = receiver.as_ref() else {
            return;
        };
        while let Ok(hydrated) = rx.try_recv() {
            if let Some(tab) = state.tabs.tab_mut(&hydrated.path) {
                if matches!(tab.editor, TabEditor::Pending) {
                    tab.note.content = hydrated.content;
                    let mut editor = hydrated.editor;
                    // In case the theme changed while this tab was hydrating. A no-op otherwise.
                    editor.set_theme(&state.theme);
                    tab.editor = TabEditor::Loaded(Box::new(editor));
                }
            }
        }
    }

    pub fn start(startup: Startup) -> Result<()> {
        let Startup {
            terminal,
            vaults,
            initial_vault,
            initial_file,
            debug,
            log_level,
            theme_override,
            obsidian_config_error,
            picker,
        } = startup;

        // Off the main thread: compiling every grammar would stall the first layout.
        std::thread::spawn(note_editor::highlight::preload);

        let version = stylized_text::stylize(VERSION, FontStyle::Script);
        let size = terminal.size()?;
        let (mut config, warnings) = config::load().unwrap();

        if let Some(name) = &theme_override {
            config.theme = config::theme::theme_by_name(name);
        }

        let workspace = if initial_file.is_some() {
            Workspace::File
        } else {
            Workspace::Vault
        };
        let show_splash = initial_vault.is_none() && initial_file.is_none();

        let vault = initial_vault.clone().unwrap_or_default();
        let initial_entries = initial_vault.as_ref().map(Vault::entries);
        let explorer = match (&initial_vault, &initial_entries) {
            (Some(v), Some(entries)) => {
                ExplorerState::new(&v.name, entries.clone(), &config.symbols)
            }
            _ => ExplorerState::default(),
        };
        let active_pane = match workspace {
            Workspace::File => ActivePane::NoteEditor,
            Workspace::Vault if initial_vault.is_some() => ActivePane::Explorer,
            Workspace::Vault => ActivePane::default(),
        };

        let mut state = AppState {
            vault,
            workspace,
            explorer,
            active_pane,
            theme: config.theme,
            screen_size: size,
            help_modal: HelpModalState::new(&help_text(&version)),
            vault_selector_modal: VaultSelectorModalState::new(vaults.clone()),
            theme_selector_modal: ThemeSelectorModalState::new(config::theme::load_themes()),
            splash_modal: SplashModalState::new(&version, vaults, show_splash),
            outline: OutlineState {
                symbols: config.symbols.clone(),
                ..Default::default()
            },
            debug_log_modal: DebugLogModalState {
                visible: debug,
                min_level: log_level,
                ..Default::default()
            },
            toasts: warnings
                .into_iter()
                .chain(obsidian_config_error)
                .map(|message| {
                    warn!(message, "config warning");
                    toast::Toast::warn(&message, Duration::from_secs(5))
                })
                .collect(),
            ..Default::default()
        };

        if let (Some(vault), Some(entries)) = (&initial_vault, &initial_entries) {
            if config.tabs_sync != TabsSync::Off {
                seed_tabs_from_workspace(&mut state, vault, entries);
            }
            sync_explorer_to_active_tab(&mut state);
            rebuild_outline(&mut state, &config);
        }

        if let Some(path) = initial_file {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            let content = fs::read_to_string(&path).unwrap_or_default();
            open_note(
                &mut state,
                &config,
                SelectedNote::new(name, &path, &content),
            );
            if let Some(editor) = state.tabs.active_editor_mut() {
                editor.set_active(true);
            }
            rebuild_outline(&mut state, &config);
        }

        apply_theme(&mut state, config.theme);

        App::new(state, config, terminal, picker).run()
    }

    fn run(&'a mut self) -> Result<()> {
        self.state.is_running = true;

        let mut state = self.state.clone();
        let config = self.config.clone();

        self.ensure_watcher_for(&state.vault);
        ensure_link_worker(&mut state);
        self.ensure_background_hydration(&mut state, &config);

        let tick_rate = Duration::from_millis(250);
        let mut last_tick = Instant::now();

        while state.is_running {
            self.apply_background_hydration(&mut state);
            self.sync_images(&mut state, &config);
            let drew = self.draw(&mut state)?;

            let timeout = if !drew || self.images.borrow().is_busy() {
                Duration::from_millis(16)
            } else {
                tick_rate.saturating_sub(last_tick.elapsed())
            };

            if event::poll(timeout)? {
                let event = event::read()?;
                let editor_input = matches!(event, Event::Key(_))
                    && state.active_component() == ActivePane::NoteEditor;

                let mut message = App::handle_event(&config, &mut state, event);
                while message.is_some() {
                    message = App::update(&self.terminal, &config, &mut state, message);
                }
                if editor_input {
                    schedule_idle_autosave(&config, &mut state, Instant::now());
                }
                self.ensure_watcher_for(&state.vault);
                ensure_link_worker(&mut state);
                self.ensure_background_hydration(&mut state, &config);
            }

            autosave_when_idle(&mut state, Instant::now());

            if let Some(entries) = self.poll_vault_scan(&state.vault) {
                self.images.borrow_mut().forget_failed();
                let mut message = Some(Message::RescanVault(entries));
                while message.is_some() {
                    message = App::update(&self.terminal, &config, &mut state, message);
                }
            }

            let changes = self.watcher_changes();
            if changes.tree {
                self.request_vault_scan(&state.vault);
            }
            if let Some(worker) = &state.link_worker {
                worker.refresh(changes.paths);
            }

            for failure in state.opener_failures.drain() {
                App::update(
                    &self.terminal,
                    &config,
                    &mut state,
                    Some(command::opener_failure_toast(&failure)),
                );
            }

            if last_tick.elapsed() >= tick_rate {
                App::update(
                    &self.terminal,
                    &config,
                    &mut state,
                    Some(Message::Toast(toast::Message::Tick)),
                );
                if state.search.visible {
                    App::update(
                        &self.terminal,
                        &config,
                        &mut state,
                        Some(Message::Search(search::Message::Poll)),
                    );
                }
                if config.tabs_sync == TabsSync::Write && state.workspace_dirty {
                    save_workspace(&state);
                    state.workspace_dirty = false;
                }
                last_tick = Instant::now();
            }
        }

        if config.tabs_sync == TabsSync::Write {
            save_workspace(&state);
        }

        if config.autosave {
            state
                .tabs
                .autosave_all()
                .into_iter()
                .try_for_each(|result| result.map(drop))?;
        }

        Ok(())
    }

    /// Skips rendering while the flush thread is busy, so a transmit is never dropped.
    fn draw(&self, state: &mut AppState<'a>) -> Result<bool> {
        if self.flusher.is_busy() {
            return Ok(false);
        }

        // A resize race is clipped by `blit`.
        let (width, height) = terminal::size()?;
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        self.render(area, &mut buffer, state);

        self.flusher.send(FlushFrame {
            buffer,
            cursor: focused_cursor(state),
            cursor_style: cursor_style(state),
        });

        Ok(true)
    }

    fn sync_images(&self, state: &mut AppState<'a>, config: &Config) {
        let mut store = self.images.borrow_mut();
        store.set_vault(&state.vault);
        store.poll();

        let note_dir = state
            .tabs
            .active_note()
            .and_then(|note| note.path().parent())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let Some(editor) = state.tabs.active_editor_mut() else {
            return;
        };
        editor.set_image_meta(store.font_size(), config.image_max_height);

        let sources = ast::image_sources(&editor.ast_nodes);
        sources
            .iter()
            .for_each(|source| store.request(source, &note_dir));
        let entries = sources
            .into_iter()
            .map(|source| (source.clone(), store.entry(source, &note_dir)))
            .collect();
        editor.set_image_entries(entries);
        store.retain_sizes(
            editor
                .virtual_document
                .image_placements()
                .iter()
                .map(|placement| (&placement.mark.key, placement.mark.size)),
        );
    }

    fn handle_event(
        config: &'a Config,
        state: &mut AppState<'_>,
        event: Event,
    ) -> Option<Message<'a>> {
        match event {
            Event::Resize(cols, rows) => Some(Message::Resize(Size::new(cols, rows))),
            Event::Key(key_event) if key_event.kind == KeyEventKind::Press => {
                App::handle_key_event(config, state, key_event)
            }
            _ => None,
        }
    }

    fn handle_key_event(
        config: &'a Config,
        state: &mut AppState<'_>,
        key_event: KeyEvent,
    ) -> Option<Message<'a>> {
        if state.unsaved_modal.is_visible() {
            state.pending_keys.clear();
            return unsaved_modal::handle_key_event(key_event).map(Message::UnsavedModal);
        }

        // Vim normal-mode inputs no static binding can express: a pending
        // replace/find/text-object target, or count digits.
        if matches!(state.active_component(), ActivePane::NoteEditor) {
            let raw = state
                .tabs
                .active_editor()
                .filter(|editor| editor.is_editing() && editor.vim_mode() && !editor.insert_mode())
                .and_then(|editor| normal_mode_raw_key(editor, &key_event));
            if let Some(message) = raw {
                state.pending_keys.clear();
                return Some(Message::NoteEditor(message));
            }
        }

        match state.active_component() {
            ActivePane::NoteEditor
                if state
                    .tabs
                    .active_editor()
                    .is_some_and(|editor| editor.is_editing() && editor.insert_mode()) =>
            {
                state.pending_keys.clear();
                state
                    .tabs
                    .active_editor()
                    .filter(|editor| state.completion.is_active_for(editor))
                    .and_then(|_| completion::handle_key_event(key_event, &state.completion))
                    .map(Message::Completion)
                    .or_else(|| {
                        note_editor::handle_editing_event(key_event).map(Message::NoteEditor)
                    })
            }
            ActivePane::Input if state.input_modal.is_editing() => {
                state.pending_keys.clear();
                input::handle_editing_event(key_event).map(Message::Input)
            }
            ActivePane::SearchModal => {
                state.pending_keys.clear();
                search::handle_key_event(key_event).map(Message::Search)
            }
            ActivePane::NoteEditor
                if state
                    .tabs
                    .active_editor()
                    .is_some_and(|editor| !editor.is_editing()) =>
            {
                let key = Keystroke::from(key_event);
                state.pending_keys.push(key.clone());
                if let Some(message) = config
                    .note_editor_read
                    .sequence_to_message(&state.pending_keys)
                {
                    state.pending_keys.clear();
                    return Some(message);
                }
                state.pending_keys.pop();
                App::handle_pending_keys(
                    key,
                    config,
                    ActivePane::NoteEditor,
                    &mut state.pending_keys,
                )
            }
            active => App::handle_pending_keys(
                Keystroke::from(key_event),
                config,
                active,
                &mut state.pending_keys,
            ),
        }
    }

    fn handle_pending_keys(
        key: Keystroke,
        config: &'a Config,
        active: ActivePane,
        pending_keys: &mut Vec<Keystroke>,
    ) -> Option<Message<'a>> {
        pending_keys.push(key.clone());
        let section = active_config_section(config, active);

        let global_message = config.global.sequence_to_message(pending_keys);
        if global_message.is_some() {
            pending_keys.clear();
            return global_message;
        }

        let section_message = section.sequence_to_message(pending_keys);
        if section_message.is_some() {
            pending_keys.clear();
            return section_message;
        }

        let is_sequence_prefix = config.global.is_sequence_prefix(pending_keys)
            || section.is_sequence_prefix(pending_keys);

        if is_sequence_prefix {
            return None;
        }

        let is_sequence = pending_keys.len() > 1;

        pending_keys.clear();
        is_sequence
            .then(|| App::handle_pending_keys(key, config, active, pending_keys))
            .flatten()
    }

    fn update(
        terminal: &Arc<Mutex<DefaultTerminal>>,
        config: &Config,
        state: &mut AppState<'a>,
        message: Option<Message<'a>>,
    ) -> Option<Message<'a>> {
        let message = message?;
        autosave_on_leave(config, state, &message);
        match message {
            Message::Batch(messages) => {
                for msg in messages {
                    let mut next = Some(msg);
                    while next.is_some() {
                        next = App::update(terminal, config, state, next);
                    }
                }
            }
            Message::Quit => request_quit(state),
            Message::Resize(size) => state.screen_size = size,
            Message::RefreshVault { rename, select } => {
                let link_rename = rename
                    .as_ref()
                    .and_then(|(old, new)| LinkRename::new(old, new).ok().flatten());
                if let Some((old, new)) = &rename {
                    if let Some(worker) = &state.link_worker {
                        worker.rename(old, new);
                    }
                    let name = new
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or_default();
                    state.tabs.rename(old, new, name);
                }
                if let Some(link_rename) = &link_rename {
                    state.tabs.rewrite_links(link_rename);
                }
                state.explorer.with_entries(state.vault.entries(), select);
                debug!(?rename, "refreshed vault");

                // Reload the note editor for the currently selected note
                let selected_note = if state
                    .explorer
                    .list_state
                    .selected()
                    .zip(state.explorer.selected_item_index)
                    .is_some_and(|(a, b)| a == b)
                {
                    if let Some(Item::File { note, .. }) = state.explorer.current_item() {
                        // The link worker may not have rewritten the file yet.
                        let mut selected = SelectedNote::from(note);
                        if let Some(link_rename) = &link_rename {
                            selected.set_content(&link_rename.apply(selected.content()));
                        }
                        Some(selected)
                    } else {
                        None
                    }
                } else {
                    state.tabs.active_note().cloned()
                };

                if let Some(note) = selected_note {
                    return Some(Message::Batch(vec![
                        Message::SelectNote(note),
                        Message::SetActivePane(ActivePane::Explorer),
                    ]));
                }
                return Some(Message::SetActivePane(ActivePane::Explorer));
            }
            Message::RescanVault(entries) => {
                state.explorer.refresh_entries(entries);
                debug!("rescanned vault after watcher change");
            }
            Message::CreateUntitledNote => {
                let path = match state.explorer.current_item() {
                    Some(Item::Directory { path, .. }) => path,
                    Some(Item::File { note, .. }) => {
                        note.path().parent().unwrap_or(&state.vault.path)
                    }
                    _ => &state.vault.path,
                };
                match create_untitled_note(path) {
                    Ok(note) => {
                        info!(path = %note.path().display(), "created note");
                        return Some(Message::Batch(vec![
                            Message::Explorer(explorer::Message::Open),
                            Message::RefreshVault {
                                rename: None,
                                select: Some(note.path().to_path_buf()),
                            },
                            Message::Toast(toast::Message::Create(toast::Toast::success(
                                "Note created",
                                Duration::from_secs(2),
                            ))),
                            Message::SelectNote(note.into()),
                        ]));
                    }
                    Err(error) => {
                        error!(?error, "failed to create note");
                        return Some(Message::Toast(toast::Message::Create(toast::Toast::error(
                            "Failed to create a new note",
                            Duration::from_secs(2),
                        ))));
                    }
                }
            }
            Message::CreateUntitledFolder => {
                let path = match state.explorer.current_item() {
                    Some(Item::Directory { path, .. }) => path,
                    Some(Item::File { note, .. }) => {
                        note.path().parent().unwrap_or(&state.vault.path)
                    }
                    _ => &state.vault.path,
                };
                match create_untitled_dir(path) {
                    Ok(note) => {
                        info!(path = %note.path().display(), "created folder");
                        return Some(Message::Batch(vec![
                            Message::Explorer(explorer::Message::Open),
                            Message::RefreshVault {
                                rename: None,
                                select: Some(note.path().to_path_buf()),
                            },
                            Message::Toast(toast::Message::Create(toast::Toast::success(
                                "Folder created",
                                Duration::from_secs(2),
                            ))),
                        ]));
                    }
                    Err(error) => {
                        error!(?error, "failed to create folder");
                        return Some(Message::Toast(toast::Message::Create(toast::Toast::error(
                            "Failed to create a new folder",
                            Duration::from_secs(2),
                        ))));
                    }
                }
            }
            Message::DeleteNote(note) => delete_note(state, config, note),
            Message::SetActivePane(active_pane) => {
                let active_pane = match (state.workspace, active_pane) {
                    (Workspace::File, ActivePane::Explorer) => match state.active_pane {
                        ActivePane::NoteEditor => ActivePane::Outline,
                        _ => ActivePane::NoteEditor,
                    },
                    _ => active_pane,
                };
                match active_pane {
                    ActivePane::Explorer => {
                        state.active_pane = active_pane;
                        // TODO: use event/message
                        state.explorer.set_active(true);
                    }
                    ActivePane::NoteEditor => {
                        state.active_pane = active_pane;
                        // TODO: use event/message
                        if let Some(editor) = state.tabs.active_editor_mut() {
                            editor.set_active(true);
                        }
                        if state.explorer.visibility == Visibility::FullWidth {
                            return Some(Message::Explorer(explorer::Message::HidePane));
                        }
                    }
                    ActivePane::Outline => {
                        state.active_pane = active_pane;
                        // TODO: use event/message
                        state.outline.set_active(true);
                    }
                    ActivePane::Input => {
                        state.active_pane = active_pane;
                    }
                    _ => {}
                }
            }
            Message::OpenVault(vault) => {
                info!(vault = %vault.name, "opened vault");
                if config.tabs_sync == TabsSync::Write {
                    save_workspace(state);
                }
                state.workspace_dirty = false;
                state.workspace = Workspace::Vault;
                state.vault = vault.clone();
                let entries = vault.entries();
                state.tabs = Tabs::default();
                if config.tabs_sync != TabsSync::Off {
                    seed_tabs_from_workspace(state, vault, &entries);
                }
                state.explorer = ExplorerState::new(&vault.name, entries, &config.symbols);
                sync_explorer_to_active_tab(state);
                rebuild_outline(state, config);
                apply_theme(state, state.theme);
                return Some(Message::SetActivePane(ActivePane::Explorer));
            }
            Message::SelectNote(selected_note) => {
                info!(note = %selected_note.name, "selected note");
                let is_different = state
                    .tabs
                    .active_note()
                    .is_some_and(|note| note.content != selected_note.content);

                open_note(state, config, selected_note);

                rebuild_outline(state, config);

                apply_theme(state, state.theme);

                if state.explorer.visibility == Visibility::FullWidth && is_different {
                    return Some(Message::Explorer(explorer::Message::HidePane));
                }
            }
            Message::JumpToLine { line, column } => {
                if let Some(editor) = state.tabs.active_editor_mut() {
                    editor.jump_to_line(line, column);
                }
            }
            Message::UpdateSelectedNoteContent((updated_content, nodes)) => {
                if let Some(selected_note) = state.tabs.active_note_mut() {
                    selected_note.content = updated_content;
                    return nodes.map(|nodes| Message::Outline(outline::Message::SetNodes(nodes)));
                }
            }
            Message::TabNext => {
                state.tabs.next();
                hydrate_active_tab(state, config);
                focus_active_editor(state);
                sync_explorer_to_active_tab(state);
                rebuild_outline(state, config);
                state.workspace_dirty = true;
            }
            Message::TabPrevious => {
                state.tabs.prev();
                hydrate_active_tab(state, config);
                focus_active_editor(state);
                sync_explorer_to_active_tab(state);
                rebuild_outline(state, config);
                state.workspace_dirty = true;
            }
            Message::CloseTab => request_close_tab(state, config),
            Message::UnsavedModal(message) => return resolve_unsaved(state, config, message),
            Message::Exec(command) => {
                let (note_name, note_path) = state
                    .tabs
                    .active_note()
                    .map(|note| (note.name(), note.path().to_string_lossy()))
                    .unwrap_or_default();

                // Hold the lock so the flush thread pauses while the editor runs.
                let mut terminal = terminal.lock().unwrap_or_else(|poison| poison.into_inner());
                return command::sync_command(
                    &mut terminal,
                    command,
                    &state.vault.name,
                    note_name,
                    &note_path,
                );
            }

            Message::Spawn(command) => {
                let (note_name, note_path) = state
                    .tabs
                    .active_note()
                    .map(|note| (note.name(), note.path().to_string_lossy()))
                    .unwrap_or_default();

                return command::spawn_command(command, &state.vault.name, note_name, &note_path);
            }

            Message::FollowLink(note_editor::LinkTarget::Url(url)) => {
                return command::open_url(&url, &state.opener_failures);
            }
            Message::FollowLink(note_editor::LinkTarget::Wikilink(name)) => {
                // The explorer tree is a few hundred milliseconds behind the disk at
                // worst, so fall back to a walk before creating a duplicate note.
                let note = state
                    .explorer
                    .find_note(&name)
                    .cloned()
                    .or_else(|| state.vault.find_note(&name));
                if let Some(note) = note {
                    state.explorer.reveal_path(note.path());
                    return Some(Message::SelectNote(note.into()));
                }
                let directory = state
                    .tabs
                    .active_note()
                    .and_then(|note| note.path().parent())
                    .unwrap_or(&state.vault.path);
                match create_note(directory, &name) {
                    Ok(note) => {
                        info!(path = %note.path().display(), "created note from wiki link");
                        return Some(Message::Batch(vec![
                            Message::RefreshVault {
                                rename: None,
                                select: Some(note.path().to_path_buf()),
                            },
                            Message::SelectNote(note.into()),
                            Message::Toast(toast::Message::Create(toast::Toast::success(
                                "Note created",
                                Duration::from_secs(2),
                            ))),
                        ]));
                    }
                    Err(error) => {
                        error!(?error, name, "failed to create note from wiki link");
                        return Some(Message::Toast(toast::Message::Create(toast::Toast::error(
                            "Failed to create note",
                            Duration::from_secs(2),
                        ))));
                    }
                }
            }

            Message::CopyToClipboard(text) => {
                let toast = match crate::clipboard::copy(&text) {
                    Ok(_) => Toast::success("Yanked to clipboard", Duration::from_secs(2)),
                    Err(_) => Toast::error("Failed to copy to clipboard", Duration::from_secs(2)),
                };
                return Some(Message::Toast(toast::Message::Create(toast)));
            }

            Message::HelpModal(message) => {
                return help_modal::update(&message, state.screen_size, &mut state.help_modal);
            }
            Message::VaultSelectorModal(message) => {
                return vault_selector_modal::update(&message, &mut state.vault_selector_modal);
            }
            Message::Search(message) => {
                // No vault is loaded behind the splash, so search has nothing
                // to open over.
                if state.splash_modal.visible {
                    return None;
                }
                return search::update(message, &mut state.search, &state.vault);
            }
            Message::ThemeSelectorModal(message) => {
                return theme_selector_modal::update(
                    &message,
                    &mut state.theme_selector_modal,
                    state.theme,
                );
            }
            Message::PreviewTheme(theme) => apply_theme(state, theme),
            Message::SaveTheme(name) => {
                let toast = match config::save_theme(&name) {
                    Ok(_) => {
                        Toast::success(&format!("Saved theme \"{name}\""), Duration::from_secs(2))
                    }
                    Err(error) => Toast::error(
                        &format!("Could not save theme: {error}"),
                        Duration::from_secs(4),
                    ),
                };
                return Some(Message::Toast(toast::Message::Create(toast)));
            }
            Message::Splash(message) => {
                return splash_modal::update(&message, &mut state.splash_modal);
            }
            Message::Explorer(message) => {
                return explorer::update(&message, state.screen_size, &mut state.explorer);
            }
            Message::Outline(message) => {
                return outline::update(&message, &mut state.outline);
            }
            Message::NoteEditor(message) => {
                let size = state.screen_size;
                if let Some(editor) = state.tabs.active_editor_mut() {
                    let opened = completion::opens_completion(&message);
                    let was_editing = editor.is_editing();
                    let result = note_editor::update(message, size, editor);
                    let stopped_editing = was_editing && !editor.is_editing();
                    completion::sync(&mut state.completion, editor, opened, || {
                        state.explorer.notes()
                    });
                    if config.autosave && stopped_editing {
                        let saved = state.tabs.autosave_active();
                        record_autosaves(state, saved);
                    }
                    return result;
                }
                // With no open tab there is no editor to update, but pane
                // navigation must still work so the user isn't trapped in the
                // empty editor.
                return match message {
                    note_editor::Message::SwitchPaneNext => {
                        Some(Message::SetActivePane(ActivePane::Outline))
                    }
                    note_editor::Message::SwitchPanePrevious => {
                        Some(Message::SetActivePane(ActivePane::Explorer))
                    }
                    note_editor::Message::ToggleExplorer => {
                        Some(Message::Explorer(explorer::Message::Toggle))
                    }
                    note_editor::Message::ToggleOutline => {
                        Some(Message::Outline(outline::Message::Toggle))
                    }
                    _ => None,
                };
            }
            Message::Completion(message) => {
                return match state.tabs.active_editor_mut() {
                    Some(editor) => completion::update(message, &mut state.completion, editor),
                    None => {
                        state.completion.hide();
                        None
                    }
                };
            }
            Message::Input(message) => return input::update(message, &mut state.input_modal),
            Message::DebugLog(message) => {
                return debug_log::update(&message, state.screen_size, &mut state.debug_log_modal);
            }
            Message::Toast(message) => return toast::update(message, &mut state.toasts),
        };

        None
    }

    fn render_splash(
        &self,
        area: Rect,
        buf: &mut Buffer,
        theme: Theme,
        state: &mut SplashModalState<'a>,
    ) {
        let border_modal = self.config.symbols.border_modal.into();
        let vault_active = self.config.symbols.vault_active.clone();
        let preset = self.config.symbols.preset;
        SplashModal::new(border_modal, vault_active, theme, preset).render(area, buf, state)
    }

    fn render_main(&self, area: Rect, buf: &mut Buffer, state: &mut AppState<'a>) {
        let [header, content, statusbar] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .horizontal_margin(1)
        .areas(area);

        Header::new(&self.config.symbols, &state.theme, &state.tabs).render(header, buf);

        let outline_pane = if state.outline.is_open() {
            Constraint::Length(35)
        } else {
            Constraint::Length(4)
        };

        let (explorer_pane, note, outline) = match state.workspace {
            Workspace::Vault => {
                let (left, right) = match state.explorer.visibility {
                    Visibility::Hidden => (Constraint::Length(4), Constraint::Fill(1)),
                    Visibility::Visible => (Constraint::Length(35), Constraint::Fill(1)),
                    Visibility::FullWidth => (Constraint::Fill(1), Constraint::Length(0)),
                };
                let [explorer_pane, note, outline] =
                    Layout::horizontal([left, right, outline_pane]).areas(content);
                (Some(explorer_pane), note, outline)
            }
            Workspace::File => {
                let [note, outline] =
                    Layout::horizontal([Constraint::Fill(1), outline_pane]).areas(content);
                (None, note, outline)
            }
        };

        let theme = state.theme;

        if let Some(explorer_pane) = explorer_pane {
            Explorer::new().render(explorer_pane, buf, &mut state.explorer);
            let border_modal = self.config.symbols.border_modal.into();
            Input::new(border_modal, theme).render(explorer_pane, buf, &mut state.input_modal);
        }

        match state.tabs.active_editor_mut() {
            Some(editor) => NoteEditor::default().render(note, buf, editor),
            None => {
                let mut empty = NoteEditorState::new("", "", Path::new(""), &self.config.symbols);
                empty.set_theme(&theme);
                empty.set_active(state.active_pane == ActivePane::NoteEditor);
                NoteEditor::default().render(note, buf, &mut empty);
            }
        }
        let mut images = self.images.borrow_mut();
        let deferred = state
            .tabs
            .active_editor()
            .is_some_and(|editor| render_note_images(note, buf, editor, &mut images));
        images.set_deferred_transmit(deferred);
        Outline.render(outline, buf, &mut state.outline);

        let cursor = state
            .tabs
            .active_editor()
            .filter(|editor| state.completion.is_active_for(editor))
            .and_then(|editor| editor.terminal_cursor);
        if let Some(cursor) = cursor {
            let border_modal = self.config.symbols.border_modal.into();
            Dropdown::new(border_modal, theme, cursor).render(content, buf, &mut state.completion);
        }

        let (word_count, char_count) = state
            .tabs
            .active_note()
            .map(|note| {
                let content = note.content.as_str();
                (WordCount::from(content), CharCount::from(content))
            })
            .unwrap_or_default();

        let mode = state
            .tabs
            .active_editor()
            .map(|editor| editor.mode())
            .unwrap_or_default();

        let mut status_bar_state = StatusBarState::new(
            state.active_pane.into(),
            mode,
            word_count.into(),
            char_count.into(),
        );

        let status_bar = StatusBar::new(&theme);
        status_bar.render(statusbar, buf, &mut status_bar_state);

        self.render_modals(area, buf, state);
        self.render_toasts(area, buf, state);

        if state.debug_log_modal.visible {
            let border_modal = self.config.symbols.border_modal.into();
            let memory_mb =
                memory_stats::memory_stats().map(|stats| stats.physical_mem as f64 / 1_048_576.0);
            DebugLogModal::new(border_modal, state.theme, memory_mb).render(
                area,
                buf,
                &mut state.debug_log_modal,
            );
        }
    }

    fn render_modals(&self, area: Rect, buf: &mut Buffer, state: &mut AppState<'a>) {
        let theme = state.theme;

        if state.splash_modal.visible {
            self.render_splash(area, buf, theme, &mut state.splash_modal);
        }

        if state.vault_selector_modal.visible {
            let border_modal = self.config.symbols.border_modal.into();
            let vault_active = self.config.symbols.vault_active.clone();
            VaultSelectorModal::new(border_modal, vault_active, theme).render(
                area,
                buf,
                &mut state.vault_selector_modal,
            );
        }

        if state.theme_selector_modal.visible {
            let border_modal = self.config.symbols.border_modal.into();
            ThemeSelectorModal::new(border_modal, theme).render(
                area,
                buf,
                &mut state.theme_selector_modal,
            );
        }

        if state.search.visible {
            let border_modal = self.config.symbols.border_modal.into();
            let prompt = self.config.symbols.search_prompt.clone();
            SearchModal::new(border_modal, theme, prompt).render(area, buf, &mut state.search);
        }

        if state.help_modal.visible {
            let border_modal = self.config.symbols.border_modal.into();
            HelpModal::new(border_modal, theme).render(area, buf, &mut state.help_modal);
        }

        if state.unsaved_modal.is_visible() {
            let border_modal = self.config.symbols.border_modal.into();
            UnsavedModal::new(border_modal, theme).render(area, buf, &mut state.unsaved_modal);
        }
    }

    fn render_toasts(&self, area: Rect, buf: &mut Buffer, state: &mut AppState<'a>) {
        let [_, toast_area] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(TOAST_WIDTH)])
                .horizontal_margin(1)
                .flex(Flex::End)
                .areas(area);

        let mut y_offset: u16 = 0;
        state.toasts.iter().rev().for_each(|toast| {
            let mut toast_area = toast_area;
            toast_area.y += y_offset;
            y_offset += toast.height();
            if toast_area.y >= area.bottom() {
                return;
            }
            let mut toast = toast.clone();
            toast.border_type = self.config.symbols.border_modal.into();
            toast.icon = toast.level_icon(&self.config.symbols);
            toast.theme = state.theme;
            toast.render(toast_area, buf)
        });
    }
}

impl<'a> StatefulWidget for &App<'a> {
    type State = AppState<'a>;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        Block::new()
            .style(Style::new().bg(state.theme.background))
            .render(area, buf);
        self.render_main(area, buf, state);
    }
}

#[cfg(test)]
mod tests {
    use crate::sandbox::Sandbox;
    use ratatui::crossterm::event::KeyModifiers;

    use super::*;

    fn config(autosave: bool) -> Config<'static> {
        Config {
            autosave,
            ..Config::default()
        }
    }

    fn state_with_edited_tabs(dir: &Path, names: &[&str]) -> AppState<'static> {
        let mut state = AppState {
            active_pane: ActivePane::NoteEditor,
            ..Default::default()
        };
        for name in names {
            let path = dir.join(format!("{name}.md"));
            let mut editor = NoteEditorState::new("", name, &path, &Symbols::unicode());
            editor.splice(0..0, name);
            state.tabs.open(Tab {
                note: SelectedNote::new(name, &path, ""),
                editor: TabEditor::Loaded(Box::new(editor)),
            });
        }
        state
    }

    #[test]
    fn deleting_a_note_moves_it_to_trash_and_keeps_the_open_note() {
        let dir = Sandbox::empty().unwrap();
        for name in ["a", "b", "c"] {
            fs::write(dir.path().join(format!("{name}.md")), "").unwrap();
        }
        let mut state = state_with_edited_tabs(dir.path(), &["c", "a"]);
        state.vault = dir.vault();
        state.explorer = ExplorerState::new("", state.vault.entries(), &Symbols::unicode());
        state.explorer.next(2);
        let Some(Item::File { note, .. }) = state.explorer.current_item().cloned() else {
            panic!("expected a note");
        };

        delete_note(&mut state, &config(false), note);

        assert!(!dir.path().join("c.md").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join(".trash/c.md")).unwrap(),
            "c",
            "unsaved changes should reach the trashed file"
        );
        assert!(dir.path().join("a.md").exists());
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs.active_note().map(SelectedNote::name), Some("a"));
        assert_eq!(
            state.explorer.current_item().map(Item::name),
            Some("b"),
            "the cursor should stay on an existing item"
        );
    }

    #[test]
    fn leaving_saves_the_active_note_when_switching_tabs() {
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_edited_tabs(dir.path(), &["a", "b"]);

        autosave_on_leave(&config(true), &mut state, &Message::TabNext);

        assert_eq!(fs::read_to_string(dir.path().join("b.md")).unwrap(), "b");
        assert!(!dir.path().join("a.md").exists());
        assert!(state.toasts.is_empty());
    }

    #[test]
    fn leaving_saves_when_focus_leaves_the_editor() {
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_edited_tabs(dir.path(), &["a"]);

        autosave_on_leave(
            &config(true),
            &mut state,
            &Message::SetActivePane(ActivePane::Explorer),
        );

        assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "a");
    }

    #[test]
    fn leaving_saves_before_running_an_external_command() {
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_edited_tabs(dir.path(), &["a"]);

        autosave_on_leave(&config(true), &mut state, &Message::Exec("vi".into()));

        assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "a");
    }

    #[test]
    fn opening_a_vault_saves_every_modified_tab() {
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_edited_tabs(dir.path(), &["a", "b"]);
        let vault = Vault::default();

        autosave_on_leave(&config(true), &mut state, &Message::OpenVault(&vault));

        assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "a");
        assert_eq!(fs::read_to_string(dir.path().join("b.md")).unwrap(), "b");
    }

    #[test]
    fn leave_autosave_ignores_messages_that_stay_on_the_note() {
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_edited_tabs(dir.path(), &["a"]);
        let same_note = state.tabs.active_note().cloned().unwrap();
        let config = config(true);

        autosave_on_leave(&config, &mut state, &Message::SelectNote(same_note));
        autosave_on_leave(
            &config,
            &mut state,
            &Message::SetActivePane(ActivePane::NoteEditor),
        );
        state.active_pane = ActivePane::Explorer;
        autosave_on_leave(
            &config,
            &mut state,
            &Message::SetActivePane(ActivePane::Outline),
        );

        assert!(!dir.path().join("a.md").exists());
    }

    #[test]
    fn autosave_off_never_saves() {
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_edited_tabs(dir.path(), &["a"]);
        let config = config(false);
        let now = Instant::now();

        autosave_on_leave(&config, &mut state, &Message::TabNext);
        schedule_idle_autosave(&config, &mut state, now);
        autosave_when_idle(&mut state, now + Duration::from_secs(60));

        assert!(state.autosave_deadline.is_none());
        assert!(!dir.path().join("a.md").exists());
    }

    #[test]
    fn idle_saves_every_modified_tab_once_the_delay_passes() {
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_edited_tabs(dir.path(), &["a", "b"]);
        let config = config(true);
        let now = Instant::now();

        schedule_idle_autosave(&config, &mut state, now);
        autosave_when_idle(&mut state, now + config.autosave_delay / 2);
        assert!(!dir.path().join("a.md").exists());

        schedule_idle_autosave(&config, &mut state, now + config.autosave_delay / 2);
        autosave_when_idle(&mut state, now + config.autosave_delay);
        assert!(!dir.path().join("a.md").exists());

        autosave_when_idle(&mut state, now + config.autosave_delay * 2);
        assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "a");
        assert_eq!(fs::read_to_string(dir.path().join("b.md")).unwrap(), "b");
        assert!(state.autosave_deadline.is_none());
    }

    fn state_with_notes<'a>(config: &Config, dir: &Sandbox, names: &[&str]) -> AppState<'a> {
        let mut state = AppState {
            is_running: true,
            ..Default::default()
        };
        for name in names {
            let path = dir.path().join(format!("{name}.md"));
            fs::write(&path, "").unwrap();
            open_note(&mut state, config, SelectedNote::new(name, &path, ""));
        }
        state
    }

    fn edit_active(state: &mut AppState, text: &str) {
        state.tabs.active_editor_mut().unwrap().splice(0..0, text);
    }

    fn press<'c>(config: &'c Config, state: &mut AppState, code: KeyCode) -> Option<Message<'c>> {
        App::handle_key_event(config, state, KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn quit_without_edits_stops_immediately() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a"]);

        request_quit(&mut state);

        assert!(!state.is_running);
        assert!(!state.unsaved_modal.is_visible());
    }

    #[test]
    fn quit_with_edits_in_a_background_tab_asks_first() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a", "b"]);
        state.tabs.prev();
        edit_active(&mut state, "draft");
        state.tabs.next();

        request_quit(&mut state);

        assert!(state.is_running);
        assert!(state.unsaved_modal.is_visible());
    }

    #[test]
    fn cancel_keeps_running_and_keeps_edits() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a"]);
        edit_active(&mut state, "draft");
        request_quit(&mut state);

        resolve_unsaved(&mut state, &config, unsaved_modal::Message::Cancel);

        assert!(state.is_running);
        assert!(!state.unsaved_modal.is_visible());
        assert_eq!(state.tabs.modified_count(), 1);
    }

    #[test]
    fn discard_quits_without_writing() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a"]);
        edit_active(&mut state, "draft");
        request_quit(&mut state);

        resolve_unsaved(&mut state, &config, unsaved_modal::Message::Discard);

        assert!(!state.is_running);
        assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "");
    }

    #[test]
    fn save_writes_every_tab_then_quits() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a", "b"]);
        edit_active(&mut state, "second");
        state.tabs.prev();
        edit_active(&mut state, "first");
        request_quit(&mut state);

        resolve_unsaved(&mut state, &config, unsaved_modal::Message::Save);

        assert!(!state.is_running);
        assert_eq!(
            fs::read_to_string(dir.path().join("a.md")).unwrap(),
            "first"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("b.md")).unwrap(),
            "second"
        );
    }

    #[test]
    fn failed_save_keeps_running() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a"]);
        edit_active(&mut state, "draft");
        fs::remove_dir_all(dir.path()).unwrap();
        request_quit(&mut state);

        let message = resolve_unsaved(&mut state, &config, unsaved_modal::Message::Save);

        assert!(state.is_running);
        assert!(state.unsaved_modal.is_visible());
        assert!(matches!(message, Some(Message::Toast(_))));
        assert_eq!(state.tabs.modified_count(), 1);
    }

    #[test]
    fn close_tab_without_edits_closes_immediately() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a", "b"]);

        request_close_tab(&mut state, &config);

        assert_eq!(state.tabs.len(), 1);
        assert!(!state.unsaved_modal.is_visible());
    }

    #[test]
    fn close_tab_ignores_edits_in_other_tabs() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a", "b"]);
        state.tabs.prev();
        edit_active(&mut state, "draft");
        state.tabs.next();

        request_close_tab(&mut state, &config);

        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs.modified_count(), 1);
    }

    #[test]
    fn close_dirty_tab_asks_then_discards() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a", "b"]);
        edit_active(&mut state, "draft");

        request_close_tab(&mut state, &config);
        assert_eq!(state.tabs.len(), 2);
        assert!(state.unsaved_modal.is_visible());

        resolve_unsaved(&mut state, &config, unsaved_modal::Message::Discard);

        assert_eq!(state.tabs.len(), 1);
        assert!(state.is_running);
        assert_eq!(fs::read_to_string(dir.path().join("b.md")).unwrap(), "");
    }

    #[test]
    fn close_dirty_tab_saves_only_that_tab() {
        let config = Config::default();
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a", "b"]);
        state.tabs.prev();
        edit_active(&mut state, "other");
        state.tabs.next();
        edit_active(&mut state, "draft");
        request_close_tab(&mut state, &config);

        resolve_unsaved(&mut state, &config, unsaved_modal::Message::Save);

        assert_eq!(state.tabs.len(), 1);
        assert!(state.is_running);
        assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "");
        assert_eq!(
            fs::read_to_string(dir.path().join("b.md")).unwrap(),
            "draft"
        );
        assert_eq!(state.tabs.modified_count(), 1);
    }

    #[test]
    fn modal_swallows_global_bindings() {
        let mut config = Config::default();
        config
            .global
            .merge_key_bindings([("q".to_string(), Message::Quit)].into());
        let dir = Sandbox::empty().unwrap();
        let mut state = state_with_notes(&config, &dir, &["a"]);
        edit_active(&mut state, "draft");
        assert_eq!(
            press(&config, &mut state, KeyCode::Char('q')),
            Some(Message::Quit)
        );
        request_quit(&mut state);

        assert_eq!(press(&config, &mut state, KeyCode::Char('q')), None);
        assert_eq!(
            press(&config, &mut state, KeyCode::Char('d')),
            Some(Message::UnsavedModal(unsaved_modal::Message::Discard))
        );
    }
}

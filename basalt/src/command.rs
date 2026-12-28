use ratatui::{
    crossterm::{
        terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
        ExecutableCommand,
    },
    DefaultTerminal,
};
use serde::{Deserialize, Deserializer};
use std::{
    fs::File,
    io::{self, stdout, Read, Seek},
    process::{self, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use tracing::error;

use crate::{
    app::{Message, ScrollAmount},
    debug_log, explorer, help_modal, input, note_editor,
    note_editor::state::Operator,
    note_editor::Direction,
    outline, search, splash_modal, theme_selector_modal, toast, vault_selector_modal,
};

trait ReplaceVar {
    fn replace_var(&self, variable: &str, content: &str) -> Self;
}

impl ReplaceVar for String {
    fn replace_var(&self, variable: &str, content: &str) -> Self {
        self.replace(variable, content)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    Quit,

    SplashUp,
    SplashDown,
    SplashOpen,

    ExplorerUp,
    ExplorerDown,
    ExplorerOpen,
    ExplorerSort,
    ExplorerToggle,
    ExplorerNewUntitledNote,
    ExplorerNewUntitledFolder,
    ExplorerToggleInputRename,
    ExplorerDelete,
    ExplorerToggleOutline,
    ExplorerSwitchPaneNext,
    ExplorerSwitchPanePrevious,
    ExplorerHidePane,
    ExplorerExpandPane,
    ExplorerScrollUpOne,
    ExplorerScrollDownOne,
    ExplorerScrollUpHalfPage,
    ExplorerScrollDownHalfPage,

    OutlineUp,
    OutlineDown,
    OutlineSelect,
    OutlineExpand,
    OutlineToggle,
    OutlineToggleExplorer,
    OutlineSwitchPaneNext,
    OutlineSwitchPanePrevious,

    HelpModalScrollUpOne,
    HelpModalScrollDownOne,
    HelpModalScrollUpHalfPage,
    HelpModalScrollDownHalfPage,
    HelpModalToggle,
    HelpModalClose,

    NoteEditorScrollUpOne,
    NoteEditorScrollDownOne,
    NoteEditorScrollUpHalfPage,
    NoteEditorScrollDownHalfPage,
    NoteEditorSwitchPaneNext,
    NoteEditorSwitchPanePrevious,
    NoteEditorToggleExplorer,
    NoteEditorToggleOutline,
    NoteEditorCursorUp,
    NoteEditorCursorDown,
    NoteEditorCursorScreenUp,
    NoteEditorCursorScreenDown,
    NoteEditorScrollToTop,
    NoteEditorScrollToBottom,

    ExplorerScrollToTop,
    ExplorerScrollToBottom,

    TabNext,
    TabPrevious,
    TabClose,

    NoteEditorCursorWordForward,
    NoteEditorCursorWordBackward,
    NoteEditorToggleView,
    NoteEditorSetEditView,
    NoteEditorSetReadView,
    NoteEditorSave,
    NoteEditorExit,
    NoteEditorCursorLeft,
    NoteEditorCursorRight,
    NoteEditorInsertMode,
    NoteEditorAppend,
    NoteEditorReplaceChar,
    NoteEditorVisualMode,
    NoteEditorVisualLineMode,
    NoteEditorCursorLineStart,
    NoteEditorCursorLineEnd,
    NoteEditorCursorFirstNonblank,
    NoteEditorCursorWordEnd,
    NoteEditorCursorWordForwardBig,
    NoteEditorCursorWordBackwardBig,
    NoteEditorCursorWordEndBig,
    NoteEditorParagraphForward,
    NoteEditorParagraphBackward,
    NoteEditorMatchingPair,
    NoteEditorFollowLink,
    NoteEditorNextLink,
    NoteEditorPreviousLink,
    NoteEditorCursorDocStart,
    NoteEditorCursorDocEnd,
    NoteEditorFindForward,
    NoteEditorFindBackward,
    NoteEditorTillForward,
    NoteEditorTillBackward,
    NoteEditorRepeatFind,
    NoteEditorRepeatFindReverse,
    NoteEditorDelete,
    NoteEditorChange,
    NoteEditorYankOperator,
    NoteEditorDeleteUnderCursor,
    NoteEditorDeleteToLineEnd,
    NoteEditorChangeToLineEnd,
    NoteEditorSubstituteChar,
    NoteEditorPasteAfter,
    NoteEditorPasteBefore,
    NoteEditorUndo,
    NoteEditorRedo,

    VaultSelectorModalUp,
    VaultSelectorModalDown,
    VaultSelectorModalClose,
    VaultSelectorModalOpen,
    VaultSelectorModalToggle,

    SearchToggle,

    DebugLogToggle,
    DebugLogClose,
    DebugLogClear,
    DebugLogCycleLevel,
    DebugLogScrollUpOne,
    DebugLogScrollDownOne,
    DebugLogScrollUpHalfPage,
    DebugLogScrollDownHalfPage,

    ThemeSelectorModalUp,
    ThemeSelectorModalDown,
    ThemeSelectorModalClose,
    ThemeSelectorModalOpen,
    ThemeSelectorModalToggle,

    InputModalWordForward,
    InputModalWordBackward,
    InputModalLeft,
    InputModalRight,
    InputModalCancel,
    InputModalAccept,
    InputModalEditMode,

    Exec(String),
    Spawn(String),
}

fn str_to_command(s: &str) -> Option<Command> {
    match s {
        "quit" => Some(Command::Quit),

        "splash_up" => Some(Command::SplashUp),
        "splash_down" => Some(Command::SplashDown),
        "splash_open" => Some(Command::SplashOpen),

        "explorer_up" => Some(Command::ExplorerUp),
        "explorer_down" => Some(Command::ExplorerDown),
        "explorer_open" => Some(Command::ExplorerOpen),
        "explorer_sort" => Some(Command::ExplorerSort),
        "explorer_toggle" => Some(Command::ExplorerToggle),
        "explorer_new_untitled_note" => Some(Command::ExplorerNewUntitledNote),
        "explorer_new_untitled_folder" => Some(Command::ExplorerNewUntitledFolder),
        "explorer_toggle_outline" => Some(Command::ExplorerToggleOutline),
        "explorer_toggle_input_rename" => Some(Command::ExplorerToggleInputRename),
        "explorer_delete" => Some(Command::ExplorerDelete),
        "explorer_switch_pane_next" => Some(Command::ExplorerSwitchPaneNext),
        "explorer_hide_pane" => Some(Command::ExplorerHidePane),
        "explorer_expand_pane" => Some(Command::ExplorerExpandPane),
        "explorer_switch_pane_previous" => Some(Command::ExplorerSwitchPanePrevious),
        "explorer_scroll_up_one" => Some(Command::ExplorerScrollUpOne),
        "explorer_scroll_down_one" => Some(Command::ExplorerScrollDownOne),
        "explorer_scroll_up_half_page" => Some(Command::ExplorerScrollUpHalfPage),
        "explorer_scroll_down_half_page" => Some(Command::ExplorerScrollDownHalfPage),

        "input_modal_word_forward" => Some(Command::InputModalWordForward),
        "input_modal_word_backward" => Some(Command::InputModalWordBackward),
        "input_modal_left" => Some(Command::InputModalLeft),
        "input_modal_right" => Some(Command::InputModalRight),
        "input_modal_cancel" => Some(Command::InputModalCancel),
        "input_modal_accept" => Some(Command::InputModalAccept),
        "input_modal_edit_mode" => Some(Command::InputModalEditMode),

        "outline_up" => Some(Command::OutlineUp),
        "outline_down" => Some(Command::OutlineDown),
        "outline_select" => Some(Command::OutlineSelect),
        "outline_expand" => Some(Command::OutlineExpand),
        "outline_toggle" => Some(Command::OutlineToggle),
        "outline_toggle_explorer" => Some(Command::OutlineToggleExplorer),
        "outline_switch_pane_next" => Some(Command::OutlineSwitchPaneNext),
        "outline_switch_pane_previous" => Some(Command::OutlineSwitchPanePrevious),

        "help_modal_scroll_up_one" => Some(Command::HelpModalScrollUpOne),
        "help_modal_scroll_down_one" => Some(Command::HelpModalScrollDownOne),
        "help_modal_scroll_up_half_page" => Some(Command::HelpModalScrollUpHalfPage),
        "help_modal_scroll_down_half_page" => Some(Command::HelpModalScrollDownHalfPage),
        "help_modal_toggle" => Some(Command::HelpModalToggle),
        "help_modal_close" => Some(Command::HelpModalClose),

        "note_editor_scroll_up_one" => Some(Command::NoteEditorScrollUpOne),
        "note_editor_scroll_down_one" => Some(Command::NoteEditorScrollDownOne),
        "note_editor_scroll_up_half_page" => Some(Command::NoteEditorScrollUpHalfPage),
        "note_editor_scroll_down_half_page" => Some(Command::NoteEditorScrollDownHalfPage),
        "note_editor_switch_pane_next" => Some(Command::NoteEditorSwitchPaneNext),
        "note_editor_switch_pane_previous" => Some(Command::NoteEditorSwitchPanePrevious),
        "note_editor_toggle_explorer" => Some(Command::NoteEditorToggleExplorer),
        "note_editor_toggle_outline" => Some(Command::NoteEditorToggleOutline),
        "note_editor_cursor_up" => Some(Command::NoteEditorCursorUp),
        "note_editor_cursor_down" => Some(Command::NoteEditorCursorDown),
        "note_editor_cursor_screen_up" => Some(Command::NoteEditorCursorScreenUp),
        "note_editor_cursor_screen_down" => Some(Command::NoteEditorCursorScreenDown),
        "note_editor_scroll_to_top" => Some(Command::NoteEditorScrollToTop),
        "note_editor_scroll_to_bottom" => Some(Command::NoteEditorScrollToBottom),

        "explorer_scroll_to_top" => Some(Command::ExplorerScrollToTop),
        "explorer_scroll_to_bottom" => Some(Command::ExplorerScrollToBottom),

        "tab_next" => Some(Command::TabNext),
        "tab_previous" => Some(Command::TabPrevious),
        "tab_close" => Some(Command::TabClose),

        "note_editor_cursor_word_forward" => Some(Command::NoteEditorCursorWordForward),
        "note_editor_cursor_word_backward" => Some(Command::NoteEditorCursorWordBackward),
        "note_editor_set_edit_view" => Some(Command::NoteEditorSetEditView),
        "note_editor_toggle_view" => Some(Command::NoteEditorToggleView),
        "note_editor_set_read_view" => Some(Command::NoteEditorSetReadView),
        "note_editor_save" => Some(Command::NoteEditorSave),
        "note_editor_exit" => Some(Command::NoteEditorExit),
        "note_editor_cursor_left" => Some(Command::NoteEditorCursorLeft),
        "note_editor_cursor_right" => Some(Command::NoteEditorCursorRight),
        "note_editor_insert_mode" => Some(Command::NoteEditorInsertMode),
        "note_editor_append" => Some(Command::NoteEditorAppend),
        "note_editor_replace_char" => Some(Command::NoteEditorReplaceChar),
        "note_editor_visual_mode" => Some(Command::NoteEditorVisualMode),
        "note_editor_visual_line_mode" => Some(Command::NoteEditorVisualLineMode),
        "note_editor_delete" => Some(Command::NoteEditorDelete),
        "note_editor_change" => Some(Command::NoteEditorChange),
        "note_editor_yank" => Some(Command::NoteEditorYankOperator),
        "note_editor_delete_under_cursor" => Some(Command::NoteEditorDeleteUnderCursor),
        "note_editor_delete_to_line_end" => Some(Command::NoteEditorDeleteToLineEnd),
        "note_editor_change_to_line_end" => Some(Command::NoteEditorChangeToLineEnd),
        "note_editor_substitute_char" => Some(Command::NoteEditorSubstituteChar),
        "note_editor_paste_after" => Some(Command::NoteEditorPasteAfter),
        "note_editor_paste_before" => Some(Command::NoteEditorPasteBefore),
        "note_editor_undo" => Some(Command::NoteEditorUndo),
        "note_editor_redo" => Some(Command::NoteEditorRedo),
        "note_editor_cursor_line_start" => Some(Command::NoteEditorCursorLineStart),
        "note_editor_cursor_line_end" => Some(Command::NoteEditorCursorLineEnd),
        "note_editor_cursor_first_non_blank" => Some(Command::NoteEditorCursorFirstNonblank),
        "note_editor_cursor_word_end" => Some(Command::NoteEditorCursorWordEnd),
        "note_editor_cursor_word_forward_big" => Some(Command::NoteEditorCursorWordForwardBig),
        "note_editor_cursor_word_backward_big" => Some(Command::NoteEditorCursorWordBackwardBig),
        "note_editor_cursor_word_end_big" => Some(Command::NoteEditorCursorWordEndBig),
        "note_editor_paragraph_forward" => Some(Command::NoteEditorParagraphForward),
        "note_editor_paragraph_backward" => Some(Command::NoteEditorParagraphBackward),
        "note_editor_matching_pair" => Some(Command::NoteEditorMatchingPair),
        "note_editor_follow_link" => Some(Command::NoteEditorFollowLink),
        "note_editor_next_link" => Some(Command::NoteEditorNextLink),
        "note_editor_previous_link" => Some(Command::NoteEditorPreviousLink),
        "note_editor_cursor_doc_start" => Some(Command::NoteEditorCursorDocStart),
        "note_editor_cursor_doc_end" => Some(Command::NoteEditorCursorDocEnd),
        "note_editor_find_forward" => Some(Command::NoteEditorFindForward),
        "note_editor_find_backward" => Some(Command::NoteEditorFindBackward),
        "note_editor_till_forward" => Some(Command::NoteEditorTillForward),
        "note_editor_till_backward" => Some(Command::NoteEditorTillBackward),
        "note_editor_repeat_find" => Some(Command::NoteEditorRepeatFind),
        "note_editor_repeat_find_reverse" => Some(Command::NoteEditorRepeatFindReverse),

        "vault_selector_modal_up" => Some(Command::VaultSelectorModalUp),
        "vault_selector_modal_down" => Some(Command::VaultSelectorModalDown),
        "vault_selector_modal_close" => Some(Command::VaultSelectorModalClose),
        "vault_selector_modal_open" => Some(Command::VaultSelectorModalOpen),
        "vault_selector_modal_toggle" => Some(Command::VaultSelectorModalToggle),

        "search_toggle" => Some(Command::SearchToggle),

        "debug_log_toggle" => Some(Command::DebugLogToggle),
        "debug_log_close" => Some(Command::DebugLogClose),
        "debug_log_clear" => Some(Command::DebugLogClear),
        "debug_log_cycle_level" => Some(Command::DebugLogCycleLevel),
        "debug_log_scroll_up_one" => Some(Command::DebugLogScrollUpOne),
        "debug_log_scroll_down_one" => Some(Command::DebugLogScrollDownOne),
        "debug_log_scroll_up_half_page" => Some(Command::DebugLogScrollUpHalfPage),
        "debug_log_scroll_down_half_page" => Some(Command::DebugLogScrollDownHalfPage),

        "theme_selector_modal_up" => Some(Command::ThemeSelectorModalUp),
        "theme_selector_modal_down" => Some(Command::ThemeSelectorModalDown),
        "theme_selector_modal_close" => Some(Command::ThemeSelectorModalClose),
        "theme_selector_modal_open" => Some(Command::ThemeSelectorModalOpen),
        "theme_selector_modal_toggle" => Some(Command::ThemeSelectorModalToggle),

        // TODO: Remove deprecations in the next major version
        // Deprecated
        "note_editor_experimental_set_edit_mode" | "note_editor_experimental_set_edit_view" => {
            Some(Command::NoteEditorSetEditView)
        }
        // Deprecated
        "note_editor_experimental_set_read_mode" | "note_editor_experimental_set_read_view" => {
            Some(Command::NoteEditorSetReadView)
        }
        // Deprecated
        "note_editor_experimental_exit_mode" | "note_editor_experimental_exit" => {
            Some(Command::NoteEditorExit)
        }
        // Deprecated
        "note_editor_experimental_toggle_view" => Some(Command::NoteEditorToggleView),
        // Deprecated
        "note_editor_experimental_save" => Some(Command::NoteEditorSave),
        // Deprecated
        "note_editor_experimental_cursor_left" => Some(Command::NoteEditorCursorLeft),
        // Deprecated
        "note_editor_experimental_cursor_right" => Some(Command::NoteEditorCursorRight),
        // Deprecated
        "note_editor_experimental_cursor_word_forward" => {
            Some(Command::NoteEditorCursorWordForward)
        }
        // Deprecated
        "note_editor_experimental_cursor_word_backward" => {
            Some(Command::NoteEditorCursorWordBackward)
        }
        _ => None,
    }
}

impl<'de> Deserialize<'de> for Command {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;

        if let Some(command) = s
            .strip_prefix("exec:")
            .map(|command| Command::Exec(command.to_string()))
            .or(s
                .strip_prefix("spawn:")
                .map(|command| Command::Spawn(command.to_string())))
        {
            return Ok(command);
        }

        str_to_command(&s).ok_or(serde::de::Error::custom(format!(
            "{s} is not a valid command"
        )))
    }
}

impl From<Command> for Message<'_> {
    fn from(value: Command) -> Self {
        match value {
            Command::Quit => Message::Quit,

            Command::SplashUp => Message::Splash(splash_modal::Message::Up),
            Command::SplashDown => Message::Splash(splash_modal::Message::Down),
            Command::SplashOpen => Message::Splash(splash_modal::Message::Open),

            Command::ExplorerUp => Message::Explorer(explorer::Message::Up),
            Command::ExplorerDown => Message::Explorer(explorer::Message::Down),
            Command::ExplorerOpen => Message::Explorer(explorer::Message::Select),
            Command::ExplorerSort => Message::Explorer(explorer::Message::Sort),
            Command::ExplorerToggle => Message::Explorer(explorer::Message::Toggle),
            Command::ExplorerToggleOutline => Message::Explorer(explorer::Message::ToggleOutline),
            Command::ExplorerToggleInputRename => {
                Message::Explorer(explorer::Message::ToggleInputRename)
            }
            Command::ExplorerDelete => Message::Explorer(explorer::Message::Delete),
            Command::ExplorerHidePane => Message::Explorer(explorer::Message::HidePane),
            Command::ExplorerExpandPane => Message::Explorer(explorer::Message::ExpandPane),
            Command::ExplorerSwitchPaneNext => Message::Explorer(explorer::Message::SwitchPaneNext),
            Command::ExplorerSwitchPanePrevious => {
                Message::Explorer(explorer::Message::SwitchPanePrevious)
            }
            Command::ExplorerScrollUpOne => {
                Message::Explorer(explorer::Message::ScrollUp(ScrollAmount::One))
            }
            Command::ExplorerScrollDownOne => {
                Message::Explorer(explorer::Message::ScrollDown(ScrollAmount::One))
            }
            Command::ExplorerScrollUpHalfPage => {
                Message::Explorer(explorer::Message::ScrollUp(ScrollAmount::HalfPage))
            }
            Command::ExplorerScrollDownHalfPage => {
                Message::Explorer(explorer::Message::ScrollDown(ScrollAmount::HalfPage))
            }
            Command::ExplorerNewUntitledNote => Message::CreateUntitledNote,
            Command::ExplorerNewUntitledFolder => Message::CreateUntitledFolder,

            Command::InputModalEditMode => Message::Input(input::Message::EditMode),
            Command::InputModalAccept => Message::Input(input::Message::Accept),
            Command::InputModalCancel => Message::Input(input::Message::Cancel),
            Command::InputModalLeft => Message::Input(input::Message::CursorLeft),
            Command::InputModalRight => Message::Input(input::Message::CursorRight),
            Command::InputModalWordForward => Message::Input(input::Message::CursorWordForward),
            Command::InputModalWordBackward => Message::Input(input::Message::CursorWordBackward),

            Command::OutlineUp => Message::Outline(outline::Message::Up),
            Command::OutlineDown => Message::Outline(outline::Message::Down),
            Command::OutlineSelect => Message::Outline(outline::Message::Select),
            Command::OutlineExpand => Message::Outline(outline::Message::Expand),
            Command::OutlineToggle => Message::Outline(outline::Message::Toggle),
            Command::OutlineToggleExplorer => Message::Outline(outline::Message::ToggleExplorer),
            Command::OutlineSwitchPaneNext => Message::Outline(outline::Message::SwitchPaneNext),
            Command::OutlineSwitchPanePrevious => {
                Message::Outline(outline::Message::SwitchPanePrevious)
            }

            Command::HelpModalScrollUpOne => {
                Message::HelpModal(help_modal::Message::ScrollUp(ScrollAmount::One))
            }
            Command::HelpModalScrollDownOne => {
                Message::HelpModal(help_modal::Message::ScrollDown(ScrollAmount::One))
            }
            Command::HelpModalScrollUpHalfPage => {
                Message::HelpModal(help_modal::Message::ScrollUp(ScrollAmount::HalfPage))
            }
            Command::HelpModalScrollDownHalfPage => {
                Message::HelpModal(help_modal::Message::ScrollDown(ScrollAmount::HalfPage))
            }
            Command::HelpModalToggle => Message::HelpModal(help_modal::Message::Toggle),
            Command::HelpModalClose => Message::HelpModal(help_modal::Message::Close),

            Command::NoteEditorScrollUpOne => {
                Message::NoteEditor(note_editor::Message::ScrollUp(ScrollAmount::One))
            }
            Command::NoteEditorScrollDownOne => {
                Message::NoteEditor(note_editor::Message::ScrollDown(ScrollAmount::One))
            }
            Command::NoteEditorScrollUpHalfPage => {
                Message::NoteEditor(note_editor::Message::ScrollUp(ScrollAmount::HalfPage))
            }
            Command::NoteEditorScrollDownHalfPage => {
                Message::NoteEditor(note_editor::Message::ScrollDown(ScrollAmount::HalfPage))
            }
            Command::NoteEditorSwitchPaneNext => {
                Message::NoteEditor(note_editor::Message::SwitchPaneNext)
            }
            Command::NoteEditorSwitchPanePrevious => {
                Message::NoteEditor(note_editor::Message::SwitchPanePrevious)
            }
            Command::NoteEditorCursorUp => Message::NoteEditor(note_editor::Message::CursorUp),
            Command::NoteEditorCursorDown => Message::NoteEditor(note_editor::Message::CursorDown),
            Command::NoteEditorCursorScreenUp => {
                Message::NoteEditor(note_editor::Message::CursorScreenUp)
            }
            Command::NoteEditorCursorScreenDown => {
                Message::NoteEditor(note_editor::Message::CursorScreenDown)
            }
            Command::NoteEditorScrollToTop => {
                Message::NoteEditor(note_editor::Message::ScrollToTop)
            }
            Command::NoteEditorScrollToBottom => {
                Message::NoteEditor(note_editor::Message::ScrollToBottom)
            }
            Command::ExplorerScrollToTop => Message::Explorer(explorer::Message::ScrollToTop),
            Command::ExplorerScrollToBottom => Message::Explorer(explorer::Message::ScrollToBottom),

            Command::TabNext => Message::TabNext,
            Command::TabPrevious => Message::TabPrevious,
            Command::TabClose => Message::CloseTab,
            Command::NoteEditorToggleExplorer => {
                Message::NoteEditor(note_editor::Message::ToggleExplorer)
            }
            Command::NoteEditorToggleOutline => {
                Message::NoteEditor(note_editor::Message::ToggleOutline)
            }
            Command::NoteEditorToggleView => Message::NoteEditor(note_editor::Message::ToggleView),
            Command::NoteEditorSetEditView => Message::NoteEditor(note_editor::Message::EditView),
            Command::NoteEditorSetReadView => Message::NoteEditor(note_editor::Message::ReadView),
            Command::NoteEditorSave => Message::NoteEditor(note_editor::Message::Save),
            Command::NoteEditorExit => Message::NoteEditor(note_editor::Message::Exit),
            Command::NoteEditorCursorWordForward => {
                Message::NoteEditor(note_editor::Message::CursorWordForward)
            }
            Command::NoteEditorCursorWordBackward => {
                Message::NoteEditor(note_editor::Message::CursorWordBackward)
            }
            Command::NoteEditorCursorLeft => Message::NoteEditor(note_editor::Message::CursorLeft),
            Command::NoteEditorCursorRight => {
                Message::NoteEditor(note_editor::Message::CursorRight)
            }
            Command::NoteEditorInsertMode => Message::NoteEditor(note_editor::Message::InsertMode),
            Command::NoteEditorAppend => Message::NoteEditor(note_editor::Message::Append),
            Command::NoteEditorReplaceChar => {
                Message::NoteEditor(note_editor::Message::ReplaceChar)
            }
            Command::NoteEditorVisualMode => Message::NoteEditor(note_editor::Message::VisualMode),
            Command::NoteEditorVisualLineMode => {
                Message::NoteEditor(note_editor::Message::VisualLineMode)
            }
            Command::NoteEditorDelete => {
                Message::NoteEditor(note_editor::Message::Operator(Operator::Delete))
            }
            Command::NoteEditorChange => {
                Message::NoteEditor(note_editor::Message::Operator(Operator::Change))
            }
            Command::NoteEditorYankOperator => {
                Message::NoteEditor(note_editor::Message::Operator(Operator::Yank))
            }
            Command::NoteEditorDeleteUnderCursor => {
                Message::NoteEditor(note_editor::Message::DeleteUnderCursor)
            }
            Command::NoteEditorDeleteToLineEnd => {
                Message::NoteEditor(note_editor::Message::DeleteToLineEnd)
            }
            Command::NoteEditorChangeToLineEnd => {
                Message::NoteEditor(note_editor::Message::ChangeToLineEnd)
            }
            Command::NoteEditorSubstituteChar => {
                Message::NoteEditor(note_editor::Message::SubstituteChar)
            }
            Command::NoteEditorPasteAfter => Message::NoteEditor(note_editor::Message::PasteAfter),
            Command::NoteEditorPasteBefore => {
                Message::NoteEditor(note_editor::Message::PasteBefore)
            }
            Command::NoteEditorUndo => Message::NoteEditor(note_editor::Message::Undo),
            Command::NoteEditorRedo => Message::NoteEditor(note_editor::Message::Redo),
            Command::NoteEditorCursorLineStart => {
                Message::NoteEditor(note_editor::Message::CursorLineStart)
            }
            Command::NoteEditorCursorLineEnd => {
                Message::NoteEditor(note_editor::Message::CursorLineEnd)
            }
            Command::NoteEditorCursorFirstNonblank => {
                Message::NoteEditor(note_editor::Message::CursorFirstNonblank)
            }
            Command::NoteEditorCursorWordEnd => {
                Message::NoteEditor(note_editor::Message::CursorWordEnd)
            }
            Command::NoteEditorCursorWordForwardBig => {
                Message::NoteEditor(note_editor::Message::CursorWordForwardBig)
            }
            Command::NoteEditorCursorWordBackwardBig => {
                Message::NoteEditor(note_editor::Message::CursorWordBackwardBig)
            }
            Command::NoteEditorCursorWordEndBig => {
                Message::NoteEditor(note_editor::Message::CursorWordEndBig)
            }
            Command::NoteEditorParagraphForward => {
                Message::NoteEditor(note_editor::Message::ParagraphForward)
            }
            Command::NoteEditorParagraphBackward => {
                Message::NoteEditor(note_editor::Message::ParagraphBackward)
            }
            Command::NoteEditorMatchingPair => {
                Message::NoteEditor(note_editor::Message::MatchingPair)
            }
            Command::NoteEditorFollowLink => Message::NoteEditor(note_editor::Message::FollowLink),
            Command::NoteEditorNextLink => Message::NoteEditor(note_editor::Message::NextLink),
            Command::NoteEditorPreviousLink => {
                Message::NoteEditor(note_editor::Message::PreviousLink)
            }
            Command::NoteEditorCursorDocStart => {
                Message::NoteEditor(note_editor::Message::CursorDocStart)
            }
            Command::NoteEditorCursorDocEnd => {
                Message::NoteEditor(note_editor::Message::CursorDocEnd)
            }
            Command::NoteEditorFindForward => Message::NoteEditor(note_editor::Message::FindChar {
                direction: Direction::Forward,
                till: false,
            }),
            Command::NoteEditorFindBackward => {
                Message::NoteEditor(note_editor::Message::FindChar {
                    direction: Direction::Backward,
                    till: false,
                })
            }
            Command::NoteEditorTillForward => Message::NoteEditor(note_editor::Message::FindChar {
                direction: Direction::Forward,
                till: true,
            }),
            Command::NoteEditorTillBackward => {
                Message::NoteEditor(note_editor::Message::FindChar {
                    direction: Direction::Backward,
                    till: true,
                })
            }
            Command::NoteEditorRepeatFind => {
                Message::NoteEditor(note_editor::Message::RepeatFind { reverse: false })
            }
            Command::NoteEditorRepeatFindReverse => {
                Message::NoteEditor(note_editor::Message::RepeatFind { reverse: true })
            }

            Command::VaultSelectorModalClose => {
                Message::VaultSelectorModal(vault_selector_modal::Message::Close)
            }
            Command::VaultSelectorModalToggle => {
                Message::VaultSelectorModal(vault_selector_modal::Message::Toggle)
            }
            Command::VaultSelectorModalUp => {
                Message::VaultSelectorModal(vault_selector_modal::Message::Up)
            }
            Command::VaultSelectorModalDown => {
                Message::VaultSelectorModal(vault_selector_modal::Message::Down)
            }
            Command::VaultSelectorModalOpen => {
                Message::VaultSelectorModal(vault_selector_modal::Message::Select)
            }

            Command::SearchToggle => Message::Search(search::Message::Toggle),

            Command::DebugLogToggle => Message::DebugLog(debug_log::Message::Toggle),
            Command::DebugLogClose => Message::DebugLog(debug_log::Message::Close),
            Command::DebugLogClear => Message::DebugLog(debug_log::Message::Clear),
            Command::DebugLogCycleLevel => Message::DebugLog(debug_log::Message::CycleLevel),
            Command::DebugLogScrollUpOne => {
                Message::DebugLog(debug_log::Message::ScrollUp(ScrollAmount::One))
            }
            Command::DebugLogScrollDownOne => {
                Message::DebugLog(debug_log::Message::ScrollDown(ScrollAmount::One))
            }
            Command::DebugLogScrollUpHalfPage => {
                Message::DebugLog(debug_log::Message::ScrollUp(ScrollAmount::HalfPage))
            }
            Command::DebugLogScrollDownHalfPage => {
                Message::DebugLog(debug_log::Message::ScrollDown(ScrollAmount::HalfPage))
            }
            Command::ThemeSelectorModalClose => {
                Message::ThemeSelectorModal(theme_selector_modal::Message::Close)
            }
            Command::ThemeSelectorModalToggle => {
                Message::ThemeSelectorModal(theme_selector_modal::Message::Toggle)
            }
            Command::ThemeSelectorModalUp => {
                Message::ThemeSelectorModal(theme_selector_modal::Message::Up)
            }
            Command::ThemeSelectorModalDown => {
                Message::ThemeSelectorModal(theme_selector_modal::Message::Down)
            }
            Command::ThemeSelectorModalOpen => {
                Message::ThemeSelectorModal(theme_selector_modal::Message::Select)
            }

            Command::Exec(command) => Message::Exec(command),
            Command::Spawn(command) => Message::Spawn(command),
        }
    }
}

pub fn run_command<'a>(
    command: String,
    vault_name: &str,
    note_name: &str,
    note_path: &str,
    mut callback: impl FnMut(&str, &[&str]) -> Option<Message<'a>>,
) -> Option<Message<'a>> {
    let expanded = command
        .replace_var("%vault", vault_name)
        // Order matters, otherwise all mentions of %note_path would be replaced with %note value
        .replace_var("%note_path", note_path)
        .replace_var("%note", note_name);

    let args = expanded.split_whitespace().collect::<Vec<_>>();

    match args.as_slice() {
        [command, args @ ..] => callback(command, args),
        [] => None,
    }
}

pub fn sync_command<'a>(
    terminal: &mut DefaultTerminal,
    command: String,
    vault_name: &str,
    note_name: &str,
    note_path: &str,
) -> Option<Message<'a>> {
    fn enter_alternate_screen(terminal: &mut DefaultTerminal) -> Result<(), std::io::Error> {
        disable_raw_mode()?;
        stdout().execute(LeaveAlternateScreen)?;
        stdout().execute(EnterAlternateScreen)?;
        enable_raw_mode()?;
        terminal.clear()
    }

    run_command(
        command,
        vault_name,
        note_name,
        note_path,
        |command, args| {
            if let Err(error) = process::Command::new(command).arg(args.join(" ")).status() {
                error!(?error, command, "exec command failed");
                return None;
            }
            enter_alternate_screen(terminal)
                .map(|_| Message::Explorer(explorer::Message::Select))
                .ok()
        },
    )
}

pub fn spawn_command<'a>(
    command: String,
    vault_name: &str,
    note_name: &str,
    note_path: &str,
) -> Option<Message<'a>> {
    run_command(
        command,
        vault_name,
        note_name,
        note_path,
        |command, args| {
            if let Err(error) = process::Command::new(command).arg(args.join(" ")).spawn() {
                error!(?error, command, "spawn command failed");
            }
            None
        },
    )
}

/// Opens a URL with the platform's default handler. Returns an error toast when
/// the opener cannot be launched. Failures after launch arrive later through
/// `failures`.
pub fn open_url<'a>(url: &str, failures: &OpenerFailures) -> Option<Message<'a>> {
    let (opener, args): (&str, &[&str]) = {
        if cfg!(target_os = "macos") {
            ("open", &[])
        } else if cfg!(target_os = "windows") {
            ("cmd", &["/C", "start", ""])
        } else {
            ("xdg-open", &[])
        }
    };

    let mut command = process::Command::new(opener);
    command.args(args).arg(url);

    match quiet_spawn(command) {
        Ok((child, stderr)) => {
            let failures = failures.clone();
            let url = url.to_string();
            thread::spawn(move || {
                if let Some(failure) = opener_failure(child, stderr) {
                    error!(failure, url, "url opener failed");
                    failures.push(failure);
                }
            });
            None
        }
        Err(error) => {
            error!(?error, url, "failed to open url");
            Some(Message::Toast(toast::Message::Create(toast::Toast::error(
                "Failed to open link",
                Duration::from_secs(2),
            ))))
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct OpenerFailures(Arc<Mutex<Vec<String>>>);

impl OpenerFailures {
    fn push(&self, failure: String) {
        if let Ok(mut failures) = self.0.lock() {
            failures.push(failure);
        }
    }

    pub fn drain(&self) -> Vec<String> {
        self.0
            .lock()
            .map(|mut failures| std::mem::take(&mut *failures))
            .unwrap_or_default()
    }
}

pub fn opener_failure_toast<'a>(failure: &str) -> Message<'a> {
    Message::Toast(toast::Message::Create(toast::Toast::error(
        &format!("Failed to open link: {failure}"),
        Duration::from_secs(4),
    )))
}

const STDERR_LIMIT: u64 = 64 * 1024;

/// Sends stderr to an anonymous file, not a pipe. A handler that the opener
/// starts inherits stderr and can outlive both the opener and Basalt; with a
/// pipe it would hold the reader until it exits and get SIGPIPE after Basalt
/// quits.
fn quiet_spawn(mut command: process::Command) -> io::Result<(process::Child, File)> {
    let stderr = tempfile::tempfile()?;
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr.try_clone()?)
        .spawn()?;
    Ok((child, stderr))
}

fn opener_failure(mut child: process::Child, stderr: File) -> Option<String> {
    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => return Some(error.to_string()),
    };
    if status.success() {
        return None;
    }
    let stderr = read_head(stderr).unwrap_or_default();
    let stderr = String::from_utf8_lossy(&stderr);
    let last_line = stderr.lines().map(str::trim).rfind(|line| !line.is_empty());
    Some(last_line.map_or_else(|| status.to_string(), str::to_string))
}

fn read_head(mut file: File) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(STDERR_LIMIT).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(all(test, unix))]
mod opener_tests {
    use super::*;

    fn run(script: &str) -> Option<String> {
        let mut command = process::Command::new("sh");
        command.args(["-c", script]);
        let (child, stderr) = quiet_spawn(command).unwrap();
        opener_failure(child, stderr)
    }

    #[test]
    fn a_successful_opener_reports_nothing() {
        assert_eq!(run("echo noise; echo more noise >&2"), None);
    }

    #[test]
    fn a_failing_opener_reports_its_last_error_line() {
        assert_eq!(
            run("echo 'www-browser: not found' >&2; echo 'elinks: not found' >&2; echo; exit 3"),
            Some("elinks: not found".to_string())
        );
    }

    #[test]
    fn a_silent_failure_reports_the_exit_status() {
        assert_eq!(run("exit 4"), Some("exit status: 4".to_string()));
    }

    #[test]
    fn a_background_child_does_not_delay_the_report() {
        let start = std::time::Instant::now();

        assert_eq!(
            run("sleep 10 & echo 'no handler' >&2; exit 1"),
            Some("no handler".to_string())
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn failures_drain_once() {
        let failures = OpenerFailures::default();
        failures.clone().push("boom".to_string());

        assert_eq!(failures.drain(), ["boom"]);
        assert!(failures.drain().is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn experimental_editor_commands_alias_the_editor_commands() {
        [
            ("set_edit_view", Command::NoteEditorSetEditView),
            ("toggle_view", Command::NoteEditorToggleView),
            ("set_read_view", Command::NoteEditorSetReadView),
            ("save", Command::NoteEditorSave),
            ("exit", Command::NoteEditorExit),
            ("cursor_left", Command::NoteEditorCursorLeft),
            ("cursor_right", Command::NoteEditorCursorRight),
            ("cursor_word_forward", Command::NoteEditorCursorWordForward),
            (
                "cursor_word_backward",
                Command::NoteEditorCursorWordBackward,
            ),
        ]
        .into_iter()
        .for_each(|(name, command)| {
            assert_eq!(
                str_to_command(&format!("note_editor_{name}")),
                Some(command.clone())
            );
            assert_eq!(
                str_to_command(&format!("note_editor_experimental_{name}")),
                Some(command)
            );
        });
    }
}

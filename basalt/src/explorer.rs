mod item;
mod state;

use basalt_core::obsidian::directory::Directory;
pub use item::Item;
use ratatui::layout::Position;
use ratatui::layout::Size;
use ratatui::widgets::Borders;
pub use state::ExplorerState;
pub use state::Sort;
pub use state::Visibility;

use std::{marker::PhantomData, path::PathBuf, time::Duration};

use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, List, ListItem, StatefulWidget},
};

use crate::app::{
    calc_scroll_amount, ActivePane, Message as AppMessage, ScrollAmount, SelectedNote,
};
use crate::config::{Symbols, Theme};
use crate::input;
use crate::input::InputModalConfig;
use crate::outline;
use crate::toast::{self, Toast};

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Up,
    Down,
    Open,
    Select,
    Sort,
    Toggle,
    ToggleOutline,
    ToggleInputRename,
    Delete,
    HidePane,
    ExpandPane,
    SwitchPaneNext,
    SwitchPanePrevious,
    ScrollUp(ScrollAmount),
    ScrollDown(ScrollAmount),
    ScrollToTop,
    ScrollToBottom,
}

pub fn update<'a>(
    message: &Message,
    screen_size: Size,
    state: &mut ExplorerState,
) -> Option<AppMessage<'a>> {
    match message {
        Message::Up => state.previous(1),
        Message::Down => state.next(1),
        Message::Sort => state.sort(),
        Message::Toggle => state.toggle(),
        Message::HidePane => state.hide_pane(),
        Message::ExpandPane => state.expand_pane(),
        Message::SwitchPaneNext => {
            state.set_active(false);
            return Some(AppMessage::SetActivePane(ActivePane::NoteEditor));
        }
        Message::SwitchPanePrevious => {
            state.set_active(false);
            return Some(AppMessage::SetActivePane(ActivePane::Outline));
        }
        Message::ScrollUp(scroll_amount) => {
            state.previous(calc_scroll_amount(scroll_amount, screen_size.height.into()));
        }
        Message::ScrollDown(scroll_amount) => {
            state.next(calc_scroll_amount(scroll_amount, screen_size.height.into()));
        }
        Message::ScrollToTop => {
            state.previous(usize::MAX);
        }
        Message::ScrollToBottom => {
            state.next(usize::MAX);
        }
        Message::ToggleOutline => {
            return Some(AppMessage::Outline(outline::Message::Toggle));
        }
        Message::ToggleInputRename => {
            if let Some(current_item) = state.current_item() {
                let selected_index = state.list_state.selected().unwrap_or(0);
                let (label, input, callback) = match current_item {
                    Item::File { note, .. } => {
                        let input = note.name();
                        ("Rename", input, input::Callback::RenameNote(note.clone()))
                    }
                    Item::Directory { name, path, .. } => (
                        "Rename Directory",
                        name.as_str(),
                        input::Callback::RenameDir(Directory::new(name, path)),
                    ),
                };
                return Some(AppMessage::Input(input::Message::Open(InputModalConfig {
                    // Offset of 2 is used to move the area two rows down so that the original row is visible.
                    position: Position::from((
                        2 + (current_item.depth() * 2) as u16,
                        (selected_index + 2).saturating_sub(state.list_state.offset()) as u16,
                    )),
                    label: label.to_string(),
                    initial_input: input.to_string(),
                    callback,
                })));
            }
        }
        Message::Delete => {
            return match state.current_item()? {
                Item::File { note, .. } => Some(AppMessage::DeleteNote(note.clone())),
                Item::Directory { .. } => Some(AppMessage::Toast(toast::Message::Create(
                    Toast::info("Only notes can be deleted", Duration::from_secs(2)),
                ))),
            };
        }
        Message::Open => {
            if state.open().is_some_and(|v| v) {
                let note = state.selected_note.as_ref()?;
                return Some(AppMessage::SelectNote(SelectedNote::from(note)));
            }
        }
        Message::Select => {
            if state.select() {
                let note = state.selected_note.as_ref()?;
                return Some(AppMessage::SelectNote(SelectedNote::from(note)));
            }
        }
    };

    None
}

#[derive(Default)]
pub struct Explorer<'a> {
    _lifetime: PhantomData<&'a ()>,
}

impl Explorer<'_> {
    pub fn new() -> Self {
        Self {
            _lifetime: PhantomData::<&()>,
        }
    }

    fn list_item<'a>(
        symbols: &'a Symbols,
        theme: &'a Theme,
        selected_path: Option<PathBuf>,
        is_open: bool,
    ) -> impl Fn(&'a (Item, usize)) -> ListItem<'a> {
        move |(item, depth)| {
            let indentation = if *depth > 0 {
                Span::raw(format!("{} ", symbols.tree_indent).repeat(*depth)).black()
            } else {
                Span::raw("  ".repeat(*depth)).black()
            };
            match item {
                Item::File { note, .. } => {
                    let name = note.name();
                    let path = note.path();

                    let is_selected = selected_path
                        .as_ref()
                        .is_some_and(|selected| selected == path);
                    ListItem::new(Line::from(match (is_open, is_selected) {
                        (true, true) => [
                            indentation,
                            format!("{} ", symbols.selected).into(),
                            name.bold().underlined(),
                        ]
                        .to_vec(),
                        (true, false) => [
                            indentation,
                            format!("{} ", symbols.unselected).fg(theme.muted),
                            name.into(),
                        ]
                        .to_vec(),
                        (false, true) => [symbols.selected.clone().into()].to_vec(),
                        (false, false) => [symbols.unselected.clone().fg(theme.muted)].to_vec(),
                    }))
                }
                Item::Directory { expanded, name, .. } => {
                    let folder = Span::styled(name.as_str(), theme.folder.to_style());
                    ListItem::new(Line::from(match (is_open, expanded) {
                        (true, true) => [
                            indentation,
                            format!("{} ", symbols.tree_expanded).fg(theme.muted),
                            folder,
                        ]
                        .to_vec(),
                        (true, false) => [
                            indentation,
                            format!("{} ", symbols.tree_collapsed).fg(theme.muted),
                            folder,
                        ]
                        .to_vec(),
                        (false, true) => {
                            [symbols.folder_expanded_collapsed.clone().fg(theme.muted)].to_vec()
                        }
                        (false, false) => {
                            [symbols.folder_collapsed_collapsed.clone().fg(theme.muted)].to_vec()
                        }
                    }))
                }
            }
        }
    }
}

impl<'a> StatefulWidget for Explorer<'a> {
    type State = ExplorerState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        let active = state.active;
        let pane = state.theme.explorer;
        let fallback = if active {
            state.symbols.border_active
        } else {
            state.symbols.border_inactive
        }
        .into();
        let border_line = pane.border_line(fallback);

        let border_set = match (border_line.is_some(), state.is_open()) {
            (false, _) => Borders::NONE,
            (true, true) => pane.border_edges.to_borders(),
            (true, false) => pane.collapsed_borders(Borders::LEFT | Borders::TOP | Borders::BOTTOM),
        };

        let mut block = Block::new()
            .borders(border_set)
            .style(Style::new().fg(state.theme.text).bg(pane.background))
            .border_style(Style::new().fg(pane.border(active)))
            .title_style(Style::default().italic().bold());
        if let Some(line) = border_line {
            block = block.border_type(line);
        }

        let Rect { height, .. } = block.inner(area);
        state.update_offset_mut(height.into());

        let sort_symbol = match state.sort {
            Sort::Asc => &state.symbols.sort_asc,
            Sort::Desc => &state.symbols.sort_desc,
        };

        let items: Vec<ListItem> = state
            .flat_items
            .iter()
            .map(Self::list_item(
                &state.symbols,
                &state.theme,
                state.selected_path(),
                state.is_open(),
            ))
            .collect();

        if state.is_open() {
            List::new(items)
                .block(
                    block
                        .title(format!(
                            "{} {} ",
                            if state.visibility == Visibility::FullWidth {
                                format!(" {} ", state.symbols.pane_full)
                            } else {
                                String::default()
                            },
                            state.title
                        ))
                        .title(
                            Line::from(vec![
                                " ".into(),
                                sort_symbol.into(),
                                format!(" {} ", state.symbols.pane_close).into(),
                            ])
                            .alignment(Alignment::Right),
                        ),
                )
                .highlight_style(Style::new().reversed().fg(state.theme.muted))
                .highlight_symbol(" ")
                .render(area, buf, &mut state.list_state);
        } else {
            let layout = Layout::horizontal([Constraint::Length(5)]).split(area);

            List::new(items)
                .block(block.title(format!(" {} ", state.symbols.pane_open)))
                .highlight_style(Style::new().reversed().fg(state.theme.muted))
                .highlight_symbol(" ")
                .render(layout[0], buf, &mut state.list_state);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use basalt_core::obsidian::{Note, VaultEntry};
    use insta::assert_snapshot;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn delete_targets_the_note_under_the_cursor() {
        let note = |name: &str| Note::new_unchecked(name, Path::new(&format!("{name}.md")));
        let entries = vec![VaultEntry::File(note("a")), VaultEntry::File(note("b"))];
        let mut state = ExplorerState::new("Test", entries, &Symbols::unicode());
        state.select();
        state.next(1);

        let message = update(&Message::Delete, Size::new(80, 20), &mut state);

        assert_eq!(message, Some(AppMessage::DeleteNote(note("b"))));
    }

    #[test]
    fn delete_leaves_directories_alone() {
        let entries = vec![VaultEntry::Directory {
            name: "dir".into(),
            path: "dir".into(),
            entries: vec![],
        }];
        let mut state = ExplorerState::new("Test", entries, &Symbols::unicode());

        let message = update(&Message::Delete, Size::new(80, 20), &mut state);

        assert!(matches!(message, Some(AppMessage::Toast(_))));
    }

    #[test]
    fn test_toggle_input_rename_position_accounts_for_scroll_offset() {
        let items: Vec<VaultEntry> = (0..30)
            .map(|i| {
                VaultEntry::File(Note::new_unchecked(
                    &format!("Note_{i}"),
                    Path::new(&format!("Note_{i}.md")),
                ))
            })
            .collect();

        let mut state = ExplorerState::new("Test", items, &Symbols::unicode());
        state.next(25);

        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| Explorer::default().render(frame.area(), frame.buffer_mut(), &mut state))
            .unwrap();

        let offset = state.list_state.offset();
        assert!(offset > 0, "offset should be non-zero after scrolling");

        let selected = state.list_state.selected().unwrap();
        let result = update(&Message::ToggleInputRename, Size::new(80, 20), &mut state);
        let expected_y = (selected + 2).saturating_sub(offset) as u16;

        match result {
            Some(AppMessage::Input(input::Message::Open(config))) => {
                assert_eq!(config.position, Position::from((2, expected_y)));
            }
            other => panic!("Expected AppMessage::Input(Open(..)), got: {other:?}"),
        }
    }

    #[test]
    fn test_render_entries() {
        let tests = [
            [].to_vec(),
            [
                VaultEntry::File(Note::new_unchecked("Test", Path::new("Test.md"))),
                VaultEntry::File(Note::new_unchecked("Andesite", Path::new("Andesite.md"))),
            ]
            .to_vec(),
            [VaultEntry::Directory {
                name: "TestDir".into(),
                path: "TestDir".into(),
                entries: vec![],
            }]
            .to_vec(),
            [VaultEntry::Directory {
                name: "TestDir".into(),
                path: "TestDir".into(),
                entries: vec![
                    VaultEntry::File(Note::new_unchecked("Andesite", Path::new("Andesite.md"))),
                    VaultEntry::Directory {
                        name: "Notes".into(),
                        path: "TestDir/Notes".into(),
                        entries: vec![VaultEntry::File(Note::new_unchecked(
                            "Pathing",
                            Path::new("TestDir/Notes/Pathing.md"),
                        ))],
                    },
                    VaultEntry::Directory {
                        name: "Amber Specs".into(),
                        path: "TestDir/Amber Specs".into(),
                        entries: vec![VaultEntry::File(Note::new_unchecked(
                            "Spec_01",
                            Path::new("TestDir/Amber Specs/Spec_01.md"),
                        ))],
                    },
                ],
            }]
            .to_vec(),
        ];

        let mut terminal = Terminal::new(TestBackend::new(30, 10)).unwrap();

        tests.into_iter().for_each(|items| {
            _ = terminal.clear();
            let mut state = ExplorerState::new("Test", items, &Symbols::unicode());
            state.select();
            state.sort();

            terminal
                .draw(|frame| {
                    Explorer::default().render(frame.area(), frame.buffer_mut(), &mut state)
                })
                .unwrap();
            assert_snapshot!(terminal.backend());
        });
    }
}

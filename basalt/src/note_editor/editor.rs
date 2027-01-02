use std::{marker::PhantomData, ops::Range};

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{
        Block, Borders, Padding, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
        StatefulWidget, Widget,
    },
};
use unicode_width::UnicodeWidthChar;

use crate::{
    config::{LineNumbers, Theme},
    note_editor::{
        cursor::CursorMode, state::NoteEditorState, viewport::Viewport,
        virtual_document::VirtualLine,
    },
};

const SELECTION_STYLE: Style = Style::new().reversed();
const YANK_FLASH_STYLE: Style = Style::new().bg(Color::LightCyan);

fn render_highlight(
    buf: &mut Buffer,
    inner_area: Rect,
    viewport: &Viewport,
    meta: &[VirtualLine],
    doc: &[VirtualLine],
    range: &Range<usize>,
    style: Style,
) {
    let meta_len = meta.len();
    let viewport_top = viewport.top() as usize;
    let horizontal_scroll = viewport.left();

    let paint = |buf: &mut Buffer, col: u16, y: u16, width: u16| {
        if col >= horizontal_scroll {
            let cell = Rect::new(inner_area.x + col - horizontal_scroll, y, width.max(1), 1)
                .intersection(inner_area);
            buf.set_style(cell, style);
        }
    };

    meta.iter()
        .chain(doc.iter())
        .enumerate()
        .skip(viewport_top)
        .take(inner_area.height as usize)
        .filter(|(idx, _)| *idx >= meta_len)
        .for_each(|(idx, line)| {
            let y = inner_area.y + (idx - viewport_top) as u16;
            let spans = line.virtual_spans();
            let mut col = 0u16;

            for (i, span) in spans.iter().enumerate() {
                match span.source_range() {
                    Some(source_range) => {
                        span.char_indices().fold(col, |col, (byte_idx, ch)| {
                            let width = ch.width().unwrap_or(0) as u16;
                            if range.contains(&(source_range.start + byte_idx)) {
                                paint(buf, col, y, width);
                            }
                            col + width
                        });
                    }
                    // A synthetic span (rendered list marker, prefix, quote glyph)
                    // stands in for source it does not carry. Highlight it when the
                    // content it precedes is selected, so a selected line's marker
                    // is not left blank.
                    None => {
                        let precedes_selection = spans[i + 1..]
                            .iter()
                            .find_map(|span| span.source_range())
                            .is_some_and(|next| range.contains(&next.start));
                        if precedes_selection {
                            paint(buf, col, y, span.width() as u16);
                        }
                    }
                }
                col += span.width() as u16;
            }
        });
}

fn render_line_highlight(
    buf: &mut Buffer,
    inner_area: Rect,
    viewport: &Viewport,
    meta: &[VirtualLine],
    doc: &[VirtualLine],
    range: &Range<usize>,
    bg: Color,
) {
    let meta_len = meta.len();
    let viewport_top = viewport.top() as usize;
    let style = Style::new().bg(bg);
    // The next logical line starts past `range.end`, so an inclusive test on a
    // row's source start also catches the one row of an empty line.
    let line_span = range.start..=range.end;
    let starts_in_line = |line: &&VirtualLine| {
        line.source_range()
            .is_some_and(|source| line_span.contains(&source.start))
    };

    meta.iter()
        .chain(doc.iter())
        .enumerate()
        .skip(viewport_top)
        .take(inner_area.height as usize)
        .filter(|(idx, line)| *idx >= meta_len && starts_in_line(line))
        .for_each(|(idx, _)| {
            let y = inner_area.y + (idx - viewport_top) as u16;
            buf.set_style(Rect::new(inner_area.x, y, inner_area.width, 1), style);
        });
}

fn gutter_numbers(doc: &[VirtualLine], content: &str) -> Vec<Option<usize>> {
    let bytes = content.as_bytes();
    let mut scanned_offset = 0;
    let mut scanned_lines = 0;
    let mut line_at = |offset: usize| {
        if let Some(slice) = bytes.get(scanned_offset..offset) {
            scanned_lines += slice.iter().filter(|&&byte| byte == b'\n').count();
            scanned_offset = offset;
        }
        scanned_lines
    };

    fn drain_gap(
        numbers: &mut [Option<usize>],
        gap: &mut Vec<usize>,
        covered: Option<usize>,
        upto: usize,
    ) {
        let first_blank = covered.map_or(0, |line| line + 1);
        let take = upto.saturating_sub(first_blank).min(gap.len());
        let base = upto - take;
        for (offset, &row) in gap[gap.len() - take..].iter().enumerate() {
            numbers[row] = Some(base + offset);
        }
        gap.clear();
    }

    let mut numbers = vec![None; doc.len()];
    let mut gap: Vec<usize> = Vec::new();
    let mut covered: Option<usize> = None;

    for (row, line) in doc.iter().enumerate() {
        match line.source_range() {
            Some(range) => {
                let first = line_at(range.start);
                if covered.is_none_or(|line| first > line) {
                    drain_gap(&mut numbers, &mut gap, covered, first);
                    numbers[row] = Some(first);
                }
                let last = line_at(range.end.saturating_sub(1).max(range.start));
                covered = Some(covered.map_or(last, |line| line.max(last)));
            }
            None => gap.push(row),
        }
    }
    drain_gap(&mut numbers, &mut gap, covered, line_at(content.len()) + 1);
    numbers
}

#[allow(clippy::too_many_arguments)]
fn render_gutter(
    buf: &mut Buffer,
    area: Rect,
    meta_len: usize,
    doc: &[VirtualLine],
    viewport_top: usize,
    content: &str,
    cursor_offset: usize,
    line_numbers: LineNumbers,
    theme: &Theme,
) {
    let number_width = match line_numbers {
        LineNumbers::Both => area.width.saturating_sub(2) / 2,
        _ => area.width.saturating_sub(1),
    } as usize;
    let numbers = gutter_numbers(doc, content);
    let cursor_line = content.as_bytes().get(..cursor_offset).map_or(0, |slice| {
        slice.iter().filter(|&&byte| byte == b'\n').count()
    });

    (0..meta_len + doc.len())
        .skip(viewport_top)
        .take(area.height as usize)
        .filter_map(|index| {
            let source_line = index.checked_sub(meta_len).and_then(|row| numbers[row])?;
            Some((index, source_line))
        })
        .for_each(|(index, source_line)| {
            let y = area.y + (index - viewport_top) as u16;
            let current = source_line == cursor_line;
            let distance = source_line.abs_diff(cursor_line);
            let text = match (line_numbers, current) {
                (LineNumbers::Both, true) => {
                    format!("{:>number_width$} {:number_width$} ", source_line + 1, "")
                }
                (LineNumbers::Both, false) => {
                    format!(
                        "{:>number_width$} {distance:>number_width$} ",
                        source_line + 1
                    )
                }
                (LineNumbers::Relative, false) => format!("{distance:>number_width$} "),
                _ => format!("{:>number_width$} ", source_line + 1),
            };
            let color = if current { theme.text } else { theme.muted };
            buf.set_stringn(area.x, y, text, area.width as usize, Style::new().fg(color));
        });
}

#[derive(Default)]
pub struct NoteEditor<'a>(pub PhantomData<&'a ()>);

fn editor_block(state: &NoteEditorState) -> Block<'static> {
    let theme = state.theme();
    let active = state.active();
    let pane = theme.note_editor;
    let fallback = if active {
        state.symbols.border_active
    } else {
        state.symbols.border_inactive
    }
    .into();
    let border_line = pane.border_line(fallback);

    // The editor mode is shown in the status bar and the modified marker in the
    // tab, so the border only carries the pending-keys hint (which-key), and
    // only while keys are pending, keeping a clean note's border unbroken.
    let pending = state.pending_hint();
    let footer: Vec<Span> = if pending.is_empty() {
        Vec::new()
    } else {
        vec![format!(" {pending} ").fg(theme.accent).bold()]
    };

    let mut block = Block::new()
        .borders(if border_line.is_some() {
            pane.border_edges.to_borders()
        } else {
            Borders::NONE
        })
        .style(Style::new().fg(theme.text).bg(pane.background))
        .border_style(Style::new().fg(pane.border(active)))
        .title_bottom(footer)
        .padding(Padding::horizontal(1));

    if let Some(line) = border_line {
        block = block.border_type(line);
    }
    block
}

pub fn text_area(state: &NoteEditorState, area: Rect) -> Rect {
    beside_gutter(editor_block(state).inner(area), state.gutter_width())
}

fn beside_gutter(inner_area: Rect, gutter_width: u16) -> Rect {
    Rect {
        x: inner_area.x + gutter_width,
        width: inner_area.width.saturating_sub(gutter_width),
        ..inner_area
    }
}

impl<'a> StatefulWidget for NoteEditor<'a> {
    type State = NoteEditorState<'a>;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        let theme = state.theme();
        let block = editor_block(state);
        let inner_area = block.inner(area);

        let gutter_width = state.gutter_width();
        let gutter_area = Rect {
            width: gutter_width,
            ..inner_area
        };
        let text_area = beside_gutter(inner_area, gutter_width);

        // NOTE: We only reliably know the size of the area for the editor once we arrive at this point.
        // Calling the resize_width will cause the visual blocks to be populated in the state.
        // If width or height is not changed between frames, the resize_width is a noop.
        state.resize_viewport(text_area.as_size());

        state.update_layout();

        let meta = state.virtual_document.meta();
        let doc = state.virtual_document.lines();
        let total_lines = state.virtual_document.height();

        // Clone only the on-screen window, never the whole document.
        let visible_lines = meta
            .iter()
            .chain(doc.iter())
            .skip(state.viewport().top() as usize)
            .take(state.viewport().bottom() as usize)
            .cloned()
            .map(|visual_line| visual_line.into())
            .collect::<Vec<Line>>();

        block.render(area, buf);

        Paragraph::new(visible_lines)
            .scroll((0, state.viewport().left()))
            .render(text_area, buf);

        if gutter_width > 0 {
            let content = state.live_content();
            render_gutter(
                buf,
                gutter_area,
                meta.len(),
                doc,
                state.viewport().top() as usize,
                &content,
                state.cursor.source_offset(),
                state.line_numbers(),
                &theme,
            );
        }

        if !state.content.is_empty() || state.is_editing() {
            if let Some(bg) = theme.line_highlight {
                render_line_highlight(
                    buf,
                    inner_area,
                    state.viewport(),
                    meta,
                    doc,
                    &state.line_highlight_range(),
                    bg,
                );
            }
        }

        if let Some(range) = state.selection_range() {
            render_highlight(
                buf,
                text_area,
                state.viewport(),
                meta,
                doc,
                &range,
                SELECTION_STYLE,
            );
        }

        if let Some(range) = state.yank_flash_range() {
            render_highlight(
                buf,
                text_area,
                state.viewport(),
                meta,
                doc,
                &range,
                YANK_FLASH_STYLE,
            );
        }

        // The line-highlight tint marks the active line in both views. Read
        // view also tags it with a slim gutter glyph and shows no terminal
        // cursor; edit view places the terminal cursor instead.
        state.terminal_cursor = None;
        let scroll = state.viewport().area();
        let cursor_y = (state.cursor.virtual_row() as u16)
            .saturating_add(meta.len() as u16)
            .saturating_sub(scroll.top())
            .saturating_add(text_area.y);

        match *state.cursor.mode() {
            CursorMode::Read if !state.content.is_empty() => {
                let gutter_x = text_area.x.saturating_sub(1);
                if (text_area.y..text_area.bottom()).contains(&cursor_y) {
                    if let Some(cell) = buf.cell_mut((gutter_x, cursor_y)) {
                        cell.set_symbol(&state.symbols.read_cursor)
                            .set_fg(theme.accent);
                    }
                }
            }
            CursorMode::Edit => {
                let x = (state.cursor.virtual_column() as u16)
                    .saturating_add(text_area.x)
                    .saturating_sub(scroll.left());
                let position = Position { x, y: cursor_y };
                state.terminal_cursor = text_area.contains(position).then_some(position);
            }
            _ => {}
        }

        if !area.is_empty() && total_lines as u16 > inner_area.bottom() {
            // Track the scroll offset, since the cursor cannot enter a trailing image.
            let max_top = total_lines.saturating_sub(inner_area.height as usize);
            let mut scroll_state =
                ScrollbarState::new(max_top + 1).position(state.viewport().top() as usize);

            Scrollbar::new(ScrollbarOrientation::VerticalRight).render(
                area,
                buf,
                &mut scroll_state,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use crate::{
        config::{ImageMaxHeight, Symbols},
        image::{ImageKey, PixelSize},
        note_editor::{
            ast::ImageSource,
            state::{EditMode, ImageOverlays, SelectionMode, View},
            ImageEntry,
        },
    };

    use super::*;
    use indoc::indoc;
    use insta::assert_snapshot;
    use ratatui::{backend::TestBackend, layout::Size, Terminal};

    fn decoded(name: &str, width: u32, height: u32) -> HashMap<ImageSource, ImageEntry> {
        HashMap::from([(
            ImageSource::Embed(name.to_string()),
            ImageEntry::Decoded {
                key: ImageKey::Path(Path::new("/vault").join(name)),
                size: PixelSize { width, height },
            },
        )])
    }

    #[test]
    fn test_image_reserves_space() {
        let content = indoc! { r#"## Diagram

            ![[diagram.png]]

            Text after the image.
            "#};

        let mut state =
            NoteEditorState::new(content, "Test", Path::new("test.md"), &Symbols::unicode());

        state.set_image_meta(Size::new(10, 20), ImageMaxHeight::try_from(0.8).unwrap());
        state.set_image_entries(decoded("diagram.png", 200, 100));

        let mut terminal = Terminal::new(TestBackend::new(40, 14)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();
        assert_snapshot!(terminal.backend());
    }

    #[test]
    fn image_reserves_rows_when_it_resolves_after_layout() {
        let content = indoc! { r#"## Diagram

            ![[diagram.png]]

            Text after the image.
            "#};

        let mut state =
            NoteEditorState::new(content, "Test", Path::new("test.md"), &Symbols::unicode());
        state.set_image_meta(Size::new(10, 20), ImageMaxHeight::try_from(0.8).unwrap());
        state.resize_viewport(Size::new(40, 20));
        assert!(
            state.virtual_document.image_placements().is_empty(),
            "an unresolved image reserves no rows yet"
        );

        state.set_image_entries(decoded("diagram.png", 200, 100));
        state.update_layout();

        assert_eq!(
            state.virtual_document.image_placements().len(),
            1,
            "a resolved image must reserve its rows without a resize"
        );
    }

    #[test]
    fn a_drawn_mermaid_block_shows_as_an_image_and_otherwise_as_code() {
        let source = "graph TD\n  a --> b\n";
        let content = format!("Text.\n\n```mermaid\n{source}```\n");
        let mut state =
            NoteEditorState::new(&content, "Test", Path::new("test.md"), &Symbols::unicode());
        state.set_image_meta(Size::new(10, 20), ImageMaxHeight::try_from(0.8).unwrap());
        state.resize_viewport(Size::new(40, 20));
        assert!(state.virtual_document.image_placements().is_empty());

        let mermaid = ImageSource::Mermaid(source.to_string());
        let entry = ImageEntry::Decoded {
            key: ImageKey::Path(Path::new("/diagram").to_path_buf()),
            size: PixelSize {
                width: 100,
                height: 200,
            },
        };
        state.set_image_entries(HashMap::from([(mermaid.clone(), entry)]));
        state.update_layout();
        assert_eq!(state.virtual_document.image_placements().len(), 1);

        state.set_image_entries(HashMap::from([(mermaid, ImageEntry::Failed)]));
        state.update_layout();
        assert!(state.virtual_document.image_placements().is_empty());
    }

    #[test]
    fn scrolls_to_reveal_a_trailing_image() {
        let content = indoc! { r#"# Title

            Some text.

            ![[tall.png]]
            "#};

        let mut state =
            NoteEditorState::new(content, "Test", Path::new("test.md"), &Symbols::unicode());

        state.set_image_meta(Size::new(10, 20), ImageMaxHeight::try_from(3.0).unwrap());
        state.set_image_entries(decoded("tall.png", 100, 400));
        state.resize_viewport(Size::new(40, 10));

        let max_top = state.virtual_document.height().saturating_sub(10);
        assert!(max_top > 0, "the image should exceed the viewport height");

        assert_eq!(state.viewport().y, 0);
        state.cursor_to_end();
        assert_eq!(state.viewport().y as usize, max_top);
    }

    #[test]
    fn image_overlays_start_right_of_the_gutter() {
        let mut state = edit_state("Text.\n\n![[diagram.png]]\n");
        state.set_image_meta(Size::new(10, 20), ImageMaxHeight::try_from(0.8).unwrap());
        state.set_image_entries(decoded("diagram.png", 200, 100));
        rendered_rows(&mut state, 40, 14);

        let area = Rect::new(0, 0, 40, 14);
        let inner_area = editor_block(&state).inner(area);
        let ImageOverlays { clip, overlays } = state.image_overlays(area);

        assert!(state.gutter_width() > 0);
        assert_eq!(clip.x, inner_area.x + state.gutter_width());
        assert_eq!(overlays.len(), 1);
    }

    #[test]
    fn test_rendered_markdown_view() {
        let tests = [
            indoc! { r#"## Headings

            # This is a heading 1

            ## This is a heading 2

            ### This is a heading 3

            #### This is a heading 4

            ##### This is a heading 5

            ###### This is a heading 6
            "#},
            indoc! { r#"## Quotes

            You can quote text by adding a > symbols before the text.

            > Human beings face ever more complex and urgent problems, and their effectiveness in dealing with these problems is a matter that is critical to the stability and continued progress of society.
            >
            > - Doug Engelbart, 1961
            "#},
            indoc! { r#"## Callout Blocks

            > [!tip]
            >
            >You can turn your quote into a [callout](https://help.obsidian.md/Editing+and+formatting/Callouts) by adding `[!info]` as the first line in a quote.
            "#},
            indoc! { r#"## Deep Quotes

            You can have deeper levels of quotes by adding a > symbols before the text inside the block quote.

            > Regular thoughts
            >
            > > Deeper thoughts
            > >
            > > > Very deep thoughts
            > > >
            > > > - Someone on the internet 1996
            >
            > Back to regular thoughts
            "#},
            indoc! { r#"## Lists

            You can create an unordered list by adding a `-`, `*`, or `+` before the text.

            - First list item
            - Second list item
            - Third list item

            To create an ordered list, start each line with a number followed by a `.` symbol.

            1. First list item
            2. Second list item
            3. Third list item
            "#},
            indoc! { r#"## Indented Lists

            Lists can be indented

            - First list item
              - Second list item
                - Third list item

            "#},
            indoc! { r#"## Task lists

            To create a task list, start each list item with a hyphen and space followed by `[ ]`.

            - [x] This is a completed task.
            - [ ] This is an incomplete task.

            >You can use any character inside the brackets to mark it as complete.

            - [x] Oats
            - [?] Flour
            - [d] Apples
            "#},
            indoc! { r#"## Code blocks

            To format a block of code, surround the code with triple backticks.

            ```
            cd ~/Desktop
            ```

            You can also create a code block by indenting the text using `Tab` or 4 blank spaces.

                cd ~/Desktop
            "#},
            indoc! { r#"## Code blocks

            You can add syntax highlighting to a code block, by adding a language code after the first set of backticks.

            ```js
            function fancyAlert(arg) {
              if(arg) {
                $.facebox({div:'#foo'})
              }
            }
            ```
            "#},
        ];

        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();

        tests.iter().for_each(|text| {
            _ = terminal.clear();
            let mut state =
                NoteEditorState::new(text, "Test", Path::new("test.md"), &Symbols::unicode());
            terminal
                .draw(|frame| {
                    NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
                })
                .unwrap();
            assert_snapshot!(terminal.backend());
        });
    }

    #[test]
    fn test_rendered_editor_states() {
        type TestCase = (&'static str, Box<dyn Fn(Rect) -> NoteEditorState<'static>>);

        let content = indoc! { r#"## Deep Quotes

            You can have deeper levels of quotes by adding a > symbols before the text inside the block quote.

            > Regular thoughts
            >
            > > Deeper thoughts
            > >
            > > > Very deep thoughts
            > > >
            > > > - Someone on the internet 1996
            >
            > Back to regular thoughts
            "#};

        let tests: Vec<TestCase> = vec![
            (
                "empty_default_state",
                Box::new(|_| NoteEditorState::default()),
            ),
            (
                "read_mode_with_content",
                Box::new(|_| {
                    NoteEditorState::new(content, "Test", Path::new("test.md"), &Symbols::unicode())
                }),
            ),
            (
                "edit_mode_with_content",
                Box::new(|_| {
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.set_view(View::Edit(EditMode::Source));
                    state
                }),
            ),
            (
                "edit_mode_with_content_and_simple_change",
                Box::new(|area| {
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    state.insert_char('#');
                    state.exit_insert();
                    state.set_view(View::Read);
                    state
                }),
            ),
            (
                "edit_mode_with_arbitrary_cursor_move",
                Box::new(|area| {
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    state.cursor_right(7);
                    state.insert_char(' ');
                    state.insert_char('B');
                    state.insert_char('a');
                    state.insert_char('s');
                    state.insert_char('a');
                    state.insert_char('l');
                    state.insert_char('t');
                    state.exit_insert();
                    state.set_view(View::Read);
                    state
                }),
            ),
            (
                "edit_mode_task_list_then_multiple_empty_lines",
                Box::new(|_| {
                    let content = indoc! { r#"## Tasks
                    - [ ] one
                    - [ ] two



                    next paragraph
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.set_view(View::Edit(EditMode::Source));
                    state
                }),
            ),
            (
                "edit_mode_typing_newline_in_active_block_stable_trailing",
                Box::new(|area| {
                    let content = "para1\n\npara2\n";
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    state.cursor_right(5);
                    state.insert_char('\n');
                    state.insert_char('\n');
                    state
                }),
            ),
            (
                "edit_mode_no_empty_line_between_adjacent_blocks",
                Box::new(|_| {
                    let content = indoc! { r#"## Heading
                    Paragraph immediately under heading.
                    - first item
                    - second item
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.set_view(View::Edit(EditMode::Source));
                    state
                }),
            ),
            (
                "edit_mode_preserves_loose_list_empty_lines",
                Box::new(|_| {
                    let content = indoc! { r#"## Lists with line breaks

                    1. First list item

                    2. Second list item
                    3. Third list item

                    4. Fourth list item
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.set_view(View::Edit(EditMode::Source));
                    state
                }),
            ),
            (
                "edit_mode_with_content_with_complete_word_input_change",
                Box::new(|area| {
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.cursor_down(1);
                    state.set_view(View::Edit(EditMode::Source));
                    state.insert_char('\n');
                    state.insert_char('B');
                    state.insert_char('a');
                    state.insert_char('s');
                    state.insert_char('a');
                    state.insert_char('l');
                    state.insert_char('t');
                    state.insert_char('\n');
                    state.insert_char('\n');
                    state.exit_insert();
                    state.set_view(View::Read);
                    state
                }),
            ),
            (
                // A table edits as a box; only the cursor's row reveals raw. Here
                // the cursor is on the header row.
                "edit_mode_table_cursor_header",
                Box::new(|area| {
                    let content = indoc! { r#"## Tables

                    | Name  | Role       |
                    | :---- | :--------: |
                    | Alice | Maintainer |
                    | Bob   | Reviewer   |
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state
                }),
            ),
            (
                // A broken table (invalid delimiter row) is edited fully raw so the
                // broken markdown stays visible and fixable — no box hides it, even
                // with the cursor away from the broken line.
                "edit_mode_table_broken_is_raw",
                Box::new(|area| {
                    let content = indoc! { r#"## Tables

                    | Name  | Role       |
                    | :xx-- | :--------: |
                    | Alice | Maintainer |
                    | Bob   | Reviewer   |
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state
                }),
            ),
            (
                // Breaking a live table by deleting a delimiter column (so the
                // delimiter no longer matches the header) drops it out of table
                // syntax. Even though the cursor moves away from the broken line, the
                // whole block falls back to raw so it stays visible and fixable.
                "edit_mode_table_break_column_count",
                Box::new(|area| {
                    let content = indoc! { r#"## Tables

                    | Name | Role |
                    | ---- | ---- |
                    | A    | B    |
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    // Onto the delimiter row, then delete its second column.
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state.cursor_right(40);
                    for _ in 0..7 {
                        state.delete_char();
                    }
                    // Move the cursor back up to the header, away from the break.
                    state.cursor_up(1);
                    state
                }),
            ),
            (
                // The delimiter row is reachable too: landing on it reveals it raw
                // so its alignment markers can be edited.
                "edit_mode_table_cursor_delimiter",
                Box::new(|area| {
                    let content = indoc! { r#"## Tables

                    | Name  | Role       |
                    | :---- | :--------: |
                    | Alice | Maintainer |
                    | Bob   | Reviewer   |
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state
                }),
            ),
            (
                // Stepping down reveals a body row raw while the rest stays boxed.
                "edit_mode_table_cursor_body",
                Box::new(|area| {
                    let content = indoc! { r#"## Tables

                    | Name  | Role       |
                    | :---- | :--------: |
                    | Alice | Maintainer |
                    | Bob   | Reviewer   |
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state
                }),
            ),
            (
                // Only the list item under the cursor should render raw; the
                // surrounding items stay rendered. Ref: issue #486.
                "edit_mode_list_line_by_line_raw",
                Box::new(|area| {
                    let content = indoc! { r#"## Shopping

                    - apples
                    - bananas
                    - cherries
                    "#};
                    let mut state = NoteEditorState::new(
                        content,
                        "Test",
                        Path::new("test.md"),
                        &Symbols::unicode(),
                    );
                    state.resize_viewport(area.as_size());
                    state.set_view(View::Edit(EditMode::Source));
                    // Enter the list (lands on the first item), then step down to
                    // the "bananas" item.
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state.cursor_down(1);
                    state
                }),
            ),
        ];

        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();

        tests.into_iter().for_each(|(name, state_fn)| {
            _ = terminal.clear();
            terminal
                .draw(|frame| {
                    let mut state = state_fn(frame.area());
                    NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
                })
                .unwrap();
            assert_snapshot!(name, terminal.backend());
        });
    }

    #[test]
    fn test_basic_formatting() {
        let tests = [
            (
                "paragraphs",
                indoc! { r#"## Paragraphs
                To create paragraphs in Markdown, use a **blank line** to separate blocks of text. Each block of text separated by a blank line is treated as a distinct paragraph.

                This is a paragraph.

                This is another paragraph.

                A blank line between lines of text creates separate paragraphs. This is the default behavior in Markdown.
                "#},
            ),
            (
                "headings",
                indoc! { r#"## Headings
                To create a heading, add up to six `#` symbols before your heading text. The number of `#` symbols determines the size of the heading.

                # This is a heading 1
                ## This is a heading 2
                ### This is a heading 3
                #### This is a heading 4
                ##### This is a heading 5
                ###### This is a heading 6
                "#},
            ),
            (
                "lists",
                indoc! { r#"## Lists
                You can create an unordered list by adding a `-`, `*`, or `+` before the text.

                - First list item
                - Second list item
                - Third list item

                To create an ordered list, start each line with a number followed by a `.` or `)` symbol.

                1. First list item
                2. Second list item
                3. Third list item

                1) First list item
                2) Second list item
                3) Third list item
                "#},
            ),
            (
                "lists_line_breaks",
                indoc! { r#"## Lists with line breaks
                You can use line breaks within an ordered list without altering the numbering.

                1. First list item

                2. Second list item
                3. Third list item

                4. Fourth list item
                5. Fifth list item
                6. Sixth list item
                "#},
            ),
            (
                "task_lists",
                indoc! { r#"## Task lists
                To create a task list, start each list item with a hyphen and space followed by `[ ]`.

                - [x] This is a completed task.
                - [ ] This is an incomplete task.

                You can toggle a task in Reading view by selecting the checkbox.

                > [!tip]
                > You can use any character inside the brackets to mark it as complete.
                >
                > - [x] Milk
                > - [?] Eggs
                > - [-] Eggs
                "#},
            ),
            (
                "nesting_lists",
                indoc! { r#"## Nesting lists
                You can nest any type of list—ordered, unordered, or task lists—under any other type of list.

                To create a nested list, indent one or more list items. You can mix list types within a nested structure:

                1. First list item
                   1. Ordered nested list item
                2. Second list item
                   - Unordered nested list item
                "#},
            ),
            (
                "nesting_task_lists",
                indoc! { r#"## Nesting task lists
                Similarly, you can create a nested task list by indenting one or more list items:

                - [ ] Task item 1
                  - [ ] Subtask 1
                - [ ] Task item 2
                  - [ ] Subtask 1
                "#},
            ),
            // TODO: Implement horizontal rule
            // (
            //     "horizontal_rule",
            //     indoc! { r#"## Horizontal rule
            //     You can use three or more stars `***`, hyphens `---`, or underscore `___` on its own line to add a horizontal bar. You can also separate symbols using spaces.
            //
            //     ***
            //     ****
            //     * * *
            //     ---
            //     ----
            //     - - -
            //     ___
            //     ____
            //     _ _ _
            //     "#},
            // ),
            (
                "tables",
                indoc! { r#"## Tables
                Columns size to their content and wrap long text so the table fits.

                | Name  | Role       | Notes                                                            |
                | :---- | :--------: | ---------------------------------------------------------------: |
                | Alice | Maintainer | Writes most of the core code and reviews incoming pull requests. |
                | Bob   | Reviewer   | Short note.                                                      |
                "#},
            ),
            (
                "links",
                indoc! { r#"## Links
                Link to [[Internal note]], an [[Internal note|alias]] or a [[Internal note#Heading]].

                Markdown links show their [label](https://example.com), bare URLs stay as written: https://example.com.

                - A list item linking [[Another note]]
                - [ ] A task with [a link](https://example.com)
                "#},
            ),
            (
                "code_blocks",
                indoc! { r#"## Code blocks
                To format code as a block, enclose it with three backticks or three tildes.

                ```md
                cd ~/Desktop
                ```

                You can also create a code block by indenting the text using `Tab` or 4 blank spaces.

                    cd ~/Desktop

                "#},
            ),
            (
                "code_syntax_highlighting_in_blocks",
                indoc! { r#"## Code syntax highlighting in blocks
                You can add syntax highlighting to a code block, by adding a language code after the first set of backticks.

                ```js
                function fancyAlert(arg) {
                  if(arg) {
                    $.facebox({div:'#foo'})
                  }
                }
                ```
                "#},
            ),
        ];

        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();

        tests.into_iter().for_each(|(name, content)| {
            let mut state =
                NoteEditorState::new(content, name, Path::new("test.md"), &Symbols::unicode());
            _ = terminal.clear();
            terminal
                .draw(|frame| {
                    NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
                })
                .unwrap();
            assert_snapshot!(name, terminal.backend());
        });
    }

    #[test]
    fn test_selected_list_marker_is_highlighted() {
        use ratatui::{layout::Size, style::Modifier};

        let mut state = NoteEditorState::new(
            "- alpha\n- beta\n",
            "test",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.set_vim_mode(true);
        state.resize_viewport(Size::new(40, 10));
        state.set_view(View::Edit(EditMode::Source));

        // Linewise-select from the first item down onto the second. The cursor
        // lands on line two (rendered raw), so line one keeps its prettified
        // "●" marker while sitting inside the selection.
        state.toggle_selection(SelectionMode::Line);
        state.cursor_down(1);

        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let highlighted = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|cell| cell.symbol() == "●" && cell.modifier.contains(Modifier::REVERSED));

        assert!(
            highlighted,
            "the prettified list marker on a selected line should be highlighted"
        );
    }

    #[test]
    fn test_metadata_block_below_the_top_is_visible() {
        use ratatui::layout::Size;

        let mut state = NoteEditorState::new(
            "intro\n\n---\nhidden\n\n---\n\noutro\n",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(30, 10));

        let mut terminal = Terminal::new(TestBackend::new(30, 10)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        assert_snapshot!("metadata_block_below_the_top", terminal.backend());
    }

    #[test]
    fn test_line_highlight_tints_every_wrapped_row_in_edit_mode() {
        use crate::config::Theme;
        use ratatui::layout::Size;

        let tint = Color::Rgb(1, 2, 3);
        let content =
            "short first line\nsecond line long enough to wrap across the editor width for sure\nthird\n";
        let mut state =
            NoteEditorState::new(content, "", Path::new("test.md"), &Symbols::unicode());
        let theme = Theme {
            line_highlight: Some(tint),
            ..Theme::default()
        };
        state.set_theme(&theme);
        state.resize_viewport(Size::new(30, 12));
        state.set_view(View::Edit(EditMode::Source));

        state.cursor_down(1);

        let mut terminal = Terminal::new(TestBackend::new(30, 12)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let tinted_rows: std::collections::BTreeSet<u16> = (0..buffer.area.height)
            .filter(|&y| {
                (0..buffer.area.width).any(|x| buffer.cell((x, y)).is_some_and(|c| c.bg == tint))
            })
            .collect();

        assert!(
            tinted_rows.len() >= 2,
            "the wrapped current line should tint each of its rows, got {tinted_rows:?}",
        );
        assert!(
            tinted_rows
                .iter()
                .zip(tinted_rows.iter().skip(1))
                .all(|(a, b)| b - a == 1),
            "the tinted rows should be contiguous, got {tinted_rows:?}",
        );
    }

    #[test]
    fn test_line_highlight_marks_the_cursor_line_in_read_mode() {
        use crate::config::Theme;
        use ratatui::layout::Size;

        let tint = Color::Rgb(4, 5, 6);
        let mut state = NoteEditorState::new(
            "first line\nsecond line\nthird line\n",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        let theme = Theme {
            line_highlight: Some(tint),
            ..Theme::default()
        };
        state.set_theme(&theme);
        state.resize_viewport(Size::new(30, 12));
        state.cursor_down(1);

        let mut terminal = Terminal::new(TestBackend::new(30, 12)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let tinted = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|c| c.bg == tint);

        assert!(
            tinted,
            "read mode should tint the cursor's line with the line-highlight colour",
        );
    }

    #[test]
    fn test_code_block_tokens_take_syntax_colours() {
        use crate::config::Theme;
        use crate::note_editor::highlight;
        use ratatui::layout::Size;

        highlight::preload();
        let mut state = NoteEditorState::new(
            "```js\nconst x = 1;\n```\n",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(30, 8));

        let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let cells = &terminal.backend().buffer().content;
        // Skip the read-cursor gutter glyph, which shares the accent colour.
        let read_cursor = &Symbols::unicode().read_cursor;
        let text_in = |color: Color| -> String {
            cells
                .iter()
                .filter(|cell| cell.fg == color && cell.symbol() != read_cursor)
                .map(|cell| cell.symbol())
                .collect()
        };
        let theme = Theme::default();
        assert_eq!(text_in(theme.syntax.keyword), "const");
        assert_eq!(text_in(theme.syntax.constant), "1");
        let plain = cells.iter().find(|cell| cell.symbol() == "x").unwrap();
        assert_eq!(plain.fg, Color::Reset, "plain code keeps the text colour");
    }

    #[test]
    fn test_links_are_underlined_in_the_link_colour() {
        use crate::config::Theme;
        use ratatui::{layout::Size, style::Modifier};

        let content = "See [[Note|alias]] and [label](https://x.com)\n\nVisit https://y.com now\n";
        let views = [
            (View::Read, "aliaslabelhttps://y.com"),
            (
                View::Edit(EditMode::Source),
                "[[Note|alias]][label](https://x.com)https://y.com",
            ),
        ];

        for (view, expected) in views {
            let mut state =
                NoteEditorState::new(content, "", Path::new("test.md"), &Symbols::unicode());
            state.resize_viewport(Size::new(60, 10));
            state.set_view(view);

            let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
            terminal
                .draw(|frame| {
                    NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
                })
                .unwrap();

            let link: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .filter(|cell| {
                    cell.fg == Theme::default().link && cell.modifier.contains(Modifier::UNDERLINED)
                })
                .map(|cell| cell.symbol())
                .collect();
            assert_eq!(link, expected, "{view:?}");
        }
    }

    #[test]
    fn test_inline_emphasis_renders_with_modifiers() {
        use ratatui::{layout::Size, style::Modifier};

        let mut state = NoteEditorState::new(
            "A **bold** and *italic* and ~~struck~~ word.",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(60, 10));
        state.set_view(View::Read);

        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let text_with = |modifier: Modifier| -> String {
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .filter(|cell| cell.modifier.contains(modifier))
                .map(|cell| cell.symbol())
                .collect()
        };

        assert_eq!(text_with(Modifier::BOLD), "bold");
        assert_eq!(text_with(Modifier::ITALIC), "italic");
        assert_eq!(text_with(Modifier::CROSSED_OUT), "struck");
    }

    #[test]
    fn test_inline_code_renders_with_code_background() {
        use crate::config::Theme;
        use ratatui::layout::Size;

        let code_bg = Color::Rgb(5, 6, 7);
        let render = |view: View| -> String {
            let mut state = NoteEditorState::new(
                "A `snippet` here.",
                "",
                Path::new("test.md"),
                &Symbols::unicode(),
            );
            state.set_theme(&Theme {
                code_bg,
                ..Theme::default()
            });
            state.resize_viewport(Size::new(40, 6));
            state.set_view(view);

            let mut terminal = Terminal::new(TestBackend::new(40, 6)).unwrap();
            terminal
                .draw(|frame| {
                    NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
                })
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .filter(|cell| cell.bg == code_bg)
                .map(|cell| cell.symbol())
                .collect()
        };

        // Read mode drops the backticks; edit mode keeps them so they stay editable.
        assert_eq!(render(View::Read), "snippet");
        assert_eq!(render(View::Edit(EditMode::Source)), "`snippet`");
    }

    #[test]
    fn test_edit_mode_styles_inline_markdown_keeping_markers() {
        use ratatui::{layout::Size, style::Modifier};

        // Line 1 holds the cursor (rendered raw); line 2 is decorated. Both keep
        // their markers and still style inline marks.
        let mut state = NoteEditorState::new(
            "alpha **bold** beta\ngamma *italic* delta",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(60, 10));
        state.set_view(View::Edit(EditMode::Source));

        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let text_with = |modifier: Modifier| -> String {
            buffer
                .content
                .iter()
                .filter(|cell| cell.modifier.contains(modifier))
                .map(|cell| cell.symbol())
                .collect()
        };

        // Markers stay in place; the whole token carries the style.
        assert_eq!(text_with(Modifier::BOLD), "**bold**");
        assert_eq!(text_with(Modifier::ITALIC), "*italic*");
    }

    #[test]
    fn test_edit_mode_composes_nested_inline_styles() {
        use ratatui::{layout::Size, style::Modifier};

        // The inner span sits inside both strong and emphasis, so it carries both
        // modifiers; the emphasis delimiters are part of that span too.
        let mut state = NoteEditorState::new(
            "A **bold _and italic_** word.",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(60, 10));
        state.set_view(View::Edit(EditMode::Source));

        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let both: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .filter(|cell| {
                cell.modifier.contains(Modifier::BOLD) && cell.modifier.contains(Modifier::ITALIC)
            })
            .map(|cell| cell.symbol())
            .collect();

        assert_eq!(both, "_and italic_");
    }

    #[test]
    fn test_read_mode_composes_nested_inline_styles() {
        use ratatui::{layout::Size, style::Modifier};

        // Read mode hides the markers, and the inner text still carries both the
        // outer strong and the inner emphasis.
        let mut state = NoteEditorState::new(
            "A **bold _and italic_** word.",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(60, 10));
        state.set_view(View::Read);

        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let both: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .filter(|cell| {
                cell.modifier.contains(Modifier::BOLD) && cell.modifier.contains(Modifier::ITALIC)
            })
            .map(|cell| cell.symbol())
            .collect();

        assert_eq!(both, "and italic");
    }

    #[test]
    fn test_selected_link_is_reversed_in_read_view() {
        use ratatui::{layout::Size, style::Modifier};

        let mut state = NoteEditorState::new(
            "See [[Note|alias]] and [label](https://x.com)\n",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        state.resize_viewport(Size::new(60, 6));
        state.jump_to_link(true);
        state.jump_to_link(true);

        let mut terminal = Terminal::new(TestBackend::new(60, 6)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let reversed: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .filter(|cell| cell.modifier.contains(Modifier::REVERSED))
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(reversed, "label");
    }

    #[test]
    fn test_line_highlight_can_be_disabled() {
        use crate::config::Theme;
        use ratatui::layout::Size;

        let mut state = NoteEditorState::new(
            "alpha\nbeta\n",
            "",
            Path::new("test.md"),
            &Symbols::unicode(),
        );
        let theme = Theme {
            line_highlight: None,
            ..Theme::default()
        };
        state.set_theme(&theme);
        state.resize_viewport(Size::new(30, 8));
        state.set_view(View::Edit(EditMode::Source));

        let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        let default_bg = terminal
            .backend()
            .buffer()
            .cell((0, 0))
            .map(|c| c.bg)
            .unwrap();
        let all_base_bg = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .all(|c| c.bg == default_bg);

        assert!(
            all_base_bg,
            "a `none` tint should leave every row on the base background"
        );
    }

    fn rendered_rows(state: &mut NoteEditorState, width: u16, height: u16) -> Vec<String> {
        use ratatui::layout::Size;

        state.resize_viewport(Size::new(width - 2, height - 2));
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut *state)
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        (1..height - 1)
            .map(|y| {
                (1..width - 1)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn edit_state(content: &str) -> NoteEditorState<'static> {
        let mut state =
            NoteEditorState::new(content, "test", Path::new("test.md"), &Symbols::unicode());
        state.set_view(View::Edit(EditMode::Source));
        state
    }

    #[test]
    fn test_gutter_absolute_numbers_source_lines() {
        let mut state = edit_state("alpha\nbeta\ngamma\n");
        let rows = rendered_rows(&mut state, 30, 10);

        assert!(rows.iter().any(|row| row.contains(" 1 alpha")));
        assert!(rows.iter().any(|row| row.contains(" 2 beta")));
        assert!(rows.iter().any(|row| row.contains(" 3 gamma")));
    }

    #[test]
    fn test_gutter_relative_numbers_from_cursor() {
        let mut state = edit_state("alpha\nbeta\ngamma\n");
        state.set_line_numbers(LineNumbers::Relative);
        let rows = rendered_rows(&mut state, 30, 10);

        assert!(rows.iter().any(|row| row.contains(" 1 alpha")));
        assert!(rows.iter().any(|row| row.contains(" 1 beta")));
        assert!(rows.iter().any(|row| row.contains(" 2 gamma")));
    }

    #[test]
    fn test_gutter_both_shows_absolute_and_relative_columns() {
        let mut state = edit_state("alpha\nbeta\ngamma\n");
        state.set_line_numbers(LineNumbers::Both);
        let rows = rendered_rows(&mut state, 30, 10);

        assert_eq!(state.gutter_width(), 6);
        assert!(rows.iter().any(|row| row.contains(" 1    alpha")));
        assert!(rows.iter().any(|row| row.contains(" 2  1 beta")));
        assert!(rows.iter().any(|row| row.contains(" 3  2 gamma")));
    }

    #[test]
    fn test_gutter_off_hides_numbers() {
        let mut state = edit_state("alpha\nbeta\ngamma\n");
        state.set_line_numbers(LineNumbers::Off);
        let rows = rendered_rows(&mut state, 30, 10);

        assert_eq!(state.gutter_width(), 0);
        assert!(rows.iter().any(|row| row.trim_start() == "alpha"));
    }

    #[test]
    fn test_gutter_width_scales_with_line_count() {
        assert_eq!(edit_state("alpha\nbeta\n").gutter_width(), 3);
        assert_eq!(edit_state(&"x\n".repeat(1200)).gutter_width(), 5);
    }

    #[test]
    fn test_gutter_numbers_blank_line_between_blocks() {
        let mut state = edit_state("first\n\nthird\n");
        let rows = rendered_rows(&mut state, 30, 10);

        assert!(rows.iter().any(|row| row.contains(" 1 first")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 2")));
        assert!(rows.iter().any(|row| row.contains(" 3 third")));
    }

    #[test]
    fn test_gutter_numbers_a_blank_line_inside_the_active_code_block() {
        use ratatui::layout::Size;

        let content = "```js\nconst x = 1;\n\n```\nafter\n";
        let mut state = edit_state(content);
        state.resize_viewport(Size::new(28, 8));
        state.jump_to_offset(content.find("const x").unwrap());
        let rows = rendered_rows(&mut state, 30, 10);

        assert!(rows.iter().any(|row| row.contains(" 2  const x = 1;")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 3")));
        assert!(rows.iter().any(|row| row.contains(" 4  ```")));
        assert!(rows.iter().any(|row| row.contains(" 5 after")));
    }

    #[test]
    fn test_gutter_numbers_prettified_code_block() {
        let mut state = edit_state("para\n\n```markdown\n> [!INFO]\n> line\n```\nafter\n");
        state.resize_viewport(ratatui::layout::Size::new(42, 20));
        state.jump_to_offset(state.content.len() - 1);
        let rows = rendered_rows(&mut state, 44, 22);

        assert!(rows.iter().any(|row| row.contains(" 1 para")));
        assert!(rows.iter().any(|row| row.contains(" 4  > [!INFO]")));
        assert!(rows.iter().any(|row| row.contains(" 5  > line")));
        assert!(rows.iter().any(|row| row.contains(" 7 after")));
    }

    #[test]
    fn test_gutter_keeps_appended_blank_lines_after_moving_up() {
        let mut state = edit_state("first\nlast\n");
        state.jump_to_offset(10);
        state.insert_char('\n');
        state.insert_char('\n');
        state.cursor_up(usize::MAX);

        let rows = rendered_rows(&mut state, 30, 12);

        assert!(rows.iter().any(|row| row.contains(" 1 first")));
        assert!(rows.iter().any(|row| row.contains(" 2 last")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 3")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 4")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 5")));
    }

    #[test]
    fn test_gutter_numbers_trailing_blanks_of_inactive_last_block() {
        let mut state = edit_state("head\n\ntext\n\n");
        let rows = rendered_rows(&mut state, 30, 12);

        assert!(rows.iter().any(|row| row.contains(" 1 head")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 2")));
        assert!(rows.iter().any(|row| row.contains(" 3 text")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 4")));
        assert!(rows.iter().any(|row| row.trim_end().ends_with(" 5")));
    }

    /// Typing in one block must not disturb the highlighted colours of an
    /// unrelated, unchanged code block elsewhere in the document. This guards
    /// against the code-block cache serving stale or mismatched token ranges
    /// for a block it did not recompute.
    #[test]
    fn test_editing_one_block_keeps_other_code_blocks_highlighted() {
        use crate::config::Theme;
        use crate::note_editor::highlight;
        use ratatui::layout::Size;

        highlight::preload();
        let mut state = edit_state("para\n\n```js\nconst x = 1;\n```\n\nafter\n");
        state.resize_viewport(Size::new(40, 12));
        state.jump_to_offset(0);

        let keyword_text = |state: &mut NoteEditorState| -> String {
            let mut terminal = Terminal::new(TestBackend::new(42, 14)).unwrap();
            terminal
                .draw(|frame| NoteEditor::default().render(frame.area(), frame.buffer_mut(), state))
                .unwrap();
            let theme = Theme::default();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .filter(|cell| cell.fg == theme.syntax.keyword)
                .map(|cell| cell.symbol())
                .collect()
        };

        assert_eq!(keyword_text(&mut state), "const");

        state.insert_char('!');
        assert_eq!(keyword_text(&mut state), "const");
    }

    /// Typing near the middle of a large code block must not corrupt
    /// highlighting for lines the edit never touched.
    #[test]
    fn test_typing_inside_large_code_block_keeps_highlighting_correct() {
        use crate::config::Theme;
        use crate::note_editor::highlight;
        use ratatui::layout::Size;

        highlight::preload();
        let lines = (0..800)
            .map(|i| format!("const value_{i} = {i};"))
            .collect::<Vec<_>>()
            .join("\n");
        let content = format!("```js\n{lines}\n```\n");

        let mut state = edit_state(&content);
        state.resize_viewport(Size::new(60, 20));
        let mid_offset = content.find("value_400").unwrap();
        state.jump_to_offset(mid_offset);

        let render = |state: &mut NoteEditorState| -> ratatui::buffer::Buffer {
            let mut terminal = Terminal::new(TestBackend::new(62, 22)).unwrap();
            terminal
                .draw(|frame| NoteEditor::default().render(frame.area(), frame.buffer_mut(), state))
                .unwrap();
            terminal.backend().buffer().clone()
        };

        let theme = Theme::default();
        let keyword_count = |buffer: &ratatui::buffer::Buffer| -> usize {
            buffer
                .content
                .iter()
                .filter(|cell| cell.fg == theme.syntax.keyword)
                .count()
        };

        let before = render(&mut state);
        assert!(before.content.iter().any(|cell| cell.symbol() == "4"));
        let keywords_before = keyword_count(&before);
        assert!(keywords_before > 0);

        for _ in 0..5 {
            state.insert_char('x');
        }

        let after = render(&mut state);
        let keywords_after = keyword_count(&after);
        assert_eq!(
            keywords_before, keywords_after,
            "typing should not change how many keyword-coloured cells are on screen"
        );
    }

    #[test]
    fn test_wrapped_lines_keep_their_last_letter_next_to_the_scrollbar() {
        let content = indoc! {"
            - aaaa bbbbbbb cc
            - aaaa bbbbbb cccc dddd eeee

            > aaaa bbbbbbb cc

            > aaaa bbbbbb cccc dddd eeee
        "};
        let mut state =
            NoteEditorState::new(content, "Test", Path::new("test.md"), &Symbols::unicode());

        let mut terminal = Terminal::new(TestBackend::new(17, 16)).unwrap();
        terminal
            .draw(|frame| {
                NoteEditor::default().render(frame.area(), frame.buffer_mut(), &mut state)
            })
            .unwrap();

        assert_snapshot!(terminal.backend());
    }
}

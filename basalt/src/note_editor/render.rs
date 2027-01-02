use std::ops::Range;

use ratatui::{
    layout::Size,
    style::{Color, Modifier, Style, Stylize},
    text::Span,
};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{
    config::{Symbols, Theme},
    image::ImageKey,
    motion,
    note_editor::{
        ast::{self, ImageSource, SourceRange},
        highlight::{self, Token},
        rich_text::{self, RichText},
        text_wrap::wrap_preserve_trailing,
        virtual_document::{
            content_span, empty_virtual_line, synthetic_span, virtual_line, wrap_marker_span,
            CodeCache, ImageContext, ImageMark, Placement, VirtualBlock, VirtualLine, VirtualSpan,
        },
    },
    stylized_text::stylize,
};

trait SpanExt {
    fn merge(self, other: Span) -> Span;
}

impl SpanExt for &Span<'_> {
    fn merge(self, other: Span) -> Span {
        Span::styled(
            format!("{}{}", self.content, other.content),
            self.style.patch(other.style),
        )
    }
}

/// Vertical bar drawn down the side of a plain block quote.
const QUOTE_BAR: &str = "┃ ";

/// Bolder solid bar for callout blocks so they stand out from plain quotes.
/// Ref: #79.
const CALLOUT_BAR: &str = "▋ ";

#[derive(Clone, PartialEq, Debug)]
pub enum RenderStyle {
    Raw,
    Visual,
    Reader,
}

impl RenderStyle {
    pub fn is_styled(&self) -> bool {
        matches!(self, Self::Visual | Self::Reader)
    }
}

// Internal consolidated text wrapping function
// FIXME: Use options struct or similar
#[allow(clippy::too_many_arguments)]
fn text_wrap_internal<'a>(
    text_content: &str,
    text_style: Style,
    prefix: Span<'static>,
    source_range: &SourceRange<usize>,
    width: usize,
    marker: Option<Span<'static>>,
    option: &RenderStyle,
    symbols: &Symbols,
) -> Vec<VirtualLine<'a>> {
    let wrap_marker = &symbols.wrap_marker;
    let marker_width = marker.as_ref().map_or(0, Span::width);
    let first_marker_width = if option.is_styled() { marker_width } else { 0 };
    let (first_width, rest_width) = match symbols.wrap {
        true => (
            width.saturating_sub(prefix.width() + first_marker_width),
            width.saturating_sub(prefix.width() + marker_width + wrap_marker.width()),
        ),
        false => (usize::MAX, usize::MAX),
    };
    let wrapped_lines = wrap_preserve_trailing(text_content, first_width, rest_width);

    let mut current_range_start = source_range.start;

    wrapped_lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let line_byte_len = line.len();

            let line_source_range =
                current_range_start..(current_range_start + line_byte_len).min(source_range.end);

            current_range_start += line_byte_len;

            let first_line = i == 0;
            let content_span = Span::styled(line.to_string(), text_style);

            match (&marker, first_line) {
                (Some(marker), true) if option.is_styled() => virtual_line!([
                    synthetic_span!(prefix),
                    synthetic_span!(marker),
                    content_span!(content_span, line_source_range)
                ]),
                (_, true) => virtual_line!([
                    synthetic_span!(prefix),
                    content_span!(content_span, line_source_range)
                ]),
                _ => {
                    let marker_padding = marker.as_ref().map(|m| m.width()).unwrap_or(0);
                    virtual_line!([
                        synthetic_span!(prefix),
                        synthetic_span!(Span::styled(" ".repeat(marker_padding), prefix.style)),
                        wrap_marker_span!(Span::styled(wrap_marker.clone(), Style::new().black())),
                        content_span!(content_span, line_source_range)
                    ])
                }
            }
        })
        .collect()
}

fn render_raw_line<'a>(
    line: &str,
    prefix: Span<'static>,
    source_range: &SourceRange<usize>,
    max_width: usize,
    symbols: &Symbols,
) -> Vec<VirtualLine<'a>> {
    text_wrap_internal(
        // Tabs are kept here so the content span stays byte-aligned with the
        // source (the cursor maps by byte offset); they are expanded to spaces
        // at draw time so they don't break the terminal layout.
        line,
        Style::default(),
        prefix,
        source_range,
        max_width,
        None,
        &RenderStyle::Raw,
        symbols,
    )
}

/// A ratatui style over a byte range of inline text. In read mode the range
/// addresses the flattened paragraph text; in edit mode it addresses the raw
/// source line.
type StyleRun = (Range<usize>, Style);

fn link_style(theme: &Theme) -> Style {
    Style::new()
        .fg(theme.link)
        .add_modifier(Modifier::UNDERLINED)
}

/// Ratatui style for one inline mark, or `None` when the mark carries no style
/// of its own ([`rich_text::Style::Link`] is turned into a run by [`link_runs`]
/// instead, so it also covers the wikilinks and bare URLs the parser marks).
fn inline_style(style: &rich_text::Style, theme: &Theme) -> Option<Style> {
    use rich_text::Style::*;
    match style {
        Emphasis => Some(Style::new().add_modifier(Modifier::ITALIC)),
        Strong => Some(Style::new().add_modifier(Modifier::BOLD)),
        Strikethrough => Some(Style::new().add_modifier(Modifier::CROSSED_OUT)),
        Code => Some(Style::new().bg(theme.code_bg)),
        Link => None,
    }
}

/// Style runs from a parsed [`RichText`], for read mode. A segment's marks
/// compose into one style, so nested markup (bold inside italic) keeps both.
/// Offsets address the flattened text, matching [`RichText::links`].
fn segment_style_runs(text: &RichText, theme: &Theme) -> Vec<StyleRun> {
    text.segment_ranges()
        .filter_map(|(range, segment)| {
            let style = segment
                .styles
                .iter()
                .filter_map(|style| inline_style(style, theme))
                .reduce(|style, mark| style.patch(mark))?;
            Some((range, style))
        })
        .collect()
}

/// Style runs over raw source `text`, markers included, for live styling while
/// editing. Reuses the CommonMark parser's offsets so ranges map 1:1 to the
/// source and the cursor stays aligned.
fn source_style_runs(text: &str, theme: &Theme) -> Vec<StyleRun> {
    crate::note_editor::parser::inline_style_ranges(text)
        .into_iter()
        .filter_map(|(range, style)| Some((range, inline_style(&style, theme)?)))
        .collect()
}

/// Link ranges as style runs, so links flow through [`style_runs`] like every
/// other mark instead of needing a styling pass of their own.
fn link_runs(links: &[Range<usize>], theme: &Theme) -> Vec<StyleRun> {
    let style = link_style(theme);
    links.iter().map(|range| (range.clone(), style)).collect()
}

/// Link runs from a parsed [`RichText`], for read mode. The link whose source
/// range is `selected_link` renders reversed.
fn rich_link_runs(
    text: &RichText,
    selected_link: Option<&Range<usize>>,
    theme: &Theme,
) -> Vec<StyleRun> {
    text.links()
        .into_iter()
        .map(|(range, source)| match Some(&source) == selected_link {
            true => (range, link_style(theme).add_modifier(Modifier::REVERSED)),
            false => (range, link_style(theme)),
        })
        .collect()
}

/// Restricts style runs to `line` and rebases them to its start.
fn shift_runs(runs: &[StyleRun], line: Range<usize>) -> Vec<StyleRun> {
    runs.iter()
        .filter(|(range, _)| range.start < line.end && line.start < range.end)
        .map(|(range, style)| {
            (
                range.start.max(line.start) - line.start..range.end.min(line.end) - line.start,
                *style,
            )
        })
        .collect()
}

/// Splits already-wrapped `lines` into spans carrying `runs`, patching each
/// sub-span with every run that covers it so overlapping marks (bold inside
/// italic, a bare URL inside bold) compose. `base` is the source offset the
/// runs are measured from.
fn style_runs<'a>(
    lines: Vec<VirtualLine<'a>>,
    base: usize,
    runs: &[StyleRun],
) -> Vec<VirtualLine<'a>> {
    if runs.is_empty() {
        return lines;
    }
    lines
        .into_iter()
        .map(|line| {
            let spans: Vec<_> = line
                .virtual_spans()
                .iter()
                .flat_map(|span| match span {
                    VirtualSpan::Content(content, range)
                        if range.start >= base && !content.content.is_empty() =>
                    {
                        split_runs(content, range, range.start - base, runs)
                    }
                    span => vec![span.clone()],
                })
                .collect();
            VirtualLine::new(&spans)
        })
        .collect()
}

fn split_runs<'a>(
    span: &Span<'a>,
    range: &SourceRange<usize>,
    offset: usize,
    runs: &[StyleRun],
) -> Vec<VirtualSpan<'a>> {
    let text = span.content.as_ref();
    let local = |at: usize| at.saturating_sub(offset).min(text.len());
    let mut cuts = vec![0, text.len()];
    cuts.extend(
        runs.iter()
            .flat_map(|(run, _)| [local(run.start), local(run.end)])
            .filter(|&cut| text.is_char_boundary(cut)),
    );
    cuts.sort_unstable();
    cuts.dedup();

    cuts.windows(2)
        .map(|cut| {
            let (start, end) = (cut[0], cut[1]);
            let style = runs
                .iter()
                .filter(|(run, _)| run.start <= offset + start && offset + end <= run.end)
                .fold(span.style, |style, (_, run_style)| style.patch(*run_style));
            let source_start = range.start + start;
            let source_end = (range.start + end).min(range.end).max(source_start);
            content_span!(
                Span::styled(text[start..end].to_string(), style),
                source_start..source_end
            )
        })
        .collect()
}

/// Display width of source text, counting tabs as two columns to match how they
/// are expanded at draw time and how the cursor measures columns.
fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| if c == '\t' { 2 } else { c.width().unwrap_or(0) })
        .sum()
}

/// Renders source lines for edit mode, keeping a 1:1 mapping between source and
/// display lines. The line under the cursor is shown raw (so its markers and
/// indentation are editable); every other line is decorated in place — the
/// leading marker is replaced with its rendered icon while the text after it
/// stays byte-aligned with the source. This mirrors how editing-markdown
/// previews work (decorate, reveal raw on the cursor line) and keeps nested
/// lists and structural edits reliable.
pub fn edit_lines<'a>(
    content: &str,
    base: usize,
    cursor_offset: usize,
    max_width: usize,
    horizontal_offset: usize,
    symbols: &Symbols,
    theme: &Theme,
) -> Vec<VirtualLine<'a>> {
    // Full-width fills (code backgrounds, heading rules) extend by the horizontal
    // scroll so they still span the viewport once it pans to follow the cursor.
    let fill_width = max_width + horizontal_offset;

    let mut lines = Vec::new();
    let mut start = base;
    // The info string of the open fenced code block. Its lines are literal,
    // never decorated as markdown.
    let mut code: Option<&str> = None;
    // A quote's first line fixes the accent its body lines inherit.
    let mut quote: Option<QuoteStyle> = None;

    // Code lines accumulate here so the whole run is highlighted in one parse,
    // instead of one grammar parse per line.
    let mut run: Vec<(&str, SourceRange<usize>)> = Vec::new();

    for line in content.split_inclusive('\n') {
        let line_range = start..start + line.len();
        start = line_range.end;
        let text = line.strip_suffix('\n').unwrap_or(line);
        let fence = fence_info(text);

        if code.is_some() || fence.is_some() {
            quote = None;
            match fence {
                Some(info) => {
                    lines.extend(code_run_lines(
                        content,
                        base,
                        std::mem::take(&mut run),
                        code,
                        fill_width,
                        theme,
                    ));
                    lines.push(code_line(text, &line_range, fill_width, None, theme));
                    code = code.is_none().then_some(info);
                }
                None => run.push((text, line_range)),
            }
        } else {
            let rest = text.trim_start();
            quote = quote_prefix(rest).map(|(prefix_len, _)| {
                quote.unwrap_or_else(|| quote_style(&rest[prefix_len..], theme))
            });
            lines.extend(edit_line(
                text,
                &line_range,
                line_range.contains(&cursor_offset),
                max_width,
                fill_width,
                quote,
                symbols,
                theme,
            ));
        }
    }
    lines.extend(code_run_lines(content, base, run, code, fill_width, theme));

    lines
}

/// Renders a run of consecutive code lines of `content`, highlighted in one
/// grammar parse when `language` names a grammar. `base` is the source offset
/// of `content`.
fn code_run_lines<'a>(
    content: &str,
    base: usize,
    run: Vec<(&str, SourceRange<usize>)>,
    language: Option<&str>,
    fill_width: usize,
    theme: &Theme,
) -> Vec<VirtualLine<'a>> {
    let text = match (run.first(), run.last()) {
        (Some((_, first)), Some((last_text, last))) => {
            &content[first.start - base..last.start - base + last_text.len()]
        }
        _ => "",
    };
    let tokens = language.and_then(|language| highlight::block_tokens(language, text));
    run.into_iter()
        .enumerate()
        .map(|(index, (text, line_range))| {
            let line_tokens = tokens.as_ref().and_then(|lines| lines.get(index));
            code_line(
                text,
                &line_range,
                fill_width,
                line_tokens.map(Vec::as_slice),
                theme,
            )
        })
        .collect()
}

/// Renders a single non-code source line for edit mode.
#[allow(clippy::too_many_arguments)]
fn edit_line<'a>(
    text: &str,
    line_range: &SourceRange<usize>,
    is_cursor: bool,
    max_width: usize,
    fill_width: usize,
    quote: Option<QuoteStyle>,
    symbols: &Symbols,
    theme: &Theme,
) -> Vec<VirtualLine<'a>> {
    if text.is_empty() {
        return vec![virtual_line!([content_span!(
            "".to_string(),
            line_range.clone()
        )])];
    }

    let indent_len = text.len() - text.trim_start().len();
    let rest = &text[indent_len..];

    // Headings always keep their rendered style (bold, colour, underline) while
    // editing; the `#` markers stay visible but dimmed so they can still be edited.
    if let Some(level) = heading_level(rest) {
        return heading_lines(
            text, line_range, indent_len, level, fill_width, symbols, theme,
        );
    }

    if is_cursor {
        // Raw markers stay visible so they can be edited, but inline marks
        // (bold, italic, code, links) are still live-styled for a WYSIWYG feel.
        let mut runs = source_style_runs(text, theme);
        runs.extend(link_runs(&motion::link_ranges(text), theme));
        if let Some((prefix_len, _)) = quote_prefix(rest) {
            let lines = vec![raw_quote_line(
                text, line_range, indent_len, prefix_len, quote,
            )];
            return style_runs(lines, line_range.start, &runs);
        }
        let lines = render_raw_line(text, Span::default(), line_range, max_width, symbols);
        return style_runs(lines, line_range.start, &runs);
    }

    decorate_line(text, line_range, max_width, quote, symbols, theme)
}

/// The info string of a line that opens or closes a fenced code block
/// (``` ``` ``` or `~~~`), or `None` for any other line.
fn fence_info(text: &str) -> Option<&str> {
    let trimmed = text.trim_start();
    trimmed
        .strip_prefix("```")
        .or_else(|| trimmed.strip_prefix("~~~"))
        .map(|info| info.trim_start_matches(['`', '~']))
}

/// Renders a code-block line literally, with the code background. Its content
/// is never interpreted as markdown. `tokens` is `None` for a fence line or
/// when no grammar matches the language.
fn code_line<'a>(
    text: &str,
    line_range: &SourceRange<usize>,
    fill_width: usize,
    tokens: Option<&[Token]>,
    theme: &Theme,
) -> VirtualLine<'a> {
    let code_bg = Style::new().bg(theme.code_bg);
    let pad = fill_width.saturating_sub(display_width(text) + 1);
    let mut spans = vec![synthetic_span!(Span::styled(" ", code_bg))];
    spans.extend(code_spans(text, line_range, tokens, theme));
    spans.push(synthetic_span!(Span::styled(" ".repeat(pad), code_bg)));
    VirtualLine::new(&spans)
}

/// Content spans for one code line, one per token. The last span runs to the
/// end of the line, before its newline. `tokens` is `None` for plain code (no
/// grammar matched the language).
fn code_spans<'a>(
    line: &str,
    line_range: &SourceRange<usize>,
    tokens: Option<&[Token]>,
    theme: &Theme,
) -> Vec<VirtualSpan<'a>> {
    let code_bg = Style::new().bg(theme.code_bg);
    let plain = [Token {
        range: 0..line.len(),
        kind: None,
    }];
    let tokens = tokens.filter(|tokens| !tokens.is_empty()).unwrap_or(&plain);
    let last = tokens.len() - 1;
    tokens
        .iter()
        .enumerate()
        .map(|(index, token)| {
            let end = match index == last {
                true => line_range.start + line.len(),
                false => line_range.start + token.range.end,
            };
            let style = token
                .kind
                .map_or(code_bg, |kind| code_bg.fg(kind.color(&theme.syntax)));
            content_span!(
                Span::styled(line[token.range.clone()].to_string(), style),
                line_range.start + token.range.start..end
            )
        })
        .collect()
}

/// Renders a heading line for edit mode: the `#` markers are kept (dimmed) so
/// they remain editable, the title carries its heading style, and H1/H2 get
/// their underline rule — matching how headings look when not editing.
fn heading_lines<'a>(
    text: &str,
    line_range: &SourceRange<usize>,
    indent_len: usize,
    level: usize,
    fill_width: usize,
    symbols: &Symbols,
    theme: &Theme,
) -> Vec<VirtualLine<'a>> {
    let marker_end = (indent_len + level + 1).min(text.len());
    let title = &text[marker_end..];
    let start = line_range.start;

    let mut lines = vec![virtual_line!([
        content_span!(text[..indent_len].to_string(), start..start + indent_len),
        content_span!(
            text[indent_len..marker_end].to_string().fg(theme.muted),
            (start + indent_len)..(start + marker_end)
        ),
        content_span!(
            heading_span(title, level, theme),
            (start + marker_end)..line_range.end
        )
    ])];

    match level {
        1 => lines.push(virtual_line!([synthetic_span!(Span::raw(
            symbols.h1_underline.repeat(fill_width)
        ))])),
        2 => lines.push(virtual_line!([synthetic_span!(symbols
            .h2_underline
            .repeat(fill_width)
            .fg(theme.heading_2.fg()))])),
        _ => {}
    }
    lines
}

/// Renders the cursor's block-quote line raw, but with the `>` markers (all
/// nesting levels) coloured to match the rendered `┃` markers on other lines.
fn raw_quote_line<'a>(
    text: &str,
    line_range: &SourceRange<usize>,
    indent_len: usize,
    prefix_len: usize,
    quote: Option<QuoteStyle>,
) -> VirtualLine<'a> {
    let start = line_range.start;
    let marker_end = indent_len + prefix_len;
    let color = quote.map_or(Color::Magenta, |quote| quote.color);
    virtual_line!([
        content_span!(text[..indent_len].to_string(), start..start + indent_len),
        content_span!(
            text[indent_len..marker_end].to_string().fg(color),
            (start + indent_len)..(start + marker_end)
        ),
        content_span!(
            text[marker_end..].to_string(),
            (start + marker_end)..line_range.end
        )
    ])
}

/// Renders one non-cursor source line with its marker replaced by a rendered
/// icon. The content span starts after the marker, so it stays byte-aligned
/// with the source and the cursor can target it (revealing the raw line).
fn decorate_line<'a>(
    text: &str,
    line_range: &SourceRange<usize>,
    max_width: usize,
    quote: Option<QuoteStyle>,
    symbols: &Symbols,
    theme: &Theme,
) -> Vec<VirtualLine<'a>> {
    let indent_len = text.len() - text.trim_start().len();
    let rest = &text[indent_len..];
    // Expand tabs to spaces (the terminal collapses raw tabs, which would hide
    // the indentation) and derive nesting depth from the visible width.
    let indent = text[..indent_len].replace('\t', "  ");
    let depth = indent.chars().count() / 2;
    let prefix = Span::raw(indent);

    let render = |marker: Option<Span<'static>>, content_start: usize, content: Span<'a>| {
        let content_range = (line_range.start + content_start)..line_range.end;
        let lines = text_wrap(
            &content,
            prefix.clone(),
            &content_range,
            max_width,
            marker,
            &RenderStyle::Visual,
            symbols,
        );
        let rest = &text[content_start..];
        let mut runs = source_style_runs(rest, theme);
        runs.extend(link_runs(&motion::link_ranges(rest), theme));
        style_runs(lines, content_range.start, &runs)
    };

    if let Some((checked, marker_len)) = task_marker(rest) {
        let content_start = indent_len + marker_len;
        let (icon, content) = if checked {
            (
                Span::styled(format!("{} ", symbols.task_checked), theme.task.to_style()),
                Span::raw(text[content_start..].to_string())
                    .fg(theme.muted)
                    .add_modifier(Modifier::CROSSED_OUT),
            )
        } else {
            (
                format!("{} ", symbols.task_unchecked).fg(theme.muted),
                Span::raw(text[content_start..].to_string()),
            )
        };
        return render(Some(icon), content_start, content);
    }
    if let Some(marker_len) = unordered_marker(rest) {
        let bullet = if symbols.list_markers.is_empty() {
            "-"
        } else {
            &symbols.list_markers[depth % symbols.list_markers.len()]
        };
        let content_start = indent_len + marker_len;
        return render(
            Some(Span::styled(
                format!("{bullet} "),
                theme.list_marker.to_style(),
            )),
            content_start,
            Span::raw(text[content_start..].to_string()),
        );
    }
    if let Some(marker_len) = ordered_marker(rest) {
        let content_start = indent_len + marker_len;
        return render(
            Some(Span::styled(
                rest[..marker_len].to_string(),
                theme.list_marker.to_style(),
            )),
            content_start,
            Span::raw(text[content_start..].to_string()),
        );
    }
    if let Some((prefix_len, levels)) = quote_prefix(rest) {
        let content_start = indent_len + prefix_len;
        let quote = quote.unwrap_or_default();
        return render(
            Some(Span::raw(quote.bar().repeat(levels)).fg(quote.color)),
            content_start,
            Span::raw(text[content_start..].to_string()),
        );
    }

    render(None, indent_len, Span::raw(rest.to_string()))
}

/// Number of leading `#` for an ATX heading (`# ` .. `###### `), else `None`.
fn heading_level(rest: &str) -> Option<usize> {
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    ((1..=6).contains(&hashes) && rest.as_bytes().get(hashes) == Some(&b' ')).then_some(hashes)
}

/// Byte length of a `- [ ] ` task marker and whether it is checked.
fn task_marker(rest: &str) -> Option<(bool, usize)> {
    let bytes = rest.as_bytes();
    let valid = matches!(bytes.first(), Some(b'-' | b'*' | b'+'))
        && bytes.get(1) == Some(&b' ')
        && bytes.get(2) == Some(&b'[')
        && bytes.get(4) == Some(&b']')
        && bytes.get(5) == Some(&b' ');
    valid.then(|| (matches!(bytes.get(3), Some(b'x' | b'X')), 6))
}

/// Byte length of a `- `/`* `/`+ ` unordered list marker.
fn unordered_marker(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    (matches!(bytes.first(), Some(b'-' | b'*' | b'+')) && bytes.get(1) == Some(&b' ')).then_some(2)
}

/// Byte length of a `1. `/`1) ` ordered list marker.
fn ordered_marker(rest: &str) -> Option<usize> {
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    let bytes = rest.as_bytes();
    (digits > 0
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && bytes.get(digits + 1) == Some(&b' '))
    .then_some(digits + 2)
}

/// Byte length and nesting level of a block-quote prefix, consuming every
/// leading `>` marker (e.g. `> > ` is two levels) so nested quotes are coloured
/// in full.
fn quote_prefix(rest: &str) -> Option<(usize, usize)> {
    let bytes = rest.as_bytes();
    let mut len = 0;
    let mut levels = 0;
    while bytes.get(len) == Some(&b'>') {
        len += 1;
        levels += 1;
        if bytes.get(len) == Some(&b' ') {
            len += 1;
        }
    }
    (levels > 0).then_some((len, levels))
}

fn heading_span<'a>(text: &str, level: usize, theme: &Theme) -> Span<'a> {
    Span::styled(text.to_string(), theme.heading(level).to_style())
}

pub fn text_wrap<'a>(
    text: &Span<'a>,
    prefix: Span<'static>,
    source_range: &SourceRange<usize>,
    width: usize,
    marker: Option<Span<'static>>,
    option: &RenderStyle,
    symbols: &Symbols,
) -> Vec<VirtualLine<'a>> {
    text_wrap_internal(
        &text.content,
        text.style,
        prefix,
        source_range,
        width,
        marker,
        option,
        symbols,
    )
}

// FIXME: Use options struct or similar
#[allow(clippy::too_many_arguments)]
pub fn heading<'a>(
    level: ast::HeadingLevel,
    content: &str,
    prefix: Span<'static>,
    text: &RichText,
    source_range: &SourceRange<usize>,
    max_width: usize,
    horizontal_offset: usize,
    option: &RenderStyle,
    symbols: &Symbols,
    theme: &Theme,
) -> VirtualBlock<'a> {
    use ast::HeadingLevel::*;

    let (text, heading_source_range, remaining) = match option {
        RenderStyle::Visual | RenderStyle::Reader => (text.to_string(), source_range.clone(), None),
        RenderStyle::Raw => {
            let node_content = content.get(source_range.clone()).unwrap_or(content);
            match node_content.split_once('\n') {
                Some((first, rest)) => {
                    let end = (source_range.start + first.len()).min(source_range.end);
                    (
                        first.to_string(),
                        source_range.start..end,
                        Some(!rest.is_empty()),
                    )
                }
                None => (node_content.to_string(), source_range.clone(), None),
            }
        }
    };

    let prefix_width = prefix.width();

    let h = |marker: Span<'static>, content: Span<'a>| {
        let mut wrapped_heading = text_wrap(
            &content,
            prefix.clone(),
            &heading_source_range,
            max_width,
            Some(marker),
            option,
            symbols,
        );

        if option.is_styled() {
            wrapped_heading.push(empty_virtual_line!());
        }
        wrapped_heading
    };

    let h_with_underline = |content: Span<'a>, underline: Span<'static>| {
        let mut wrapped_heading = text_wrap(
            &content,
            prefix.clone(),
            &heading_source_range,
            max_width,
            None,
            option,
            symbols,
        );
        wrapped_heading.push(virtual_line!([synthetic_span!(underline)]));
        wrapped_heading
    };

    // Extend the underline by the horizontal scroll so it still spans the viewport when panned.
    let underline_width = (max_width + horizontal_offset).saturating_sub(prefix_width);
    let mut lines = match level {
        H1 => h_with_underline(
            Span::styled(
                if option.is_styled() {
                    text.to_uppercase()
                } else {
                    text
                },
                theme.heading(1).to_style(),
            ),
            symbols
                .h1_underline
                .repeat(underline_width)
                .fg(theme.heading_1.fg()),
        ),
        H2 => h_with_underline(
            Span::styled(text, theme.heading(2).to_style()),
            symbols
                .h2_underline
                .repeat(underline_width)
                .fg(theme.heading_2.fg()),
        ),
        H3 => h(
            format!("{} ", symbols.h3_marker).fg(theme.heading_3.fg()),
            Span::styled(text, theme.heading(3).to_style()),
        ),
        H4 => h(
            format!("{} ", symbols.h4_marker).fg(theme.heading_4.fg()),
            Span::styled(text, theme.heading(4).to_style()),
        ),
        H5 => h(
            format!("{} ", symbols.h5_marker).fg(theme.heading_5.fg()),
            Span::styled(
                match symbols.h5_font_style {
                    Some(style) => stylize(&text, style),
                    None => text,
                },
                theme.heading(5).to_style(),
            ),
        ),
        H6 => h(
            format!("{} ", symbols.h6_marker).fg(theme.heading_6.fg()),
            Span::styled(
                match symbols.h6_font_style {
                    Some(style) => stylize(&text, style),
                    None => text,
                },
                theme.heading(6).to_style(),
            ),
        ),
    };

    if remaining == Some(true) {
        // +1 skip the `\n` that we split on.
        let remaining_start = (heading_source_range.end + 1).min(source_range.end);
        let remaining_range = remaining_start..source_range.end;
        lines.extend(render_raw(
            content,
            &remaining_range,
            max_width,
            prefix.clone(),
            symbols,
        ));
    }

    VirtualBlock::new(&lines, source_range)
}

pub fn render_raw<'a>(
    content: &str,
    source_range: &SourceRange<usize>,
    max_width: usize,
    prefix: Span<'static>,
    symbols: &Symbols,
) -> Vec<VirtualLine<'a>> {
    // `content` is the whole document; slice down to this node's source text.
    let content = content.get(source_range.clone()).unwrap_or(content);
    let mut current_range_start = source_range.start;

    let mut lines = content
        .lines()
        .flat_map(|line| {
            // TODO: Make sure that the line cannot exceed the source range end
            let line_range = line_range(current_range_start, line.len(), true);
            current_range_start = line_range.end;

            if line.is_empty() {
                vec![virtual_line!([
                    synthetic_span!(prefix.clone()),
                    content_span!("".to_string(), line_range)
                ])]
            } else {
                render_raw_line(line, prefix.clone(), &line_range, max_width, symbols)
            }
        })
        .collect::<Vec<_>>();

    // When content is empty (e.g. empty file), produce a content line so the
    // cursor has something to land on.
    if lines.is_empty() {
        lines.push(virtual_line!([
            synthetic_span!(prefix.clone()),
            content_span!("".to_string(), source_range)
        ]));
    }

    lines.push(empty_virtual_line!());
    lines
}

// TODO: Bundle the shared render context (max_width, option, symbols, theme)
// into a struct passed by reference. The same group threads through task, item
// and decorate_line, so one type removes the argument count here and there.
#[allow(clippy::too_many_arguments)]
pub fn paragraph<'a>(
    content: &str,
    prefix: Span<'static>,
    text: &RichText,
    source_range: &SourceRange<usize>,
    max_width: usize,
    option: &RenderStyle,
    symbols: &Symbols,
    theme: &Theme,
    selected_link: Option<&Range<usize>>,
) -> VirtualBlock<'a> {
    let lines = match option {
        RenderStyle::Raw => render_raw(content, source_range, max_width, prefix, symbols),
        RenderStyle::Visual | RenderStyle::Reader => {
            let mut runs = segment_style_runs(text, theme);
            runs.extend(rich_link_runs(text, selected_link, theme));
            let text = text.plain_text();
            let line_starts = text.split_inclusive('\n').scan(0, |start, line| {
                let line_start = *start;
                *start += line.len();
                Some(line_start)
            });

            let mut lines = text_line_ranges(content, source_range.start, &text)
                .zip(line_starts)
                .flat_map(|((line, line_range), line_start)| {
                    let lines = text_wrap(
                        &line.to_string().into(),
                        prefix.clone(),
                        &line_range,
                        max_width,
                        None,
                        option,
                        symbols,
                    );
                    let line_runs = shift_runs(&runs, line_start..line_start + line.len());
                    style_runs(lines, line_range.start, &line_runs)
                })
                .collect::<Vec<_>>();

            if prefix.to_string().is_empty() {
                lines.extend([empty_virtual_line!()]);
            }

            lines
        }
    };

    VirtualBlock::new(&lines, source_range)
}

/// Inputs that stay fixed for a whole layout pass, threaded through every
/// block renderer instead of being repeated in each signature.
pub struct RenderContext<'c> {
    pub content: &'c str,
    pub max_width: usize,
    pub horizontal_offset: usize,
    pub option: &'c RenderStyle,
    pub symbols: &'c Symbols,
    pub theme: &'c Theme,
    pub code_cache: &'c mut CodeCache,
    pub selected_link: Option<Range<usize>>,
    pub images: &'c ImageContext,
}

pub fn code_block<'a>(
    prefix: Span<'static>,
    lang: Option<&str>,
    text: &RichText,
    source_range: &SourceRange<usize>,
    context: &mut RenderContext<'_>,
) -> VirtualBlock<'a> {
    let RenderContext {
        content,
        max_width,
        horizontal_offset,
        option,
        theme,
        ..
    } = *context;
    // Extend the background by the horizontal scroll so it still spans the viewport when panned.
    let diagram = matches!(option, RenderStyle::Visual | RenderStyle::Reader)
        .then(|| ImageSource::mermaid(lang, text))
        .flatten()
        .map(|source| context.images.placement(&source, None, max_width));
    if let Some(Placement::Image { key, size }) = diagram {
        return image(size, source_range, key);
    }

    let fill_width = max_width + horizontal_offset;
    let code_bg = theme.code_bg;
    let lines = match option {
        RenderStyle::Raw => {
            let content = content.get(source_range.clone()).unwrap_or(content);
            let mut current_range_start = source_range.start;

            let mut lines = content
                .lines()
                .map(|line| {
                    let line_range = line_range(current_range_start, line.len(), true);
                    current_range_start = line_range.end;

                    virtual_line!([
                        synthetic_span!(prefix.clone()),
                        synthetic_span!(Span::styled(" ", Style::new().bg(code_bg))),
                        content_span!(line.to_string().bg(code_bg), line_range),
                        synthetic_span!(" "
                            .repeat(
                                fill_width
                                    .saturating_sub(prefix.width() + line.chars().count())
                                    .saturating_sub(1)
                            )
                            .bg(code_bg)),
                    ])
                })
                .collect::<Vec<_>>();

            lines.push(empty_virtual_line!());
            lines
        }
        RenderStyle::Visual | RenderStyle::Reader => {
            let text = text.plain_text();

            let padding_line = virtual_line!([
                synthetic_span!(prefix.clone()),
                synthetic_span!(" "
                    .repeat(fill_width.saturating_sub(prefix.width()))
                    .bg(code_bg))
            ]);

            // Only a fenced block has a language, even an empty one, and a fence line to skip.
            let raw = content.get(source_range.clone()).unwrap_or("");
            let after_fence = lang.and(raw.find('\n')).map_or(0, |index| index + 1);

            // A whole-block parse, cached by (language, text), so an unrelated
            // edit elsewhere in the document does not re-run the syntax grammar
            // on every unchanged code block.
            let block_tokens =
                lang.and_then(|language| context.code_cache.get_or_compute(language, &text));

            let mut lines = vec![padding_line.clone()];
            lines.extend(
                text_line_ranges(content, source_range.start + after_fence, &text)
                    .enumerate()
                    .map(|(index, (line, source_range))| {
                        let mut spans = vec![
                            synthetic_span!(prefix.clone()),
                            synthetic_span!(Span::styled(" ", Style::new().bg(code_bg))),
                        ];
                        let ranges = block_tokens
                            .as_ref()
                            .and_then(|lines| lines.get(index))
                            .map(Vec::as_slice);
                        spans.extend(code_spans(line, &source_range, ranges, theme));
                        spans.push(synthetic_span!(" "
                            .repeat(
                                fill_width
                                    .saturating_sub(prefix.width() + line.chars().count())
                                    .saturating_sub(1)
                            )
                            .bg(code_bg)));
                        VirtualLine::new(&spans)
                    }),
            );
            lines.extend([padding_line]);
            lines.extend([empty_virtual_line!()]);
            lines
        }
    };

    VirtualBlock::new(&lines, source_range)
}

pub fn list<'a>(
    prefix: Span<'static>,
    nodes: &[ast::Node],
    source_range: &SourceRange<usize>,
    list_depth: usize,
    context: &mut RenderContext<'_>,
) -> VirtualBlock<'a> {
    let RenderContext {
        content,
        max_width,
        option,
        symbols,
        ..
    } = *context;
    let lines = match option {
        RenderStyle::Raw => render_raw(content, source_range, max_width, prefix, symbols),
        RenderStyle::Visual | RenderStyle::Reader => {
            let preserve_empty_lines = matches!(option, RenderStyle::Visual);
            let mut lines: Vec<VirtualLine<'a>> = nodes
                .iter()
                .enumerate()
                .flat_map(|(i, node)| {
                    let mut lines = Vec::new();

                    if preserve_empty_lines && i > 0 {
                        let prev_slice = content
                            .get(nodes[i - 1].source_range().clone())
                            .unwrap_or("");
                        let empties = trailing_empty_lines(prev_slice);
                        lines.extend(
                            (0..empties).map(|_| virtual_line!([synthetic_span!(prefix.clone())])),
                        );
                    }

                    lines.extend(render_node(node, prefix.clone(), list_depth, context).lines);
                    lines
                })
                .collect();

            if prefix.to_string().is_empty() {
                lines.extend([empty_virtual_line!()]);
            }
            lines
        }
    };

    VirtualBlock::new(&lines, source_range)
}

/// Counts trailing empty lines at the end of a source slice.
pub(crate) fn trailing_empty_lines(slice: &str) -> usize {
    slice
        .lines()
        .rev()
        .take_while(|line| line.trim().is_empty())
        .count()
}

pub fn task<'a>(
    prefix: Span<'static>,
    kind: &ast::TaskKind,
    nodes: &[ast::Node],
    source_range: &SourceRange<usize>,
    list_depth: usize,
    context: &mut RenderContext<'_>,
) -> VirtualBlock<'a> {
    let RenderContext {
        content,
        max_width,
        option,
        symbols,
        theme,
        ..
    } = *context;
    let lines = match option {
        RenderStyle::Raw => render_raw(content, source_range, max_width, prefix, symbols),
        RenderStyle::Visual | RenderStyle::Reader => {
            let Some((text, rest)) = nodes.split_first().and_then(|(first, rest)| {
                let text = first.rich_text()?;
                Some((text, rest))
            }) else {
                return VirtualBlock::new(&[], source_range);
            };

            let mut runs = segment_style_runs(text, theme);
            runs.extend(rich_link_runs(text, context.selected_link.as_ref(), theme));
            let text = text.to_string();
            let (marker, text) = match kind {
                ast::TaskKind::Unchecked => (
                    format!("{} ", symbols.task_unchecked).fg(theme.muted),
                    text.into(),
                ),
                ast::TaskKind::LooselyChecked => (
                    Span::styled(format!("{} ", symbols.task_checked), theme.task.to_style()),
                    text.fg(theme.muted),
                ),
                ast::TaskKind::Checked => (
                    Span::styled(format!("{} ", symbols.task_checked), theme.task.to_style()),
                    text.fg(theme.muted).add_modifier(Modifier::CROSSED_OUT),
                ),
            };

            let mut lines = style_runs(
                text_wrap(
                    &text,
                    prefix.clone(),
                    source_range,
                    max_width,
                    Some(marker),
                    option,
                    symbols,
                ),
                source_range.start,
                &runs,
            );

            lines.extend(rest.iter().flat_map(|node| {
                render_node(node, prefix.merge("  ".into()), list_depth + 1, context).lines
            }));

            lines
        }
    };

    VirtualBlock::new(&lines, source_range)
}

pub fn item<'a>(
    prefix: Span<'static>,
    kind: &ast::ItemKind,
    nodes: &[ast::Node],
    source_range: &SourceRange<usize>,
    list_depth: usize,
    context: &mut RenderContext<'_>,
) -> VirtualBlock<'a> {
    let RenderContext {
        content,
        max_width,
        option,
        symbols,
        theme,
        ..
    } = *context;
    let lines = match option {
        RenderStyle::Raw => render_raw(content, source_range, max_width, prefix, symbols),
        RenderStyle::Visual | RenderStyle::Reader => {
            let Some((text, rest)) = nodes.split_first().and_then(|(first, rest)| {
                let text = first.rich_text()?;
                Some((text, rest))
            }) else {
                return VirtualBlock::new(&[], source_range);
            };

            let mut runs = segment_style_runs(text, theme);
            runs.extend(rich_link_runs(text, context.selected_link.as_ref(), theme));
            let text = text.to_string();

            let marker = match kind {
                ast::ItemKind::Ordered(i) => {
                    Span::styled(format!("{i}. "), theme.list_marker.to_style())
                }
                ast::ItemKind::Unordered => {
                    let marker = if symbols.list_markers.is_empty() {
                        "-"
                    } else {
                        &symbols.list_markers[list_depth % symbols.list_markers.len()]
                    };
                    Span::styled(format!("{marker} "), theme.list_marker.to_style())
                }
            };

            let mut lines = style_runs(
                text_wrap(
                    &text.into(),
                    // TODO: Make the visual marker a separate prefix so we do not repeat it
                    prefix.clone(),
                    source_range,
                    max_width,
                    Some(marker),
                    option,
                    symbols,
                ),
                source_range.start,
                &runs,
            );

            lines.extend(rest.iter().flat_map(|node| {
                render_node(node, prefix.merge("  ".into()), list_depth + 1, context).lines
            }));

            lines
        }
    };

    VirtualBlock::new(&lines, source_range)
}

/// Pairs each line of parsed `text` with the source range of the line it comes
/// from, starting at `start`. The parser strips indentation and quote markers from
/// the text, so a range measured from the text length alone drifts off the source.
fn text_line_ranges<'a>(
    content: &'a str,
    start: usize,
    text: &'a str,
) -> impl Iterator<Item = (&'a str, SourceRange<usize>)> + 'a {
    let source_lines = content
        .get(start..)
        .unwrap_or_default()
        .split_inclusive('\n')
        .scan(start, |line_start, line| {
            let range = *line_start..*line_start + line.len();
            *line_start = range.end;
            Some((line.trim_end_matches(['\n', '\r']), range))
        });

    text.lines()
        .zip(source_lines)
        .map(|(line, (source_line, range))| {
            let text_start = source_line.strip_suffix(line).map_or_else(
                || source_line.len() - source_line.trim_start().len(),
                str::len,
            );
            (line, range.start + text_start..range.end)
        })
}

pub fn line_range(start: usize, line_width: usize, newline: bool) -> SourceRange<usize> {
    // NOTE: When the content is replaced by rope the new lines are kept
    // + 1 for newline
    let end = start + line_width + if newline { 1 } else { 0 };
    start..end
}

/// Colour and bar a quote block's body lines inherit from its first line while
/// editing, since they carry no `[!kind]` marker of their own.
#[derive(Clone, Copy)]
struct QuoteStyle {
    color: Color,
    callout: bool,
}

impl Default for QuoteStyle {
    fn default() -> Self {
        Self {
            color: Color::Magenta,
            callout: false,
        }
    }
}

impl QuoteStyle {
    fn bar(&self) -> &'static str {
        if self.callout {
            CALLOUT_BAR
        } else {
            QUOTE_BAR
        }
    }
}

fn quote_style(first_line: &str, theme: &Theme) -> QuoteStyle {
    match ast::parse_callout_marker(first_line) {
        Some(marker) => QuoteStyle {
            color: callout_color(&Some(marker.kind), theme),
            callout: true,
        },
        None => QuoteStyle {
            color: theme.blockquote.fg(),
            callout: false,
        },
    }
}

/// Per-kind accent colour for a callout block quote; plain quotes (`None`) keep
/// the default magenta border.
fn callout_color(kind: &Option<ast::BlockQuoteKind>, theme: &Theme) -> Color {
    use ast::BlockQuoteKind::*;
    match kind {
        None => theme.blockquote.fg(),
        Some(Note | Info | Todo) => theme.info,
        Some(Abstract | Tip) => theme.heading_3.fg(),
        Some(Success) => theme.success,
        Some(Question | Warning) => theme.warning,
        Some(Failure | Danger | Bug) => theme.error,
        Some(Example) => theme.accent,
        Some(Quote) => theme.muted,
    }
}

/// Header label shown next to the icon on a callout's first line.
fn callout_label(kind: &ast::BlockQuoteKind) -> &'static str {
    use ast::BlockQuoteKind::*;
    match kind {
        Note => "Note",
        Abstract => "Abstract",
        Info => "Info",
        Todo => "Todo",
        Tip => "Tip",
        Success => "Success",
        Question => "Question",
        Warning => "Warning",
        Failure => "Failure",
        Danger => "Danger",
        Bug => "Bug",
        Example => "Example",
        Quote => "Quote",
    }
}

/// Configurable icon for a callout kind, pulled from the active symbol set.
fn callout_symbol<'a>(kind: &ast::BlockQuoteKind, symbols: &'a Symbols) -> &'a str {
    use ast::BlockQuoteKind::*;
    match kind {
        Note => &symbols.callout_note,
        Abstract => &symbols.callout_abstract,
        Info => &symbols.callout_info,
        Todo => &symbols.callout_todo,
        Tip => &symbols.callout_tip,
        Success => &symbols.callout_success,
        Question => &symbols.callout_question,
        Warning => &symbols.callout_warning,
        Failure => &symbols.callout_failure,
        Danger => &symbols.callout_danger,
        Bug => &symbols.callout_bug,
        Example => &symbols.callout_example,
        Quote => &symbols.callout_quote,
    }
}

pub fn block_quote<'a>(
    prefix: Span<'static>,
    kind: &Option<ast::BlockQuoteKind>,
    title: &Option<String>,
    nodes: &[ast::Node],
    source_range: &SourceRange<usize>,
    context: &mut RenderContext<'_>,
) -> VirtualBlock<'a> {
    let RenderContext {
        content,
        max_width,
        option,
        symbols,
        theme,
        ..
    } = *context;
    let color = callout_color(kind, theme);
    let bar = if kind.is_some() {
        CALLOUT_BAR
    } else {
        QUOTE_BAR
    };
    let lines = match option {
        RenderStyle::Raw => render_raw(content, source_range, max_width, prefix, symbols),
        RenderStyle::Visual | RenderStyle::Reader => {
            let is_root = prefix.to_string().is_empty();
            let bar_prefix = || prefix.merge(Span::raw(bar).fg(color));

            let mut lines: Vec<VirtualLine<'a>> = kind
                .iter()
                .map(|kind| {
                    let label = title
                        .clone()
                        .unwrap_or_else(|| callout_label(kind).to_string());
                    virtual_line!([
                        synthetic_span!(bar_prefix()),
                        synthetic_span!(Span::styled(
                            format!("{} {}", callout_symbol(kind, symbols), label),
                            Style::new().fg(color).add_modifier(Modifier::BOLD),
                        ))
                    ])
                })
                .collect();

            for (i, node) in nodes.iter().enumerate() {
                lines.extend(render_node(node, bar_prefix(), 0, context).lines);
                if is_root && i != nodes.len() - 1 {
                    lines.push(virtual_line!([synthetic_span!(bar_prefix())]));
                }
            }

            if is_root {
                lines.push(empty_virtual_line!());
            }

            lines
        }
    };

    VirtualBlock::new(&lines, source_range)
}

/// Every table column is at least one cell wide so a border is always drawable.
const MIN_COLUMN_WIDTH: usize = 1;

// FIXME: Use options struct or similar
#[allow(clippy::too_many_arguments)]
pub fn table<'a>(
    content: &str,
    prefix: Span<'static>,
    alignments: &[ast::Alignment],
    head: &[RichText],
    rows: &[Vec<RichText>],
    source_range: &SourceRange<usize>,
    max_width: usize,
    option: &RenderStyle,
    symbols: &Symbols,
) -> VirtualBlock<'a> {
    let lines = match option {
        RenderStyle::Raw => render_raw(content, source_range, max_width, prefix, symbols),
        // The table renders boxed both for reading and while editing (when this is
        // not the active block). The active block reveals the cursor's row raw via
        // `edit_table`.
        RenderStyle::Visual | RenderStyle::Reader => render_table(
            content,
            &prefix,
            alignments,
            head,
            rows,
            source_range,
            max_width,
        ),
    };

    VirtualBlock::new(&lines, source_range)
}

/// Renders the active table block while editing: every row is boxed except the one under the
/// cursor, which is shown raw so its pipes stay byte-aligned with the source and stay editable —
/// the same "decorate, reveal raw on the cursor line" pattern used for lists and headings.
///
/// Columns and alignments are derived from the live buffer (not the possibly stale AST) so the box
/// tracks in-flight edits. Until the buffer holds a header and a delimiter row, the whole block is
/// edited raw line by line.
pub fn edit_table<'a>(
    content: &str,
    base: usize,
    cursor_offset: usize,
    max_width: usize,
    horizontal_offset: usize,
    symbols: &Symbols,
    theme: &Theme,
) -> Vec<VirtualLine<'a>> {
    let prefix = Span::default();

    let mut source_lines = Vec::new();
    let mut start = base;
    for line in content.split_inclusive('\n') {
        let range = start..start + line.len();
        start = range.end;
        source_lines.push((line.strip_suffix('\n').unwrap_or(line).to_string(), range));
    }
    while source_lines
        .last()
        .is_some_and(|(text, _)| text.trim().is_empty())
    {
        source_lines.pop();
    }

    // Box only a buffer that actually parses as a table — the authoritative test,
    // matching exactly what read mode shows. The moment the syntax breaks (a bad
    // delimiter, a mismatched column count, a deleted row), it parses as a paragraph
    // instead, so we fall back to raw line-by-line editing and the broken markdown
    // stays visible and fixable.
    if !matches!(
        crate::note_editor::parser::from_str(content).as_slice(),
        [ast::Node::Table { .. }]
    ) {
        return edit_lines(
            content,
            base,
            cursor_offset,
            max_width,
            horizontal_offset,
            symbols,
            theme,
        );
    }

    let mut header = split_table_row(&source_lines[0].0);
    let alignments = split_table_row(&source_lines[1].0)
        .iter()
        .map(|cell| parse_alignment(cell))
        .collect::<Vec<_>>();

    let mut body = source_lines[2..]
        .iter()
        .map(|(text, _)| split_table_row(text))
        .collect::<Vec<_>>();

    let columns = header
        .len()
        .max(alignments.len())
        .max(body.iter().map(Vec::len).max().unwrap_or(0));
    header.resize(columns, String::new());
    body.iter_mut()
        .for_each(|row| row.resize(columns, String::new()));

    let available = max_width.saturating_sub(prefix.width());
    let widths = table_column_widths(&header, &body, columns, available);

    let on_cursor = |range: &SourceRange<usize>| range.contains(&cursor_offset);
    let raw = |text: &str, range: &SourceRange<usize>| {
        render_raw_line(text, prefix.clone(), range, max_width, symbols)
    };

    let mut lines = vec![table_rule(&prefix, &widths, None, '┌', '┬', '┐')];

    let (header_text, header_range) = &source_lines[0];
    if on_cursor(header_range) {
        lines.extend(raw(header_text, header_range));
    } else {
        lines.extend(table_content_rows(
            &prefix,
            &header,
            &widths,
            &alignments,
            true,
            Some(header_range.clone()),
        ));
    }

    // The delimiter row renders as a separator unless the cursor is on it. Anchoring its source
    // range keeps it reachable so it can be edited. With no body rows it closes the box.
    let (delimiter_text, delimiter_range) = &source_lines[1];
    if on_cursor(delimiter_range) {
        lines.extend(raw(delimiter_text, delimiter_range));
        if body.is_empty() {
            lines.push(table_rule(&prefix, &widths, None, '└', '┴', '┘'));
        }
    } else {
        let (left, junction, right) = if body.is_empty() {
            ('└', '┴', '┘')
        } else {
            ('├', '┼', '┤')
        };
        lines.push(table_rule(
            &prefix,
            &widths,
            Some(delimiter_range.clone()),
            left,
            junction,
            right,
        ));
    }

    for (i, row) in body.iter().enumerate() {
        let (text, range) = &source_lines[i + 2];
        if on_cursor(range) {
            lines.extend(raw(text, range));
        } else {
            lines.extend(table_content_rows(
                &prefix,
                row,
                &widths,
                &alignments,
                false,
                Some(range.clone()),
            ));
        }
        let (left, junction, right) = if i + 1 == body.len() {
            ('└', '┴', '┘')
        } else {
            ('├', '┼', '┤')
        };
        lines.push(table_rule(&prefix, &widths, None, left, junction, right));
    }

    lines
}

/// Splits a table source row on its pipes into trimmed cell strings, tolerating rows with or
/// without the optional leading and trailing pipe.
fn split_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    trimmed
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// Reads a column's alignment from its delimiter cell (`:---`, `:--:`, `---:`).
fn parse_alignment(cell: &str) -> ast::Alignment {
    let cell = cell.trim();
    match (cell.starts_with(':'), cell.ends_with(':')) {
        (true, true) => ast::Alignment::Center,
        (false, true) => ast::Alignment::Right,
        (true, false) => ast::Alignment::Left,
        (false, false) => ast::Alignment::None,
    }
}

/// Renders a bordered table whose columns shrink to fit `max_width`, wrapping long cell text onto
/// extra rows. Border and padding cells are synthetic; the first display line of each source row
/// carries that row's source range so the read-mode cursor can traverse the table.
fn render_table<'a>(
    content: &str,
    prefix: &Span<'static>,
    alignments: &[ast::Alignment],
    head: &[RichText],
    rows: &[Vec<RichText>],
    source_range: &SourceRange<usize>,
    max_width: usize,
) -> Vec<VirtualLine<'a>> {
    let columns = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if columns == 0 {
        return vec![empty_virtual_line!()];
    }

    let header = table_cells(head, columns);
    let body = rows
        .iter()
        .map(|row| table_cells(row, columns))
        .collect::<Vec<_>>();

    let available = max_width.saturating_sub(prefix.width());
    let widths = table_column_widths(&header, &body, columns, available);
    let source_lines = table_source_lines(content, source_range);

    let mut lines = vec![table_rule(prefix, &widths, None, '┌', '┬', '┐')];
    lines.extend(table_content_rows(
        prefix,
        &header,
        &widths,
        alignments,
        true,
        source_lines.first().cloned(),
    ));

    // A header-only table (no body rows) closes right after the header.
    if body.is_empty() {
        lines.push(table_rule(prefix, &widths, None, '└', '┴', '┘'));
    } else {
        lines.push(table_rule(prefix, &widths, None, '├', '┼', '┤'));
        for (i, row) in body.iter().enumerate() {
            // Skip the header line and the delimiter line to reach this row's source.
            let row_source = source_lines.get(i + 2).cloned();
            lines.extend(table_content_rows(
                prefix, row, &widths, alignments, false, row_source,
            ));
            let (left, junction, right) = if i + 1 == body.len() {
                ('└', '┴', '┘')
            } else {
                ('├', '┼', '┤')
            };
            lines.push(table_rule(prefix, &widths, None, left, junction, right));
        }
    }

    lines.push(empty_virtual_line!());
    lines
}

/// Flattens a row's cells to single-line strings, padding short rows out to `columns`.
fn table_cells(cells: &[RichText], columns: usize) -> Vec<String> {
    let mut row = cells
        .iter()
        .map(|cell| cell.to_string().replace('\n', " "))
        .collect::<Vec<_>>();
    row.resize(columns, String::new());
    row
}

/// Source range per line of the table's raw markdown, so display rows can map back to source.
fn table_source_lines(content: &str, source_range: &SourceRange<usize>) -> Vec<SourceRange<usize>> {
    let table = content.get(source_range.clone()).unwrap_or("");
    let mut start = source_range.start;
    table
        .split_inclusive('\n')
        .map(|line| {
            let range = start..start + line.len();
            start = range.end;
            range
        })
        .collect()
}

/// Picks a width per column. Each column wants its natural (longest cell) width but never less
/// than its longest word. When the natural widths fit `available` they are used as-is; otherwise
/// the spare width is shared out in proportion to each column's demand (`natural - minimum`), the
/// way browsers lay out tables — so a long column takes the most slack without starving the others.
fn table_column_widths(
    header: &[String],
    body: &[Vec<String>],
    columns: usize,
    available: usize,
) -> Vec<usize> {
    let mut natural = vec![MIN_COLUMN_WIDTH; columns];
    let mut minimum = vec![MIN_COLUMN_WIDTH; columns];

    for row in std::iter::once(header).chain(body.iter().map(Vec::as_slice)) {
        for (column, cell) in row.iter().enumerate() {
            let longest_word = cell
                .split_whitespace()
                .map(|w| w.width())
                .max()
                .unwrap_or(0);
            natural[column] = natural[column].max(cell.width());
            minimum[column] = minimum[column].max(longest_word);
        }
    }

    // One vertical border between and around columns, plus a space of padding each side.
    let chrome = (columns + 1) + 2 * columns;
    let budget = available.saturating_sub(chrome);

    if natural.iter().sum::<usize>() <= budget {
        return natural;
    }

    // Too wide: give every column its minimum, then share the surplus in proportion to demand.
    let demand = (0..columns)
        .map(|column| natural[column] - minimum[column])
        .collect::<Vec<_>>();
    let total_demand = demand.iter().sum::<usize>();
    let surplus = budget.saturating_sub(minimum.iter().sum());
    if total_demand == 0 || surplus == 0 {
        return minimum;
    }

    let mut widths = minimum;
    let mut remaining = surplus;
    for column in 0..columns {
        let share = surplus * demand[column] / total_demand;
        widths[column] += share;
        remaining -= share;
    }
    // Hand out the rounding remainder to the columns furthest from their natural width.
    while remaining > 0 {
        match (0..columns)
            .filter(|&column| widths[column] < natural[column])
            .max_by_key(|&column| natural[column] - widths[column])
        {
            Some(column) => {
                widths[column] += 1;
                remaining -= 1;
            }
            None => break,
        }
    }
    widths
}

/// Wraps a row's cells to their column widths, emitting one [`VirtualLine`] per wrapped text row.
fn table_content_rows<'a>(
    prefix: &Span<'static>,
    row: &[String],
    widths: &[usize],
    alignments: &[ast::Alignment],
    header: bool,
    source_range: Option<SourceRange<usize>>,
) -> Vec<VirtualLine<'a>> {
    let wrapped = row
        .iter()
        .zip(widths)
        .map(|(cell, &width)| wrap_preserve_trailing(cell, width, width))
        .collect::<Vec<_>>();

    let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);

    (0..height)
        .map(|line| {
            let mut spans = vec![synthetic_span!(prefix.clone())];
            // Anchor the row's source range on its first line (zero-width) so the
            // read-mode cursor and selection can resolve the table.
            if let (0, Some(range)) = (line, &source_range) {
                spans.push(content_span!("".to_string(), range.clone()));
            }
            spans.push(synthetic_span!(table_border("│")));
            for (column, &width) in widths.iter().enumerate() {
                // `wrap_preserve_trailing` keeps trailing spaces, which would over-fill a cell
                // and push the border out of alignment; cells don't need that fidelity.
                let text = wrapped[column]
                    .get(line)
                    .map(|cell| cell.trim_end())
                    .unwrap_or("");
                let alignment = alignments
                    .get(column)
                    .copied()
                    .unwrap_or(ast::Alignment::None);
                let cell = Span::raw(format!(" {} ", pad_cell(text, width, alignment)));
                spans.push(synthetic_span!(if header { cell.bold() } else { cell }));
                spans.push(synthetic_span!(table_border("│")));
            }
            VirtualLine::new(&spans)
        })
        .collect()
}

/// Builds a horizontal border line such as `├───┼───┤` spanning every column.
///
/// When `anchor` is set, a zero-width content span carries that source range so the line is a
/// navigation stop — used for the delimiter row, whose only rendering while editing is this
/// separator; without it the cursor could never reach the delimiter to edit it.
fn table_rule<'a>(
    prefix: &Span<'static>,
    widths: &[usize],
    anchor: Option<SourceRange<usize>>,
    left: char,
    junction: char,
    right: char,
) -> VirtualLine<'a> {
    let mut rule = String::from(left);
    for (column, &width) in widths.iter().enumerate() {
        if column > 0 {
            rule.push(junction);
        }
        rule.push_str(&"─".repeat(width + 2));
    }
    rule.push(right);

    let mut spans = vec![synthetic_span!(prefix.clone())];
    if let Some(range) = anchor {
        spans.push(content_span!("".to_string(), range));
    }
    spans.push(synthetic_span!(table_border(&rule)));
    VirtualLine::new(&spans)
}

/// Pads `content` to `width` display columns according to `alignment`.
fn pad_cell(content: &str, width: usize, alignment: ast::Alignment) -> String {
    let fill = width.saturating_sub(content.width());
    match alignment {
        ast::Alignment::Right => format!("{}{content}", " ".repeat(fill)),
        ast::Alignment::Center => {
            let left = fill / 2;
            format!("{}{content}{}", " ".repeat(left), " ".repeat(fill - left))
        }
        ast::Alignment::Left | ast::Alignment::None => format!("{content}{}", " ".repeat(fill)),
    }
}

fn table_border<'a>(text: &str) -> Span<'a> {
    Span::raw(text.to_string()).dark_gray()
}

/// Rows are spaces, not empty, so trailing-blank trimming keeps them.
pub fn image<'a>(size: Size, source_range: &SourceRange<usize>, key: ImageKey) -> VirtualBlock<'a> {
    let fill = " ".repeat(size.width as usize);
    let mark = ImageMark { key, size };
    let mut lines = vec![
        virtual_line!([content_span!(Span::raw(fill.clone()), source_range)]).with_image(mark),
    ];
    lines.extend(
        (1..size.height).map(|_| virtual_line!([synthetic_span!(Span::raw(fill.clone()))])),
    );
    lines.push(empty_virtual_line!());
    VirtualBlock::new(&lines, source_range)
}

pub fn image_notice<'a>(
    text: String,
    style: Style,
    source_range: &SourceRange<usize>,
    max_width: usize,
) -> VirtualBlock<'a> {
    let lines = vec![
        virtual_line!([content_span!(
            Span::styled(truncate_to_width(&text, max_width.saturating_sub(1)), style),
            source_range
        )]),
        empty_virtual_line!(),
    ];
    VirtualBlock::new(&lines, source_range)
}

fn truncate_to_width(text: &str, width: usize) -> String {
    text.chars()
        .scan(0, |used, char| {
            *used += char.width().unwrap_or(0);
            (*used <= width).then_some(char)
        })
        .collect()
}

pub fn render_node<'a>(
    node: &ast::Node,
    prefix: Span<'static>,
    list_depth: usize,
    context: &mut RenderContext<'_>,
) -> VirtualBlock<'a> {
    use ast::Node::*;
    let RenderContext {
        content,
        max_width,
        horizontal_offset,
        option,
        symbols,
        theme,
        images,
        ..
    } = *context;
    match node {
        Heading {
            level,
            text,
            source_range,
        } => heading(
            *level,
            content,
            prefix,
            text,
            source_range,
            max_width,
            horizontal_offset,
            option,
            symbols,
            theme,
        ),
        Paragraph { text, source_range } => paragraph(
            content,
            prefix,
            text,
            source_range,
            max_width,
            option,
            symbols,
            theme,
            context.selected_link.as_ref(),
        ),
        CodeBlock {
            lang,
            text,
            source_range,
        } => code_block(prefix, lang.as_deref(), text, source_range, context),
        List {
            nodes,
            source_range,
        } => list(prefix, nodes, source_range, list_depth, context),
        Item {
            kind,
            nodes,
            source_range,
        } => item(prefix, kind, nodes, source_range, list_depth, context),
        Task {
            kind,
            nodes,
            source_range,
        } => task(prefix, kind, nodes, source_range, list_depth, context),
        BlockQuote {
            kind,
            title,
            nodes,
            source_range,
        } => block_quote(prefix, kind, title, nodes, source_range, context),
        Table {
            alignments,
            head,
            rows,
            source_range,
        } => table(
            content,
            prefix,
            alignments,
            head,
            rows,
            source_range,
            max_width,
            option,
            symbols,
        ),
        Image {
            source,
            alt,
            size,
            source_range,
        } => match option {
            RenderStyle::Raw => VirtualBlock::new(
                &render_raw(content, source_range, max_width, prefix, symbols),
                source_range,
            ),
            RenderStyle::Visual | RenderStyle::Reader => {
                match images.placement(source, *size, max_width) {
                    Placement::Image { key, size } => image(size, source_range, key),
                    Placement::Failed => image_notice(
                        format!("image not found: {alt}"),
                        Style::new().red(),
                        source_range,
                        max_width,
                    ),
                    Placement::Loading => image_notice(
                        format!("loading image: {alt}"),
                        Style::new().dim(),
                        source_range,
                        max_width,
                    ),
                }
            }
        },
    }
}

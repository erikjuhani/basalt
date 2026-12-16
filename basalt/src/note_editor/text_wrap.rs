use std::iter;

use textwrap::{core::display_width, WordSeparator};
use unicode_width::UnicodeWidthChar;

fn is_wide(character: char) -> bool {
    character.width() == Some(2)
}

/// Splits a word into the pieces a line may break between. CJK text has no spaces, so each wide
/// character is its own piece, while a run of narrow characters (a URL, a path) stays whole.
fn break_pieces(word: &str) -> impl Iterator<Item = &str> {
    let mut rest = word;
    iter::from_fn(move || {
        let first = rest.chars().next()?;
        let end = match is_wide(first) {
            true => first.len_utf8(),
            false => rest.find(is_wide).unwrap_or(rest.len()),
        };
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some(piece)
    })
}

pub fn wrap_preserve_trailing(text: &str, first_width: usize, rest_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_width = 0;

    for word in WordSeparator::AsciiSpace.find_words(text) {
        for piece in break_pieces(word.word) {
            let max_width = match lines.is_empty() {
                true => first_width,
                false => rest_width,
            };
            let width = display_width(piece);

            if !cur.is_empty() && cur_width + width > max_width {
                lines.push(std::mem::take(&mut cur));
                cur_width = 0;
            }

            cur.push_str(piece);
            cur_width += width;
        }

        // Trailing whitespace may run past the edge: it shows nothing there.
        cur.push_str(word.whitespace);
        cur_width += display_width(word.whitespace);
    }

    // Always emit at least one line, even for empty input, so callers (e.g. an
    // empty list item `- `) still render a row instead of vanishing.
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrap_fills_each_line_to_its_width() {
        assert_eq!(
            wrap_preserve_trailing("aaaa bbbb cccc dddd", 9, 4),
            ["aaaa bbbb ", "cccc ", "dddd"]
        );
    }

    #[test]
    fn test_wrap_keeps_an_overlong_word_whole() {
        assert_eq!(
            wrap_preserve_trailing("abcdefgh ij", 4, 4),
            ["abcdefgh ", "ij"]
        );
    }

    #[test]
    fn test_wrap_breaks_cjk_text_between_characters() {
        assert_eq!(
            wrap_preserve_trailing("日本語の段落です", 6, 4),
            ["日本語", "の段", "落で", "す"]
        );
    }

    #[test]
    fn test_wrap_fills_the_line_with_cjk_text_after_a_word() {
        assert_eq!(
            wrap_preserve_trailing("ab あいうえお", 6, 6),
            ["ab あ", "いうえ", "お"]
        );
    }

    #[test]
    fn test_wrap_keeps_ascii_runs_inside_cjk_text_whole() {
        assert_eq!(
            wrap_preserve_trailing("日本Rust語", 6, 6),
            ["日本", "Rust語"]
        );
    }

    #[test]
    fn test_wrap_breaks_cjk_lines_within_the_width() {
        let text = "日本語の段落にはスペースがない。 Mixed text with words, 漢字とかなと https://example.com/path";
        [1, 2, 3, 7, 12, 40].into_iter().for_each(|width| {
            let lines = wrap_preserve_trailing(text, width, width);
            assert_eq!(lines.concat(), text);
            assert!(lines
                .iter()
                .filter(|line| line.chars().any(is_wide))
                .all(|line| display_width(line.trim_end()) <= width.max(2)));
        });
    }
}

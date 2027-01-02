use std::{
    io::{self, Read, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

use crossterm::terminal;
use ratatui::style::Color;

pub type Rgb = [u8; 3];

const ANSI: [Rgb; 16] = [
    [0, 0, 0],
    [205, 49, 49],
    [13, 188, 121],
    [229, 229, 16],
    [36, 114, 200],
    [188, 63, 188],
    [17, 168, 205],
    [229, 229, 229],
    [102, 102, 102],
    [241, 76, 76],
    [35, 209, 139],
    [245, 245, 67],
    [59, 142, 234],
    [214, 112, 214],
    [41, 184, 219],
    [255, 255, 255],
];

const DEVICE_STATUS: &[u8] = b"\x1b[0n";

/// The RGB values behind the colours that the terminal chooses: the default foreground and
/// background, and the 16 ANSI colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalColors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub ansi: [Rgb; 16],
}

impl Default for TerminalColors {
    fn default() -> Self {
        Self {
            foreground: ANSI[7],
            background: ANSI[0],
            ansi: ANSI,
        }
    }
}

enum Slot {
    Foreground,
    Background,
    Ansi(usize),
}

impl TerminalColors {
    /// Asks the terminal with OSC 10, 11 and 4. Every terminal answers the closing Device
    /// Status Report, so the read ends even when the terminal ignores the colour queries.
    pub fn query(timeout: Duration) -> Self {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || sender.send(exchange()));
        receiver
            .recv_timeout(timeout)
            .ok()
            .and_then(Result::ok)
            .map_or_else(Self::default, |answers| Self::default().with(&answers))
    }

    fn with(self, answers: &str) -> Self {
        answers
            .split("\x1b]")
            .filter_map(answer)
            .fold(self, |colors, (slot, rgb)| match slot {
                Slot::Foreground => Self {
                    foreground: rgb,
                    ..colors
                },
                Slot::Background => Self {
                    background: rgb,
                    ..colors
                },
                Slot::Ansi(index) => {
                    let mut ansi = colors.ansi;
                    ansi[index] = rgb;
                    Self { ansi, ..colors }
                }
            })
    }

    /// Gives nothing for [`Color::Reset`], whose meaning depends on where the colour is used.
    pub fn rgb(&self, color: Color) -> Option<Rgb> {
        let index = match color {
            Color::Reset => return None,
            Color::Rgb(red, green, blue) => return Some([red, green, blue]),
            Color::Indexed(index) => index,
            Color::Black => 0,
            Color::Red => 1,
            Color::Green => 2,
            Color::Yellow => 3,
            Color::Blue => 4,
            Color::Magenta => 5,
            Color::Cyan => 6,
            Color::Gray => 7,
            Color::DarkGray => 8,
            Color::LightRed => 9,
            Color::LightGreen => 10,
            Color::LightYellow => 11,
            Color::LightBlue => 12,
            Color::LightMagenta => 13,
            Color::LightCyan => 14,
            Color::White => 15,
        };
        Some(self.indexed(index))
    }

    fn indexed(&self, index: u8) -> Rgb {
        let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
        match index {
            0..=15 => self.ansi[usize::from(index)],
            16..=231 => {
                let cube = index - 16;
                [level(cube / 36), level(cube / 6 % 6), level(cube % 6)]
            }
            232..=255 => [8 + (index - 232) * 10; 3],
        }
    }
}

fn exchange() -> io::Result<String> {
    terminal::enable_raw_mode()?;
    let answers = query_and_read();
    terminal::disable_raw_mode()?;
    answers
}

fn query_and_read() -> io::Result<String> {
    let palette: String = (0..16)
        .map(|index| format!("\x1b]4;{index};?\x1b\\"))
        .collect();
    let mut stdout = io::stdout();
    write!(stdout, "\x1b]10;?\x1b\\\x1b]11;?\x1b\\{palette}\x1b[5n")?;
    stdout.flush()?;

    let mut answers = Vec::new();
    for byte in io::stdin().lock().bytes() {
        answers.push(byte?);
        if answers.ends_with(DEVICE_STATUS) {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&answers).into_owned())
}

fn answer(text: &str) -> Option<(Slot, Rgb)> {
    let text = text.split(['\x07', '\x1b']).next()?;
    let (slot, spec) = match text.split(';').collect::<Vec<_>>()[..] {
        ["10", spec] => (Slot::Foreground, spec),
        ["11", spec] => (Slot::Background, spec),
        ["4", index, spec] => (
            Slot::Ansi(index.parse().ok().filter(|index| *index < 16)?),
            spec,
        ),
        _ => return None,
    };
    Some((slot, parse_rgb(spec)?))
}

fn parse_rgb(spec: &str) -> Option<Rgb> {
    spec.strip_prefix("rgb:")?
        .split('/')
        .map(channel)
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()
}

/// Scales a channel of 1 to 4 hex digits, as X11 writes it, to 8 bits.
fn channel(hex: &str) -> Option<u8> {
    let digits = u32::try_from(hex.len())
        .ok()
        .filter(|digits| (1..=4).contains(digits))?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    let max = 16u32.pow(digits) - 1;
    u8::try_from((value * 255 + max / 2) / max).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answers_of_the_terminal_replace_the_fallback_colours() {
        let answers = "\x1b]10;rgb:1c1c/2020/2424\x1b\\\x1b]11;rgb:ff/fe/fd\x07\
                       \x1b]4;1;rgb:8/0/f\x1b\\\x1b]4;99;rgb:0/0/0\x1b\\\x1b[0n";
        let colors = TerminalColors::default().with(answers);
        assert_eq!(colors.foreground, [28, 32, 36]);
        assert_eq!(colors.background, [255, 254, 253]);
        assert_eq!(colors.ansi[1], [136, 0, 255]);
        assert_eq!(colors.ansi[2], ANSI[2]);
    }

    #[test]
    fn a_theme_colour_resolves_through_the_terminal_palette() {
        let colors = TerminalColors {
            ansi: [[9, 9, 9]; 16],
            ..TerminalColors::default()
        };
        assert_eq!(colors.rgb(Color::Rgb(1, 2, 3)), Some([1, 2, 3]));
        assert_eq!(colors.rgb(Color::Blue), Some([9, 9, 9]));
        assert_eq!(colors.rgb(Color::Indexed(196)), Some([255, 0, 0]));
        assert_eq!(colors.rgb(Color::Indexed(232)), Some([8, 8, 8]));
        assert_eq!(colors.rgb(Color::Reset), None);
    }
}

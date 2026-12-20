use std::sync::{Arc, LazyLock};

use image::RgbaImage;
use mermaid_rs_renderer::{render_strict, RenderOptions};
use ratatui::{layout::Size, style::Color};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{self, fontdb},
};

use crate::config::Theme;

pub type Rgb = [u8; 3];

/// The renderer measures text with the system fonts, so the image draws with them too.
static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

const TEXT_HEIGHT_PER_CELL: f32 = 0.8;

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

/// An image cannot draw in the terminal default colours, so each theme colour resolves to RGB.
/// A default background stays transparent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Palette {
    pub text: Rgb,
    pub line: Rgb,
    pub fill: Rgb,
    pub border: Rgb,
    pub background: Option<Rgb>,
}

impl From<&Theme> for Palette {
    fn from(theme: &Theme) -> Self {
        Self {
            text: rgb(theme.text).unwrap_or(ANSI[7]),
            line: rgb(theme.muted).unwrap_or(ANSI[8]),
            fill: rgb(theme.code_bg)
                .or(rgb(theme.background))
                .unwrap_or(ANSI[0]),
            border: rgb(theme.info).unwrap_or(ANSI[12]),
            background: rgb(theme.background),
        }
    }
}

impl Palette {
    fn theme(self) -> mermaid_rs_renderer::Theme {
        let [text, line, fill, border] = [self.text, self.line, self.fill, self.border].map(hex);
        mermaid_rs_renderer::Theme {
            primary_color: fill.clone(),
            primary_text_color: text.clone(),
            primary_border_color: border.clone(),
            line_color: line.clone(),
            secondary_color: fill.clone(),
            tertiary_color: fill.clone(),
            edge_label_background: fill.clone(),
            cluster_background: fill.clone(),
            cluster_border: line.clone(),
            background: self.background.map_or("transparent".into(), hex),
            sequence_actor_fill: fill.clone(),
            sequence_actor_border: border.clone(),
            sequence_actor_line: line.clone(),
            sequence_note_fill: fill.clone(),
            sequence_note_border: line.clone(),
            sequence_activation_fill: fill,
            sequence_activation_border: border,
            text_color: text,
            ..mermaid_rs_renderer::Theme::modern()
        }
    }
}

fn hex([red, green, blue]: Rgb) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn rgb(color: Color) -> Option<Rgb> {
    match color {
        Color::Reset => None,
        Color::Rgb(red, green, blue) => Some([red, green, blue]),
        Color::Indexed(index) => Some(indexed(index)),
        Color::Black => Some(ANSI[0]),
        Color::Red => Some(ANSI[1]),
        Color::Green => Some(ANSI[2]),
        Color::Yellow => Some(ANSI[3]),
        Color::Blue => Some(ANSI[4]),
        Color::Magenta => Some(ANSI[5]),
        Color::Cyan => Some(ANSI[6]),
        Color::Gray => Some(ANSI[7]),
        Color::DarkGray => Some(ANSI[8]),
        Color::LightRed => Some(ANSI[9]),
        Color::LightGreen => Some(ANSI[10]),
        Color::LightYellow => Some(ANSI[11]),
        Color::LightBlue => Some(ANSI[12]),
        Color::LightMagenta => Some(ANSI[13]),
        Color::LightCyan => Some(ANSI[14]),
        Color::White => Some(ANSI[15]),
    }
}

fn indexed(index: u8) -> Rgb {
    let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
    match index {
        0..=15 => ANSI[usize::from(index)],
        16..=231 => {
            let cube = index - 16;
            [level(cube / 36), level(cube / 6 % 6), level(cube % 6)]
        }
        232..=255 => [8 + (index - 232) * 10; 3],
    }
}

pub fn preload() {
    let _ = draw(
        "flowchart LR\n  a --> b",
        Palette::from(&Theme::default()),
        Size::new(1, 2),
    );
}

pub fn draw(source: &str, palette: Palette, cell: Size) -> Option<RgbaImage> {
    let theme = palette.theme();
    let scale = f32::from(cell.height) * TEXT_HEIGHT_PER_CELL / theme.font_size;
    let options = RenderOptions {
        theme,
        ..RenderOptions::default()
    };
    let svg = render_strict(source, options).ok()?;
    rasterize(&svg, scale, cell)
}

fn rasterize(svg: &str, scale: f32, cell: Size) -> Option<RgbaImage> {
    let options = usvg::Options {
        fontdb: Arc::clone(&FONTS),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).ok()?;
    let size = tree.size();
    let (width, height) = (size.width() * scale, size.height() * scale);
    let fit =
        |length: f32, cell: u16| (length.ceil() as u32).div_ceil(u32::from(cell)) * u32::from(cell);
    let mut pixmap = Pixmap::new(fit(width, cell.width), fit(height, cell.height))?;
    let offset = (
        (pixmap.width() as f32 - width) / 2.0,
        (pixmap.height() as f32 - height) / 2.0,
    );
    let transform = Transform::from_scale(scale, scale).post_translate(offset.0, offset.1);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let pixels = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    RgbaImage::from_raw(pixmap.width(), pixmap.height(), pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Size = Size::new(9, 18);

    fn palette() -> Palette {
        Palette::from(&Theme::default())
    }

    fn shows(image: &RgbaImage, color: Rgb) -> bool {
        image.pixels().any(|pixel| {
            pixel[3] == 255
                && pixel
                    .0
                    .iter()
                    .zip(color)
                    .all(|(channel, wanted)| channel.abs_diff(wanted) < 12)
        })
    }

    #[test]
    fn a_flowchart_draws_in_the_colours_of_the_theme() {
        let palette = palette();
        let image =
            draw("graph LR\n  a[Start] -->|go| b{Ready?}", palette, CELL).expect("a flowchart");
        assert!(shows(&image, palette.fill));
        assert!(shows(&image, palette.border));
        assert_eq!(image.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn a_drawn_diagram_fills_whole_cells() {
        let image = draw("sequenceDiagram\n  A->>B: hi", palette(), CELL).expect("a diagram");
        assert_eq!(image.width() % u32::from(CELL.width), 0);
        assert_eq!(image.height() % u32::from(CELL.height), 0);
    }

    #[test]
    fn a_source_the_renderer_cannot_read_draws_nothing() {
        assert!(draw("not a diagram", palette(), CELL).is_none());
        assert!(draw("flowchart LR\n  a --> b\n  b -->", palette(), CELL).is_none());
    }

    #[test]
    fn a_theme_colour_resolves_to_rgb_and_the_terminal_default_falls_back() {
        assert_eq!(rgb(Color::Rgb(1, 2, 3)), Some([1, 2, 3]));
        assert_eq!(rgb(Color::Indexed(196)), Some([255, 0, 0]));
        assert_eq!(rgb(Color::Indexed(232)), Some([8, 8, 8]));
        assert_eq!(rgb(Color::Reset), None);
        assert_eq!(palette().text, ANSI[7]);
        assert_eq!(palette().background, None);
    }
}

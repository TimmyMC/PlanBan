//! Labels as colored chips. A terminal colors whole cells, so rows of chips would touch.
//! In Rex the chips are an image instead, with a thin transparent gap. Its text is part
//! of the image: Rex changes text that contrasts poorly with the screen, and black must
//! stay black in a dark theme.

use std::io::{self, Write};
use std::sync::LazyLock;

use base64::prelude::{Engine, BASE64_STANDARD};
use fontdue::{Font, FontSettings};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};

use super::clip;
use crate::board::OverviewRow;

pub(super) type Rgb = [u8; 3];

static FONT: LazyLock<Font> =
    LazyLock::new(|| load(include_bytes!("../../../assets/DejaVuSansMono.ttf")));

#[allow(clippy::expect_used)] // the tests load both fonts
pub(super) fn load(bytes: &[u8]) -> Font {
    Font::from_bytes(bytes, FontSettings::default()).expect("the bundled font is valid")
}

#[derive(Debug, Clone, PartialEq)]
struct Chip {
    text: String,
    column: u16,
    row: u16,
    color: Rgb,
}

/// Labels laid out in cells, and how many did not fit.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::board) struct Chips {
    chips: Vec<Chip>,
    rows: u16,
    left_out: usize,
}

/// An image of chips and the cells it covers.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::board) struct Picture {
    pub(super) chips: Chips,
    pub(in crate::board) area: Rect,
    /// Width and height of a cell in pixels.
    pub(super) cell: (u16, u16),
    /// Pixels the chips sit below the top of the area.
    down: u16,
}

impl Chips {
    /// Fill at most `rows` lines of `width` cells.
    pub(in crate::board) fn new(row: &OverviewRow, width: usize, rows: u16) -> Self {
        let labels = &row.issue.labels;
        let mut chips = vec![];
        let (mut line, mut used, mut left_out) = (0, 0, 0);
        for (n, name) in labels.iter().enumerate() {
            let left = labels.len() - n;
            let text = clip(name, 30);
            let needed = text.chars().count() + 2;
            // The last line keeps room for the count, unless this label is the last.
            let room = |line: u16| {
                let count = if line + 1 == rows && left > 1 { 5 } else { 0 };
                width.saturating_sub(count)
            };
            if used + needed > room(line) {
                if line + 1 == rows || needed > room(line + 1) {
                    left_out = left;
                    break;
                }
                line += 1;
                used = 0;
            }
            let hex = row.issue.label_colors.get(name);
            let hex = hex.and_then(|hex| u32::from_str_radix(hex, 16).ok());
            let [_, r, g, b] = hex.unwrap_or(0xed_ed_ed).to_be_bytes();
            chips.push(Chip {
                text,
                column: used as u16,
                row: line,
                color: readable([r, g, b]),
            });
            used += needed + 1;
        }
        Chips {
            chips,
            rows: line + 1,
            left_out,
        }
    }

    pub(super) fn rows(&self) -> u16 {
        self.rows
    }

    /// One line per row. `blank` leaves the cells of the chips to a picture.
    pub(in crate::board) fn lines(&self, blank: bool) -> Vec<Line<'static>> {
        let mut lines = vec![Line::default(); usize::from(self.rows)];
        for chip in &self.chips {
            let line = &mut lines[usize::from(chip.row)];
            if blank {
                line.push_span(" ".repeat(chip.text.chars().count() + 3));
                continue;
            }
            let [r, g, b] = chip.color;
            let color = Color::Rgb(r, g, b);
            let style = Style::new().bg(color).fg(Color::Rgb(0, 0, 0));
            line.spans.extend([
                "\u{e0b6}".fg(color),
                Span::styled(chip.text.clone(), style),
                "\u{e0b4}".fg(color),
                " ".into(),
            ]);
        }
        if self.left_out > 0 {
            let count = format!("+{}", self.left_out).dim();
            lines.iter_mut().last().into_iter().for_each(|line| {
                line.push_span(count.clone());
            });
        }
        lines
    }

    /// The chips of several issues that are visible in a list, each with its first row. The
    /// list starts at the row `top` and shows `height` of them.
    pub(in crate::board) fn visible(all: Vec<(usize, Chips)>, top: usize, height: u16) -> Self {
        let mut chips = vec![];
        for (first, issue) in all {
            chips.extend(issue.chips.into_iter().filter_map(|chip| {
                let row = (first + usize::from(chip.row)).checked_sub(top)?;
                let row = u16::try_from(row).ok().filter(|row| *row < height)?;
                Some(Chip { row, ..chip })
            }));
        }
        Chips {
            rows: chips.iter().map(|chip| chip.row + 1).max().unwrap_or(0),
            chips,
            left_out: 0,
        }
    }

    /// Whether a picture can show them: the bundled font may lack characters of a label.
    pub(in crate::board) fn drawable(&self, cell: (u16, u16)) -> bool {
        let known = |chip: &Chip| chip.text.chars().all(|c| FONT.has_glyph(c));
        cell.0 >= 4 && cell.1 >= 8 && self.chips.iter().all(known)
    }

    /// The chips as a picture whose top left cell is at `x`, `y`. `None` if there is
    /// nothing to draw, or a label has characters the bundled font lacks. `centered` moves
    /// the chips toward the half row of margin that tall buttons leave below them.
    pub(in crate::board) fn picture(
        self,
        x: u16,
        y: u16,
        cell: (u16, u16),
        centered: bool,
    ) -> Option<Picture> {
        if !self.drawable(cell) {
            return None;
        }
        let end = |chip: &Chip| chip.column + chip.text.chars().count() as u16 + 2;
        let width = self.chips.iter().map(end).max()?;
        // The count of labels left out is text, so it can't move along.
        let down = if centered && self.left_out == 0 {
            cell.1 / 5
        } else {
            0
        };
        Some(Picture {
            area: Rect::new(x, y, width, self.rows + u16::from(down > 0)),
            down,
            chips: self,
            cell,
        })
    }
}

impl Picture {
    pub(super) fn draw(&self) -> Canvas {
        let (w, h) = (usize::from(self.cell.0), usize::from(self.cell.1));
        let size = (
            usize::from(self.area.width) * w,
            usize::from(self.area.height) * h,
        );
        let mut canvas = Canvas::new(size.0, size.1);
        let gap = (h / 9).max(2) as f32;
        for chip in &self.chips.chips {
            let (x, y) = (usize::from(chip.column) * w, usize::from(chip.row) * h);
            let y = y + usize::from(self.down);
            let length = chip.text.chars().count();
            canvas.pill(
                [x as f32, y as f32 + gap / 2.0],
                [((length + 2) * w) as f32, h as f32 - gap],
                chip.color,
            );
            for (n, c) in chip.text.chars().enumerate() {
                canvas.glyph(&FONT, c, (x + (n + 1) * w, y), (w, h), [0; 3]);
            }
        }
        canvas
    }

    /// Show the picture below the text, in place of the previous one (Kitty graphics).
    pub(in crate::board) fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let data = BASE64_STANDARD.encode(self.draw().png()?);
        let Rect {
            x,
            y,
            width,
            height,
        } = self.area;
        write!(out, "\x1b7\x1b[{};{}H", y + 1, x + 1)?;
        let mut first = format!("a=T,f=100,i=1,p=1,C=1,z=-1,c={width},r={height},");
        let mut rest = data.as_str();
        while !rest.is_empty() {
            // Each piece must reach the console in one write. Windows can put the title of
            // a command that starts between two writes, and the rest then shows as text.
            // Rust splits console writes over 4096 bytes, so leave room for the header.
            let (part, after) = rest.split_at(rest.len().min(3072));
            let more = u8::from(!after.is_empty());
            out.write_all(format!("\x1b_G{first}q=2,m={more};{part}\x1b\\").as_bytes())?;
            first.clear();
            rest = after;
        }
        write!(out, "\x1b8")?;
        out.flush()
    }
}

pub(in crate::board) fn remove_picture(out: &mut impl Write) -> io::Result<()> {
    write!(out, "\x1b_Ga=d,d=I,i=1,q=2\x1b\\")?;
    out.flush()
}

/// WCAG relative luminance.
fn luminance(color: Rgb) -> f32 {
    let [r, g, b] = color.map(|c| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub(super) fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// The color, lightened as far as black text on it needs.
fn readable(color: Rgb) -> Rgb {
    let lighter = |n: u16| color.map(|c| c + ((255 - u16::from(c)) * n / 20) as u8);
    let mut colors = (0..=20).map(lighter);
    colors
        .find(|c| contrast(*c, [0; 3]) >= 4.5)
        .unwrap_or([255; 3])
}

/// Pixels with an alpha channel, transparent at first.
pub(super) struct Canvas {
    pub(super) width: usize,
    pub(super) pixels: Vec<[u8; 4]>,
}

impl Canvas {
    pub(super) fn new(width: usize, height: usize) -> Self {
        Canvas {
            width,
            pixels: vec![[0; 4]; width * height],
        }
    }

    /// Paint one pixel over what is there. `cover` is between 0 and 1.
    pub(super) fn blend(&mut self, x: usize, y: usize, color: Rgb, cover: f32) {
        let i = y * self.width + x;
        if x >= self.width || i >= self.pixels.len() || cover <= 0.0 {
            return;
        }
        let [r, g, b, a] = self.pixels[i];
        let below = f32::from(a) / 255.0 * (1.0 - cover);
        let alpha = cover + below;
        let mix = |new: u8, old: u8| {
            ((f32::from(new) * cover + f32::from(old) * below) / alpha).round() as u8
        };
        self.pixels[i] = [
            mix(color[0], r),
            mix(color[1], g),
            mix(color[2], b),
            (alpha * 255.0).round() as u8,
        ];
    }

    /// A box with fully round ends.
    fn pill(&mut self, [x, y]: [f32; 2], [w, h]: [f32; 2], color: Rgb) {
        let radius = h / 2.0;
        for py in y as usize..(y + h).ceil() as usize {
            for px in x as usize..(x + w) as usize {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                // Distance to the line between the centers of both ends.
                let dx = cx - cx.clamp(x + radius, x + w - radius);
                let dy = cy - (y + radius);
                let edge = radius - (dx * dx + dy * dy).sqrt() + 0.5;
                self.blend(px, py, color, edge.clamp(0.0, 1.0));
            }
        }
    }

    /// A character in the cell at `x`, `y`, placed like a terminal does.
    pub(super) fn glyph(
        &mut self,
        font: &Font,
        c: char,
        (x, y): (usize, usize),
        (w, h): (usize, usize),
        color: Rgb,
    ) {
        let size = w as f32 / font.metrics('m', 1.0).advance_width;
        let Some(line) = font.horizontal_line_metrics(size) else {
            return;
        };
        let baseline = ((h as f32 + line.ascent + line.descent) / 2.0) as i32;
        let (glyph, cover) = font.rasterize(c, size);
        for (i, &value) in cover.iter().enumerate() {
            let left = glyph.xmin + (i % glyph.width) as i32;
            let top = baseline - glyph.ymin - (glyph.height - i / glyph.width) as i32;
            // Like a terminal, never outside the row.
            if (0..h as i32).contains(&top) && x as i32 + left >= 0 {
                let at = ((x as i32 + left) as usize, y + top as usize);
                self.blend(at.0, at.1, color, f32::from(value) / 255.0);
            }
        }
    }

    pub(super) fn png(&self) -> io::Result<Vec<u8>> {
        let height = self.pixels.len() / self.width;
        let mut data = vec![];
        let mut encoder = png::Encoder::new(&mut data, self.width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(self.pixels.as_flattened())?;
        writer.finish()?;
        Ok(data)
    }
}

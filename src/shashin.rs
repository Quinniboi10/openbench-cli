//! Render the monochrome frame and ASCII palette captured by tools/render-shashin.sh.
use anyhow::Result;
use crossterm::{
    QueueableCommand,
    style::{Color, Colors, ResetColor, SetColors},
    terminal,
};
use std::io::{self, IsTerminal, Write};

const WIDTH: usize = 256;
const HEIGHT: usize = 198;
const FRAME: &[u8; WIDTH * HEIGHT] = include_bytes!("shashin.gray");
const ASCII: &[u8] = include_bytes!("shashin.txt");

// Average each region so small terminals retain thin strokes in the caption.
fn sample(x: usize, y: usize, width: usize, height: usize) -> u8 {
    let left = x * WIDTH / width;
    let right = (x + 1) * WIDTH / width;
    let top = y * HEIGHT / height;
    let bottom = (y + 1) * HEIGHT / height;
    let mut sum = 0;
    for row in top..bottom {
        for &v in &FRAME[row * WIDTH + left..row * WIDTH + right] {
            sum += usize::from(v);
        }
    }
    (sum / ((right - left) * (bottom - top))) as u8
}

fn gray(v: u8) -> Color {
    Color::Rgb { r: v, g: v, b: v }
}

// Without foreground dimming, leave shadows blank and stretch the midtones.
fn glyph(shade: u8) -> char {
    match shade.saturating_sub(64).saturating_mul(2) {
        0 => ' ',
        value => ASCII[usize::from(value)] as char,
    }
}

pub fn print(color: bool) -> Result<()> {
    let mut out = io::stdout().lock();
    let (cols, rows) = out
        .is_terminal()
        .then(terminal::size)
        .and_then(Result::ok)
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((80, 32));

    // Cells are roughly twice as tall as they are wide. Leave room for the prompt.
    let cols = usize::from(cols);
    let rows = usize::from(rows.saturating_sub(1).max(1));
    let width = cols.min(rows * 2 * WIDTH / HEIGHT).min(WIDTH);
    let height = ((width * HEIGHT + WIDTH) / (2 * WIDTH)).max(1);
    let margin = " ".repeat((cols - width) / 2);
    for y in 0..height {
        write!(out, "{margin}")?;
        for x in 0..width {
            if color {
                let top = sample(x, 2 * y, width, 2 * height);
                let bottom = sample(x, 2 * y + 1, width, 2 * height);
                out.queue(SetColors(Colors::new(gray(top), gray(bottom))))?;
                write!(out, "▀")?;
            } else {
                write!(out, "{}", glyph(sample(x, y, width, height)))?;
            }
        }
        if color {
            out.queue(ResetColor)?;
        }
        writeln!(out)?;
    }
    Ok(())
}

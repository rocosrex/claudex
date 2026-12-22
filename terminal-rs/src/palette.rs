//! Colors, following the Claudex dark theme.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

pub const FOREGROUND: Rgb = Rgb { r: 0xe2, g: 0xe8, b: 0xf0 };
pub const BACKGROUND: Rgb = Rgb { r: 0x0f, g: 0x17, b: 0x2a };
pub const CURSOR: Rgb = Rgb { r: 0x81, g: 0x8c, b: 0xf8 };
pub const SELECTION: u32 = 0x6366f166;
pub const MATCH: u32 = 0xfacc1540;
pub const CURRENT_MATCH: u32 = 0xf97316b0;

const ANSI: [u32; 16] = [
    0x1e293b, 0xf87171, 0x4ade80, 0xfacc15, 0x60a5fa, 0xc084fc, 0x22d3ee, 0xe2e8f0, //
    0x64748b, 0xfca5a5, 0x86efac, 0xfde047, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xf8fafc,
];

fn rgb(hex: u32) -> Rgb {
    Rgb { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8 }
}

pub fn hsla(c: Rgb) -> gpui::Hsla {
    gpui::rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into()
}

/// Default for an index in alacritty's color table (0-255, then named colors).
pub fn default_color(index: usize) -> Rgb {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        0..=15 => rgb(ANSI[index]),
        16..=231 => {
            let i = index - 16;
            Rgb { r: LEVELS[i / 36], g: LEVELS[i / 6 % 6], b: LEVELS[i % 6] }
        }
        232..=255 => {
            let v = 8 + 10 * (index - 232) as u8;
            Rgb { r: v, g: v, b: v }
        }
        i if i == NamedColor::Background as usize => BACKGROUND,
        i if i == NamedColor::Cursor as usize => CURSOR,
        i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
            dim(rgb(ANSI[i - NamedColor::DimBlack as usize]))
        }
        i if i == NamedColor::DimForeground as usize => dim(FOREGROUND),
        _ => FOREGROUND,
    }
}

pub fn dim(c: Rgb) -> Rgb {
    let mix = |a: u8, b: u8| ((a as u16 * 3 + b as u16 * 2) / 5) as u8;
    Rgb { r: mix(c.r, BACKGROUND.r), g: mix(c.g, BACKGROUND.g), b: mix(c.b, BACKGROUND.b) }
}

pub fn resolve(color: Color, overrides: &Colors, bold: bool) -> Rgb {
    let index = match color {
        Color::Spec(rgb) => return rgb,
        Color::Indexed(i) => i as usize,
        // Bold brightens the eight base colors, like Terminal.app
        Color::Named(n) if bold && (n as usize) < 8 => n as usize + 8,
        Color::Named(n) => n as usize,
    };
    overrides[index].unwrap_or_else(|| default_color(index))
}

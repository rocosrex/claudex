//! Color themes. The first follows Claudex.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Colors are 0xRRGGBB; those marked "alpha" are 0xRRGGBBAA and drawn under text.
#[derive(Debug)]
pub struct Theme {
    pub name: &'static str,
    pub background: u32,
    pub foreground: u32,
    /// Cursor, and marks for what is current
    pub accent: u32,
    pub selection: u32,     // alpha
    pub found: u32,         // alpha
    pub current_match: u32, // alpha
    ansi: [u32; 16],
    /// Tab bar, search bar and settings
    pub bar: u32,
    pub bar_hover: u32,
    pub bar_active: u32,
    pub bar_text: u32,
    pub bar_strong: u32,
    /// Lines between tabs and panes
    pub line: u32,
    /// Behind the syllable being composed
    pub preedit: u32,
}

pub static THEMES: [Theme; 4] = [
    Theme {
        name: "Claudex Dark",
        background: 0x0f172a,
        foreground: 0xe2e8f0,
        accent: 0x818cf8,
        selection: 0x6366f166,
        found: 0xfacc1540,
        current_match: 0xf97316b0,
        ansi: [
            0x1e293b, 0xf87171, 0x4ade80, 0xfacc15, 0x60a5fa, 0xc084fc, 0x22d3ee, 0xe2e8f0, //
            0x64748b, 0xfca5a5, 0x86efac, 0xfde047, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xf8fafc,
        ],
        bar: 0x1e293b,
        bar_hover: 0x334155,
        bar_active: 0x475569,
        bar_text: 0xcbd5e1,
        bar_strong: 0xffffff,
        line: 0x475569,
        preedit: 0x334155,
    },
    Theme {
        name: "Claudex Light",
        background: 0xffffff,
        foreground: 0x1e293b,
        accent: 0x4f46e5,
        selection: 0x6366f140,
        found: 0xfacc1566,
        current_match: 0xfb923cb0,
        ansi: [
            0x1e293b, 0xb91c1c, 0x15803d, 0x92400e, 0x1d4ed8, 0x7e22ce, 0x0e7490, 0x64748b, //
            0x475569, 0xdc2626, 0x166534, 0xa16207, 0x2563eb, 0x9333ea, 0x155e75, 0x334155,
        ],
        bar: 0xe2e8f0,
        bar_hover: 0xcbd5e1,
        bar_active: 0xffffff,
        bar_text: 0x334155,
        bar_strong: 0x0f172a,
        line: 0x94a3b8,
        preedit: 0xe0e7ff,
    },
    Theme {
        name: "Black",
        background: 0x000000,
        foreground: 0xf5f5f5,
        accent: 0x38bdf8,
        selection: 0x38bdf860,
        found: 0xfacc1550,
        current_match: 0xf97316b0,
        ansi: [
            0x262626, 0xff6b6b, 0x5af78e, 0xf3f99d, 0x6cb6ff, 0xff8df2, 0x6be5fd, 0xe5e5e5, //
            0x808080, 0xff9c9c, 0x9dffbf, 0xfbffc9, 0xa5d2ff, 0xffb8f7, 0xa8f0ff, 0xffffff,
        ],
        bar: 0x1c1c1c,
        bar_hover: 0x333333,
        bar_active: 0x4a4a4a,
        bar_text: 0xd4d4d4,
        bar_strong: 0xffffff,
        line: 0x4a4a4a,
        preedit: 0x333333,
    },
    Theme {
        name: "Warm Dark",
        background: 0x282420,
        foreground: 0xebdbb2,
        accent: 0xfe8019,
        selection: 0xd7992150,
        found: 0xfabd2f40,
        current_match: 0xd65d0ec0,
        ansi: [
            0x3c3836, 0xfb6a55, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2, //
            0x928374, 0xff8f7d, 0xd0d34a, 0xffd05e, 0xa3c5b8, 0xe9a6b9, 0xaadb98, 0xfbf1c7,
        ],
        bar: 0x3c3836,
        bar_hover: 0x504945,
        bar_active: 0x665c54,
        bar_text: 0xd5c4a1,
        bar_strong: 0xffffff,
        line: 0x665c54,
        preedit: 0x504945,
    },
];

/// One theme for the whole app: programs refer to colors by number, so a
/// change also recolors what they have already written.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn theme() -> &'static Theme {
    &THEMES[CURRENT.load(Ordering::Relaxed)]
}

/// Unknown names give the default theme.
pub fn set_theme(name: &str) {
    CURRENT.store(THEMES.iter().position(|t| t.name == name).unwrap_or(0), Ordering::Relaxed);
}

pub fn rgb(hex: u32) -> Rgb {
    Rgb { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8 }
}

pub fn hsla(c: Rgb) -> gpui::Hsla {
    gpui::rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into()
}

/// Default for an index in alacritty's color table (0-255, then named colors).
pub fn default_color(index: usize) -> Rgb {
    theme().color(index)
}

pub fn dim(c: Rgb) -> Rgb {
    let background = rgb(theme().background);
    let mix = |a: u8, b: u8| ((a as u16 * 3 + b as u16 * 2) / 5) as u8;
    Rgb { r: mix(c.r, background.r), g: mix(c.g, background.g), b: mix(c.b, background.b) }
}

impl Theme {
    fn color(&self, index: usize) -> Rgb {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        match index {
            0..=15 => rgb(self.ansi[index]),
            16..=231 => {
                let i = index - 16;
                Rgb { r: LEVELS[i / 36], g: LEVELS[i / 6 % 6], b: LEVELS[i % 6] }
            }
            232..=255 => {
                let v = 8 + 10 * (index - 232) as u8;
                Rgb { r: v, g: v, b: v }
            }
            i if i == NamedColor::Background as usize => rgb(self.background),
            i if i == NamedColor::Cursor as usize => rgb(self.accent),
            i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                dim(rgb(self.ansi[i - NamedColor::DimBlack as usize]))
            }
            i if i == NamedColor::DimForeground as usize => dim(rgb(self.foreground)),
            _ => rgb(self.foreground),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: u32, b: u32) -> f32 {
        let luminance = |hex: u32| {
            let c = rgb(hex);
            let part = |v: u8| {
                let v = v as f32 / 255.;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_theme_is_readable() {
        for t in &THEMES {
            assert!(contrast(t.foreground, t.background) >= 7., "{} text", t.name);
            for i in (1..7).chain(9..15) {
                assert!(contrast(t.ansi[i], t.background) >= 4.5, "{} color {i}", t.name);
            }
            assert!(contrast(t.bar_text, t.bar) >= 4.5, "{} tabs", t.name);
            assert!(contrast(t.bar_strong, t.bar_active) >= 4.5, "{} selected tab", t.name);
            assert!(contrast(t.foreground, t.preedit) >= 4.5, "{} preedit", t.name);
            assert!(contrast(t.accent, t.background) >= 3., "{} cursor", t.name);
        }
    }
}

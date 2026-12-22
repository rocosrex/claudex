//! User settings, applied to every terminal as soon as they change.

use crate::palette;
use crate::state::write_file;
use gpui::{App, Global, SharedString, TextSystem, font, px};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const FONT_SIZES: std::ops::RangeInclusive<f32> = 8.0..=40.0;
pub const HISTORY: [usize; 3] = [10_000, 50_000, 100_000];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub font: String,
    pub hangul_font: String,
    pub font_size: f32,
    /// Lines kept above the screen
    pub history: usize,
}

impl Default for Settings {
    fn default() -> Self {
        let name = |key: &str, default: &str| std::env::var(key).unwrap_or_else(|_| default.into());
        Self {
            theme: palette::THEMES[0].name.into(),
            font: name("CLAUDEX_FONT", "Menlo"),
            hangul_font: name("CLAUDEX_HANGUL_FONT", "Apple SD Gothic Neo"),
            font_size: 13.,
            history: HISTORY[0],
        }
    }
}

#[derive(Default)]
struct Store {
    settings: Settings,
    path: Option<PathBuf>,
}

impl Global for Store {}

impl Settings {
    pub fn default_path() -> Option<PathBuf> {
        Some(std::env::home_dir()?.join("Library/Application Support/Claudex Terminal/settings.json"))
    }

    /// Missing or damaged values become the defaults.
    fn load(path: &Path) -> Self {
        let read = || serde_json::from_slice::<Self>(&std::fs::read(path).ok()?).ok();
        read().unwrap_or_default().checked()
    }

    fn checked(mut self) -> Self {
        let default = Self::default();
        self.font_size = if self.font_size.is_finite() { self.font_size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end()) } else { default.font_size };
        self.history = self.history.clamp(HISTORY[0], HISTORY[2]);
        if !palette::THEMES.iter().any(|t| t.name == self.theme) {
            self.theme = default.theme;
        }
        self
    }

    pub fn get(cx: &App) -> Self {
        cx.try_global::<Store>().map(|s| s.settings.clone()).unwrap_or_default()
    }

    /// Change, apply and save.
    pub fn update(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let path = cx.try_global::<Store>().and_then(|s| s.path.clone());
        let before = Self::get(cx);
        let mut settings = before.clone();
        change(&mut settings);
        let settings = settings.checked();
        if settings == before {
            return;
        }
        if let Some(path) = &path
            && let Err(error) = serde_json::to_vec_pretty(&settings).map_err(Into::into).and_then(|json| write_file(path, &json))
        {
            eprintln!("could not save {}: {error:#}", path.display());
        }
        palette::set_theme(&settings.theme);
        cx.set_global(Store { settings, path });
        cx.refresh_windows();
    }
}

/// Read the settings, and keep changes in the same file.
pub fn init(path: Option<PathBuf>, cx: &mut App) {
    let settings = path.as_deref().map(Settings::load).unwrap_or_default();
    palette::set_theme(&settings.theme);
    cx.set_global(Store { settings, path });
}

pub fn observe<T: 'static>(cx: &mut gpui::Context<T>, on_change: impl FnMut(&mut T, &mut gpui::Context<T>) + 'static) {
    cx.observe_global::<Store>(on_change).detach();
}

/// Whether an installed font can be used for Latin text (all characters
/// equally wide) and for Hangul.
pub fn font_uses(name: &str, text: &TextSystem) -> (bool, bool) {
    // Hidden system fonts, and symbols in place of letters
    if name.starts_with('.') || name == "Webdings" {
        return (false, false);
    }
    let id = text.resolve_font(&font(SharedString::from(name.to_string())));
    let width = |c| text.advance(id, px(100.), c).ok().map(|size| size.width).filter(|w| *w > px(1.));
    let latin = matches!((width('i'), width('M')), (Some(i), Some(m)) if (i - m).abs() < px(0.1));
    (latin, width('가').is_some() && width('힣').is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_or_partial_files_fall_back() {
        let path = std::env::temp_dir().join(format!("claudex-settings-{}.json", std::process::id()));
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::write(&path, "{\"font_size\": 900, \"theme\": \"gone\", \"hangul_font\": \"나눔고딕\", \"history\": 1}").unwrap();
        let expected = Settings { font_size: 40., hangul_font: "나눔고딕".into(), ..Default::default() };
        assert_eq!(Settings::load(&path), expected);
        std::fs::write(&path, "{").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::remove_file(&path).unwrap();
    }
}

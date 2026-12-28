//! What is restored when the app opens again: the window, its tabs and panes,
//! and their folders. Programs are not restarted.

use crate::terminal::tree::Tree;
use gpui::{App, Bounds, Pixels, Window, WindowBounds, WindowOptions, point, px, size};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Only for full screen, where it cannot be measured
const TITLE_BAR: Pixels = px(32.);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub window: Option<SavedWindow>,
    /// The tab in front, of all projects
    pub active: usize,
    /// Those of a project are next to each other. None if all were on other
    /// computers, as those are not connected to again
    pub tabs: Vec<SavedTab>,
    #[serde(default = "shown")]
    pub sidebar: bool,
    #[serde(default = "sidebar_width")]
    pub sidebar_width: f32,
    /// Only the sidebar is shown
    #[serde(default)]
    pub collapsed: bool,
    /// Above the windows of other apps
    #[serde(default)]
    pub on_top: bool,
}

pub fn sidebar_width() -> f32 {
    220.
}

fn shown() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    /// Leaves are positions in `panes`
    pub tree: Tree<usize>,
    pub panes: Vec<SavedPane>,
    pub focused: usize,
    /// Id of the project it was opened for
    #[serde(default)]
    pub project: Option<String>,
    /// The one to show among those of its project
    #[serde(default)]
    pub front: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    pub directory: Option<PathBuf>,
    pub font_size: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    display: Option<String>,
    mode: Mode,
    /// x, y, width, height; relative to the display
    bounds: [f32; 4],
}

impl SavedWindow {
    pub fn new(window: &Window, cx: &App) -> Self {
        let (mode, b) = match window.window_bounds() {
            WindowBounds::Windowed(b) => (Mode::Windowed, b),
            WindowBounds::Maximized(b) => (Mode::Maximized, b),
            WindowBounds::Fullscreen(b) => (Mode::Fullscreen, b),
        };
        // Windows are measured with the title bar but opened without it, so
        // each restart would add its height
        let height = match mode {
            Mode::Fullscreen => b.size.height - TITLE_BAR,
            _ => window.viewport_size().height,
        };
        Self {
            display: window.display(cx).and_then(|d| d.uuid().ok()).map(|id| id.to_string()),
            mode,
            bounds: [b.origin.x, b.origin.y, b.size.width, height].map(Pixels::as_f32),
        }
    }

    /// As if the window were this wide.
    pub fn with_width(mut self, width: Pixels) -> Self {
        self.bounds[2] = width.as_f32();
        self
    }

    /// Same place if the display is still there, else centered.
    pub fn apply(&self, options: &mut WindowOptions, cx: &App) {
        let [x, y, w, h] = self.bounds;
        if !self.bounds.iter().all(|v| v.is_finite()) || w < 200. || h < 120. {
            return;
        }
        let displays = cx.displays();
        let display = displays.iter().find(|d| self.display.is_some() && d.uuid().ok().map(|id| id.to_string()) == self.display);
        let saved = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let bounds = match display {
            Some(d) if reachable(saved, d.bounds()) => saved,
            _ => Bounds::centered(display.map(|d| d.id()), saved.size, cx),
        };
        options.display_id = display.map(|d| d.id());
        options.window_bounds = Some(match self.mode {
            Mode::Windowed => WindowBounds::Windowed(bounds),
            Mode::Maximized => WindowBounds::Maximized(bounds),
            Mode::Fullscreen => WindowBounds::Fullscreen(bounds),
        });
    }
}

/// Enough of the title bar is on the screen to grab the window.
fn reachable(window: Bounds<Pixels>, screen: Bounds<Pixels>) -> bool {
    window.top() >= px(0.)
        && window.top() < screen.size.height - px(40.)
        && window.left() < screen.size.width - px(80.)
        && window.right() > px(80.)
}

/// Replaces the file in one step, so that it is never half written.
pub fn write_file(path: &Path, content: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let new = path.with_extension("json.new");
    std::fs::write(&new, content)?;
    std::fs::rename(new, path)?;
    Ok(())
}

impl State {
    pub fn default_path() -> Option<PathBuf> {
        Some(std::env::home_dir()?.join("Library/Application Support/Claudex Terminal/state.json"))
    }

    /// None if there is nothing usable, whatever the reason: the app then
    /// opens a plain window instead of failing.
    pub fn load(path: &Path) -> Option<Self> {
        let mut state: State = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let dropped = state.tabs.iter().take(state.active).filter(|tab| !tab.is_valid()).count();
        state.tabs.retain(SavedTab::is_valid);
        state.active = (state.active - dropped).min(state.tabs.len().saturating_sub(1));
        Some(state)
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        write_file(path, &serde_json::to_vec_pretty(self)?)
    }
}

impl SavedTab {
    fn is_valid(&self) -> bool {
        let mut leaves: Vec<usize> = self.tree.panes().iter().map(|(leaf, _)| *leaf).collect();
        leaves.sort();
        leaves.iter().copied().eq(0..self.panes.len())
            && self.focused < self.panes.len()
            && self.tree.dividers().iter().all(|d| (0.01..=0.99).contains(&d.ratio))
    }
}

impl SavedPane {
    /// The folder, if it still exists.
    pub fn directory(&self) -> Option<PathBuf> {
        self.directory.clone().filter(|dir| dir.is_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::tree::Axis;

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("claudex-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    fn tab(directory: &str) -> SavedTab {
        let pane = SavedPane { directory: Some(directory.into()), font_size: 13. };
        let mut tree = Tree::Leaf(0);
        tree.split(0, Axis::Vertical, 1);
        SavedTab { tree, panes: vec![pane.clone(), pane], focused: 1, project: Some("a".into()), front: true }
    }

    #[test]
    fn survives_a_round_trip() {
        let path = file("round-trip/state.json");
        let window = SavedWindow { display: None, mode: Mode::Windowed, bounds: [1., 2., 860., 560.] };
        let state = State { window: Some(window), active: 1, tabs: vec![tab("/tmp"), tab("/Users/한글 폴더")], sidebar: false, sidebar_width: 300., collapsed: true, on_top: true };
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), Some(state));
    }

    #[test]
    fn damaged_files_are_ignored() {
        let path = file("damaged.json");
        assert_eq!(State::load(&path), None);
        std::fs::write(&path, "{\"active\":0,\"ta").unwrap();
        assert_eq!(State::load(&path), None);
        // Only the tab that makes no sense is dropped
        let mut bad = tab("/tmp");
        bad.panes.pop();
        let state = State { window: None, active: 1, tabs: vec![bad, tab("/")], sidebar: true, sidebar_width: 220., collapsed: false, on_top: false };
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), Some(State { window: None, active: 0, tabs: vec![tab("/")], sidebar: true, sidebar_width: 220., collapsed: false, on_top: false }));
    }

    #[test]
    fn windows_off_the_screen_are_not_reachable() {
        let screen = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
        let at = |x: f32, y: f32| reachable(Bounds::new(point(px(x), px(y)), size(px(860.), px(560.))), screen);
        assert!(at(100., 100.) && at(-400., 30.));
        assert!(!at(1900., 100.) && !at(100., 1070.) && !at(-850., 100.) && !at(100., -50.));
    }
}

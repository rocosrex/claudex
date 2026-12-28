//! The terminal view: drawing, keyboard, macOS input method and mouse.

use crate::files::{self, DraggedPath};
use crate::terminal::frame::Frame;
use crate::field::{Field, FieldEvent};
use crate::terminal::links::{self, Link};
use crate::terminal::search::{self, Match};
use crate::settings::{self, FONT_SIZES, HISTORY, Settings};
use crate::terminal::transcript::{self, State as Transcript};
use crate::terminal::session::{GridSize, Session};
use crate::palette::hsla as color;
use crate::terminal::{keys, mouse};
use crate::{hangul, palette};
use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Term, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::CursorShape;
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::ops::Range;
use std::time::Duration;

actions!(terminal, [Copy, Paste, SelectAll, ClearScrollback, FontLarger, FontSmaller, FontReset, Find, FindNewer, FindOlder, Quit]);

const PADDING: f32 = 8.;
/// Rows at the top that the search bar may hide
const COVERED_ROWS: usize = 4;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-a", SelectAll, None),
        KeyBinding::new("cmd-k", ClearScrollback, None),
        KeyBinding::new("cmd-=", FontLarger, None),
        KeyBinding::new("cmd-+", FontLarger, None),
        KeyBinding::new("cmd--", FontSmaller, None),
        KeyBinding::new("cmd-0", FontReset, None),
        KeyBinding::new("cmd-f", Find, None),
        KeyBinding::new("cmd-g", FindNewer, None),
        KeyBinding::new("cmd-shift-g", FindOlder, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

#[derive(Clone)]
struct Fonts {
    latin: Font,
    hangul: Font,
}

impl Fonts {
    fn new(settings: &Settings) -> Self {
        let mut latin = font(SharedString::from(settings.font.clone()));
        latin.fallbacks = Some(FontFallbacks::from_fonts(vec![settings.hangul_font.clone()]));
        Self { latin, hangul: font(SharedString::from(settings.hangul_font.clone())) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Metrics {
    size: Pixels,
    /// Hangul is drawn slightly larger than Latin so it fills its two cells.
    hangul_size: Pixels,
    cell: Size<Pixels>,
    baseline: Pixels,
}

impl Metrics {
    fn new(fonts: &Fonts, size: Pixels, window: &Window) -> Self {
        let text = window.text_system();
        let latin = text.resolve_font(&fonts.latin);
        let width = text.advance(latin, size, 'M').map(|a| a.width).unwrap_or(size * 0.6);
        let ascent = text.ascent(latin, size);
        let descent = text.descent(latin, size).abs();
        // Whole device pixels vertically keep box-drawing lines unbroken
        let height = px((ascent + descent).as_f32().ceil() + 1.);
        let hangul = text.resolve_font(&fonts.hangul);
        let advance = text.advance(hangul, size, '가').map(|a| a.width).unwrap_or(size);
        let scale = (width * 2. * 0.97 / advance).clamp(0.5, 1.15);
        Self {
            size,
            hangul_size: size * scale,
            cell: gpui::size(width, height),
            baseline: (height - ascent - descent) / 2. + ascent,
        }
    }
}

pub enum TerminalEvent {
    TitleChanged,
    Bell,
    Clicked,
    Exited,
}

/// Text the input method is still composing. It is drawn at the caret but not
/// sent to the program until macOS commits it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Preedit {
    text: String,
    selected: Range<usize>, // UTF-16
}

/// The current match is the terminal's selection, which stays with its text
/// when the output scrolls.
struct Search {
    field: Entity<Field>,
    /// The keyboard is in the field, not in the terminal
    typing: bool,
    matches: Vec<Match>,
    current: Option<usize>,
    /// How far the terminal was scrolled back when the search began
    origin: usize,
    /// The user chose the current match, so a longer query starts from it
    stepped: bool,
    recount: bool,
    screen_only: bool,
    _events: Subscription,
}

impl Search {
    fn status(&self) -> String {
        match self.current {
            _ if self.matches.is_empty() => "No results".into(),
            Some(i) => format!("{}/{}", i + 1, self.matches.len()),
            None => self.matches.len().to_string(),
        }
    }
}

pub struct TerminalView {
    session: Session,
    focus: FocusHandle,
    settings: Settings,
    fonts: Fonts,
    font_size: f32,
    metrics: Option<Metrics>,
    grid: GridSize,
    bounds: Bounds<Pixels>,
    preedit: Option<Preedit>,
    selecting: bool,
    reported_cell: Option<(usize, usize)>,
    pressed: Option<u8>,
    scroll_rest: f32,
    /// Title set by a program, and the process that was in front at the time
    title: Option<(Option<i32>, String)>,
    search: Option<Search>,
    last_query: Option<Entity<Field>>,
    transcript: Transcript,
    /// Under the mouse while ⌘ is held
    link: Option<Link>,
    /// Pressed, and opened if the button is also released on it
    pressed_link: Option<Link>,
    #[cfg(test)]
    pretend_claude: bool,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.search {
            Some(search) if search.typing => search.field.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl TerminalView {
    pub fn new(session: Session, mut events: UnboundedReceiver<Event>, font_size: Option<f32>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let grid = {
            let term = session.term.lock();
            GridSize { cols: term.columns(), rows: term.screen_lines() }
        };
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if this.update(cx, |view, cx| view.on_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let settings = Settings::get(cx);
        if settings.history != HISTORY[0] {
            session.set_history(settings.history);
        }
        settings::observe(cx, Self::settings_changed);
        Self {
            session,
            focus,
            fonts: Fonts::new(&settings),
            font_size: font_size.unwrap_or(settings.font_size),
            settings,
            metrics: None,
            grid,
            bounds: Bounds::default(),
            preedit: None,
            selecting: false,
            reported_cell: None,
            pressed: None,
            scroll_rest: 0.,
            title: None,
            search: None,
            last_query: None,
            transcript: Transcript::Closed,
            link: None,
            pressed_link: None,
            #[cfg(test)]
            pretend_claude: false,
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn grid(&self) -> GridSize {
        self.grid
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// What runs here, in its own words if it has set a title. None at a prompt.
    pub fn program(&self) -> Option<String> {
        let session = &self.session;
        // A title outlives the program that set it, so check that it is still there
        let front = session.foreground();
        let title = self.title.as_ref().filter(|(pid, _)| *pid == front).map(|(_, title)| title.clone());
        if session.has_process() { session.running().map(|name| title.unwrap_or(name)) } else { title }
    }

    /// "folder", or "folder — what is running there".
    pub fn label(&self) -> String {
        let session = &self.session;
        let folder = session.working_directory().map(|dir| {
            if std::env::home_dir().is_some_and(|home| home == dir) {
                return "~".to_string();
            }
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
            hangul::compose(&name.unwrap_or_else(|| "/".into())).into_owned()
        });
        match (folder, self.program()) {
            (Some(folder), Some(program)) => format!("{folder} — {program}"),
            (Some(text), None) | (None, Some(text)) => text,
            (None, None) => "Claudex Terminal".into(),
        }
    }

    /// Another tab is taking over the keyboard and mouse.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.commit_preedit(cx);
        if let Some(search) = &self.search {
            search.field.update(cx, |field, _| field.commit());
        }
        self.selecting = false;
        self.pressed = None;
    }

    fn mode(&self) -> TermMode {
        *self.session.term.lock().mode()
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Wakeup => {
                self.recount_soon(cx);
                cx.notify();
            }
            Event::PtyWrite(text) => self.session.write(text.into_bytes()),
            Event::Title(title) => {
                let title = hangul::compose(title.trim()).into_owned();
                self.title = (!title.is_empty()).then(|| (self.session.foreground(), title));
                cx.emit(TerminalEvent::TitleChanged);
            }
            Event::ResetTitle => {
                self.title = None;
                cx.emit(TerminalEvent::TitleChanged);
            }
            Event::Bell => cx.emit(TerminalEvent::Bell),
            Event::ClipboardStore(_, text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Event::ColorRequest(index, format) => {
                let color = self.session.term.lock().colors()[index];
                let color = color.unwrap_or_else(|| palette::default_color(index));
                self.session.write(format(color).into_bytes());
            }
            Event::TextAreaSizeRequest(format) => {
                let cell = self.metrics.map(|m| m.cell).unwrap_or_default();
                let reply = format(WindowSize {
                    num_cols: self.grid.cols as u16,
                    num_lines: self.grid.rows as u16,
                    cell_width: cell.width.as_f32().round() as u16,
                    cell_height: cell.height.as_f32().round() as u16,
                });
                self.session.write(reply.into_bytes());
            }
            // Not if the window is about to close, see `Workspace::close`
            Event::Exit if !self.session.is_hung_up() => cx.emit(TerminalEvent::Exited),
            _ => {}
        }
    }

    /// User input: jump back to the prompt and drop the selection.
    fn type_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        {
            let mut term = self.session.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.session.write(bytes);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return; // typed into the search field
        }
        // While composing, macOS offers the key to the input method first and
        // only sends it here if the input method did not use it.
        if let Some(bytes) = keys::encode(&event.keystroke, self.mode()) {
            self.type_bytes(bytes, cx);
            cx.stop_propagation();
        } else if event.is_held
            && let Some(text) = &event.keystroke.key_char
            && text.is_ascii()
        {
            // Repeat held keys instead of opening the accent popup
            self.type_bytes(text.clone().into_bytes(), cx);
            cx.stop_propagation();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.session.term.lock().selection_to_string();
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(hangul::compose(&text).into_owned()));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.type_bytes(keys::paste(&text, self.mode()), cx);
        }
    }

    /// As if pasted, each as one word.
    pub fn insert_paths(&mut self, paths: &[impl AsRef<str>], cx: &mut Context<Self>) {
        self.commit_preedit(cx);
        let text: String = paths.iter().map(|path| files::as_word(path.as_ref()) + " ").collect();
        self.type_bytes(keys::paste(&text, self.mode()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        {
            let mut term = self.session.term.lock();
            let start = GridPoint::new(term.topmost_line(), Column(0));
            let end = GridPoint::new(term.bottommost_line(), term.last_column());
            let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
            selection.update(end, Side::Right);
            term.selection = Some(selection);
        }
        cx.notify();
    }

    fn clear(&mut self, _: &ClearScrollback, _: &mut Window, cx: &mut Context<Self>) {
        self.session.term.lock().grid_mut().clear_history();
        // Let the shell redraw its own prompt
        self.type_bytes(vec![0x0c], cx);
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.settings, Settings::get(cx));
        self.fonts = Fonts::new(&self.settings);
        if old.font_size != self.settings.font_size {
            self.font_size = self.settings.font_size;
        }
        if old.history != self.settings.history {
            self.session.set_history(self.settings.history);
        }
        cx.notify();
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.font_size = size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        cx.notify();
    }

    // --- search ---

    fn open_search(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_preedit(cx);
        if self.search.is_none() {
            let field = self.last_query.take().unwrap_or_else(|| cx.new(Field::new));
            let events = cx.subscribe_in(&field, window, |view, _, event, window, cx| match event {
                FieldEvent::Changed => view.search_changed(cx),
                FieldEvent::Entered | FieldEvent::Older => view.step(true, cx),
                FieldEvent::Newer => view.step(false, cx),
                FieldEvent::Closed => view.close_search(window, cx),
            });
            let origin = self.session.term.lock().grid().display_offset();
            let search = Search { origin, stepped: false, field, typing: true, matches: Vec::new(), current: None, recount: false, screen_only: false, _events: events };
            self.search = Some(search);
            self.search_changed(cx);
            self.open_transcript(cx);
        }
        self.focus_search(window, cx);
        if let Some(search) = &self.search {
            search.field.update(cx, |field, cx| field.select_all(cx));
        }
    }

    #[cfg(feature = "snapshot")]
    pub fn find(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(&Find, window, cx);
        let field = self.search.as_ref().map(|s| s.field.clone());
        field.inspect(|f| f.update(cx, |f, cx| f.replace_text_in_range(None, text, window, cx)));
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.typing = true;
            search.field.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = self.search.take() {
            self.last_query = Some(search.field);
        }
        self.leave_transcript(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Where the current match starts, if the selection still is one.
    fn find_all(&mut self, cx: &App) -> Option<GridPoint> {
        let search = self.search.as_mut()?;
        let query = search.field.read(cx).text();
        let term = self.session.term.lock();
        search.screen_only = term.mode().contains(TermMode::ALT_SCREEN);
        search.matches = search::find(&term, &query, transcript::start(&term), term.bottommost_line());
        let start = term.selection.as_ref().and_then(|s| s.to_range(&term)).map(|range| range.start);
        search.current = search.matches.iter().position(|m| Some(m.start) == start);
        start
    }

    /// Take the closest match above where the search began: the newest output
    /// is usually what matters. Not above the current match, because "하" on the
    /// way to "한" may have matched somewhere else entirely.
    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let start = self.find_all(cx);
        let Some(search) = &self.search else { return };
        let from = start.filter(|_| search.stepped).unwrap_or_else(|| {
            let term = self.session.term.lock();
            GridPoint::new(term.bottommost_line() - search.origin, term.last_column())
        });
        let last = search.matches.len().checked_sub(1);
        let index = search.matches.iter().rposition(|m| m.start <= from).or(last);
        self.show_match(index, cx);
    }

    fn step(&mut self, older: bool, cx: &mut Context<Self>) {
        let start = self.find_all(cx);
        let (top, bottom) = self.viewport();
        let Some(search) = &mut self.search else { return };
        search.stepped = true;
        let last = search.matches.len().checked_sub(1);
        let index = if older {
            let from = start.unwrap_or(bottom);
            search.matches.iter().rposition(|m| m.start < from).or(last)
        } else {
            let from = start.unwrap_or(top);
            search.matches.iter().position(|m| m.start > from).or(last.map(|_| 0))
        };
        self.show_match(index, cx);
    }

    /// First and last visible cell.
    fn viewport(&self) -> (GridPoint, GridPoint) {
        let term = self.session.term.lock();
        let top = viewport_to_point(term.grid().display_offset(), GridPoint::new(0, Column(0)));
        (top, GridPoint::new(top.line + term.screen_lines() - 1, term.last_column()))
    }

    fn show_match(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        cx.notify();
        let Some(search) = &mut self.search else { return };
        search.current = index;
        let mut term = self.session.term.lock();
        let Some(found) = index.map(|i| search.matches[i]) else {
            term.selection = None;
            return;
        };
        let mut selection = Selection::new(SelectionType::Simple, found.start, Side::Left);
        selection.update(found.end, Side::Right);
        term.selection = Some(selection);
        let offset = term.grid().display_offset() as i32;
        let (row, rows) = (found.start.line.0 + offset, term.screen_lines() as i32);
        if row < COVERED_ROWS as i32 || row >= rows {
            term.scroll_display(Scroll::Delta(rows / 2 - row));
        }
    }

    /// Output arrives in bursts; counting matches in all of it can wait.
    fn recount_soon(&mut self, cx: &mut Context<Self>) {
        let Some(search) = self.search.as_mut().filter(|s| !s.recount) else { return };
        search.recount = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            this.update(cx, |view, cx| {
                view.find_all(cx);
                let Some(search) = &mut view.search else { return };
                search.recount = false;
                // The first results came in after the query was typed
                if search.current.is_none() && !search.stepped {
                    view.search_changed(cx);
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn in_claude(&self) -> bool {
        #[cfg(test)]
        if self.pretend_claude {
            return true;
        }
        self.session.running().as_deref() == Some(transcript::PROGRAM)
    }

    /// Full screen, and whether the transcript view is showing.
    fn transcript_screen(&self) -> (bool, bool) {
        let term = self.session.term.lock();
        (term.mode().contains(TermMode::ALT_SCREEN), transcript::is_showing(&term))
    }

    /// Have Claude Code write the conversation where it can be searched. If it
    /// does not react as expected, only the visible screen is searched.
    fn open_transcript(&mut self, cx: &mut Context<Self>) {
        let (full_screen, showing) = self.transcript_screen();
        if self.transcript != Transcript::Closed || !full_screen || !self.in_claude() {
            return;
        }
        self.transcript = Transcript::Opening;
        if !showing {
            self.session.write(transcript::TOGGLE.to_vec());
        }
        cx.spawn(async move |this, cx| {
            let mut open = Self::wait_for_screen(&this, cx, |full_screen, showing| full_screen && showing).await;
            if open {
                this.update(cx, |view, _| view.session.write(transcript::EXPORT.to_vec()))?;
                open = Self::wait_for_screen(&this, cx, |full_screen, showing| !full_screen && showing).await;
            }
            this.update(cx, |view, cx| {
                view.transcript = if open { Transcript::Open } else { Transcript::Closed };
                if view.search.is_none() {
                    view.leave_transcript(cx); // closed in the meantime
                } else if view.search.as_ref().is_some_and(|s| !s.stepped) {
                    view.search_changed(cx);
                }
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
    }

    fn leave_transcript(&mut self, cx: &mut Context<Self>) {
        if self.transcript != Transcript::Open {
            return;
        }
        self.transcript = Transcript::Closed;
        // The user may have left it already, or quit the program
        if self.transcript_screen() != (false, true) || !self.in_claude() {
            return;
        }
        self.transcript = Transcript::Leaving;
        {
            let mut term = self.session.term.lock();
            transcript::tag(&mut term);
            term.scroll_display(Scroll::Bottom);
        }
        self.session.write(transcript::LEAVE.to_vec());
        cx.spawn(async move |this, cx| {
            Self::wait_for_screen(&this, cx, |full_screen, showing| full_screen && !showing).await;
            this.update(cx, |view, cx| {
                view.transcript = Transcript::Closed;
                if view.search.is_some() {
                    view.open_transcript(cx); // opened again in the meantime
                }
            })
        })
        .detach_and_log_err(cx);
    }

    /// False if the screen does not get there within a few seconds.
    async fn wait_for_screen(this: &WeakEntity<Self>, cx: &mut AsyncApp, ready: impl Fn(bool, bool) -> bool) -> bool {
        for _ in 0..150 {
            match this.update(cx, |view, _| view.transcript_screen()) {
                Ok((full_screen, showing)) if ready(full_screen, showing) => return true,
                Ok(_) => cx.background_executor().timer(Duration::from_millis(20)).await,
                Err(_) => return false,
            }
        }
        false
    }

    fn search_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let search = self.search.as_ref()?;
        let empty = search.field.read(cx).text().is_empty();
        let button = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .flex_none()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .hover(|s| s.bg(rgb(palette::theme().line)))
                .child(text)
        };
        let bar = div()
            .debug_selector(|| "search".into())
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .w(px(340.))
            .max_w(relative(0.95))
            .h(px(34.))
            .px(px(6.))
            .gap(px(4.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .bg(rgb(palette::theme().bar))
            .border_1()
            .border_color(rgb(if search.typing { palette::theme().accent } else { palette::theme().line }))
            .text_size(px(13.))
            .text_color(rgb(palette::theme().bar_strong))
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_any_mouse_down(cx.listener(|view, _, window, cx| {
                view.focus_search(window, cx);
                cx.emit(TerminalEvent::Clicked);
            }))
            .child(div().flex_1().min_w(px(0.)).h_full().child(search.field.clone()))
            .child(div().flex_none().text_size(px(11.)).text_color(rgb(palette::theme().bar_text)).child(match (empty, search.screen_only) {
                _ if self.transcript == Transcript::Opening => "Loading…".into(),
                // Full-screen programs keep their history to themselves
                (true, true) => "Visible screen only".to_string(),
                (true, false) => "Find".into(),
                (false, true) => format!("{} on screen", search.status()),
                (false, false) => search.status(),
            }))
            .child(button("older", "↑").on_click(cx.listener(|view, _, _, cx| view.step(true, cx))))
            .child(button("newer", "↓").on_click(cx.listener(|view, _, _, cx| view.step(false, cx))))
            .child(button("close-search", "×").on_click(cx.listener(|view, _, window, cx| view.close_search(window, cx))));
        Some(bar)
    }

    // --- mouse ---

    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize, Side) {
        let Some(m) = self.metrics else { return (0, 0, Side::Left) };
        let x = ((position.x - self.bounds.left()) / m.cell.width).max(0.);
        let y = ((position.y - self.bounds.top()) / m.cell.height).max(0.);
        let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
        let last_col = self.grid.cols - 1;
        let side = if x as usize > last_col { Side::Right } else { side };
        ((x as usize).min(last_col), (y as usize).min(self.grid.rows - 1), side)
    }

    /// Programs own the mouse unless Shift or Option is held.
    fn reports_mouse(&self, mods: &Modifiers) -> bool {
        self.mode().intersects(TermMode::MOUSE_MODE) && !mods.shift && !mods.alt
    }

    fn send_mouse(&self, button: u8, position: Point<Pixels>, release: bool, mods: &Modifiers) {
        let (col, row, _) = self.cell_at(position);
        if let Some(bytes) = mouse::report(button, col, row, release, mods, self.mode()) {
            self.session.write(bytes);
        }
    }

    fn link_at(&self, position: Point<Pixels>, mods: &Modifiers) -> Option<Link> {
        if !mods.platform || !self.bounds.contains(&position) {
            return None;
        }
        let (col, row, _) = self.cell_at(position);
        let term = self.session.term.lock();
        links::at(&term, viewport_to_point(term.grid().display_offset(), GridPoint::new(row, Column(col))))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.typing = false;
        }
        self.focus.focus(window, cx);
        // Clicking elsewhere ends the composition, as in any macOS text view
        self.commit_preedit(cx);
        cx.emit(TerminalEvent::Clicked);
        self.pressed_link = self.link_at(event.position, &event.modifiers).filter(|_| event.button == MouseButton::Left);
        if self.pressed_link.is_some() {
            return cx.notify();
        }
        let button = match event.button {
            MouseButton::Left => mouse::LEFT,
            MouseButton::Middle => mouse::MIDDLE,
            MouseButton::Right => mouse::RIGHT,
            _ => return,
        };
        if self.reports_mouse(&event.modifiers) {
            self.pressed = Some(button);
            self.session.term.lock().selection = None;
            self.send_mouse(button, event.position, false, &event.modifiers);
        } else if button == mouse::LEFT {
            let (col, row, side) = self.cell_at(event.position);
            let mut term = self.session.term.lock();
            let point = viewport_to_point(term.grid().display_offset(), GridPoint::new(row, Column(col)));
            let kind = match event.click_count {
                2 => SelectionType::Semantic,
                n if n >= 3 => SelectionType::Lines,
                _ => SelectionType::Simple,
            };
            term.selection = Some(Selection::new(kind, point, side));
            drop(term);
            self.selecting = true;
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.modifiers.platform || self.link.is_some() {
            cx.notify(); // finds the link when drawing
        }
        if self.pressed_link.is_some() {
            return;
        }
        let (col, row, side) = self.cell_at(event.position);
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let mut term = self.session.term.lock();
            // Dragging past the top or bottom scrolls through history
            if event.position.y < self.bounds.top() {
                term.scroll_display(Scroll::Delta(1));
            } else if event.position.y > self.bounds.bottom() {
                term.scroll_display(Scroll::Delta(-1));
            }
            let point = viewport_to_point(term.grid().display_offset(), GridPoint::new(row, Column(col)));
            if let Some(selection) = term.selection.as_mut() {
                selection.update(point, side);
            }
            drop(term);
            cx.notify();
            return;
        }
        if event.pressed_button.is_some() && self.pressed.is_none() {
            return; // a drag that began in another pane
        }
        let mode = self.mode();
        let wanted = mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && self.pressed.is_some());
        if wanted && self.reported_cell != Some((col, row)) && (self.pressed.is_some() || self.reports_mouse(&event.modifiers)) {
            self.reported_cell = Some((col, row));
            let button = self.pressed.unwrap_or(mouse::NONE) + mouse::MOTION;
            self.send_mouse(button, event.position, false, &event.modifiers);
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(link) = self.pressed_link.take()
            && self.link_at(event.position, &event.modifiers).is_some_and(|l| l.url == link.url)
        {
            cx.open_url(&link.url);
        }
        if let Some(button) = self.pressed.take() {
            self.send_mouse(button, event.position, true, &event.modifiers);
        }
        self.selecting = false;
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.metrics else { return };
        self.scroll_rest += match event.delta {
            ScrollDelta::Pixels(p) => p.y / m.cell.height,
            ScrollDelta::Lines(l) => l.y * 3.,
        };
        let lines = self.scroll_rest.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_rest -= lines as f32;
        let mode = self.mode();
        if self.reports_mouse(&event.modifiers) {
            let button = if lines > 0 { mouse::WHEEL_UP } else { mouse::WHEEL_DOWN };
            for _ in 0..lines.abs() {
                self.send_mouse(button, event.position, false, &event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.session.write(key.repeat(lines.unsigned_abs() as usize));
        } else {
            self.session.term.lock().scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }

    // --- layout and drawing ---

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &Window) -> Metrics {
        let metrics = Metrics::new(&self.fonts, px(self.font_size), window);
        let grid = GridSize {
            cols: ((bounds.size.width / metrics.cell.width) as usize).max(2),
            rows: ((bounds.size.height / metrics.cell.height) as usize).max(1),
        };
        if grid != self.grid || self.metrics != Some(metrics) {
            self.session.resize(grid, (metrics.cell.width.as_f32(), metrics.cell.height.as_f32()));
        }
        self.bounds = bounds;
        self.grid = grid;
        self.metrics = Some(metrics);
        metrics
    }

    fn commit_preedit(&mut self, cx: &mut Context<Self>) {
        if let Some(preedit) = self.preedit.take()
            && !preedit.text.is_empty()
        {
            self.type_bytes(hangul::compose(&preedit.text).into_owned().into_bytes(), cx);
        }
    }

    /// First column of the composed text: at the caret, pulled left if it
    /// would run off the right edge.
    fn preedit_col(&self, caret_col: usize, text: &str) -> usize {
        caret_col.min(self.grid.cols.saturating_sub(hangul::columns(text)))
    }
}

struct Painter<'a> {
    fonts: &'a Fonts,
    metrics: Metrics,
    origin: Point<Pixels>,
}

impl Painter<'_> {
    fn rect(&self, row: usize, col: usize, width: usize) -> Bounds<Pixels> {
        let m = &self.metrics;
        Bounds::new(
            self.origin + point(m.cell.width * col as f32, m.cell.height * row as f32),
            size(m.cell.width * width as f32, m.cell.height),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&self, row: usize, col: usize, width: usize, text: &str, ascii: bool, run: &TextRun, window: &mut Window, cx: &mut App) {
        let m = &self.metrics;
        let cell = self.rect(row, col, width);
        if let Some(parts) = block_element(text) {
            for part in parts {
                let origin = cell.origin + point(cell.size.width * part[0], cell.size.height * part[1]);
                window.paint_quad(fill(Bounds::new(origin, size(cell.size.width * part[2], cell.size.height * part[3])), run.color));
            }
            return;
        }
        if self.box_line(text, cell, run.color, window) {
            return;
        }
        let mut run = TextRun { len: text.len(), ..run.clone() };
        let (font_size, force) = if ascii { (m.size, Some(m.cell.width)) } else if width == 2 {
            run.font = Font { family: self.fonts.hangul.family.clone(), ..run.font };
            (m.hangul_size, None)
        } else {
            (m.size, None)
        };
        let shape = |size: Pixels, window: &Window| {
            window.text_system().shape_line(SharedString::from(text.to_string()), size, std::slice::from_ref(&run), force)
        };
        let mut line = shape(font_size, window);
        // Emoji and rare symbols come from fallback fonts of any width
        if !ascii && line.width() > cell.size.width * 1.02 {
            line = shape(font_size * (cell.size.width / line.width()), window);
        }
        let inset = if ascii { px(0.) } else { ((cell.size.width - line.width()) / 2.).max(px(0.)) };
        // paint() centers each font by its own metrics; undo that so Hangul
        // and Latin share one baseline.
        let own = (m.cell.height - line.ascent - line.descent) / 2. + line.ascent;
        let origin = cell.origin + point(inset, m.baseline - own);
        let _ = line.paint(origin, m.cell.height, TextAlign::Left, None, window, cx);
    }
}

impl Painter<'_> {
    /// Light box-drawing characters, drawn edge to edge so that table borders
    /// have no gaps between rows. Returns false for anything else.
    fn box_line(&self, text: &str, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) -> bool {
        // Arms: left, right, up, down; then whether the corner is rounded
        let (l, r, u, d, round) = match text {
            "─" => (true, true, false, false, false),
            "│" => (false, false, true, true, false),
            "┌" => (false, true, false, true, false),
            "┐" => (true, false, false, true, false),
            "└" => (false, true, true, false, false),
            "┘" => (true, false, true, false, false),
            "├" => (false, true, true, true, false),
            "┤" => (true, false, true, true, false),
            "┬" => (true, true, false, true, false),
            "┴" => (true, true, true, false, false),
            "┼" => (true, true, true, true, false),
            "╭" => (false, true, false, true, true),
            "╮" => (true, false, false, true, true),
            "╰" => (false, true, true, false, true),
            "╯" => (true, false, true, false, true),
            _ => return false,
        };
        let line = window.pixel_snap((self.metrics.size / 13.).max(px(1.)));
        let x = window.pixel_snap(cell.center().x - line / 2.);
        let y = window.pixel_snap(cell.center().y - line / 2.);
        if round {
            // One corner of a rounded box twice the cell's size, clipped to the cell
            let (left, right) = if r { (x, x + cell.size.width * 2.) } else { (x + line - cell.size.width * 2., x + line) };
            let (top, bottom) = if d { (y, y + cell.size.height * 2.) } else { (y + line - cell.size.height * 2., y + line) };
            let frame = Bounds::from_corners(point(left, top), point(right, bottom));
            window.with_content_mask(Some(ContentMask { bounds: cell }), |window| {
                window.paint_quad(quad(frame, cell.size.width * 0.5, transparent_black(), line, color, BorderStyle::Solid));
            });
            return true;
        }
        if l || r {
            let from = if l { cell.left() } else { x };
            let to = if r { cell.right() } else { x + line };
            window.paint_quad(fill(Bounds::from_corners(point(from, y), point(to, y + line)), color));
        }
        if u || d {
            let from = if u { cell.top() } else { y };
            let to = if d { cell.bottom() } else { y + line };
            window.paint_quad(fill(Bounds::from_corners(point(x, from), point(x + line, to)), color));
        }
        true
    }
}

/// Block elements as [x, y, w, h] fractions of the cell, so that logos and
/// progress bars have no seams.
fn block_element(text: &str) -> Option<Vec<[f32; 4]>> {
    let mut chars = text.chars();
    let (c, None) = (chars.next()?, chars.next()) else { return None };
    const TL: [f32; 4] = [0., 0., 0.5, 0.5];
    const TR: [f32; 4] = [0.5, 0., 0.5, 0.5];
    const BL: [f32; 4] = [0., 0.5, 0.5, 0.5];
    const BR: [f32; 4] = [0.5, 0.5, 0.5, 0.5];
    let code = c as u32;
    Some(match code {
        0x2580 => vec![[0., 0., 1., 0.5]],
        0x2581..=0x2588 => {
            let h = (code - 0x2580) as f32 / 8.;
            vec![[0., 1. - h, 1., h]]
        }
        0x2589..=0x258f => vec![[0., 0., (0x2590 - code) as f32 / 8., 1.]],
        0x2590 => vec![[0.5, 0., 0.5, 1.]],
        0x2594 => vec![[0., 0., 1., 0.125]],
        0x2595 => vec![[0.875, 0., 0.125, 1.]],
        0x2596 => vec![BL],
        0x2597 => vec![BR],
        0x2598 => vec![TL],
        0x2599 => vec![TL, BL, BR],
        0x259a => vec![TL, BR],
        0x259b => vec![TL, TR, BL],
        0x259c => vec![TL, TR, BR],
        0x259d => vec![TR],
        0x259e => vec![TR, BL],
        0x259f => vec![TR, BL, BR],
        _ => return None,
    })
}

/// Row, column and width of the parts that are in view.
fn visible_spans<T>(term: &Term<T>, found: impl IntoIterator<Item = Match>) -> Vec<(usize, usize, usize)> {
    let top = viewport_to_point(term.grid().display_offset(), GridPoint::new(0, Column(0))).line;
    let bottom = top + term.screen_lines() - 1;
    let mut spans = Vec::new();
    for found in found {
        let mut line = found.start.line.max(top);
        while line <= found.end.line.min(bottom) {
            let from = if line == found.start.line { found.start.column.0 } else { 0 };
            let to = if line == found.end.line { found.end.column.0 } else { term.columns() - 1 };
            spans.push(((line.0 - top.0) as usize, from, to + 1 - from));
            line += 1i32;
        }
    }
    spans
}

/// Found again for every frame, so that the marks never lag behind scrolling
/// output.
fn visible_matches<T>(term: &Term<T>, query: &str) -> Vec<(usize, usize, usize)> {
    let top = viewport_to_point(term.grid().display_offset(), GridPoint::new(0, Column(0))).line;
    visible_spans(term, search::find(term, query, top, top + term.screen_lines() - 1))
}

fn paint(view: &Entity<TerminalView>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let focus = view.read(cx).focus.clone();
    window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
    let focused = focus.is_focused(window) && window.is_window_active();

    let (frame, metrics, fonts, preedit, matches, link) = {
        let v = view.read(cx);
        let Some(metrics) = v.metrics else { return };
        let term = v.session.term.lock();
        let query = v.search.as_ref().map(|s| s.field.read(cx).text());
        (Frame::new(&*term), metrics, v.fonts.clone(), v.preedit.clone(), query.map(|q| visible_matches(&term, &q)), visible_spans(&term, v.link.as_ref().map(|l| l.cells)))
    };
    let p = Painter { fonts: &fonts, metrics, origin: bounds.origin };

    for f in &frame.fills {
        window.paint_quad(fill(p.rect(f.row, f.col, f.width), color(f.color)));
    }
    for &(row, col, width) in matches.iter().flatten() {
        window.paint_quad(fill(p.rect(row, col, width), rgba(palette::theme().found)));
    }
    let selection = if matches.is_some() { palette::theme().current_match } else { palette::theme().selection };
    for &(row, col, width) in &frame.selection {
        window.paint_quad(fill(p.rect(row, col, width), rgba(selection)));
    }

    let accent = Hsla::from(rgb(palette::theme().accent));
    let block = frame.cursor.filter(|_| focused && preedit.is_none());
    if let Some(c) = frame.cursor.filter(|_| preedit.is_none()) {
        let rect = p.rect(c.row, c.col, c.width);
        let quad = match c.shape {
            _ if !focused => outline(rect, accent, BorderStyle::Solid),
            CursorShape::Beam => fill(Bounds::new(rect.origin, size(px(2.), rect.size.height)), accent),
            CursorShape::Underline => {
                fill(Bounds::new(rect.origin + point(px(0.), rect.size.height - px(2.)), size(rect.size.width, px(2.))), accent)
            }
            _ => fill(rect, accent),
        };
        window.paint_quad(quad);
    }

    for run in &frame.runs {
        let s = run.style;
        let hsla = color(s.color);
        let text_run = TextRun {
            len: run.text.len(),
            font: Font {
                weight: if s.bold { FontWeight::BOLD } else { FontWeight::NORMAL },
                style: if s.italic { FontStyle::Italic } else { FontStyle::Normal },
                ..fonts.latin.clone()
            },
            color: hsla,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        p.text(run.row, run.col, run.width, &run.text, run.ascii, &text_run, window, cx);
        // Drawn per cell so lines stay continuous under mixed Hangul and Latin
        let rect = p.rect(run.row, run.col, run.width);
        for (on, y) in [(s.underline, metrics.baseline + px(2.)), (s.strikeout, metrics.baseline - metrics.size * 0.3)] {
            if on {
                window.paint_quad(fill(Bounds::new(rect.origin + point(px(0.), y), size(rect.size.width, px(1.))), hsla));
            }
        }
        // The character under a block cursor is redrawn in the background color
        if let Some(c) = block.filter(|c| c.shape == CursorShape::Block && c.row == run.row)
            && (run.col..run.col + run.width).contains(&c.col)
        {
            let text: String = if run.ascii { run.text.chars().nth(c.col - run.col).into_iter().collect() } else { run.text.clone() };
            window.paint_quad(fill(p.rect(c.row, c.col, c.width), accent));
            let text_run = TextRun { color: rgb(palette::theme().background).into(), ..text_run };
            p.text(c.row, c.col, c.width, &text, run.ascii, &text_run, window, cx);
        }
    }

    for (row, col, width) in link {
        let rect = p.rect(row, col, width);
        window.paint_quad(fill(Bounds::new(rect.origin + point(px(0.), metrics.baseline + px(2.)), size(rect.size.width, px(1.5))), accent));
    }

    if let Some(preedit) = preedit {
        let (row, caret) = frame.caret;
        let mut col = view.read(cx).preedit_col(caret, &preedit.text);
        let run = TextRun {
            len: 0,
            font: fonts.latin.clone(),
            color: rgb(palette::theme().foreground).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        for (text, width) in hangul::cells(&preedit.text) {
            let rect = p.rect(row, col, width);
            window.paint_quad(fill(rect, rgb(palette::theme().preedit)));
            p.text(row, col, width, &text, false, &run, window, cx);
            window.paint_quad(fill(
                Bounds::new(rect.origin + point(px(0.), rect.size.height - px(2.)), size(rect.size.width, px(2.))),
                accent,
            ));
            col += width;
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The text may have moved under a mouse that did not
        self.link = self.link_at(window.mouse_position(), &window.modifiers());
        let theme = palette::theme();
        let view = cx.entity();
        let layout_view = view.clone();
        div()
            .relative()
            .size_full()
            .p(px(PADDING))
            .bg(rgb(palette::theme().background))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .cursor(if self.link.is_some() { CursorStyle::PointingHand } else { CursorStyle::IBeam })
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::clear))
            .on_action(cx.listener(Self::open_search))
            .on_action(cx.listener(|v, _: &FindOlder, _, cx| v.step(true, cx)))
            .on_action(cx.listener(|v, _: &FindNewer, _, cx| v.step(false, cx)))
            .on_action(cx.listener(|v, _: &FontLarger, _, cx| v.set_font_size(v.font_size + 1., cx)))
            .on_action(cx.listener(|v, _: &FontSmaller, _, cx| v.set_font_size(v.font_size - 1., cx)))
            .on_action(cx.listener(|v, _: &FontReset, _, cx| v.set_font_size(v.settings.font_size, cx)))
            .on_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_drop(cx.listener(|view, path: &DraggedPath, window, cx| {
                view.insert_paths(&[&path.0], cx);
                view.focus.focus(window, cx);
            }))
            .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                let paths: Vec<_> = paths.paths().iter().map(|p| p.to_string_lossy()).collect();
                view.insert_paths(&paths, cx);
                view.focus.focus(window, cx);
            }))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        layout_view.update(cx, |v, _| v.layout(bounds, window));
                    },
                    move |bounds, _, window, cx| paint(&view, bounds, window, cx),
                )
                .size_full(),
            )
            // The text of a link can say anything, so show where it leads
            .when_some(self.link.as_ref(), |s, link| {
                s.child(
                    div()
                        .debug_selector(|| "link".into())
                        .absolute()
                        .left_0()
                        .bottom_0()
                        .max_w_full()
                        .px(px(8.))
                        .py(px(3.))
                        .truncate()
                        .rounded_tr(px(6.))
                        .bg(rgb(theme.bar))
                        .text_size(px(12.))
                        .text_color(rgb(theme.bar_strong))
                        .child(link.url.clone()),
                )
            })
            .when_some(self.search_bar(cx), |s, bar| s.child(bar))
    }
}

// --- macOS input method ---
//
// The "document" macOS sees is only the text being composed: what has been
// committed belongs to the program on the other end and cannot be edited.

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn utf16_slice(text: &str, range: Range<usize>) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let end = range.end.min(units.len());
    String::from_utf16_lossy(&units[range.start.min(end)..end])
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let text = &self.preedit.as_ref()?.text;
        let end = range.end.min(utf16_len(text));
        let range = range.start.min(end)..end;
        adjusted.replace(range.clone());
        Some(utf16_slice(text, range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let range = self.preedit.as_ref().map(|p| p.selected.clone()).unwrap_or(0..0);
        Some(UTF16Selection { range, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.preedit.as_ref().map(|p| 0..utf16_len(&p.text))
    }

    /// macOS is done composing and keeps the text as it stands.
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_preedit(cx);
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit = None;
        if !text.is_empty() {
            let text = hangul::compose(text).replace('\n', "\r");
            self.type_bytes(text.into_bytes(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit = (!text.is_empty()).then(|| {
            let end = utf16_len(text);
            Preedit { text: text.to_string(), selected: selected.unwrap_or(end..end) }
        });
        self.session.term.lock().scroll_display(Scroll::Bottom);
        cx.notify();
    }

    /// Where the candidate window (Hanja, emoji) should appear.
    fn bounds_for_range(&mut self, range: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let m = self.metrics?;
        let (row, caret) = Frame::new(&*self.session.term.lock()).caret;
        let text = self.preedit.as_ref().map(|p| p.text.as_str()).unwrap_or_default();
        let col = self.preedit_col(caret, text) + hangul::columns(&utf16_slice(text, 0..range.start));
        let width = hangul::columns(&utf16_slice(text, range)).max(1);
        Some(Bounds::new(
            bounds.origin + point(m.cell.width * col as f32, m.cell.height * row as f32),
            size(m.cell.width * width as f32, m.cell.height),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test`
    use std::sync::{Arc, Mutex};
    use unicode_normalization::UnicodeNormalization;

    type Written = Arc<Mutex<Vec<u8>>>;

    fn open<'a>(cx: &'a mut TestAppContext, output: &str) -> (Entity<TerminalView>, Written, &'a mut VisualTestContext) {
        let (session, events, written) = Session::capture(GridSize { cols: 80, rows: 24 });
        cx.update(bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| TerminalView::new(session, events, None, window, cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.session.feed(output.as_bytes());
            cx.notify();
        });
        cx.run_until_parked();
        (view, written, cx)
    }

    fn typed(w: &Written) -> String {
        String::from_utf8(std::mem::take(&mut w.lock().unwrap())).unwrap()
    }

    fn at(view: &Entity<TerminalView>, cx: &mut VisualTestContext, col: f32, row: f32) -> Point<Pixels> {
        view.read_with(cx, |v, _| {
            let m = v.metrics.unwrap();
            v.bounds.origin + point(m.cell.width * col, m.cell.height * row)
        })
    }

    #[gpui::test]
    fn composing_sends_nothing_until_committed(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "");
        // What macOS sends while typing "한ㄱ" on the 2-set layout
        view.update_in(cx, |v, w, cx| {
            for step in ["ㅎ", "하", "한"] {
                v.replace_and_mark_text_in_range(None, step, Some(1..1), w, cx);
                assert_eq!(v.marked_text_range(w, cx), Some(0..1));
            }
        });
        assert_eq!(typed(&written), "");
        view.update_in(cx, |v, w, cx| {
            v.replace_text_in_range(None, "한", w, cx);
            v.replace_and_mark_text_in_range(None, "ㄱ", Some(1..1), w, cx);
        });
        assert_eq!(typed(&written), "한");
        view.update_in(cx, |v, w, cx| {
            assert_eq!(v.preedit.as_ref().unwrap().text, "ㄱ");
            v.unmark_text(w, cx);
            assert_eq!(v.marked_text_range(w, cx), None);
        });
        assert_eq!(typed(&written), "ㄱ");
    }

    #[gpui::test]
    fn deleting_the_last_jamo_cancels_the_composition(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "");
        view.update_in(cx, |v, w, cx| {
            v.replace_and_mark_text_in_range(None, "ㅎ", Some(1..1), w, cx);
            v.replace_and_mark_text_in_range(None, "", Some(0..0), w, cx);
            assert_eq!(v.marked_text_range(w, cx), None);
            v.unmark_text(w, cx);
        });
        assert_eq!(typed(&written), "");
    }

    #[gpui::test]
    fn enter_after_commit_keeps_order(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "");
        view.update_in(cx, |v, w, cx| {
            v.replace_and_mark_text_in_range(None, "글", Some(1..1), w, cx);
            v.replace_text_in_range(None, "글", w, cx);
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written), "글\r");
    }

    #[gpui::test]
    fn candidate_window_follows_the_caret(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx, "한글 ");
        view.update_in(cx, |v, w, cx| {
            let m = v.metrics.unwrap();
            let bounds = v.bounds;
            v.replace_and_mark_text_in_range(None, "가", Some(1..1), w, cx);
            let rect = v.bounds_for_range(0..1, bounds, w, cx).unwrap();
            assert_eq!(rect.origin, bounds.origin + point(m.cell.width * 5., px(0.)));
            assert_eq!(rect.size.width, m.cell.width * 2.);
        });
    }

    #[gpui::test]
    fn dragging_copies_whole_syllables(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx, "가나다라 abc");
        // From the right half of 가 to the left half of 다: neither is split
        let (from, to) = (at(&view, cx, 2.1, 0.5), at(&view, cx, 5.9, 0.5));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("나다"));
    }

    #[gpui::test]
    fn copy_composes_decomposed_text(cx: &mut TestAppContext) {
        let nfd: String = "한글파일".nfd().collect();
        let (_, _, cx) = open(cx, &nfd);
        cx.simulate_keystrokes("cmd-a cmd-c");
        let text = cx.read_from_clipboard().and_then(|i| i.text()).unwrap();
        assert_eq!(text.trim_end(), "한글파일");
    }

    #[gpui::test]
    fn paste_sends_composed_text(cx: &mut TestAppContext) {
        let (_, written, cx) = open(cx, "\x1b[?2004h");
        cx.write_to_clipboard(ClipboardItem::new_string("한글".nfd().collect()));
        cx.simulate_keystrokes("cmd-v");
        assert_eq!(typed(&written), "\x1b[200~한글\x1b[201~");
    }

    #[gpui::test]
    fn mouse_goes_to_programs_that_ask_and_option_overrides(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "가나\x1b[?1000h\x1b[?1006h");
        let (from, to) = (at(&view, cx, 0.1, 0.5), at(&view, cx, 3.9, 0.5));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::default());
        assert_eq!(typed(&written), "\x1b[<0;1;1M\x1b[<0;1;1m");
        let option = Modifiers { alt: true, ..Default::default() };
        cx.simulate_mouse_down(from, MouseButton::Left, option);
        cx.simulate_mouse_move(to, MouseButton::Left, option);
        cx.simulate_mouse_up(to, MouseButton::Left, option);
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("가나"));
        assert_eq!(typed(&written), "");
    }

    /// The search field's text, "3/12", and whether it has the keyboard.
    fn search_state(view: &Entity<TerminalView>, cx: &mut VisualTestContext) -> (String, String) {
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            let search = v.search.as_ref().expect("search is open");
            (search.field.read(cx).text(), search.status())
        })
    }

    fn compose(view: &Entity<TerminalView>, text: &str, commit: bool, cx: &mut VisualTestContext) {
        let field = view.read_with(cx, |v, _| v.search.as_ref().unwrap().field.clone());
        field.update_in(cx, |f, w, cx| {
            if commit { f.replace_text_in_range(None, text, w, cx) } else { f.replace_and_mark_text_in_range(None, text, None, w, cx) }
        });
        cx.run_until_parked();
    }

    fn copied(cx: &mut VisualTestContext) -> String {
        cx.simulate_keystrokes("cmd-c");
        cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default()
    }

    #[gpui::test]
    fn search_follows_the_syllable_being_composed(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "한글 하나\r\n한글 둘\r\n");
        cx.simulate_keystrokes("cmd-f");
        for (step, status) in [("ㅎ", "No results"), ("하", "1/1"), ("한", "2/2")] {
            compose(&view, step, false, cx);
            assert_eq!(search_state(&view, cx), (step.into(), status.into()));
        }
        compose(&view, "한", true, cx);
        compose(&view, "글 둘", true, cx);
        assert_eq!(search_state(&view, cx), ("한글 둘".into(), "1/1".into()));
        cx.simulate_keystrokes("backspace");
        assert_eq!(search_state(&view, cx).0, "한글 ");
        assert_eq!(typed(&written), "", "nothing reaches the program");
    }

    #[gpui::test]
    fn search_steps_through_matches_and_wraps(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "오류 1\r\n오류 2\r\n오류 3\r\n");
        cx.simulate_keystrokes("cmd-f");
        compose(&view, "오류", true, cx);
        for (keys, status) in [
            ("", "3/3"), // the newest first
            ("enter", "2/3"),
            ("up", "1/3"),
            ("enter", "3/3"),
            ("shift-enter", "1/3"),
            ("cmd-g", "2/3"),
            ("cmd-shift-g", "1/3"),
        ] {
            cx.simulate_keystrokes(keys);
            assert_eq!(search_state(&view, cx).1, status, "{keys}");
        }
        assert_eq!(copied(cx), "오류");
        cx.simulate_keystrokes("escape enter");
        assert!(view.read_with(cx, |v, _| v.search.is_none()));
        assert_eq!(typed(&written), "\r", "the keyboard is back in the terminal");
        // Reopening offers the last query, and typing replaces it
        cx.simulate_keystrokes("cmd-f");
        assert_eq!(search_state(&view, cx).0, "오류");
        compose(&view, "3", true, cx);
        assert_eq!(search_state(&view, cx), ("3".into(), "1/1".into()));
    }

    #[gpui::test]
    fn search_scrolls_to_history_and_stays_with_the_match(cx: &mut TestAppContext) {
        let output: String = (0..200).map(|i| format!("줄 {i}.\r\n")).collect();
        let (view, _, cx) = open(cx, &output);
        cx.simulate_keystrokes("cmd-f");
        compose(&view, "줄 50.", true, cx);
        let visible = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| Frame::new(&*v.session.term.lock()).selection.clone());
        let rows = visible(cx);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0 >= COVERED_ROWS);
        view.update(cx, |v, _| v.session.feed("줄 새로\r\n".as_bytes()));
        cx.run_until_parked();
        assert_eq!(visible(cx).len(), 1);
        assert_eq!(copied(cx), "줄 50.");
    }

    const FOOTER: &str = "Showing detailed transcript · ctrl+o to toggle";

    fn feed(view: &Entity<TerminalView>, output: &str, cx: &mut VisualTestContext) {
        view.update(cx, |v, _| v.session.feed(output.as_bytes()));
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn search_in_claude_code_covers_the_conversation(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "$ claude\r\n\x1b[?1049h\x1b[2J\x1b[HPrompt");
        view.update(cx, |v, _| v.pretend_claude = true);
        for _ in 0..2 {
            cx.simulate_keystrokes("cmd-f");
            compose(&view, "학습", true, cx);
            assert_eq!(typed(&written), "\x0f", "nothing more until the transcript shows");
            feed(&view, &format!("\x1b[2J\x1b[H{FOOTER}"), cx);
            assert_eq!(typed(&written), "[");
            let conversation = "기계 학습 자료\r\n".to_string() + &"줄\r\n".repeat(60);
            feed(&view, &format!("\x1b[?1049l{conversation}{FOOTER}"), cx);
            // Once, although the second round exports the same text again
            assert_eq!(search_state(&view, cx), ("학습".into(), "1/1".into()));
            cx.simulate_keystrokes("escape");
            assert_eq!(typed(&written), "\x1b");
            feed(&view, "\r\n\x1b[?1049h\x1b[2J\x1b[HPrompt", cx);
            assert_eq!(view.read_with(cx, |v, _| v.transcript), Transcript::Closed);
        }
    }

    #[gpui::test]
    fn no_stray_keys_when_the_transcript_does_not_open(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "\x1b[?1049hAllow this command?");
        view.update(cx, |v, _| v.pretend_claude = true);
        cx.simulate_keystrokes("cmd-f");
        compose(&view, "allow", true, cx);
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        assert_eq!(search_state(&view, cx).1, "1/1");
        cx.simulate_keystrokes("escape");
        assert_eq!(typed(&written), "\x0f");
        // Other full-screen programs get no keys at all
        view.update(cx, |v, _| v.pretend_claude = false);
        cx.simulate_keystrokes("cmd-f escape");
        assert_eq!(typed(&written), "");
    }

    #[gpui::test]
    fn closing_early_still_leaves_the_transcript(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "\x1b[?1049hPrompt");
        view.update(cx, |v, _| v.pretend_claude = true);
        cx.simulate_keystrokes("cmd-f escape");
        feed(&view, &format!("\x1b[2J\x1b[H{FOOTER}"), cx);
        feed(&view, &format!("\x1b[?1049l{FOOTER}"), cx);
        assert_eq!(typed(&written), "\x0f[\x1b");
    }

    #[gpui::test]
    fn clicks_move_the_keyboard_between_search_and_terminal(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "가나다");
        cx.simulate_keystrokes("cmd-f");
        let click = |to: Point<Pixels>, cx: &mut VisualTestContext| {
            cx.simulate_click(to, Modifiers::default());
            cx.run_until_parked();
        };
        let (terminal, field) = (at(&view, cx, 2., 10.), cx.debug_bounds("search").unwrap().center());
        click(terminal, cx);
        cx.simulate_keystrokes("backspace");
        assert_eq!(typed(&written), "\x7f");
        click(field, cx);
        cx.simulate_keystrokes("backspace left tab ctrl-c");
        assert_eq!(typed(&written), "");
    }

    #[gpui::test]
    fn command_click_opens_links_even_in_programs_that_own_the_mouse(cx: &mut TestAppContext) {
        let (view, written, cx) = open(cx, "문서: https://example.com/a에서 보기\x1b[?1003h\x1b[?1006h");
        let (link, text) = (at(&view, cx, 10.5, 0.5), at(&view, cx, 1.5, 0.5));
        let command = Modifiers { platform: true, ..Default::default() };
        cx.simulate_click(link, Modifiers::default());
        assert_eq!(typed(&written), "\x1b[<0;11;1M\x1b[<0;11;1m");
        assert_eq!(cx.opened_url(), None);
        // Released somewhere else: changed their mind
        cx.simulate_mouse_down(link, MouseButton::Left, command);
        cx.simulate_mouse_up(text, MouseButton::Left, command);
        assert_eq!(cx.opened_url(), None);
        cx.simulate_mouse_move(link, None, command);
        cx.run_until_parked();
        assert!(cx.debug_bounds("link").is_some(), "shows the address");
        written.lock().unwrap().clear();
        cx.simulate_click(link, command);
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/a"));
        assert_eq!(typed(&written), "");
    }
}

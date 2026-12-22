//! The terminal view: drawing, keyboard, macOS input method and mouse.

use crate::frame::Frame;
use crate::session::{GridSize, Session};
use crate::palette::hsla as color;
use crate::{hangul, keys, mouse, palette};
use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::CursorShape;
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::*;
use std::ops::Range;

actions!(terminal, [Copy, Paste, SelectAll, ClearScrollback, FontLarger, FontSmaller, FontReset, Quit]);

const PADDING: f32 = 8.;
const DEFAULT_FONT_SIZE: f32 = 13.;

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
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

#[derive(Clone)]
struct Fonts {
    latin: Font,
    hangul: Font,
}

impl Fonts {
    fn new() -> Self {
        let name = |key: &str, default: &str| std::env::var(key).unwrap_or_else(|_| default.into());
        let hangul_name = name("CLAUDEX_HANGUL_FONT", "Apple SD Gothic Neo");
        let mut latin = font(name("CLAUDEX_FONT", "Menlo"));
        latin.fallbacks = Some(FontFallbacks::from_fonts(vec![hangul_name.clone()]));
        Self { latin, hangul: font(hangul_name) }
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

pub struct TerminalView {
    session: Session,
    focus: FocusHandle,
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
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
        Self {
            session,
            focus,
            fonts: Fonts::new(),
            font_size: font_size.unwrap_or(DEFAULT_FONT_SIZE),
            metrics: None,
            grid,
            bounds: Bounds::default(),
            preedit: None,
            selecting: false,
            reported_cell: None,
            pressed: None,
            scroll_rest: 0.,
            title: None,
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
        // A title outlives the program that set it, so check that it is still there
        let front = session.foreground();
        let title = self.title.as_ref().filter(|(pid, _)| *pid == front).map(|(_, title)| title.clone());
        let program = if session.has_process() { session.running().map(|name| title.unwrap_or(name)) } else { title };
        match (folder, program) {
            (Some(folder), Some(program)) => format!("{folder} — {program}"),
            (Some(text), None) | (None, Some(text)) => text,
            (None, None) => "Claudex Terminal".into(),
        }
    }

    /// Another tab is taking over the keyboard and mouse.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.commit_preedit(cx);
        self.selecting = false;
        self.pressed = None;
    }

    fn mode(&self) -> TermMode {
        *self.session.term.lock().mode()
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Wakeup => cx.notify(),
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
            Event::Exit => cx.emit(TerminalEvent::Exited),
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

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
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

    fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.font_size = size.clamp(8., 40.);
        cx.notify();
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

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        // Clicking elsewhere ends the composition, as in any macOS text view
        self.commit_preedit(cx);
        cx.emit(TerminalEvent::Clicked);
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

fn paint(view: &Entity<TerminalView>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let focus = view.read(cx).focus.clone();
    window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
    let focused = focus.is_focused(window) && window.is_window_active();

    let (frame, metrics, fonts, preedit) = {
        let v = view.read(cx);
        let Some(metrics) = v.metrics else { return };
        let frame = Frame::new(&*v.session.term.lock());
        (frame, metrics, v.fonts.clone(), v.preedit.clone())
    };
    let p = Painter { fonts: &fonts, metrics, origin: bounds.origin };

    for f in &frame.fills {
        window.paint_quad(fill(p.rect(f.row, f.col, f.width), color(f.color)));
    }
    for &(row, col, width) in &frame.selection {
        window.paint_quad(fill(p.rect(row, col, width), rgba(palette::SELECTION)));
    }

    let accent = color(palette::CURSOR);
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
            let text_run = TextRun { color: color(palette::BACKGROUND), ..text_run };
            p.text(c.row, c.col, c.width, &text, run.ascii, &text_run, window, cx);
        }
    }

    if let Some(preedit) = preedit {
        let (row, caret) = frame.caret;
        let mut col = view.read(cx).preedit_col(caret, &preedit.text);
        let run = TextRun {
            len: 0,
            font: fonts.latin.clone(),
            color: color(palette::FOREGROUND),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        for (text, width) in hangul::cells(&preedit.text) {
            let rect = p.rect(row, col, width);
            window.paint_quad(fill(rect, rgb(0x334155)));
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let layout_view = view.clone();
        div()
            .size_full()
            .p(px(PADDING))
            .bg(color(palette::BACKGROUND))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::clear))
            .on_action(cx.listener(|v, _: &FontLarger, _, cx| v.set_font_size(v.font_size + 1., cx)))
            .on_action(cx.listener(|v, _: &FontSmaller, _, cx| v.set_font_size(v.font_size - 1., cx)))
            .on_action(cx.listener(|v, _: &FontReset, _, cx| v.set_font_size(DEFAULT_FONT_SIZE, cx)))
            .on_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        layout_view.update(cx, |v, _| v.layout(bounds, window));
                    },
                    move |bounds, _, window, cx| paint(&view, bounds, window, cx),
                )
                .size_full(),
            )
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
}

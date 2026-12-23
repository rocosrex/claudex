//! One window with several terminals: tabs, each split into panes. The bar is
//! hidden while there is only one tab, like Terminal.app.

use crate::palette;
use crate::session::{GridSize, Session};
use crate::settings_panel::{Closed, SettingsPanel};
use crate::state::{SavedPane, SavedTab, SavedWindow, State};
use crate::tree::{Axis, Direction, Tree};
use crate::view::{Quit, TerminalEvent, TerminalView};
use alacritty_terminal::event::Event;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::PathBuf;
use std::time::Duration;

actions!(tabs, [NewTab, Close, NextTab, PreviousTab, SplitRight, SplitDown, FocusLeft, FocusRight, FocusUp, FocusDown, OpenSettings]);

/// Jump to a tab by position; the last position means the last tab.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = tabs, no_json)]
pub struct SelectTab(pub usize);

const LAST: usize = 8;
const BAR_HEIGHT: f32 = 30.;
/// Panes cannot be split below this size
const MIN_GRID: GridSize = GridSize { cols: 10, rows: 3 };
/// Panes cannot be dragged below this size
const MIN_PANE: Pixels = px(80.);
/// Easier to grab than the line that is drawn
const DIVIDER: Pixels = px(8.);

/// The tab being dragged along the bar, by its id. The tab itself moves, so
/// nothing is drawn at the mouse.
struct DraggedTab(usize);

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-w", Close, None),
        KeyBinding::new("cmd-d", SplitRight, None),
        KeyBinding::new("cmd-shift-d", SplitDown, None),
        KeyBinding::new("cmd-alt-left", FocusLeft, None),
        KeyBinding::new("cmd-alt-right", FocusRight, None),
        KeyBinding::new("cmd-alt-up", FocusUp, None),
        KeyBinding::new("cmd-alt-down", FocusDown, None),
        KeyBinding::new("cmd-shift-w", Quit, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("cmd-}", NextTab, None),
        KeyBinding::new("cmd-shift-[", PreviousTab, None),
        KeyBinding::new("cmd-{", PreviousTab, None),
    ]);
    const DIGITS: [&str; LAST + 1] = ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9"];
    cx.bind_keys(DIGITS.iter().enumerate().map(|(i, keys)| KeyBinding::new(keys, SelectTab(i), None)));
}

pub type Opened = (Session, UnboundedReceiver<Event>);
type Opener = Box<dyn Fn(Option<PathBuf>, GridSize) -> anyhow::Result<Opened>>;

struct Pane {
    view: Entity<TerminalView>,
    _events: Subscription,
}

struct Tab {
    id: usize,
    /// Never empty; `tree` says where each one goes
    panes: Vec<Pane>,
    tree: Tree<EntityId>,
    focused: EntityId,
    label: SharedString,
    /// Rang the bell while in the background
    bell: bool,
}

impl Tab {
    fn pane(&self, id: EntityId) -> Option<&Entity<TerminalView>> {
        self.panes.iter().map(|p| &p.view).find(|v| v.entity_id() == id)
    }

    fn view(&self) -> &Entity<TerminalView> {
        self.pane(self.focused).unwrap_or(&self.panes[0].view)
    }

    fn running(&self, cx: &App) -> Vec<String> {
        self.panes.iter().filter_map(|p| p.view.read(cx).session().running()).collect()
    }
}

pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
    next_id: usize,
    open: Opener,
    window_title: SharedString,
    asking: bool,
    /// Where the panes are drawn
    area: Bounds<Pixels>,
    /// The divider being dragged
    dragging: Option<usize>,
    settings: Option<(Entity<SettingsPanel>, Subscription)>,
    /// Where to keep the state, and what is there already
    store: Option<PathBuf>,
    stored: Option<State>,
}

impl Tabs {
    /// `open` starts the shell for each further terminal.
    pub fn new(
        first: Opened,
        open: impl Fn(Option<PathBuf>, GridSize) -> anyhow::Result<Opened> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
            open: Box::new(open),
            window_title: SharedString::default(),
            asking: false,
            area: Bounds::default(),
            dragging: None,
            settings: None,
            store: None,
            stored: None,
        };
        this.add(first, None, window, cx);

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |tabs, cx| tabs.may_close_window(window, cx)).unwrap_or(true)
        });
        // The folder and the running program change without any notification
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update_in(cx, |tabs, window, cx| {
                    tabs.refresh_labels(window, cx);
                    tabs.save(window, cx);
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    /// Keep the state in this file from now on.
    pub fn save_to(&mut self, path: PathBuf) {
        self.store = Some(path);
    }

    /// Open the rest of a saved state. The first pane of its first tab is
    /// expected to be open already.
    pub fn restore(&mut self, state: &State, window: &mut Window, cx: &mut Context<Self>) {
        let grid = self.active().read(cx).grid();
        for (index, saved) in state.tabs.iter().enumerate() {
            let mut panes = Vec::new();
            for (number, pane) in saved.panes.iter().enumerate() {
                if index == 0 && number == 0 {
                    panes.push(self.tabs[0].panes.remove(0));
                    panes[0].view.update(cx, |view, cx| view.set_font_size(pane.font_size, cx));
                    continue;
                }
                match (self.open)(pane.directory(), grid) {
                    Ok(opened) => panes.push(self.pane(opened, Some(pane.font_size), window, cx)),
                    Err(error) => {
                        eprintln!("could not restore all terminals: {error:#}");
                        break;
                    }
                }
            }
            if panes.is_empty() {
                break;
            }
            let ids: Vec<_> = panes.iter().map(|p| p.view.entity_id()).collect();
            let mut tree = saved.tree.clone();
            for missing in ids.len()..saved.panes.len() {
                tree.remove(missing);
            }
            let tree = tree.map(&|pane| ids[pane]);
            let focused = ids.get(saved.focused).copied().unwrap_or(ids[0]);
            if index == 0 {
                let tab = &mut self.tabs[0];
                (tab.panes, tab.tree, tab.focused) = (panes, tree, focused);
            } else {
                let id = self.next_id;
                self.next_id += 1;
                self.tabs.push(Tab { id, panes, tree, focused, label: SharedString::default(), bell: false });
            }
        }
        self.select(state.active.min(self.tabs.len() - 1), window, cx);
    }

    fn state(&self, window: &Window, cx: &App) -> State {
        let tabs = self.tabs.iter().map(|tab| {
            let position = |id: EntityId| tab.panes.iter().position(|p| p.view.entity_id() == id).unwrap_or(0);
            let panes = tab.panes.iter().map(|pane| {
                let view = pane.view.read(cx);
                SavedPane { directory: view.session().working_directory(), font_size: view.font_size() }
            });
            SavedTab { tree: tab.tree.map(&position), panes: panes.collect(), focused: position(tab.focused) }
        });
        State { window: Some(SavedWindow::new(window, cx)), active: self.active, tabs: tabs.collect() }
    }

    /// Write the state if it changed.
    fn save(&mut self, window: &Window, cx: &App) {
        let Some(path) = &self.store else { return };
        let state = self.state(window, cx);
        if self.stored.as_ref() != Some(&state) {
            if let Err(error) = state.save(path) {
                eprintln!("could not save {}: {error:#}", path.display());
            }
            self.stored = Some(state);
        }
    }

    /// Closing the window keeps its tabs for the next time.
    fn close_window(&mut self, window: &mut Window, cx: &App) {
        self.save(window, cx);
        self.store = None;
        window.remove_window();
    }

    /// The terminal that has the keyboard.
    pub fn active(&self) -> &Entity<TerminalView> {
        self.tabs[self.active].view()
    }

    fn position(&self, id: usize) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn tab_of(&self, pane: EntityId) -> Option<usize> {
        self.tabs.iter().position(|t| t.pane(pane).is_some())
    }

    fn pane(&self, opened: Opened, font_size: Option<f32>, window: &mut Window, cx: &mut Context<Self>) -> Pane {
        let (session, events) = opened;
        let view = cx.new(|cx| TerminalView::new(session, events, font_size, window, cx));
        let events = cx.subscribe_in(&view, window, |tabs, view, event, window, cx| {
            let Some(index) = tabs.tab_of(view.entity_id()) else { return };
            match event {
                TerminalEvent::TitleChanged => tabs.refresh_labels(window, cx),
                TerminalEvent::Bell if index != tabs.active => {
                    tabs.tabs[index].bell = true;
                    cx.notify();
                }
                TerminalEvent::Bell => {}
                TerminalEvent::Clicked => tabs.focus_pane(view.entity_id(), window, cx),
                TerminalEvent::Exited => tabs.remove_pane(view.entity_id(), window, cx),
            }
        });
        Pane { view, _events: events }
    }

    /// Insert after the current tab and switch to it.
    fn add(&mut self, opened: Opened, font_size: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(opened, font_size, window, cx);
        let focused = pane.view.entity_id();
        let index = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        let id = self.next_id;
        self.next_id += 1;
        let tab = Tab { id, panes: vec![pane], tree: Tree::Leaf(focused), focused, label: SharedString::default(), bell: false };
        self.tabs.insert(index, tab);
        self.select(index, window, cx);
    }

    /// Start a shell in the folder of the current terminal.
    fn open_beside(&mut self, grid: GridSize, window: &mut Window, cx: &mut Context<Self>) -> Option<(Opened, f32)> {
        let (directory, font_size) = self.active().update(cx, |view, cx| {
            // Finish the syllable being composed where it was typed
            view.leave(cx);
            (view.session().working_directory(), view.font_size())
        });
        match (self.open)(directory, grid) {
            Ok(opened) => Some((opened, font_size)),
            Err(error) => {
                drop(window.prompt(PromptLevel::Critical, "Could not open a new terminal", Some(&format!("{error:#}")), &["OK"], cx));
                None
            }
        }
    }

    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let grid = self.active().read(cx).grid();
        if let Some((opened, font_size)) = self.open_beside(grid, window, cx) {
            self.add(opened, Some(font_size), window, cx);
        }
    }

    pub fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let mut grid = self.active().read(cx).grid();
        match axis {
            Axis::Horizontal => grid.cols /= 2,
            Axis::Vertical => grid.rows /= 2,
        }
        if grid.cols < MIN_GRID.cols || grid.rows < MIN_GRID.rows {
            return; // no room for two
        }
        let Some((opened, font_size)) = self.open_beside(grid, window, cx) else { return };
        let pane = self.pane(opened, Some(font_size), window, cx);
        let id = pane.view.entity_id();
        let tab = &mut self.tabs[self.active];
        tab.tree.split(tab.focused, axis, id);
        tab.panes.push(pane);
        self.focus_pane(id, window, cx);
    }

    pub fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return self.focus_pane(self.tabs[self.active].focused, window, cx);
        }
        self.active().update(cx, |view, cx| view.leave(cx));
        let panel = cx.new(SettingsPanel::new);
        panel.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(&panel, window, |tabs, _, _: &Closed, window, cx| {
            tabs.focus_pane(tabs.tabs[tabs.active].focused, window, cx);
        });
        self.settings = Some((panel, closed));
        cx.notify();
    }

    /// Give the keyboard to a terminal in the active tab.
    fn focus_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = None;
        self.tabs[self.active].focused = id;
        for pane in self.tabs.iter().flat_map(|t| &t.panes) {
            if pane.view.entity_id() != id {
                pane.view.update(cx, |view, cx| view.leave(cx));
            }
        }
        self.active().focus_handle(cx).focus(window, cx);
        self.refresh_labels(window, cx);
        cx.notify();
    }

    fn focus_neighbor(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        if let Some(id) = tab.tree.neighbor(tab.focused, direction) {
            self.focus_pane(id, window, cx);
        }
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(index) else { return };
        tab.bell = false;
        let focused = tab.focused;
        self.active = index;
        self.dragging = None;
        self.focus_pane(focused, window, cx);
    }

    /// Move a tab to where the mouse is over the tabs, which are equally wide.
    fn drag_tab(&mut self, id: usize, x: Pixels, bar: Bounds<Pixels>, cx: &mut Context<Self>) {
        // It may have been closed by its program meanwhile
        let Some(from) = self.position(id) else { return };
        let last = self.tabs.len() - 1;
        let to = (((x - bar.left()) / bar.size.width * self.tabs.len() as f32).max(0.) as usize).min(last);
        if from == to {
            return;
        }
        let active = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.position(active).unwrap_or(to);
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let index = (self.active as isize + by).rem_euclid(self.tabs.len() as isize);
        self.select(index as usize, window, cx);
    }

    fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            return self.close_window(window, cx); // main() quits with the last window
        }
        self.tabs.remove(index);
        let next = if index < self.active { self.active - 1 } else { self.active };
        self.select(next.min(self.tabs.len() - 1), window, cx);
    }

    /// Remove one terminal, and its tab if it was the last one there.
    fn remove_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tab_of(id) else { return };
        let tab = &mut self.tabs[index];
        let Some(next) = tab.tree.remove(id) else { return self.remove(index, window, cx) };
        tab.panes.retain(|p| p.view.entity_id() != id);
        if tab.focused == id {
            tab.focused = next;
        }
        self.dragging = None;
        // Also moves the keyboard if it was in the removed terminal
        self.focus_pane(self.tabs[self.active].focused, window, cx);
    }

    /// Ask first if a program would be stopped.
    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else { return };
        let (id, running) = (tab.id, tab.running(cx));
        if running.is_empty() {
            return self.remove(index, window, cx);
        }
        self.ask("Close this tab?", &running, window, cx, move |tabs, window, cx| {
            // It may have moved or exited while the question was open
            if let Some(index) = tabs.position(id) {
                tabs.remove(index, window, cx);
            }
        });
    }

    /// Close the current terminal, asking like `close`.
    fn close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        if tab.panes.len() == 1 {
            return self.close(self.active, window, cx);
        }
        let id = tab.focused;
        match self.active().read(cx).session().running() {
            None => self.remove_pane(id, window, cx),
            Some(program) => self.ask("Close this pane?", &[program], window, cx, move |tabs, window, cx| {
                tabs.remove_pane(id, window, cx);
            }),
        }
    }

    /// False if the user has to be asked first; the window then closes from
    /// the answer.
    fn may_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let running: Vec<_> = self.tabs.iter().flat_map(|t| t.running(cx)).collect();
        if running.is_empty() {
            self.save(window, cx);
            return true;
        }
        self.ask("Close the window?", &running, window, cx, |tabs, window, cx| tabs.close_window(window, cx));
        false
    }

    fn ask(
        &mut self,
        question: &str,
        running: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if std::mem::replace(&mut self.asking, true) {
            return;
        }
        let detail = format!("Still running, and will be stopped: {}", running.join(", "));
        let answer = window.prompt(PromptLevel::Warning, question, Some(&detail), &["Close", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let close = answer.await == Ok(0);
            this.update_in(cx, |tabs, window, cx| {
                tabs.asking = false;
                if close {
                    then(tabs, window, cx);
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn refresh_labels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &mut self.tabs {
            let label = tab.view().read(cx).label();
            if tab.label != label {
                tab.label = label.into();
                cx.notify();
            }
        }
        let title = &self.tabs[self.active].label;
        if self.window_title != *title {
            window.set_window_title(title);
            self.window_title = title.clone();
        }
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = palette::theme();
        let line = rgb(theme.line);
        let button = |id: ElementId, text: &'static str| {
            div()
                .id(id)
                .flex_none()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .text_size(px(14.))
                .hover(|s| s.bg(rgb(theme.line)))
                // Do not also select the tab underneath
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(text)
        };
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let active = index == self.active;
            let id = tab.id;
            let close = move |tabs: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(index) = tabs.position(id) {
                    tabs.close(index, window, cx);
                }
            };
            div()
                .id(("tab", id))
                .debug_selector(move || format!("tab-{index}"))
                .group("tab")
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .px(px(6.))
                .gap(px(4.))
                .flex()
                .items_center()
                .border_r_1()
                .border_color(line)
                .map(|s| if active { s.bg(rgb(theme.bar_active)).text_color(rgb(theme.bar_strong)).font_weight(FontWeight::SEMIBOLD) } else { s.hover(|s| s.bg(rgb(theme.bar_hover))) })
                .when(active, |s| {
                    s.relative().child(div().absolute().top_0().left_0().w_full().h(px(2.)).bg(rgb(theme.accent)))
                })
                .on_mouse_down(MouseButton::Left, cx.listener(move |tabs, _, window, cx| {
                    if let Some(index) = tabs.position(id) {
                        tabs.select(index, window, cx);
                    }
                }))
                .on_drag(DraggedTab(id), |tab, _, _, cx| cx.new(|_| DraggedTab(tab.0)))
                .on_mouse_down(MouseButton::Middle, cx.listener(move |tabs, _, window, cx| close(tabs, window, cx)))
                .child(
                    button(("close", id).into(), "×")
                        .debug_selector(move || format!("close-{index}"))
                        .when(!active, |s| s.invisible().group_hover("tab", |s| s.visible()))
                        .on_click(cx.listener(move |tabs, _, window, cx| close(tabs, window, cx))),
                )
                .child(div().flex_1().min_w(px(0.)).text_center().truncate().child(tab.label.clone()))
                // As wide as the close button, which keeps the title centered
                .child(div().flex_none().w(px(18.)).flex().justify_center().when(tab.bell, |s| {
                    s.child(div().size(px(6.)).rounded_full().bg(rgb(theme.accent)))
                }))
        });
        div()
            .flex_none()
            .h(px(BAR_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .bg(rgb(theme.bar))
            .border_b_1()
            .border_color(line)
            .text_size(px(13.))
            .text_color(rgb(theme.bar_text))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .on_drag_move(cx.listener(|tabs, event: &DragMoveEvent<DraggedTab>, _, cx| {
                        let id = event.drag(cx).0;
                        tabs.drag_tab(id, event.event.position.x, event.bounds, cx);
                    }))
                    .children(tabs),
            )
            .child(
                div().flex_none().px(px(6.)).child(
                    button("new-tab".into(), "+")
                        .debug_selector(|| "new-tab".into())
                        .on_click(cx.listener(|tabs, _, window, cx| tabs.new_tab(window, cx))),
                ),
            )
    }

    fn drag_divider(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let tree = &mut self.tabs[self.active].tree;
        let Some((index, divider)) = self.dragging.and_then(|i| Some((i, *tree.dividers().get(i)?))) else { return };
        let (at, start, length) = match divider.axis {
            Axis::Horizontal => {
                let width = self.area.size.width;
                (position.x, self.area.left() + width * divider.area.x, width * divider.area.w)
            }
            Axis::Vertical => {
                let height = self.area.size.height;
                (position.y, self.area.top() + height * divider.area.y, height * divider.area.h)
            }
        };
        let least = (MIN_PANE / length).min(0.5);
        tree.set_ratio(index, ((at - start) / length).clamp(least, 1. - least));
        cx.notify();
    }

    fn panes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = &self.tabs[self.active];
        let split = tab.panes.len() > 1;
        let tabs = cx.entity();
        let panes = tab.tree.panes().into_iter().filter_map(|(id, rect)| {
            let view = tab.pane(id)?.clone();
            let line = rgb(if id == tab.focused { palette::theme().accent } else { palette::theme().bar_hover });
            Some(
                div()
                    .absolute()
                    .left(relative(rect.x))
                    .top(relative(rect.y))
                    .w(relative(rect.w))
                    .h(relative(rect.h))
                    // A frame shows which pane has the keyboard
                    .when(split, |s| s.border_1().border_color(line))
                    .child(view),
            )
        });
        let cursor = |axis| match axis {
            Axis::Horizontal => CursorStyle::ResizeLeftRight,
            Axis::Vertical => CursorStyle::ResizeUpDown,
        };
        let dividers = tab.tree.dividers();
        let dragged = self.dragging.and_then(|i| dividers.get(i)).map(|d| d.axis);
        let dividers = dividers.into_iter().enumerate().map(|(index, d)| {
            let handle = div().absolute().occlude().cursor(cursor(d.axis)).debug_selector(move || format!("divider-{index}"));
            match d.axis {
                Axis::Horizontal => handle
                    .left(relative(d.area.x + d.area.w * d.ratio))
                    .ml(-DIVIDER / 2.)
                    .w(DIVIDER)
                    .top(relative(d.area.y))
                    .h(relative(d.area.h)),
                Axis::Vertical => handle
                    .top(relative(d.area.y + d.area.h * d.ratio))
                    .mt(-DIVIDER / 2.)
                    .h(DIVIDER)
                    .left(relative(d.area.x))
                    .w(relative(d.area.w)),
            }
            .on_mouse_down(MouseButton::Left, cx.listener(move |tabs, _, _, cx| {
                tabs.dragging = Some(index);
                cx.notify();
            }))
        });
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .child(canvas(move |bounds, _, cx| tabs.update(cx, |t, _| t.area = bounds), |_, _, _, _| {}).absolute().size_full())
            .children(panes)
            .children(dividers)
            // Keeps the mouse away from the terminals during a drag
            .when_some(dragged, |s, axis| {
                let stop = |tabs: &mut Self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
                    tabs.dragging = None;
                    cx.notify();
                };
                s.child(
                    div()
                        .absolute()
                        .size_full()
                        .occlude()
                        .cursor(cursor(axis))
                        .on_mouse_move(cx.listener(|tabs, event: &MouseMoveEvent, _, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                tabs.drag_divider(event.position, cx);
                            } else {
                                tabs.dragging = None;
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(stop))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(stop)),
                )
            })
    }
}

impl Render for Tabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .on_action(cx.listener(|tabs, _: &OpenSettings, window, cx| tabs.toggle_settings(window, cx)))
            .on_action(cx.listener(|tabs, _: &NewTab, window, cx| tabs.new_tab(window, cx)))
            .on_action(cx.listener(|tabs, _: &Close, window, cx| tabs.close_pane(window, cx)))
            .on_action(cx.listener(|tabs, _: &SplitRight, window, cx| tabs.split(Axis::Horizontal, window, cx)))
            .on_action(cx.listener(|tabs, _: &SplitDown, window, cx| tabs.split(Axis::Vertical, window, cx)))
            .on_action(cx.listener(|tabs, _: &FocusLeft, window, cx| tabs.focus_neighbor(Direction::Left, window, cx)))
            .on_action(cx.listener(|tabs, _: &FocusRight, window, cx| tabs.focus_neighbor(Direction::Right, window, cx)))
            .on_action(cx.listener(|tabs, _: &FocusUp, window, cx| tabs.focus_neighbor(Direction::Up, window, cx)))
            .on_action(cx.listener(|tabs, _: &FocusDown, window, cx| tabs.focus_neighbor(Direction::Down, window, cx)))
            .on_action(cx.listener(|tabs, _: &NextTab, window, cx| tabs.step(1, window, cx)))
            .on_action(cx.listener(|tabs, _: &PreviousTab, window, cx| tabs.step(-1, window, cx)))
            .on_action(cx.listener(|tabs, action: &SelectTab, window, cx| {
                let index = if action.0 == LAST { tabs.tabs.len() - 1 } else { action.0 };
                tabs.select(index, window, cx);
            }))
            .on_action(cx.listener(|tabs, _: &Quit, window, cx| {
                if tabs.may_close_window(window, cx) {
                    tabs.close_window(window, cx);
                }
            }))
            .when(self.tabs.len() > 1, |s| s.child(self.bar(cx)))
            .child(self.panes(cx))
            .children(self.settings.as_ref().map(|(panel, _)| panel.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test`
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    /// What was typed into each terminal, in the order they were opened.
    type Written = Rc<RefCell<Vec<Arc<Mutex<Vec<u8>>>>>>;

    fn open(cx: &mut TestAppContext) -> (Entity<Tabs>, Written, &mut VisualTestContext) {
        cx.update(|cx| {
            crate::view::bind_keys(cx);
            bind_keys(cx);
        });
        let written = Written::default();
        let log = written.clone();
        let start = move |_: Option<PathBuf>, grid| {
            let (session, events, bytes) = Session::capture(grid);
            log.borrow_mut().push(bytes);
            Ok((session, events))
        };
        let first = start(None, GridSize { cols: 80, rows: 24 }).unwrap();
        let (tabs, cx) = cx.add_window_view(|window, cx| Tabs::new(first, start, window, cx));
        cx.run_until_parked();
        (tabs, written, cx)
    }

    fn typed(written: &Written, terminal: usize) -> String {
        String::from_utf8(std::mem::take(&mut written.borrow()[terminal].lock().unwrap())).unwrap()
    }

    fn state(tabs: &Entity<Tabs>, cx: &mut VisualTestContext) -> (usize, usize) {
        tabs.read_with(cx, |t, _| (t.active, t.tabs.len()))
    }

    fn feed(tabs: &Entity<Tabs>, tab: usize, output: &str, cx: &mut VisualTestContext) {
        tabs.read_with(cx, |t, cx| t.tabs[tab].view().read(cx).session().feed(output.as_bytes()));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_syllable_being_composed_stays_in_its_tab(cx: &mut TestAppContext) {
        let (tabs, written, cx) = open(cx);
        let compose = |text: &'static str, cx: &mut VisualTestContext| {
            let view = tabs.read_with(cx, |t, _| t.active().clone());
            view.update_in(cx, |v, w, cx| v.replace_and_mark_text_in_range(None, text, None, w, cx));
        };
        compose("한", cx);
        cx.simulate_keystrokes("cmd-t");
        compose("글", cx);
        cx.simulate_keystrokes("cmd-1");
        assert_eq!((typed(&written, 0), typed(&written, 1)), ("한".into(), "글".into()));
        cx.simulate_keystrokes("enter");
        assert_eq!((typed(&written, 0), typed(&written, 1)), ("\r".into(), "".into()));
    }

    #[gpui::test]
    fn shortcuts_move_between_tabs(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        cx.simulate_keystrokes("cmd-t cmd-t");
        assert_eq!(state(&tabs, cx), (2, 3));
        for (keys, active) in [
            ("ctrl-tab", 0),
            ("ctrl-shift-tab", 2),
            ("cmd-shift-[", 1),
            ("cmd-shift-]", 2),
            ("cmd-1", 0),
            ("cmd-9", 2),
            ("cmd-2", 1),
            ("cmd-7", 1),
        ] {
            cx.simulate_keystrokes(keys);
            assert_eq!(state(&tabs, cx), (active, 3), "{keys}");
        }
        // A new tab opens next to the current one
        cx.simulate_keystrokes("cmd-t");
        assert_eq!(state(&tabs, cx), (2, 4));
    }

    #[gpui::test]
    fn closing_keeps_a_sensible_tab_active(cx: &mut TestAppContext) {
        let (tabs, written, cx) = open(cx);
        cx.simulate_keystrokes("cmd-t cmd-t cmd-2 cmd-w");
        assert_eq!(state(&tabs, cx), (1, 2));
        cx.simulate_keystrokes("enter"); // focus went to the third terminal
        assert_eq!(typed(&written, 2), "\r");
        // A program that ends in the background does not steal the tab
        let first = tabs.read_with(cx, |t, _| t.tabs[0].view().clone());
        first.update(cx, |_, cx| cx.emit(TerminalEvent::Exited));
        cx.run_until_parked();
        assert_eq!(state(&tabs, cx), (0, 1));
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 2), "\r");
        cx.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn mouse_selects_closes_and_opens(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        assert!(cx.debug_bounds("tab-0").is_none(), "no bar for a single tab");
        cx.simulate_keystrokes("cmd-t");
        let click = |name: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).unwrap().center();
            cx.simulate_click(at, Modifiers::default());
        };
        click("tab-0", cx);
        assert_eq!(state(&tabs, cx), (0, 2));
        click("new-tab", cx);
        assert_eq!(state(&tabs, cx), (1, 3));
        click("close-1", cx);
        assert_eq!(state(&tabs, cx), (1, 2));
    }

    #[gpui::test]
    fn the_bar_takes_rows_from_the_terminal(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        let rows = |cx: &mut VisualTestContext| tabs.read_with(cx, |t, cx| t.active().read(cx).grid().rows);
        let before = rows(cx);
        cx.simulate_keystrokes("cmd-t cmd-1");
        assert!(rows(cx) < before);
        cx.simulate_keystrokes("cmd-2 cmd-w");
        assert_eq!(rows(cx), before);
    }

    #[gpui::test]
    fn bell_marks_background_tabs_until_visited(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        cx.simulate_keystrokes("cmd-t");
        feed(&tabs, 0, "\x07", cx);
        feed(&tabs, 1, "\x07", cx);
        let bells = |cx: &mut VisualTestContext| tabs.read_with(cx, |t, _| t.tabs.iter().map(|t| t.bell).collect::<Vec<_>>());
        assert_eq!(bells(cx), [true, false]);
        cx.simulate_keystrokes("cmd-1");
        assert_eq!(bells(cx), [false, false]);
    }

    #[gpui::test]
    fn titles_are_composed(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        cx.simulate_keystrokes("cmd-t");
        feed(&tabs, 0, "\x1b]0;\u{1112}\u{1161}\u{11ab}\x07", cx);
        tabs.read_with(cx, |t, _| assert_eq!(t.tabs[0].label.as_ref(), "한"));
    }

    #[gpui::test]
    fn asks_before_stopping_a_program(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        let (busy, _) = Session::spawn(Some("sleep 985".into()), None, GridSize { cols: 80, rows: 24 }).unwrap();
        // The test scheduler does not allow events from the real PTY's thread
        let busy = (busy, futures::channel::mpsc::unbounded().1);
        tabs.update_in(cx, |t, window, cx| t.add(busy, None, window, cx));
        cx.simulate_keystrokes("cmd-w");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(state(&tabs, cx), (1, 2));

        // The window asks too, even from an idle tab
        cx.simulate_keystrokes("cmd-1 cmd-q");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);

        cx.simulate_keystrokes("cmd-2 cmd-w");
        cx.simulate_prompt_answer("Close");
        cx.run_until_parked();
        assert_eq!(state(&tabs, cx), (0, 1));
    }

    fn focused_pane(tabs: &Entity<Tabs>, cx: &mut VisualTestContext) -> usize {
        tabs.read_with(cx, |t, _| {
            let tab = &t.tabs[t.active];
            tab.panes.iter().position(|p| p.view.entity_id() == tab.focused).unwrap()
        })
    }

    #[gpui::test]
    fn a_syllable_being_composed_stays_in_its_pane(cx: &mut TestAppContext) {
        let (tabs, written, cx) = open(cx);
        let compose = |text: &'static str, cx: &mut VisualTestContext| {
            let view = tabs.read_with(cx, |t, _| t.active().clone());
            view.update_in(cx, |v, w, cx| v.replace_and_mark_text_in_range(None, text, None, w, cx));
        };
        compose("한", cx);
        cx.simulate_keystrokes("cmd-d");
        compose("글", cx);
        cx.simulate_keystrokes("cmd-alt-left enter");
        assert_eq!((typed(&written, 0), typed(&written, 1)), ("한\r".into(), "글".into()));
    }

    #[gpui::test]
    fn splits_share_the_tab_and_give_space_back(cx: &mut TestAppContext) {
        let (tabs, written, cx) = open(cx);
        let grid = |pane: usize, cx: &mut VisualTestContext| tabs.read_with(cx, |t, cx| t.tabs[0].panes[pane].view.read(cx).grid());
        let whole = grid(0, cx);
        cx.simulate_keystrokes("cmd-d cmd-shift-d");
        assert_eq!(focused_pane(&tabs, cx), 2);
        assert!(grid(0, cx).cols < whole.cols / 2 + 1 && grid(0, cx).rows + 1 >= whole.rows);
        assert!(grid(2, cx).cols < whole.cols / 2 + 1 && grid(2, cx).rows < whole.rows / 2 + 1);
        cx.simulate_keystrokes("cmd-alt-up");
        assert_eq!(focused_pane(&tabs, cx), 1);
        cx.simulate_keystrokes("cmd-alt-left");
        assert_eq!(focused_pane(&tabs, cx), 0);
        cx.simulate_keystrokes("cmd-w enter");
        assert_eq!(typed(&written, 1), "\r");
        cx.simulate_keystrokes("cmd-w");
        assert_eq!(grid(0, cx), whole);
        assert_eq!(state(&tabs, cx), (0, 1));
    }

    #[gpui::test]
    fn clicking_a_pane_focuses_it_and_tabs_remember(cx: &mut TestAppContext) {
        let (tabs, written, cx) = open(cx);
        cx.simulate_keystrokes("cmd-d");
        let area = tabs.read_with(cx, |t, _| t.area);
        cx.simulate_click(area.origin + point(px(40.), px(40.)), Modifiers::default());
        assert_eq!(focused_pane(&tabs, cx), 0);
        cx.simulate_keystrokes("cmd-t cmd-1 enter");
        assert_eq!(focused_pane(&tabs, cx), 0);
        assert_eq!(typed(&written, 0), "\r");
        // A program that ends in the other pane does not take the keyboard
        let other = tabs.read_with(cx, |t, _| t.tabs[0].panes[1].view.clone());
        other.update(cx, |_, cx| cx.emit(TerminalEvent::Exited));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 0), "\r");
        assert_eq!(state(&tabs, cx), (0, 2));
    }

    #[gpui::test]
    fn dividers_can_be_dragged_but_not_past_the_edge(cx: &mut TestAppContext) {
        let (tabs, written, cx) = open(cx);
        cx.simulate_keystrokes("cmd-d");
        // The left program wants every mouse event, but not those of the drag
        feed(&tabs, 0, "\x1b[?1003h\x1b[?1006h", cx);
        let from = cx.debug_bounds("divider-0").unwrap().center();
        let area = tabs.read_with(cx, |t, _| t.area);
        let ratio = |cx: &mut VisualTestContext| tabs.read_with(cx, |t, _| t.tabs[0].tree.dividers()[0].ratio);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(area.left() + area.size.width * 0.25, from.y), MouseButton::Left, Modifiers::default());
        assert!((ratio(cx) - 0.25).abs() < 0.01);
        cx.simulate_mouse_move(point(area.left(), from.y), MouseButton::Left, Modifiers::default());
        assert!((area.size.width * ratio(cx) - MIN_PANE).abs() < px(1.));
        cx.simulate_mouse_up(point(area.left(), from.y), MouseButton::Left, Modifiers::default());
        assert_eq!(tabs.read_with(cx, |t, _| t.dragging), None);
        assert_eq!((typed(&written, 0), typed(&written, 1)), ("".into(), "".into()));
    }

    #[gpui::test]
    fn small_panes_are_not_split(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        for _ in 0..12 {
            cx.simulate_keystrokes("cmd-d");
        }
        tabs.read_with(cx, |t, cx| {
            assert!(t.tabs[0].panes.len() < 12);
            assert!(t.tabs[0].panes.iter().all(|p| p.view.read(cx).grid().cols >= MIN_GRID.cols - 3));
        });
    }

    #[gpui::test]
    fn tabs_and_panes_are_restored(cx: &mut TestAppContext) {
        let path = std::env::temp_dir().join(format!("claudex-tabs-{}.json", std::process::id()));
        let (tabs, _, cx) = open(cx);
        tabs.update(cx, |t, _| t.save_to(path.clone()));
        cx.simulate_keystrokes("cmd-d cmd-shift-d cmd-= cmd-alt-left cmd-t cmd-t cmd-d cmd-1");
        tabs.update(cx, |t, _| t.tabs[0].tree.set_ratio(0, 0.3));
        let before = tabs.update_in(cx, |t, window, cx| t.state(window, cx));
        cx.simulate_keystrokes("cmd-q");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());

        let saved = State::load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(saved, before);
        assert_eq!((saved.active, saved.tabs.len(), saved.tabs[0].panes.len(), saved.tabs[0].focused), (0, 3, 3, 0));

        let (tabs, written, cx) = open(cx);
        tabs.update_in(cx, |t, window, cx| t.restore(&saved, window, cx));
        cx.run_until_parked();
        assert_eq!(tabs.update_in(cx, |t, window, cx| t.state(window, cx)).tabs, saved.tabs);
        assert_eq!(written.borrow().len(), 6);
        // The keyboard is where it was, and restored panes close as usual
        cx.simulate_keystrokes("enter cmd-alt-right enter cmd-w");
        assert_eq!((typed(&written, 0), typed(&written, 1)), ("\r".into(), "\r".into()));
        assert_eq!(tabs.read_with(cx, |t, _| t.tabs[0].panes.len()), 2);
    }

    #[gpui::test]
    fn terminals_that_fail_to_open_are_left_out(cx: &mut TestAppContext) {
        let (tabs, _, cx) = open(cx);
        cx.simulate_keystrokes("cmd-d cmd-shift-d cmd-t");
        let saved = tabs.update_in(cx, |t, window, cx| t.state(window, cx));
        cx.simulate_keystrokes("cmd-q");
        let (tabs, _, cx) = open(cx);
        tabs.update_in(cx, |t, window, cx| {
            t.open = Box::new(|_, _| anyhow::bail!("no more terminals"));
            t.restore(&saved, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(state(&tabs, cx), (0, 1));
        assert_eq!(tabs.read_with(cx, |t, _| t.tabs[0].tree.panes().len()), 1);
    }

    #[gpui::test]
    fn settings_apply_to_every_terminal(cx: &mut TestAppContext) {
        use crate::settings::{self, Settings};
        let path = std::env::temp_dir().join(format!("claudex-panel-{}.json", std::process::id()));
        cx.update(|cx| settings::init(Some(path.clone()), cx));
        let (tabs, written, cx) = open(cx);
        let sizes = |cx: &mut VisualTestContext| {
            tabs.read_with(cx, |t, cx| t.tabs.iter().flat_map(|t| &t.panes).map(|p| p.view.read(cx).font_size()).collect::<Vec<_>>())
        };
        cx.simulate_keystrokes("cmd-d cmd-t cmd-=");
        assert_eq!(sizes(cx), [13., 13., 14.]);
        cx.simulate_keystrokes("cmd-,");
        for _ in 0..2 {
            let larger = cx.debug_bounds("larger").unwrap().center();
            cx.simulate_click(larger, Modifiers::default());
        }
        assert_eq!(sizes(cx), [15., 15., 15.]);
        // Typing does not reach the terminal until the panel is closed
        cx.simulate_keystrokes("enter a escape enter");
        assert_eq!(typed(&written, 2), "\r");
        // New terminals and the default size follow the setting
        cx.simulate_keystrokes("cmd-= cmd-0 cmd-t");
        assert_eq!(sizes(cx), [15., 15., 15., 15.]);
        let saved = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(saved.contains("\"font_size\": 15.0"));

        // More history can be kept from now on
        cx.update(|_, cx| Settings::update(cx, |s| s.history = 50_000));
        feed(&tabs, 0, &"줄\r\n".repeat(20_000), cx);
        tabs.read_with(cx, |t, cx| {
            use alacritty_terminal::grid::Dimensions;
            assert!(t.tabs[0].view().read(cx).session().term.lock().history_size() > 19_000);
        });
        std::fs::remove_file(&path).unwrap();
    }

    #[gpui::test]
    fn tabs_can_be_dragged_to_another_place(cx: &mut TestAppContext) {
        let (tabs, written, cx) = open(cx);
        cx.simulate_keystrokes("cmd-t cmd-t cmd-t");
        let order = |cx: &mut VisualTestContext| tabs.read_with(cx, |t, _| (t.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), t.tabs[t.active].id));
        let (ids, _) = order(cx);
        let [a, b, c, d] = ids[..] else { panic!("{ids:?}") };
        // Programs that follow the mouse do not see any of this
        for tab in 0..4 {
            feed(&tabs, tab, "\x1b[?1003h\x1b[?1006h", cx);
        }
        let left = Some(MouseButton::Left);
        let center = |cx: &mut VisualTestContext, selector| cx.debug_bounds(selector).unwrap().center();
        let (first, third, last) = (center(cx, "tab-0"), center(cx, "tab-2"), center(cx, "tab-3"));

        cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(first + point(px(10.), px(0.)), left, Modifiers::default());
        assert_eq!(order(cx), (vec![a, b, c, d], a), "still over its own place");
        cx.simulate_mouse_move(third, left, Modifiers::default());
        assert_eq!(order(cx), (vec![b, c, a, d], a), "moves along while dragging");
        // Leaving the bar downwards, and past the last tab
        cx.simulate_mouse_move(last + point(px(0.), px(200.)), left, Modifiers::default());
        cx.simulate_mouse_move(last + point(px(2000.), px(200.)), left, Modifiers::default());
        assert_eq!(order(cx), (vec![b, c, d, a], a));
        cx.simulate_mouse_up(last + point(px(0.), px(200.)), MouseButton::Left, Modifiers::default());
        assert!(written.borrow().iter().all(|w| w.lock().unwrap().is_empty()), "mouse reached a program");

        // Released: moving on changes nothing, and typing goes to the same tab
        cx.simulate_mouse_move(first, None, Modifiers::default());
        assert_eq!(order(cx), (vec![b, c, d, a], a));
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 0), "\r");
        // Shortcuts follow the new order, and closing works after a drag
        cx.simulate_keystrokes("cmd-1");
        assert_eq!(order(cx).1, b);
        let close = center(cx, "close-0");
        cx.simulate_click(close, Modifiers::default());
        assert_eq!(order(cx).0, [c, d, a]);
    }

    #[gpui::test]
    fn a_tab_that_ends_while_dragged_is_forgotten(cx: &mut TestAppContext) {
        let (tabs, _written, cx) = open(cx);
        cx.simulate_keystrokes("cmd-t cmd-t");
        let first = cx.debug_bounds("tab-0").unwrap().center();
        let last = cx.debug_bounds("tab-2").unwrap().center();
        let left = Some(MouseButton::Left);
        cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(first + point(px(10.), px(0.)), left, Modifiers::default());
        tabs.update_in(cx, |t, window, cx| t.remove(0, window, cx));
        let ids = tabs.read_with(cx, |t, _| t.tabs.iter().map(|t| t.id).collect::<Vec<_>>());
        cx.simulate_mouse_move(last, left, Modifiers::default());
        cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
        assert_eq!(tabs.read_with(cx, |t, _| t.tabs.iter().map(|t| t.id).collect::<Vec<_>>()), ids);
    }
}

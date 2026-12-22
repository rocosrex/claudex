//! One window with several terminals. The bar is hidden while there is only
//! one tab, like Terminal.app.

use crate::palette;
use crate::session::{GridSize, Session};
use crate::view::{Quit, TerminalEvent, TerminalView};
use alacritty_terminal::event::Event;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::PathBuf;
use std::time::Duration;

actions!(tabs, [NewTab, CloseTab, NextTab, PreviousTab]);

/// Jump to a tab by position; the last position means the last tab.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = tabs, no_json)]
pub struct SelectTab(pub usize);

const LAST: usize = 8;
const BAR_HEIGHT: f32 = 30.;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-w", CloseTab, None),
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

struct Tab {
    view: Entity<TerminalView>,
    label: SharedString,
    /// Rang the bell while in the background
    bell: bool,
    _events: Subscription,
}

pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
    open: Opener,
    window_title: SharedString,
    asking: bool,
}

impl Tabs {
    /// `open` starts the shell for each further tab.
    pub fn new(
        first: Opened,
        open: impl Fn(Option<PathBuf>, GridSize) -> anyhow::Result<Opened> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self { tabs: Vec::new(), active: 0, open: Box::new(open), window_title: SharedString::default(), asking: false };
        this.add(first, None, window, cx);

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |tabs, cx| tabs.may_close_window(window, cx)).unwrap_or(true)
        });
        // The folder and the running program change without any notification
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update_in(cx, |tabs, window, cx| tabs.refresh_labels(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    pub fn active(&self) -> &Entity<TerminalView> {
        &self.tabs[self.active].view
    }

    fn position(&self, id: EntityId) -> Option<usize> {
        self.tabs.iter().position(|t| t.view.entity_id() == id)
    }

    /// Insert after the current tab and switch to it.
    fn add(&mut self, opened: Opened, font_size: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let (session, events) = opened;
        let view = cx.new(|cx| TerminalView::new(session, events, font_size, window, cx));
        let subscription = cx.subscribe_in(&view, window, |tabs, view, event, window, cx| {
            let Some(index) = tabs.position(view.entity_id()) else { return };
            match event {
                TerminalEvent::TitleChanged => tabs.refresh_labels(window, cx),
                TerminalEvent::Bell if index != tabs.active => {
                    tabs.tabs[index].bell = true;
                    cx.notify();
                }
                TerminalEvent::Bell => {}
                TerminalEvent::Exited => tabs.remove(index, window, cx),
            }
        });
        let index = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        self.tabs.insert(index, Tab { view, label: SharedString::default(), bell: false, _events: subscription });
        self.select(index, window, cx);
    }

    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (directory, grid, font_size) = self.active().update(cx, |view, cx| {
            // Finish the syllable being composed where it was typed
            view.leave(cx);
            (view.session().working_directory(), view.grid(), view.font_size())
        });
        match (self.open)(directory, grid) {
            Ok(opened) => self.add(opened, Some(font_size), window, cx),
            Err(error) => {
                drop(window.prompt(PromptLevel::Critical, "Could not open a new tab", Some(&format!("{error:#}")), &["OK"], cx));
            }
        }
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if i != index {
                tab.view.update(cx, |view, cx| view.leave(cx));
            }
        }
        self.active = index;
        self.tabs[index].bell = false;
        self.active().focus_handle(cx).focus(window, cx);
        self.refresh_labels(window, cx);
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let index = (self.active as isize + by).rem_euclid(self.tabs.len() as isize);
        self.select(index as usize, window, cx);
    }

    fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            window.remove_window(); // main() quits with the last window
            return;
        }
        self.tabs.remove(index);
        let next = if index < self.active { self.active - 1 } else { self.active };
        self.select(next.min(self.tabs.len() - 1), window, cx);
    }

    /// Ask first if a program would be stopped.
    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.tabs.get(index).map(|t| t.view.clone()) else { return };
        match view.read(cx).session().running() {
            None => self.remove(index, window, cx),
            Some(program) => self.ask("Close this tab?", &[program], window, cx, move |tabs, window, cx| {
                // It may have moved or exited while the question was open
                if let Some(index) = tabs.position(view.entity_id()) {
                    tabs.remove(index, window, cx);
                }
            }),
        }
    }

    /// False if the user has to be asked first; the window then closes from
    /// the answer.
    fn may_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let running: Vec<_> = self.tabs.iter().filter_map(|t| t.view.read(cx).session().running()).collect();
        if running.is_empty() {
            return true;
        }
        self.ask("Close the window?", &running, window, cx, |_, window, _| window.remove_window());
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
            let label = tab.view.update(cx, |view, _| view.label());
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
        let line = rgb(0x475569);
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
                .hover(|s| s.bg(rgb(0x64748b)))
                // Do not also select the tab underneath
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(text)
        };
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let active = index == self.active;
            let id = tab.view.entity_id();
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
                .map(|s| if active { s.bg(rgb(0x475569)).text_color(rgb(0xffffff)).font_weight(FontWeight::SEMIBOLD) } else { s.hover(|s| s.bg(rgb(0x334155))) })
                .when(active, |s| {
                    s.relative().child(div().absolute().top_0().left_0().w_full().h(px(2.)).bg(palette::hsla(palette::CURSOR)))
                })
                .on_mouse_down(MouseButton::Left, cx.listener(move |tabs, _, window, cx| {
                    if let Some(index) = tabs.position(id) {
                        tabs.select(index, window, cx);
                    }
                }))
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
                    s.child(div().size(px(6.)).rounded_full().bg(palette::hsla(palette::CURSOR)))
                }))
        });
        div()
            .flex_none()
            .h(px(BAR_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .bg(rgb(0x1e293b))
            .border_b_1()
            .border_color(line)
            .text_size(px(13.))
            .text_color(rgb(0xcbd5e1))
            .children(tabs)
            .child(
                div().flex_none().px(px(6.)).child(
                    button("new-tab".into(), "+")
                        .debug_selector(|| "new-tab".into())
                        .on_click(cx.listener(|tabs, _, window, cx| tabs.new_tab(window, cx))),
                ),
            )
    }
}

impl Render for Tabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|tabs, _: &NewTab, window, cx| tabs.new_tab(window, cx)))
            .on_action(cx.listener(|tabs, _: &CloseTab, window, cx| tabs.close(tabs.active, window, cx)))
            .on_action(cx.listener(|tabs, _: &NextTab, window, cx| tabs.step(1, window, cx)))
            .on_action(cx.listener(|tabs, _: &PreviousTab, window, cx| tabs.step(-1, window, cx)))
            .on_action(cx.listener(|tabs, action: &SelectTab, window, cx| {
                let index = if action.0 == LAST { tabs.tabs.len() - 1 } else { action.0 };
                tabs.select(index, window, cx);
            }))
            .on_action(cx.listener(|tabs, _: &Quit, window, cx| {
                if tabs.may_close_window(window, cx) {
                    window.remove_window();
                }
            }))
            .when(self.tabs.len() > 1, |s| s.child(self.bar(cx)))
            .child(div().flex_1().min_h(px(0.)).w_full().child(self.active().clone()))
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
        tabs.read_with(cx, |t, cx| t.tabs[tab].view.read(cx).session().feed(output.as_bytes()));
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
        let first = tabs.read_with(cx, |t, _| t.tabs[0].view.clone());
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
        let busy = Session::spawn(Some("sleep 985".into()), None, GridSize { cols: 80, rows: 24 }).unwrap();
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
}

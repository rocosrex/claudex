//! The settings, shown over the terminals so that changes can be judged at once.

use crate::palette::{self, THEMES};
use crate::claude_hooks;
use crate::settings::{FONT_SIZES, HISTORY, Settings, font_uses};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::PathBuf;

pub struct Closed;

pub struct SettingsPanel {
    focus: FocusHandle,
    latin: Vec<SharedString>,
    hangul: Vec<SharedString>,
    scroll: [ScrollHandle; 2],
    /// The settings of Claude Code
    claude: PathBuf,
    /// Whether it sends notifications, or what went wrong
    notifies: Result<bool, String>,
}

impl EventEmitter<Closed> for SettingsPanel {}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Looking at every font takes a moment, so the lists fill in steps
        cx.spawn(async move |this, cx| {
            let names = cx.update(|cx| cx.text_system().all_font_names());
            for names in names.chunks(12) {
                this.update(cx, |panel, cx| {
                    let text = cx.text_system().clone();
                    for name in names {
                        let (latin, hangul) = font_uses(name, &text);
                        if latin {
                            panel.latin.push(name.clone().into());
                        }
                        if hangul {
                            panel.hangul.push(name.clone().into());
                        }
                    }
                    cx.notify();
                })?;
                cx.background_executor().timer(std::time::Duration::from_millis(1)).await;
            }
            // Start with the current fonts in view
            this.update(cx, |panel, cx| {
                let settings = Settings::get(cx);
                for (names, current, scroll) in [(&panel.latin, settings.font, &panel.scroll[0]), (&panel.hangul, settings.hangul_font, &panel.scroll[1])] {
                    if let Some(index) = names.iter().position(|name| *name == current) {
                        scroll.scroll_to_item(index);
                    }
                }
                cx.notify();
            })?;
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
        Self { focus: cx.focus_handle(), latin: Vec::new(), hangul: Vec::new(), scroll: Default::default(), claude: PathBuf::new(), notifies: Ok(false) }.with_claude(claude_hooks::default_path())
    }

    fn with_claude(mut self, path: PathBuf) -> Self {
        self.notifies = claude_hooks::is_on(&path).map_err(|error| format!("{error:#}"));
        self.claude = path;
        self
    }

    #[cfg(test)]
    pub fn set_claude(&mut self, path: PathBuf) {
        self.notifies = Ok(claude_hooks::is_on(&path).unwrap());
        self.claude = path;
    }

    fn set_notifies(&mut self, on: bool, cx: &mut Context<Self>) {
        let result = claude_hooks::set(&self.claude, on).and_then(|()| claude_hooks::is_on(&self.claude));
        self.notifies = result.map_err(|error| format!("{error:#}"));
        cx.notify();
    }

    fn button(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
        let theme = palette::theme();
        div()
            .id(id)
            .px(px(8.))
            .py(px(3.))
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(if selected { theme.accent } else { theme.line }))
            .map(|s| if selected { s.bg(rgb(theme.bar_active)).text_color(rgb(theme.bar_strong)) } else { s.hover(|s| s.bg(rgb(theme.bar_hover))) })
    }

    fn row(label: &'static str) -> Div {
        div().flex().items_center().gap(px(6.)).child(div().flex_none().w(px(84.)).child(label))
    }

    fn fonts(
        id: &'static str,
        title: &'static str,
        sample: &'static str,
        names: &[SharedString],
        current: &str,
        scroll: &ScrollHandle,
        set: fn(&mut Settings, String),
    ) -> impl IntoElement {
        let theme = palette::theme();
        let rows = names.iter().enumerate().map(|(i, name)| {
            let selected = name.as_ref() == current;
            let value = name.to_string();
            div()
                .id((id, i))
                .debug_selector(|| format!("{id}-{name}"))
                .flex_none()
                .flex()
                .justify_between()
                .gap(px(8.))
                .px(px(8.))
                .py(px(3.))
                .map(|s| if selected { s.bg(rgb(theme.bar_active)).text_color(rgb(theme.bar_strong)) } else { s.hover(|s| s.bg(rgb(theme.bar_hover))) })
                .child(div().flex_1().min_w(px(0.)).truncate().child(name.clone()))
                .child(div().flex_none().font_family(name.clone()).child(sample))
                .on_click(move |_, _, cx| Settings::update(cx, |s| set(s, value.clone())))
        });
        div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(4.)).child(title).child(
            div()
                .id(id)
                .h(px(170.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .flex()
                .flex_col()
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(theme.line))
                .children(rows),
        )
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = palette::theme();
        let settings = Settings::get(cx);
        let size = settings.font_size;
        let themes = THEMES.iter().enumerate().map(|(i, t)| {
            Self::button(("theme", i), t.name == settings.theme)
                .debug_selector(|| format!("theme-{i}"))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(14.)).rounded_full().border_2().border_color(rgb(t.accent)).bg(rgb(t.background)))
                .child(t.name)
                .on_click(|_, _, cx| Settings::update(cx, |s| s.theme = t.name.into()))
        });
        let sizes = |id: &'static str, text: &'static str, by: f32| {
            Self::button(id, false).debug_selector(|| id.into()).child(text).on_click(move |_, _, cx| Settings::update(cx, |s| s.font_size += by))
        };
        let history = HISTORY.iter().map(|&lines| {
            Self::button(("history", lines), lines == settings.history)
                .child(format!("{},000 lines", lines / 1000))
                .on_click(move |_, _, cx| Settings::update(cx, |s| s.history = lines))
        });
        let panel = div()
            .debug_selector(|| "settings".into())
            .w(px(600.))
            .max_w(relative(0.96))
            .max_h(relative(0.96))
            .id("settings")
            .overflow_y_scroll()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(10.))
            .bg(rgb(theme.bar))
            .border_1()
            .border_color(rgb(theme.line))
            .shadow_lg()
            .text_size(px(13.))
            .text_color(rgb(theme.bar_text))
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.bar_strong)).child("Settings"))
                    .child(Self::button("close-settings", false).debug_selector(|| "close-settings".into()).child("Done").on_click(cx.listener(|_, _, _, cx| cx.emit(Closed)))),
            )
            .child(Self::row("Theme").children(themes))
            .child(
                Self::row("Text size")
                    .child(sizes("smaller", "−", -1.).when(size <= *FONT_SIZES.start(), |s| s.opacity(0.4)))
                    .child(div().w(px(28.)).text_center().child(size.to_string()))
                    .child(sizes("larger", "+", 1.).when(size >= *FONT_SIZES.end(), |s| s.opacity(0.4)))
                    .child(div().text_size(px(11.)).child("Applies to every pane. ⌘+ and ⌘− change only the current one.")),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(Self::fonts("font", "Font", "Aa 0O 1l", &self.latin, &settings.font, &self.scroll[0], |s, name| s.font = name))
                    .child(Self::fonts("hangul", "Hangul font", "한글 가나다", &self.hangul, &settings.hangul_font, &self.scroll[1], |s, name| s.hangul_font = name)),
            )
            .child(Self::row("History").children(history).child(div().text_size(px(11.)).child("More uses more memory.")))
            .child(
                Self::row("Claude")
                    .children([("Notify", true), ("Off", false)].map(|(text, on)| {
                        let id = if on { "notify-on" } else { "notify-off" };
                        Self::button(id, self.notifies == Ok(on)).flex_none().debug_selector(|| id.into()).child(text).on_click(cx.listener(move |panel, _, _, cx| panel.set_notifies(on, cx)))
                    }))
                    .child(div().flex_1().min_w(px(0.)).text_size(px(11.)).child(match &self.notifies {
                        Err(error) => error.clone(),
                        Ok(_) => "Tells you when Claude is done or has a question. Adds hooks to the settings of Claude Code, which do nothing in other terminals.".into(),
                    })),
            )
            .child(
                div().flex().child(
                    Self::button("defaults", false)
                        .debug_selector(|| "defaults".into())
                        .child("Restore Defaults")
                        .on_click(|_, _, cx| Settings::update(cx, |s| *s = Settings::default())),
                ),
            );
        div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .track_focus(&self.focus)
            // Nothing typed here is meant for the terminal
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(Closed);
                }
                cx.stop_propagation();
            }))
            .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.emit(Closed)))
            .child(panel)
    }
}

//! The list of projects, by which the window goes from one to another.

use crate::field::{Field, FieldEvent};
use crate::{hangul, palette};
use crate::projects::{Place, Project};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::PathBuf;
use std::sync::Arc;

/// Terminals that belong to no project
const GENERAL: &str = "General";

pub enum SidebarEvent {
    /// Go to the project with this id, or to "General"
    Open(Option<String>),
    RunClaude(Project),
    /// The keyboard is no longer wanted here
    Left,
    ToggleTerminals,
    ToggleOnTop,
    NewProject,
    Edit(Project),
    /// Folders were dropped here
    Dropped(Vec<PathBuf>),
}

/// What the buttons at the top show.
#[derive(Clone, Copy, Default)]
pub struct Buttons {
    pub collapsed: bool,
    pub can_collapse: bool,
    pub on_top: bool,
}

const LOGO: &[u8] = include_bytes!("../../assets/claudex.svg");
/// The icons are those of the Electron app
const PANES: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3"><rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M6 2.5v11"/></svg>"##;
const PIN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 2h5M6.25 2v4.5L4 9.5h8L9.75 6.5V2"/><path d="M8 9.5V14"/></svg>"##;
const PINNED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path fill="#000" d="M5.5 2h5M6.25 2v4.5L4 9.5h8L9.75 6.5V2"/><path d="M8 9.5V14"/></svg>"##;

struct Tooltip(&'static str);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = palette::theme();
        div()
            .px(px(7.))
            .py(px(3.))
            .rounded(px(5.))
            .bg(rgb(theme.background))
            .border_1()
            .border_color(rgb(theme.line))
            .text_size(px(12.))
            .text_color(rgb(theme.foreground))
            .child(self.0)
    }
}

/// A project (or "General") that has terminals.
pub struct OpenSpace {
    pub project: Option<String>,
    /// Of the terminal in front there
    pub label: SharedString,
    /// Something there wants attention
    pub bell: bool,
}

enum Item<'a> {
    General,
    Project(&'a Project),
    /// Has terminals, but is no longer among the projects
    Gone(&'a OpenSpace),
}

impl Item<'_> {
    fn id(&self) -> Option<&String> {
        match self {
            Item::General => None,
            Item::Project(project) => Some(&project.id),
            Item::Gone(space) => space.project.as_ref(),
        }
    }
}

pub struct Sidebar {
    projects: Vec<Project>,
    /// Why some may be missing
    problem: Option<SharedString>,
    field: Entity<Field>,
    /// Among those shown; opened by Return
    selected: usize,
    /// The last one is on the screen
    open: Vec<OpenSpace>,
    buttons: Buttons,
    logo: Arc<Image>,
    _events: Subscription,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Focusable for Sidebar {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let field = cx.new(Field::new);
        let events = cx.subscribe(&field, |sidebar, _, event, cx| match event {
            FieldEvent::Changed => {
                sidebar.selected = 0;
                cx.notify();
            }
            FieldEvent::Older => sidebar.step(-1, cx),
            FieldEvent::Newer => sidebar.step(1, cx),
            FieldEvent::Entered => {
                let target = sidebar.shown(cx).get(sidebar.selected).filter(|i| sidebar.can_open(i)).map(|i| i.id().cloned());
                if let Some(target) = target {
                    sidebar.leave(cx);
                    cx.emit(SidebarEvent::Open(target));
                }
            }
            FieldEvent::Closed => {
                sidebar.leave(cx);
                cx.emit(SidebarEvent::Left);
            }
        });
        let logo = Arc::new(Image::from_bytes(ImageFormat::Svg, LOGO.to_vec()));
        Self { projects: Vec::new(), problem: None, field, selected: 0, open: Vec::new(), buttons: Buttons::default(), logo, _events: events }
    }

    pub fn set_projects(&mut self, projects: Vec<Project>, problem: Option<String>, cx: &mut Context<Self>) {
        let problem = problem.map(SharedString::from);
        if self.projects != projects || self.problem != problem {
            (self.projects, self.problem) = (projects, problem);
            cx.notify();
        }
    }

    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    #[cfg(test)]
    pub fn field(&self) -> &Entity<Field> {
        &self.field
    }

    /// Called while drawing, before the sidebar itself is drawn.
    pub fn set_open(&mut self, open: Vec<OpenSpace>, buttons: Buttons) {
        (self.open, self.buttons) = (open, buttons);
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = palette::theme();
        let Buttons { collapsed, can_collapse, on_top } = self.buttons;
        let button = |id: &'static str, icon: &[u8], on: bool, hint: &'static str| {
            let color = if on { theme.accent } else { theme.bar_text };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .w(px(28.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .when(on, |s| s.bg(rgba(theme.accent << 8 | 0x33)))
                .hover(|s| s.bg(rgb(theme.bar_hover)))
                .tooltip(move |_, cx| cx.new(|_| Tooltip(hint)).into())
                .child(svg().data(icon).size(px(16.)).text_color(rgb(color)))
        };
        let panes = match (collapsed, can_collapse) {
            (true, _) => "Show Terminals (⇧⌘B)",
            (_, true) => "Hide Terminals (⇧⌘B)",
            _ => "Exit full screen to hide the terminals",
        };
        div()
            .flex_none()
            .pt(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(2.))
            .child(img(self.logo.clone()).flex_none().size(px(28.)).rounded(px(7.)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .pl(px(6.))
                    .truncate()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.bar_strong))
                    .child("Claudex"),
            )
            .child(
                button("toggle-terminals", PANES, false, panes)
                    .when(!collapsed && !can_collapse, |s| s.opacity(0.4))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ToggleTerminals))),
            )
            .child(
                button("on-top", if on_top { PINNED } else { PIN }, on_top, if on_top { "Always on Top: On" } else { "Always on Top: Off" })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ToggleOnTop))),
            )
    }

    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    /// Show all projects again.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.selected = 0;
        self.field.update(cx, |field, cx| field.clear(cx));
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Vec<Item<'_>> {
        let query = self.field.read(cx).text();
        let gone = self.open.iter().filter(|s| s.project.as_ref().is_some_and(|id| self.project(id).is_none()));
        std::iter::once(Item::General)
            .filter(|_| hangul::contains(GENERAL, &query))
            .chain(self.projects.iter().filter(|p| hangul::contains(&p.name, &query)).map(Item::Project))
            .chain(gone.filter(|s| hangul::contains(&s.label, &query)).map(Item::Gone))
            .collect()
    }

    fn space(&self, id: Option<&String>) -> Option<&OpenSpace> {
        self.open.iter().find(|s| s.project.as_ref() == id)
    }

    /// What is open stays reachable, even if its folder is gone.
    fn can_open(&self, item: &Item) -> bool {
        match item {
            Item::Project(project) => project.can_open() || self.space(item.id()).is_some(),
            _ => true,
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.shown(cx).len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(by).min(last);
        cx.notify();
    }

    /// `index` counts the projects only.
    fn row(&self, index: usize, item: &Item, selected: bool, cx: &Context<Self>) -> AnyElement {
        let theme = palette::theme();
        let space = self.space(item.id());
        let active = self.open.last().is_some_and(|s| s.project.as_ref() == item.id());
        let usable = self.can_open(item);
        let (name, color, note) = match item {
            Item::General => (GENERAL.to_string(), None, ""),
            Item::Gone(space) => (space.label.to_string(), None, "Not in list"),
            Item::Project(project) => {
                let note = match (&project.place, project.status.as_str()) {
                    (Place::Ssh(_), _) => "SSH",
                    (Place::Missing(_), _) => "No folder",
                    (_, "paused") => "Paused",
                    (_, "completed") => "Done",
                    _ => "",
                };
                (format!("{} {}", project.icon, project.name).trim().to_string(), Some(project.color), note)
            }
        };
        let run = match item {
            Item::Project(project) if project.can_open() => Some((*project).clone()),
            _ => None,
        };
        let edit = match item {
            Item::Project(project) if project.own => Some((*project).clone()),
            _ => None,
        };
        let small = |id: ElementId| {
            div()
                .id(id)
                .flex_none()
                .px(px(6.))
                .rounded(px(4.))
                .text_size(px(11.))
                .text_color(rgb(theme.bar_strong))
                .border_1()
                .border_color(rgb(theme.line))
                .when(!active, |s| s.bg(rgb(theme.bar_hover)).invisible().group_hover("project", |s| s.visible()))
                .hover(|s| s.bg(rgb(theme.line)))
        };
        let buttons = (run.is_some() || edit.is_some()).then(|| {
            div()
                .flex_none()
                .flex()
                .gap(px(4.))
                // Else over the end of the row, leaving that to the name
                .when(!active, |s| s.absolute().right(px(6.)))
                .children(edit.map(|project| {
                    small(("edit", index).into()).debug_selector(move || format!("edit-{index}")).child("Edit").on_click(cx.listener(move |sidebar, _, _, cx| {
                        cx.stop_propagation();
                        sidebar.leave(cx);
                        cx.emit(SidebarEvent::Edit(project.clone()));
                    }))
                }))
                .children(run.map(|project| {
                    small(("claude", index).into()).debug_selector(move || format!("claude-{index}")).child("Claude").on_click(cx.listener(move |sidebar, _, _, cx| {
                        // Not also a click on the project
                        cx.stop_propagation();
                        sidebar.leave(cx);
                        cx.emit(SidebarEvent::RunClaude(project.clone()));
                    }))
                }))
        });
        let target = item.id().cloned();
        let general = target.is_none();
        div()
            .id(("project", index))
            .debug_selector(move || if general { "general".into() } else { format!("project-{index}") })
            .group("project")
            .relative()
            .flex_none()
            .h(px(28.))
            .px(px(8.))
            .gap(px(7.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .border_1()
            .border_color(if selected { rgb(theme.accent).into() } else { transparent_black() })
            .when(active, |s| s.bg(rgb(theme.bar_active)).text_color(rgb(theme.bar_strong)))
            .when(!usable, |s| s.opacity(0.5))
            .when(usable, |s| {
                s.when(!active, |s| s.hover(|s| s.bg(rgb(theme.bar_hover)))).on_click(cx.listener(move |sidebar, _, _, cx| {
                    sidebar.leave(cx);
                    cx.emit(SidebarEvent::Open(target.clone()));
                }))
            })
            .child(match color {
                Some(color) => div().flex_none().size(px(8.)).rounded_full().bg(rgb(color)),
                None => div().flex_none().size(px(8.)).rounded_full().border_1().border_color(rgb(theme.bar_text)),
            })
            .child(div().flex_1().min_w(px(0.)).truncate().child(name))
            .when(!note.is_empty(), |s| s.child(div().flex_none().text_size(px(10.)).child(note)))
            // Has terminals; brighter and larger if a program there rang the bell
            .when_some(space, |s, space| {
                let dot = div().flex_none().rounded_full();
                s.child(if space.bell {
                    dot.debug_selector(move || format!("bell-{index}")).size(px(7.)).bg(rgb(theme.accent))
                } else {
                    dot.size(px(4.)).bg(rgb(theme.bar_text))
                })
            })
            .children(buttons)
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = palette::theme();
        let typing = self.field.focus_handle(cx).is_focused(window);
        let empty = self.field.read(cx).text().is_empty();
        let shown = self.shown(cx);
        let count = shown.iter().filter(|i| matches!(i, Item::Project(_))).count();
        let (mut general, mut rows) = (None, Vec::new());
        for (position, item) in shown.iter().enumerate() {
            let row = self.row(rows.len(), item, typing && position == self.selected, cx);
            match item {
                Item::General => general = Some(row),
                _ => rows.push(row),
            }
        }
        let nothing = general.is_none() && rows.is_empty();
        let message = match &self.problem {
            Some(problem) => Some(problem.clone()),
            None if self.projects.is_empty() => Some("No projects yet. Add some with +, or drop a folder here.".into()),
            None if nothing => Some("Nothing found".into()),
            None => None,
        };
        div()
            .debug_selector(|| "sidebar".into())
            .on_drop(cx.listener(|_, paths: &ExternalPaths, _, cx| cx.emit(SidebarEvent::Dropped(paths.paths().to_vec()))))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(rgb(palette::theme().bar_hover)))
            .flex_none()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.bar))
            .border_r_1()
            .border_color(rgb(theme.line))
            .text_size(px(13.))
            .text_color(rgb(theme.bar_text))
            .cursor(CursorStyle::Arrow)
            .child(self.header(cx))
            .child(
                div()
                    .debug_selector(|| "project-search".into())
                    .flex_none()
                    .m(px(8.))
                    .h(px(26.))
                    .px(px(8.))
                    .relative()
                    .rounded(px(5.))
                    .bg(rgb(theme.background))
                    .text_color(rgb(theme.foreground))
                    .border_1()
                    .border_color(rgb(if typing { theme.accent } else { theme.line }))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(|sidebar, _, window, cx| {
                        sidebar.field.focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))
                    .when(empty, |s| s.child(div().absolute().left(px(12.)).h_full().flex().items_center().opacity(0.5).child("Search projects")))
                    .child(self.field.clone()),
            )
            .children(general.map(|row| div().flex_none().px(px(6.)).pb(px(8.)).child(row)))
            .child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .pb(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .child("PROJECTS")
                    .child(div().flex_1().opacity(0.7).child(count.to_string()))
                    .child(
                        div()
                            .id("new-project")
                            .debug_selector(|| "new-project".into())
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .text_size(px(16.))
                            .hover(|s| s.bg(rgb(theme.bar_hover)))
                            .tooltip(|_, cx| cx.new(|_| Tooltip("New Project (⌘N)")).into())
                            .child("+")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewProject))),
                    ),
            )
            .child(
                div()
                    .id("projects")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(px(6.))
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .children(rows)
                    .when_some(message, |s, text| s.child(div().p(px(8.)).opacity(0.7).child(text))),
            )
    }
}

//! The list of projects, by which the window goes from one to another.

use crate::field::{Field, FieldEvent};
use crate::file_tree::{FileTree, TreeEvent};
use crate::files::Root;
use crate::{hangul, mac, palette};
use crate::projects::{Place, Project};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Terminals that belong to no project
pub const GENERAL: &str = "General";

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
    /// All ids, in their new order
    Arranged(Vec<String>),
    /// The keyboard is wanted here
    Typing,
    /// Type this path into the terminal
    Insert(String),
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

const LOGO: &[u8] = include_bytes!("../assets/icon.svg");
/// The icons are those of the Electron app
const PANES: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3"><rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M6 2.5v11"/></svg>"##;
const PIN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 2h5M6.25 2v4.5L4 9.5h8L9.75 6.5V2"/><path d="M8 9.5V14"/></svg>"##;
const PINNED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path fill="#000" d="M5.5 2h5M6.25 2v4.5L4 9.5h8L9.75 6.5V2"/><path d="M8 9.5V14"/></svg>"##;

pub(crate) struct Tooltip(pub SharedString);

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
            .child(self.0.clone())
    }
}

/// A project on its way to another place in the list.
struct DraggedProject {
    id: String,
    /// Among all projects
    from: usize,
    label: SharedString,
}

/// Follows the mouse
pub(crate) struct Ghost(pub SharedString);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = palette::theme();
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .opacity(0.9)
            .bg(rgb(theme.bar_active))
            .border_1()
            .border_color(rgb(theme.accent))
            .text_size(px(13.))
            .text_color(rgb(theme.bar_strong))
            .child(self.0.clone())
    }
}

/// A project (or "General") that has terminals.
pub struct OpenSpace {
    pub project: Option<String>,
    /// Of the terminal in front there
    pub label: SharedString,
    /// Something there wants attention
    pub bell: bool,
    pub notice: Option<Bubble>,
}

/// Claude has said something there.
#[derive(Clone, Copy)]
pub struct Bubble {
    /// And waits for an answer
    pub asks: bool,
    /// Off now and then, to blink
    pub lit: bool,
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

/// Where the files of a project are.
fn root(project: &Project) -> Option<Root> {
    match &project.place {
        Place::Folder(path) => Some(Root::Here(path.components().collect())),
        Place::Ssh(remote) => Some(Root::There(remote.clone())),
        Place::Missing(_) => None,
    }
}

pub struct Sidebar {
    projects: Vec<Project>,
    /// Why some may be missing
    problem: Option<SharedString>,
    /// The files of projects, by id
    trees: HashMap<String, (Entity<FileTree>, [Subscription; 2])>,
    scroll: ScrollHandle,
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
        Self { projects: Vec::new(), problem: None, trees: HashMap::new(), scroll: ScrollHandle::new(), field, selected: 0, open: Vec::new(), buttons: Buttons::default(), logo, _events: events }
    }

    pub fn set_projects(&mut self, projects: Vec<Project>, problem: Option<String>, cx: &mut Context<Self>) {
        let problem = problem.map(SharedString::from);
        if self.projects != projects || self.problem != problem {
            (self.projects, self.problem) = (projects, problem);
            // Those that are gone or now lead elsewhere
            let projects = &self.projects;
            self.trees.retain(|id, (tree, _)| projects.iter().find(|p| p.id == *id).and_then(root).as_ref() == Some(tree.read(cx).root()));
            cx.notify();
        }
    }

    /// Show or hide the files of a project. Returns None if it has none.
    pub fn toggle_files(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Entity<FileTree>> {
        if !self.trees.contains_key(id) {
            let root = root(self.project(id)?)?;
            let tree = cx.new(|cx| FileTree::new(root, cx));
            let events = cx.subscribe(&tree, |_, _, event, cx| {
                cx.emit(match event {
                    TreeEvent::Typing => SidebarEvent::Typing,
                    TreeEvent::Left => SidebarEvent::Left,
                    TreeEvent::Insert(path) => SidebarEvent::Insert(path.clone()),
                })
            });
            // It may need more or less room
            let changes = cx.observe(&tree, |_, _, cx| cx.notify());
            self.trees.insert(id.into(), (tree, [events, changes]));
        }
        let tree = self.trees[id].0.clone();
        tree.update(cx, |tree, cx| tree.show(!tree.is_shown(), cx));
        cx.notify();
        Some(tree)
    }

    fn files(&self, id: &str, cx: &App) -> Option<&Entity<FileTree>> {
        self.trees.get(id).map(|(tree, _)| tree).filter(|t| t.read(cx).is_shown())
    }

    pub fn fail(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem.into());
        cx.notify();
    }

    /// Put the project where this one is, or at the end.
    fn arrange(&mut self, id: &str, target: Option<&str>, cx: &mut Context<Self>) {
        // The list may have changed during the drag
        let position = |id: &str| self.projects.iter().position(|p| p.id == id);
        let Some(from) = position(id) else { return };
        let to = match target {
            Some(target) => position(target),
            None => Some(self.projects.len() - 1),
        };
        let Some(to) = to.filter(|to| *to != from) else { return };
        let project = self.projects.remove(from);
        self.projects.insert(to, project);
        cx.emit(SidebarEvent::Arranged(self.projects.iter().map(|p| p.id.clone()).collect()));
        cx.notify();
    }

    /// A list that is too long moves along when a project is held at its edge.
    fn scroll_along(&mut self, event: &DragMoveEvent<DraggedProject>, cx: &mut Context<Self>) {
        let (y, edge) = (event.event.position.y, px(24.));
        let step = match () {
            _ if y < event.bounds.top() + edge => px(8.),
            _ if y > event.bounds.bottom() - edge => px(-8.),
            _ => return,
        };
        let mut offset = self.scroll.offset();
        offset.y = (offset.y + step).clamp(-self.scroll.max_offset().y, px(0.));
        self.scroll.set_offset(offset);
        cx.notify();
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

    fn header(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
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
                .tooltip(move |_, cx| cx.new(|_| Tooltip(hint.into())).into())
                .child(svg().data(icon).size(px(16.)).text_color(rgb(color)))
        };
        let panes = match (collapsed, can_collapse) {
            (true, _) => "Show Terminals (⇧⌘B)",
            (_, true) => "Hide Terminals (⇧⌘B)",
            _ => "Exit full screen to hide the terminals",
        };
        let title = mac::title_area(div())
            .flex_none()
            .pl(px(12.))
            .pr(px(8.))
            .flex()
            .items_center()
            // Has room for its shadow on all sides
            .child(img(self.logo.clone()).flex_none().size(px(36.)).m(px(-4.)))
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
            );
        let buttons = div()
            .flex_none()
            .h(mac::TITLE_BAR)
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(2.))
            // Under the buttons of the window
            .child(mac::title_area(div()).flex_1().min_w(mac::buttons_width(window)).h_full())
            .child(
                button("toggle-terminals", PANES, false, panes)
                    .when(!collapsed && !can_collapse, |s| s.opacity(0.4))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ToggleTerminals))),
            )
            .child(
                button("on-top", if on_top { PINNED } else { PIN }, on_top, if on_top { "Always on Top: On" } else { "Always on Top: Off" })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ToggleOnTop))),
            );
        div().flex_none().child(buttons).child(title)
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
            .chain(self.projects.iter().filter(|p| !self.is_away(p) && hangul::contains(&p.name, &query)).map(Item::Project))
            .chain(gone.filter(|s| hangul::contains(&s.label, &query)).map(Item::Gone))
            .collect()
    }

    /// Its folder is gone, maybe with a disk that is not connected.
    fn is_away(&self, project: &Project) -> bool {
        !project.can_open() && self.space(Some(&project.id)).is_none()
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
        let notice = space.and_then(|s| s.notice);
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
        let place = match item {
            Item::Project(project) => self.projects.iter().position(|p| p.id == project.id),
            _ => None,
        };
        let drag = place.map(|from| {
            let id = item.id().cloned().unwrap_or_default();
            (id.clone(), DraggedProject { id, from, label: name.clone().into() })
        });
        let files = match item {
            Item::Project(project) if project.can_open() => Some((project.id.clone(), self.files(&project.id, cx).is_some())),
            _ => None,
        };
        let menu = files.clone();
        let target = item.id().cloned();
        let general = target.is_none();
        div()
            .id(("project", index))
            .debug_selector(move || if general { "general".into() } else { format!("project-{index}") })
            .group("project")
            .relative()
            .flex_none()
            .h(px(29.))
            .pl(px(3.))
            .pr(px(8.))
            .gap(px(5.))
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
            .when_some(drag, |s, (id, drag)| {
                let here = drag.from;
                s.on_drag(drag, |drag, _, _, cx| cx.new(|_| Ghost(drag.label.clone())))
                    // A line where it would go
                    .drag_over::<DraggedProject>(move |s, drag, _, _| {
                        let s = s.border_0().rounded(px(0.)).border_color(rgb(palette::theme().accent));
                        match drag.from.cmp(&here) {
                            std::cmp::Ordering::Less => s.border_b_2(),
                            std::cmp::Ordering::Equal => s,
                            std::cmp::Ordering::Greater => s.border_t_2(),
                        }
                    })
                    .on_drop(cx.listener(move |sidebar, drag: &DraggedProject, _, cx| sidebar.arrange(&drag.id, Some(&id), cx)))
            })
            .when_some(menu, |s, (id, shown)| {
                // Of the folder of the project; it belongs to the files
                s.on_mouse_down(MouseButton::Right, cx.listener(move |sidebar, event: &MouseDownEvent, _, cx| {
                    let tree = if shown { sidebar.files(&id, cx).cloned() } else { sidebar.toggle_files(&id, cx) };
                    if let Some(tree) = tree {
                        tree.update(cx, |tree, cx| tree.open_menu(None, event.position, cx));
                    }
                }))
            })
            .child({
                let arrow = div().id(("files", index)).flex_none().w(px(13.)).h_full().flex().items_center().justify_center().text_size(px(9.));
                match files {
                    Some((id, shown)) => arrow
                        .debug_selector(move || format!("files-{index}"))
                        .opacity(0.7)
                        .hover(|s| s.opacity(1.).text_color(rgb(theme.bar_strong)))
                        .child(if shown { "▼" } else { "▶" })
                        .on_click(cx.listener(move |sidebar, _, _, cx| {
                            cx.stop_propagation();
                            sidebar.toggle_files(&id, cx);
                        })),
                    None => arrow,
                }
            })
            .child(match color {
                Some(color) => div().flex_none().size(px(8.)).rounded_full().bg(rgb(color)),
                None => div().flex_none().size(px(8.)).rounded_full().border_1().border_color(rgb(theme.bar_text)),
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .when_some(notice, |s, notice| s.text_color(rgb(theme.accent)).font_weight(FontWeight::SEMIBOLD).when(!notice.lit, |s| s.opacity(0.4)))
                    .child(name),
            )
            .when_some(notice, |s, notice| {
                let (selector, bubble) = if notice.asks { ("asks", "❓") } else { ("finished", "💬") };
                s.child(div().debug_selector(move || format!("{selector}-{index}")).flex_none().text_size(px(11.)).child(bubble))
            })
            .when(!note.is_empty(), |s| s.child(div().flex_none().text_size(px(10.)).child(note)))
            // Has terminals; brighter and larger if a program there rang the bell
            .when_some(space.filter(|_| notice.is_none()), |s, space| {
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
        let projects = shown.iter().filter(|i| matches!(i, Item::Project(_))).count();
        let (mut general, mut rows, mut count) = (None, Vec::new(), 0);
        for (position, item) in shown.iter().enumerate() {
            let row = self.row(count, item, typing && position == self.selected, cx);
            match item {
                Item::General => general = Some(row),
                _ => {
                    count += 1;
                    // A search is for projects
                    let files = item.id().filter(|_| empty).and_then(|id| self.files(id, cx));
                    rows.push(row);
                    rows.extend(files.map(|tree| FileTree::view(tree, cx)));
                }
            }
        }
        let nothing = general.is_none() && rows.is_empty();
        let message = match &self.problem {
            Some(problem) => Some(problem.clone()),
            None if self.projects.iter().all(|p| self.is_away(p)) => Some("No projects yet. Add some with +, or drop a folder here.".into()),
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
            .child(self.header(window, cx))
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
                    .child(div().flex_1().opacity(0.7).child(projects.to_string()))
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
                            .tooltip(|_, cx| cx.new(|_| Tooltip("New Project (⌘N)".into())).into())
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
                    .track_scroll(&self.scroll)
                    .on_drag_move(cx.listener(|sidebar, event, _, cx| sidebar.scroll_along(event, cx)))
                    .px(px(6.))
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when_some(message, |s, text| s.child(div().p(px(8.)).opacity(0.7).child(text)))
                    // Below the last one: to the end
                    .child(
                        div()
                            .debug_selector(|| "list-end".into())
                            .flex_1()
                            .min_h(px(12.))
                            .drag_over::<DraggedProject>(|s, _, _, _| s.border_t_2().border_color(rgb(palette::theme().accent)))
                            .on_drop(cx.listener(|sidebar, drag: &DraggedProject, _, cx| sidebar.arrange(&drag.id, None, cx))),
                    ),
            )
    }
}

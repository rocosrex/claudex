//! The window. It goes from project to project, each a space of its own with
//! its terminals; "General" is for everything else.

use crate::{hangul, mac, palette};
use crate::notices::{Event, Message, Notice, Notices, TICK as BLINK};
use crate::project_panel::{PanelEvent, ProjectPanel};
use crate::projects::{Project, Projects};
use crate::settings_panel::{Closed, SettingsPanel};
use crate::sidebar::{Bubble, GENERAL, Buttons, OpenSpace, Sidebar, SidebarEvent};
use crate::state::{SavedTab, SavedWindow, State, sidebar_width};
use crate::terminal::process::{self, Process};
use crate::terminal::session::GridSize;
use crate::terminal::tabs::{Opened, Shared, Tabs, TabsEvent, on_actions};
use crate::terminal::view::Quit;
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The buttons of the window and ours fit beside each other
const MIN_SIDEBAR: Pixels = px(150.);
/// Left for the terminals, however wide the sidebar is
const MIN_TERMINALS: Pixels = px(300.);
/// Easier to grab than the line that is drawn
const HANDLE: Pixels = px(8.);
/// More are only counted
const CARDS: usize = 4;

actions!(workspace, [OpenSettings, ToggleSidebar, FindProject, ToggleTerminals, ToggleOnTop, NewProject, ToggleFiles]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-b", ToggleTerminals, None),
        KeyBinding::new("cmd-p", FindProject, None),
        KeyBinding::new("cmd-n", NewProject, None),
        KeyBinding::new("cmd-shift-e", ToggleFiles, None),
        KeyBinding::new("cmd-shift-w", Quit, None),
    ]);
}

struct Space {
    /// Id of the project; None for "General"
    project: Option<String>,
    tabs: Entity<Tabs>,
    _events: [Subscription; 2],
}

struct ProjectList {
    source: Projects,
    sidebar: Entity<Sidebar>,
    _events: [Subscription; 2],
}

/// The part of the window beside the sidebar. While it is hidden the window is
/// only as wide as the sidebar. The terminals are not drawn then, nor while the
/// window changes: their size would follow, and programs would redraw for it.
#[derive(Clone, Copy, PartialEq)]
enum Terminals {
    Shown,
    /// With the width of the whole window
    Hiding(Pixels),
    Hidden(Pixels),
    Showing(Pixels),
}

/// Shown over everything else, and has the keyboard.
enum Panel {
    Settings(Entity<SettingsPanel>, #[allow(dead_code)] Subscription),
    Project(Entity<ProjectPanel>, #[allow(dead_code)] Subscription),
}

impl Panel {
    fn view(&self) -> AnyView {
        match self {
            Self::Settings(panel, _) => panel.clone().into(),
            Self::Project(panel, _) => panel.clone().into(),
        }
    }
}

pub struct Workspace {
    /// Never empty. The last one is on the screen, before it the one that was
    /// there previously, and so on
    spaces: Vec<Space>,
    shared: Shared,
    projects: Option<ProjectList>,
    sidebar_shown: bool,
    /// As chosen; a small window may show it narrower
    sidebar_width: Pixels,
    /// Its edge is being dragged
    resizing: bool,
    terminals: Terminals,
    on_top: bool,
    /// Has the keyboard when no terminal can
    focus: FocusHandle,
    _window: [Subscription; 2],
    panel: Option<Panel>,
    window_title: SharedString,
    notices: Notices,
    /// They are being animated
    ticking: bool,
    /// When the last terminal ended and was replaced
    replaced: Option<Instant>,
    /// The user has agreed to quit
    closing: bool,
    /// Where to keep the state, and what is there already
    store: Option<PathBuf>,
    stored: Option<State>,
}

impl Workspace {
    /// `open` starts the shell for each further terminal.
    pub fn new(
        first: Opened,
        open: impl Fn(Option<String>, Option<PathBuf>, GridSize) -> anyhow::Result<Opened> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            spaces: Vec::new(),
            shared: Shared::new(open),
            projects: None,
            sidebar_shown: true,
            sidebar_width: px(sidebar_width()),
            resizing: false,
            terminals: Terminals::Shown,
            on_top: false,
            focus: cx.focus_handle(),
            _window: [
                cx.observe_window_bounds(window, |this, window, cx| this.settle(window, cx)),
                cx.observe_window_activation(window, |this, window, cx| this.see(window, cx)),
            ],
            panel: None,
            window_title: SharedString::default(),
            notices: Notices::default(),
            ticking: false,
            replaced: None,
            closing: false,
            store: None,
            stored: None,
        };
        this.add(None, None, first, window, cx);
        this.go(0, window, cx);

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            // `close` has things to do first
            weak.update(cx, |this, cx| this.ask_to_quit(window, cx)).is_err()
        });
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let updated = this.update_in(cx, |this, window, cx| {
                    for space in &this.spaces {
                        space.tabs.update(cx, |tabs, cx| tabs.refresh_labels(cx));
                    }
                    this.save(window, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    /// The terminals on the screen.
    pub fn tabs(&self) -> &Entity<Tabs> {
        &self.spaces[self.spaces.len() - 1].tabs
    }

    fn position(&self, project: Option<&str>) -> Option<usize> {
        self.spaces.iter().position(|s| s.project.as_deref() == project)
    }

    /// Behind the others.
    fn add(&mut self, project: Option<String>, command: Option<String>, first: Opened, window: &mut Window, cx: &mut Context<Self>) {
        let shared = self.shared.with_command(command);
        let tabs = cx.new(|cx| Tabs::new(first, shared, window, cx));
        let events = cx.subscribe_in(&tabs, window, |this, tabs, event, window, cx| match event {
            TabsEvent::Focused => match &this.panel {
                Some(Panel::Settings(..)) => {
                    this.panel = None;
                    cx.notify();
                }
                // Something ended by itself: do not lose what was typed
                Some(Panel::Project(panel, _)) => panel.focus_handle(cx).focus(window, cx),
                None => {}
            },
            TabsEvent::Empty => this.remove(tabs.entity_id(), window, cx),
        });
        let changes = cx.observe_in(&tabs, window, |this, _, window, cx| {
            this.refresh_title(window, cx);
            this.see(window, cx);
            cx.notify();
        });
        self.spaces.insert(0, Space { project, tabs, _events: [events, changes] });
    }

    /// Put a space on the screen.
    fn go(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let space = self.spaces.remove(index);
        if let Some(previous) = self.spaces.last() {
            previous.tabs.update(cx, |tabs, cx| tabs.hide(cx));
        }
        if self.terminals == Terminals::Shown {
            space.tabs.update(cx, |tabs, cx| tabs.show(true, window, cx));
        }
        self.spaces.push(space);
        self.panel = None;
        self.refresh_title(window, cx);
        self.see(window, cx);
        cx.notify();
    }

    /// Show what Claude Code tells about itself.
    pub fn listen(&mut self, mut messages: UnboundedReceiver<Message>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(message) = messages.next().await {
                let result = this.update_in(cx, |this, window, cx| {
                    let from = this.spaces.iter().flat_map(|s| s.tabs.read(cx).views()).find(|v| v.read(cx).session().device() == Some(message.device)).map(|v| v.entity_id());
                    // None for terminals in other apps that were started here
                    if let Some(terminal) = from {
                        this.tell(terminal, message.event, window, cx);
                    }
                });
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn tell(&mut self, terminal: EntityId, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let (asks, text) = match event {
            Event::Asks(text) => (true, text),
            Event::Finished(text) => (false, text),
            Event::Works => {
                self.mark(terminal, false, cx);
                self.notices.remove(terminal);
                return self.notices_changed(cx);
            }
        };
        self.mark(terminal, true, cx);
        self.notices.add(terminal, asks, text);
        self.notices_changed(cx);
        self.see(window, cx);
        self.tick(window, cx);
    }

    fn mark(&self, terminal: EntityId, on: bool, cx: &mut Context<Self>) {
        if let Some(space) = self.space_of(terminal, cx) {
            self.spaces[space].tabs.update(cx, |tabs, cx| tabs.mark(terminal, on, cx));
        }
    }

    fn space_of(&self, terminal: EntityId, cx: &App) -> Option<usize> {
        self.spaces.iter().position(|s| s.tabs.read(cx).has(terminal))
    }

    /// Drop the notices about what is on the screen, or closed.
    fn see(&mut self, window: &Window, cx: &mut Context<Self>) {
        let before = self.notices.len();
        let (spaces, watched) = (&self.spaces, window.is_window_active());
        self.notices.retain(|terminal| spaces.iter().map(|s| s.tabs.read(cx)).any(|t| t.has(terminal) && !(watched && t.shows(terminal))));
        if self.notices.len() != before {
            self.notices_changed(cx);
        }
    }

    fn notices_changed(&self, cx: &mut Context<Self>) {
        mac::set_badge(self.notices.len());
        cx.notify();
    }

    /// Let them blink and go, as long as there are any.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notices.is_empty() || std::mem::replace(&mut self.ticking, true) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let go_on = this.update_in(cx, |this, window, cx| {
                    if this.notices.tick(window.is_window_active()) {
                        cx.notify();
                    }
                    this.ticking = !this.notices.is_empty();
                    this.ticking
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn go_to(&mut self, terminal: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space_of(terminal, cx) else { return };
        self.go(space, window, cx);
        self.show_terminals(window, cx);
        self.tabs().clone().update(cx, |tabs, cx| tabs.reveal(terminal, window, cx));
    }

    fn card(&self, index: usize, notice: &Notice, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = palette::theme();
        let terminal = notice.terminal;
        let project = self.space_of(terminal, cx).and_then(|s| self.spaces[s].project.as_deref());
        let name = match project {
            Some(id) => self.project(id, cx).map_or("Project".into(), |p| format!("{} {}", p.icon, p.name).trim().to_string()),
            None => GENERAL.into(),
        };
        let (bubble, what) = if notice.asks { ("❓", "Claude is waiting for you") } else { ("💬", "Claude is done") };
        div()
            .id(("notice", terminal))
            .debug_selector(move || format!("notice-{index}"))
            .flex()
            .flex_col()
            .gap(px(3.))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(9.))
            .bg(rgb(theme.bar))
            .border_1()
            .border_color(rgb(if notice.asks { theme.accent } else { theme.line }))
            .shadow_lg()
            .occlude()
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(rgb(theme.bar_hover)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_none().child(bubble))
                    .child(div().flex_1().min_w(px(0.)).truncate().font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.bar_strong)).child(name))
                    .child(
                        div()
                            .id(("close-notice", terminal))
                            .debug_selector(move || format!("close-notice-{index}"))
                            .flex_none()
                            .px(px(5.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(rgb(theme.line)))
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation(); // not also a click on the card
                                this.notices.close_card(terminal);
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_size(px(11.)).child(what))
            .when(!notice.text.is_empty(), |s| s.child(div().line_clamp(2).text_ellipsis().text_color(rgb(theme.bar_strong)).child(notice.text.clone())))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to(terminal, window, cx)))
    }

    /// At the top right, the newest first.
    fn cards(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let shown: Vec<_> = self.notices.iter().rev().filter(|n| n.has_card()).collect();
        let more = shown.len().saturating_sub(CARDS);
        let theme = palette::theme();
        (!shown.is_empty()).then(|| {
            div()
                .absolute()
                .top(mac::TITLE_BAR + px(8.))
                .right(px(10.))
                .w(px(290.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(rgb(theme.bar_text))
                .children(shown.iter().take(CARDS).enumerate().map(|(index, notice)| self.card(index, notice, cx)))
                .when(more > 0, |s| {
                    let pill = div().debug_selector(|| "more-notices".into()).px(px(10.)).py(px(2.)).rounded_full().bg(rgb(theme.bar)).border_1().border_color(rgb(theme.line));
                    s.child(div().flex().justify_end().child(pill.child(format!("+{more} more"))))
                })
        })
    }

    /// Its last terminal was closed.
    fn remove(&mut self, tabs: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.spaces.iter().position(|s| s.tabs.entity_id() == tabs) else { return };
        if self.spaces.len() == 1 {
            return self.replace(window, cx);
        }
        self.spaces.remove(index);
        self.see(window, cx);
        let last = self.spaces.len() - 1;
        if index > last {
            self.go_on(last, window, cx);
        }
        cx.notify();
    }

    /// `go` when a terminal ended, maybe by itself: a project that is being
    /// entered stays.
    fn go_on(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.panel.take();
        self.go(index, window, cx);
        if let Some(Panel::Project(view, _)) = &panel {
            view.focus_handle(cx).focus(window, cx);
            self.panel = panel;
        }
    }

    /// The very last terminal ended. There are still the projects, so go on
    /// with a new one in "General".
    fn replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.is_none() {
            return self.close(window, cx); // main() quits with the last window
        }
        let grid = self.tabs().read(cx).active().read(cx).grid();
        // A shell that cannot start would be opened again and again
        let at_once = self.replaced.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        let opened = if at_once { None } else { self.shared.open(std::env::home_dir(), grid, window, cx) };
        let Some(opened) = opened else { return self.ask_to_retry(window, cx) };
        self.replaced = Some(Instant::now());
        self.add(None, None, opened, window, cx);
        self.go_on(0, window, cx);
        self.spaces.remove(0); // the one that ended
    }

    fn ask_to_retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(PromptLevel::Warning, "The terminal ended right away", Some("Open another one?"), &["Try Again", "Quit"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let quit = answer.await == Ok(1);
            this.update_in(cx, |this, window, cx| {
                if quit {
                    return this.close(window, cx);
                }
                this.replaced = None;
                // Unless a project was opened meanwhile
                if this.spaces.len() == 1 {
                    this.replace(window, cx);
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn project(&self, id: &str, cx: &App) -> Option<Project> {
        self.projects.as_ref()?.sidebar.read(cx).project(id).cloned()
    }

    /// Go to the terminals of a project, or open one in its folder. Returns
    /// whether it is new, or None if there is no way to open it.
    fn open(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Option<bool> {
        self.open_with(id, None, window, cx)
    }

    /// `first` is run in the first terminal on another computer.
    fn open_with(&mut self, id: Option<String>, first: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Option<bool> {
        if let Some(index) = self.position(id.as_deref()) {
            self.go(index, window, cx);
            self.show_terminals(window, cx);
            return Some(false);
        }
        let project = match &id {
            Some(id) => Some(self.project(id, cx)?),
            None => None,
        };
        let folder = match &project {
            Some(project) if project.remote().is_some() => None,
            Some(project) => Some(project.folder()?.to_path_buf()),
            None => Some(std::env::home_dir()?),
        };
        let remote = project.as_ref().and_then(Project::remote);
        let grid = self.tabs().read(cx).active().read(cx).grid();
        self.tabs().clone().update(cx, |tabs, cx| tabs.leave(cx));
        let opened = self.shared.with_command(remote.map(|r| r.command(first))).open(folder, grid, window, cx)?;
        self.add(id, remote.map(|r| r.command(None)), opened, window, cx);
        self.go(0, window, cx);
        self.show_terminals(window, cx);
        Some(true)
    }

    fn run_claude(&mut self, project: &Project, window: &mut Window, cx: &mut Context<Self>) {
        const CLAUDE: &str = "claude";
        let Some(fresh) = self.open_with(Some(project.id.clone()), Some(CLAUDE), window, cx) else { return };
        let tabs = self.tabs().clone();
        if let Some(remote) = project.remote() {
            // Not typed: that could end up in a question for the password
            if !fresh {
                tabs.update(cx, |tabs, cx| tabs.run_apart(remote.command(Some(CLAUDE)), window, cx));
            }
        } else if let Some(folder) = project.folder() {
            tabs.update(cx, |tabs, cx| tabs.run(CLAUDE, folder, fresh, window, cx));
        }
    }

    fn show_panel(&mut self, project: Option<Project>, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<ProjectPanel>> {
        let known = self.projects.as_ref()?.sidebar.read(cx).projects().to_vec();
        self.tabs().clone().update(cx, |tabs, cx| tabs.leave(cx));
        let panel = cx.new(|cx| ProjectPanel::new(project, known, cx));
        panel.focus_handle(cx).focus(window, cx);
        let events = cx.subscribe_in(&panel, window, |this, panel, event, window, cx| {
            let result = match event {
                PanelEvent::Closed => return this.focus_terminal(window, cx),
                PanelEvent::Remove(project) => return this.ask_to_remove(project.clone(), window, cx),
                PanelEvent::Add(projects) => this.add_projects(projects.clone(), window, cx),
                PanelEvent::Update(project) => this.update_project(project, window, cx),
            };
            if let Err(error) = result {
                panel.update(cx, |panel, cx| panel.fail(format!("{error:#}"), cx));
            }
        });
        self.panel = Some(Panel::Project(panel.clone(), events));
        self.show_terminals(window, cx); // else there is no room
        cx.notify();
        Some(panel)
    }

    fn new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.panel, Some(Panel::Project(..))) {
            self.show_panel(None, window, cx);
        }
    }

    /// Look for projects in these folders.
    pub fn add_folders(&mut self, folders: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.show_panel(None, window, cx) {
            panel.update(cx, |panel, cx| panel.look_into(folders, cx));
        }
    }

    fn add_projects(&mut self, mut projects: Vec<Project>, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let Some(list) = &self.projects else { return Ok(()) };
        list.source.add(&mut projects)?;
        self.load_projects(window, cx);
        self.focus_terminal(window, cx);
        if let [only] = &projects[..] {
            self.open(Some(only.id.clone()), window, cx);
        }
        Ok(())
    }

    fn update_project(&mut self, project: &Project, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let Some(list) = &self.projects else { return Ok(()) };
        list.source.update(project)?;
        if let (Some(index), Some(remote)) = (self.position(Some(&project.id)), project.remote()) {
            self.spaces[index].tabs.update(cx, |tabs, _| tabs.set_command(Some(remote.command(None))));
        }
        self.load_projects(window, cx);
        self.focus_terminal(window, cx);
        Ok(())
    }

    fn ask_to_remove(&mut self, project: Project, window: &mut Window, cx: &mut Context<Self>) {
        let question = format!("Remove “{}” from the list?", project.name);
        let answer = window.prompt(PromptLevel::Warning, &question, Some("Its folder and files stay where they are."), &["Remove", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return Ok(());
            }
            this.update_in(cx, |this, window, cx| {
                let Some(list) = &this.projects else { return };
                match (list.source.remove(&project.id), &this.panel) {
                    (Err(error), Some(Panel::Project(panel, _))) => panel.clone().update(cx, |panel, cx| panel.fail(format!("{error:#}"), cx)),
                    (Err(error), _) => eprintln!("could not remove a project: {error:#}"),
                    (Ok(()), _) => {
                        this.load_projects(window, cx);
                        this.focus_terminal(window, cx);
                    }
                }
            })
        })
        .detach_and_log_err(cx);
    }

    /// Show the projects beside the terminals.
    pub fn show_projects(&mut self, source: Projects, window: &mut Window, cx: &mut Context<Self>) {
        let sidebar = cx.new(Sidebar::new);
        let events = cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
            SidebarEvent::Open(project) => _ = this.open(project.clone(), window, cx),
            SidebarEvent::RunClaude(project) => this.run_claude(project, window, cx),
            SidebarEvent::Left => this.focus_terminal(window, cx),
            SidebarEvent::ToggleTerminals => this.toggle_terminals(window, cx),
            SidebarEvent::NewProject => this.new_project(window, cx),
            SidebarEvent::Edit(project) => _ = this.show_panel(Some(project.clone()), window, cx),
            SidebarEvent::Typing => {
                this.panel = None;
                this.tabs().clone().update(cx, |tabs, cx| tabs.leave(cx));
            }
            SidebarEvent::Insert(path) => {
                this.show_terminals(window, cx);
                let terminal = this.tabs().read(cx).active().clone();
                terminal.update(cx, |terminal, cx| terminal.insert_paths(&[path], cx));
                this.focus_terminal(window, cx);
            }
            SidebarEvent::Arranged(ids) => this.arrange(ids, window, cx),
            SidebarEvent::Dropped(paths) => this.add_folders(paths.clone(), window, cx),
            SidebarEvent::ToggleOnTop => this.set_on_top(!this.on_top, window, cx),
        });
        // Changes are made in the other app, so look when coming back
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.load_projects(window, cx);
            }
        });
        self.projects = Some(ProjectList { source, sidebar, _events: [events, activation] });
        self.load_projects(window, cx);
        cx.notify();
    }

    fn load_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ProjectList { source, sidebar, .. }) = &mut self.projects {
            let (projects, problem) = source.load();
            sidebar.update(cx, |sidebar, cx| sidebar.set_projects(projects, problem, cx));
        }
        self.refresh_title(window, cx);
    }

    fn arrange(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = &self.projects else { return };
        let result = list.source.arrange(ids);
        self.load_projects(window, cx);
        if let (Err(error), Some(list)) = (result, &self.projects) {
            list.sidebar.update(cx, |sidebar, cx| sidebar.fail(format!("The order could not be saved: {error:#}"), cx));
        }
    }

    fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        if self.terminals == Terminals::Shown {
            self.tabs().clone().update(cx, |tabs, cx| tabs.focus(window, cx));
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.terminals {
            Terminals::Shown => self.hide_terminals(window, cx),
            _ => self.show_terminals(window, cx),
        }
    }

    fn hide_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A window that fills the screen cannot become narrower
        if self.terminals != Terminals::Shown || self.projects.is_none() || window.is_fullscreen() {
            return;
        }
        let size = window.viewport_size();
        self.sidebar_shown = true;
        self.resizing = false;
        self.terminals = Terminals::Hiding(size.width);
        self.tabs().clone().update(cx, |tabs, cx| tabs.hide(cx));
        self.focus_terminal(window, cx);
        self.set_width(Self::fitting(self.sidebar_width, window), window, cx);
    }

    fn show_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Terminals::Hiding(width) | Terminals::Hidden(width)) = self.terminals else { return };
        self.terminals = Terminals::Showing(width);
        if window.is_fullscreen() {
            return self.settle(window, cx);
        }
        self.set_width(width, window, cx);
    }

    fn set_width(&mut self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        window.resize(size(width, window.viewport_size().height));
        let keep_on_screen = mac::keep_on_screen(window);
        cx.spawn_in(window, async move |this, cx| {
            // Let the window change first
            cx.background_executor().timer(Duration::from_millis(1)).await;
            keep_on_screen();
            // It says when it is done, unless it had that width already
            cx.background_executor().timer(Duration::from_millis(300)).await;
            this.update_in(cx, |this, window, cx| this.settle(window, cx))
        })
        .detach_and_log_err(cx);
        cx.notify();
    }

    /// The window has its new width.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.terminals {
            Terminals::Hiding(width) => self.terminals = Terminals::Hidden(width),
            Terminals::Showing(_) => {
                self.terminals = Terminals::Shown;
                let focus = self.panel.is_none();
                self.tabs().clone().update(cx, |tabs, cx| tabs.show(focus, window, cx));
                self.see(window, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    fn set_on_top(&mut self, on_top: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.on_top = on_top;
        mac::set_on_top(window, on_top);
        cx.notify();
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminals != Terminals::Shown {
            // Nothing would be left
            return self.show_terminals(window, cx);
        }
        self.sidebar_shown = !self.sidebar_shown;
        self.focus_terminal(window, cx);
    }

    /// The files of the project on the screen.
    fn toggle_files(&mut self, _: &ToggleFiles, _: &mut Window, cx: &mut Context<Self>) {
        let project = self.spaces.last().and_then(|s| s.project.clone());
        if let (Some(id), Some(list)) = (project, &self.projects) {
            self.sidebar_shown = true;
            list.sidebar.update(cx, |sidebar, cx| sidebar.toggle_files(&id, cx));
            cx.notify();
        }
    }

    /// What fits into the window.
    fn fitting(width: Pixels, window: &Window) -> Pixels {
        width.min(window.viewport_size().width - MIN_TERMINALS).max(MIN_SIDEBAR)
    }

    fn stop_resizing(&mut self, cx: &mut Context<Self>) {
        self.resizing = false;
        cx.notify();
    }

    /// The edge of the sidebar, to be dragged. A double click brings back the
    /// usual width.
    fn handle(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .debug_selector(|| "sidebar-edge".into())
            .absolute()
            .left(width - HANDLE / 2.)
            .top_0()
            .w(HANDLE)
            .h_full()
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.resizing = event.click_count == 1;
                if !this.resizing {
                    this.sidebar_width = px(sidebar_width());
                }
                cx.notify();
            }))
    }

    /// Keeps the mouse away from everything else during the drag.
    fn drag_area(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .absolute()
            .size_full()
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return this.stop_resizing(cx);
                }
                this.sidebar_width = Self::fitting(event.position.x, window);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.stop_resizing(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.stop_resizing(cx)))
    }

    fn find_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sidebar) = self.projects.as_ref().map(|p| p.sidebar.clone()) else { return };
        self.panel = None;
        self.sidebar_shown = true;
        self.tabs().clone().update(cx, |tabs, cx| tabs.leave(cx));
        sidebar.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.panel, Some(Panel::Settings(..))) {
            return self.focus_terminal(window, cx);
        }
        self.tabs().clone().update(cx, |tabs, cx| tabs.leave(cx));
        let panel = cx.new(SettingsPanel::new);
        panel.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(&panel, window, |this, _, _: &Closed, window, cx| this.focus_terminal(window, cx));
        self.panel = Some(Panel::Settings(panel, closed));
        self.show_terminals(window, cx); // else there is no room
        cx.notify();
    }

    fn refresh_title(&mut self, window: &mut Window, cx: &App) {
        let label = self.tabs().read(cx).label();
        let project = self.spaces.last().and_then(|s| self.project(s.project.as_deref()?, cx));
        let title = match project {
            Some(project) => format!("{} — {label}", project.name).into(),
            None => label,
        };
        if self.window_title != title {
            window.set_window_title(&title);
            self.window_title = title;
        }
    }

    /// In place of a title bar, above the terminals: the project, where its
    /// terminal is and what runs there.
    fn status(&self, beside_sidebar: bool, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let theme = palette::theme();
        let terminal = self.tabs().read(cx).active().read(cx);
        let project = self.spaces.last().and_then(|s| self.project(s.project.as_deref()?, cx));
        let place = match project.as_ref().and_then(Project::remote) {
            Some(remote) => Some([remote.destination(), remote.path.clone()].join(" ").trim().to_string()),
            None => terminal.session().working_directory().map(|folder| short(&folder)),
        };
        let (name, color) = match project {
            Some(project) => (format!("{} {}", project.icon, project.name).trim().to_string(), Some(project.color)),
            None if self.projects.is_some() => (GENERAL.into(), None),
            None => ("Claudex Terminal".into(), None),
        };
        mac::title_area(div())
            .debug_selector(|| "status".into())
            .flex_none()
            .h(mac::TITLE_BAR)
            .pl(if beside_sidebar { px(12.) } else { mac::buttons_width(window) + px(12.) })
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(rgb(theme.bar))
            .text_size(px(12.))
            .text_color(rgb(theme.bar_text))
            .cursor(CursorStyle::Arrow)
            .children(color.map(|color| div().flex_none().size(px(8.)).rounded_full().bg(rgb(color))))
            .child(div().max_w(relative(0.5)).truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.foreground)).child(name))
            .child(div().flex_1().min_w(px(0.)).truncate().opacity(0.6).children(place))
            .children(terminal.program().map(|program| div().max_w(relative(0.5)).truncate().opacity(0.8).child(program)))
    }

    /// Keep the state in this file from now on.
    pub fn save_to(&mut self, path: PathBuf) {
        self.store = Some(path);
    }

    /// Open the rest of a saved state. The first pane of its first tab is
    /// expected to be open already.
    pub fn restore(&mut self, state: &State, window: &mut Window, cx: &mut Context<Self>) {
        // Tabs of a project were not always next to each other
        let mut groups: Vec<(Option<&str>, Vec<&SavedTab>)> = Vec::new();
        for tab in &state.tabs {
            let project = tab.project.as_deref();
            match groups.iter_mut().find(|(p, _)| *p == project) {
                Some((_, tabs)) => tabs.push(tab),
                None => groups.push((project, vec![tab])),
            }
        }
        let front = state.tabs.get(state.active);
        let grid = self.tabs().read(cx).active().read(cx).grid();
        for (index, (project, saved)) in groups.iter().enumerate() {
            let project = project.map(str::to_string);
            if index == 0 {
                self.spaces[0].project = project;
            } else {
                match self.shared.try_open(saved[0].panes[0].directory(), grid) {
                    Ok(opened) => self.add(project, None, opened, window, cx),
                    Err(error) => {
                        eprintln!("could not restore all terminals: {error:#}");
                        continue;
                    }
                }
            }
            let active = saved
                .iter()
                .position(|tab| front.is_some_and(|front| std::ptr::eq(*tab, front)))
                .or_else(|| saved.iter().position(|tab| tab.front))
                .unwrap_or(0);
            self.spaces[0].tabs.update(cx, |tabs, cx| tabs.restore(saved, active, window, cx));
        }
        self.sidebar_shown = state.sidebar;
        if state.sidebar_width.is_finite() {
            self.sidebar_width = px(state.sidebar_width);
        }
        // Back in the order they were saved in; whichever opened first is on
        // the screen until now
        let place = |space: &Space| groups.iter().position(|(p, _)| *p == space.project.as_deref());
        self.spaces.sort_by_key(place);
        for space in &self.spaces {
            space.tabs.update(cx, |tabs, cx| tabs.hide(cx));
        }
        let front = front.and_then(|tab| self.position(tab.project.as_deref()));
        self.go(front.unwrap_or(self.spaces.len() - 1), window, cx);
        self.set_on_top(state.on_top, window, cx);
        if state.collapsed {
            self.hide_terminals(window, cx);
        }
    }

    fn state(&self, window: &Window, cx: &App) -> State {
        let mut tabs = Vec::new();
        let mut active = 0;
        for space in &self.spaces {
            let terminals = space.tabs.read(cx);
            if terminals.is_remote() {
                continue; // this app does not connect to anything by itself
            }
            active = tabs.len() + terminals.active_index();
            tabs.extend(terminals.save(space.project.as_ref(), cx));
        }
        let mut saved = SavedWindow::new(window, cx);
        let full = match self.terminals {
            Terminals::Hiding(width) | Terminals::Hidden(width) if !window.is_fullscreen() => Some(width),
            _ => None,
        };
        if let Some(width) = full {
            saved = saved.with_width(width);
        }
        State {
            window: Some(saved),
            active,
            tabs,
            sidebar: self.sidebar_shown,
            sidebar_width: self.sidebar_width.as_f32(),
            collapsed: full.is_some(),
            on_top: self.on_top,
        }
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
    /// Closes the terminals and then the window. In between it asks about the
    /// programs that did not end with their terminal.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        self.save(window, cx);
        self.store = None;
        let views: Vec<_> = self.spaces.iter().flat_map(|s| s.tabs.read(cx).views().cloned().collect::<Vec<_>>()).collect();
        let sessions = || views.iter().map(|v| v.read(cx).session());
        let roots: Vec<_> = sessions().filter_map(|s| s.root()).collect();
        if roots.is_empty() {
            return window.remove_window();
        }
        let front: Vec<_> = sessions().filter_map(|s| s.foreground()).collect();
        let processes = process::family(&roots);
        sessions().for_each(|s| s.hang_up());
        cx.spawn_in(window, async move |this, cx| {
            let left = settle(processes, &front, cx).await;
            if !left.is_empty() {
                let one = process::describe(&left).len() == 1;
                let question = if one { "A program is still running" } else { "Some programs are still running" };
                let detail = format!("Not stopped by closing the terminals:\n\n{}", list(&left));
                let answer = cx.prompt(PromptLevel::Warning, question, Some(&detail), &["Stop and Quit", "Leave Running and Quit"]);
                if answer.await == Ok(0) {
                    let left = stop(left, cx).await;
                    if !left.is_empty() {
                        let detail = format!("They go on without the app:\n\n{}", list(&left));
                        cx.prompt(PromptLevel::Critical, "Some programs could not be stopped", Some(&detail), &["Quit"]).await.ok();
                    }
                }
            }
            this.update_in(cx, |_, window, _| window.remove_window())
        })
        .detach_and_log_err(cx);
    }

    /// Only a plain terminal with nothing running quits without a question.
    fn ask_to_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        // Also those of projects that are not on the screen
        let running: Vec<_> = self.spaces.iter().flat_map(|s| s.tabs.read(cx).running(cx)).collect();
        if running.is_empty() && self.projects.is_none() {
            return self.close(window, cx);
        }
        self.shared.ask("Quit Claudex Terminal?", "Quit", &running, window, cx, |this: &mut Self, window, cx| this.close(window, cx));
    }
}

/// As the user would write it.
fn short(folder: &Path) -> String {
    let folder = match std::env::home_dir().and_then(|home| folder.strip_prefix(home).ok().map(|rest| Path::new("~").join(rest))) {
        Some(folder) => folder.to_string_lossy().trim_end_matches('/').to_string(),
        None => folder.to_string_lossy().into_owned(),
    };
    hangul::compose(&folder).into_owned()
}

fn list(processes: &[Process]) -> String {
    const MOST: usize = 10;
    let mut lines = process::describe(processes);
    if lines.len() > MOST {
        let more = lines.len() - MOST;
        lines.truncate(MOST);
        lines.push(format!("and {more} more"));
    }
    lines.join("\n")
}

const TICK: Duration = Duration::from_millis(50);

/// What is left once the terminals are closed. The programs that were in front
/// get some time to clean up; the others would have ended at once.
async fn settle(mut processes: Vec<Process>, front: &[i32], cx: &AsyncWindowContext) -> Vec<Process> {
    let mut quiet = 0;
    for _ in 0..60 {
        cx.background_executor().timer(TICK).await;
        processes = process::remaining(&processes);
        quiet = if processes.iter().any(|p| front.contains(&p.pid)) { 0 } else { quiet + 1 };
        if processes.is_empty() || quiet > 10 {
            break;
        }
    }
    processes
}

/// Asks them to end, and after a while makes them. Returns those that did not.
async fn stop(mut processes: Vec<Process>, cx: &AsyncWindowContext) -> Vec<Process> {
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        processes = process::remaining(&processes);
        for process in &processes {
            process.signal(signal);
            process.signal(libc::SIGCONT); // a suspended one would not notice
        }
        for _ in 0..60 {
            if processes.is_empty() {
                return processes;
            }
            cx.background_executor().timer(TICK).await;
            processes = process::remaining(&processes);
        }
    }
    processes
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.projects.as_ref().filter(|_| self.sidebar_shown).map(|p| p.sidebar.clone());
        if let Some(sidebar) = &sidebar {
            // A question is more important than what is newer
            let bubble = |tabs: &Tabs| {
                let notices = self.notices.iter().filter(|n| tabs.has(n.terminal));
                notices.max_by_key(|n| n.asks).map(|n| Bubble { asks: n.asks, lit: n.is_lit() })
            };
            let open = self.spaces.iter().map(|space| {
                let tabs = space.tabs.read(cx);
                OpenSpace { project: space.project.clone(), label: tabs.label(), bell: tabs.has_bell(), notice: bubble(tabs) }
            });
            let open = open.collect();
            let buttons = Buttons {
                collapsed: !matches!(self.terminals, Terminals::Shown | Terminals::Showing(_)),
                can_collapse: !window.is_fullscreen(),
                on_top: self.on_top,
            };
            sidebar.update(cx, |sidebar, _| sidebar.set_open(open, buttons));
        }
        let shown = self.terminals == Terminals::Shown;
        let beside_sidebar = sidebar.is_some();
        let width = match self.terminals {
            Terminals::Hidden(_) => window.viewport_size().width,
            Terminals::Shown => Self::fitting(self.sidebar_width, window),
            // Stays as it is while the window changes
            _ => self.sidebar_width.max(MIN_SIDEBAR),
        };
        let handle = (shown && sidebar.is_some()).then(|| self.handle(width, cx));
        let drag_area = self.resizing.then(|| self.drag_area(cx));
        // Without terminals the keyboard stays here, and no key acts on them.
        // With them this must not be focused, or each click would do it
        let window_area = if shown { on_actions(div(), self.tabs(), window) } else { div().track_focus(&self.focus) };
        window_area
            .size_full()
            .flex()
            .relative()
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)))
            .on_action(cx.listener(|this, _: &FindProject, window, cx| this.find_project(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleTerminals, window, cx| this.toggle_terminals(window, cx)))
            .on_action(cx.listener(Self::toggle_files))
            .on_action(cx.listener(|this, _: &NewProject, window, cx| this.new_project(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleOnTop, window, cx| this.set_on_top(!this.on_top, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                this.ask_to_quit(window, cx);
            }))
            .children(sidebar.map(|sidebar| div().flex_none().w(width).h_full().child(sidebar)))
            // An entity is laid out by its own style, so give it its place here
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(rgb(palette::theme().background))
                    .when(shown, |s| {
                        s.child(self.status(beside_sidebar, window, cx)).child(div().flex_1().min_h(px(0.)).flex().child(self.tabs().clone()))
                    }),
            )
            .children(handle)
            .children(drag_area)
            // The window can still be moved
            .children(self.panel.as_ref().map(|panel| div().absolute().top(mac::TITLE_BAR).bottom_0().left_0().right_0().child(panel.view())))
            // Without the terminals there is no room; the sidebar has the bubbles
            .children(if shown { self.cards(cx) } else { None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::Place;
    use crate::ssh::Listing;
    use crate::terminal::session::Session;
    use crate::terminal::tabs::tests::{Written, feed, open_window, state as tab_state, typed};
    use crate::terminal::view::TerminalEvent;
    use core::prelude::v1::test; // gpui::* also exports a `test`

    /// Projects "한글 앱" and "Other" in real folders, one on a server.
    fn with_projects(workspace: &Entity<Workspace>, name: &str, cx: &mut VisualTestContext) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("claudex-sidebar-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("other")).unwrap();
        let folder = |name: &str| directory.join(name).to_str().unwrap().to_string();
        let db = rusqlite::Connection::open(directory.join("source.db")).unwrap();
        db.execute_batch("CREATE TABLE projects (id, name, path, color, icon, status, created_at, sort_order, ssh_host, ssh_port, ssh_username, ssh_key_path, ssh_startup_command, ssh_remote_path)").unwrap();
        for (order, (name, path, host)) in [("한글 앱", folder(""), ""), ("Server", String::new(), "a.com"), ("Other", folder("other"), "")].iter().enumerate() {
            db.execute("INSERT INTO projects (id, name, path, status, sort_order, ssh_host) VALUES (?1, ?1, ?2, 'active', ?3, ?4)", rusqlite::params![name, path, order as i64, host]).unwrap();
        }
        let source = Projects::new(directory.join("source.db"), directory.join("copy.db"));
        workspace.update_in(cx, |w, window, cx| w.show_projects(source, window, cx));
        cx.run_until_parked();
        directory
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    fn id(name: &str) -> Option<String> {
        Some(name.into())
    }

    /// Those with terminals, the one on the screen last.
    fn spaces(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<Option<String>> {
        workspace.read_with(cx, |w, _| w.spaces.iter().map(|s| s.project.clone()).collect())
    }

    fn tabs(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<Tabs> {
        workspace.read_with(cx, |w, _| w.tabs().clone())
    }

    fn count(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
        let tabs = tabs(workspace, cx);
        tab_state(&tabs, cx).1
    }

    fn nothing_typed(written: &Written) -> bool {
        written.borrow().iter().all(|w| w.lock().unwrap().is_empty())
    }

    #[gpui::test]
    fn each_project_has_its_own_tabs(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let columns = |cx: &mut VisualTestContext| workspace.read_with(cx, |w, cx| w.tabs().read(cx).active().read(cx).grid().cols);
        let before = columns(cx);
        let directory = with_projects(&workspace, "own", cx);
        assert!(columns(cx) < before, "the sidebar takes its place from the terminal");
        let (korean, other) = (id("한글 앱"), id("Other"));

        cx.simulate_keystrokes("cmd-t cmd-t"); // terminals 0 to 2 are general
        click("project-0", cx);
        assert_eq!((spaces(&workspace, cx), count(&workspace, cx)), (vec![None, korean.clone()], 1));
        assert!(cx.debug_bounds("tab-0").is_none(), "tabs of others are not shown");
        cx.simulate_keystrokes("enter cmd-t cmd-1"); // 3 and 4
        assert_eq!((typed(&written, 3), count(&workspace, cx)), ("\r".into(), 2));
        click("project-2", cx); // 5
        assert_eq!((spaces(&workspace, cx), count(&workspace, cx)), (vec![None, korean.clone(), other.clone()], 1));

        // Each comes back with the tab that was in front there
        click("project-0", cx);
        assert_eq!(spaces(&workspace, cx), [None, other.clone(), korean.clone()]);
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 3), "\r");
        click("general", cx);
        assert_eq!(count(&workspace, cx), 3);
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 2), "\r");
        assert!(nothing_typed(&written));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn a_syllable_being_composed_stays_in_its_project(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "compose", cx);
        let compose = |text: &'static str, cx: &mut VisualTestContext| {
            let view = workspace.read_with(cx, |w, cx| w.tabs().read(cx).active().clone());
            view.update_in(cx, |v, w, cx| v.replace_and_mark_text_in_range(None, text, None, w, cx));
        };
        compose("한", cx);
        click("project-0", cx);
        compose("글", cx);
        click("general", cx);
        assert_eq!((typed(&written, 0), typed(&written, 1)), ("한".into(), "글".into()));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn claude_waits_for_the_prompt(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "claude", cx);
        // The project opens with a single terminal, which is used
        click("claude-2", cx);
        assert_eq!((spaces(&workspace, cx), count(&workspace, cx)), (vec![None, id("Other")], 1));
        cx.executor().advance_clock(Duration::from_millis(500));
        assert_eq!(typed(&written, 1), "", "the shell is not ready");
        let other = tabs(&workspace, cx);
        feed(&other, 0, "other % ", cx);
        // Going elsewhere meanwhile does not send it there
        click("general", cx);
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!((typed(&written, 0), typed(&written, 1)), ("".into(), "claude\r".into()));
        // It waits there again; what was typed is replaced
        click("claude-2", cx);
        assert_eq!((count(&workspace, cx), typed(&written, 1)), (1, "\x15claude\r".into()));
        // Another one is opened if none waits
        feed(&other, 0, "\r\nbusy\r\n", cx);
        click("claude-2", cx);
        assert_eq!(count(&workspace, cx), 2);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn closing_the_last_tab_goes_back_to_the_previous_project(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "close", cx);
        click("project-0", cx);
        click("project-2", cx);
        let in_background = workspace.read_with(cx, |w, cx| w.spaces[1].tabs.read(cx).active().clone());
        cx.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        assert_eq!(spaces(&workspace, cx), [None, id("한글 앱")]);
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 1), "\r");

        // A project that ends in the background does not take the keyboard
        click("general", cx);
        in_background.update(cx, |_, cx| cx.emit(TerminalEvent::Exited));
        cx.run_until_parked();
        assert_eq!(spaces(&workspace, cx), [None]);
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 0), "\r");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn the_app_stays_when_the_last_terminal_ends(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "last", cx);
        let end = |cx: &mut VisualTestContext| {
            let terminal = workspace.read_with(cx, |w, cx| w.tabs().read(cx).active().clone());
            terminal.update(cx, |_, cx| cx.emit(TerminalEvent::Exited));
            cx.run_until_parked();
        };
        let some_time_later = |cx: &mut VisualTestContext| workspace.update(cx, |w, _| w.replaced = w.replaced.and_then(|t| t.checked_sub(Duration::from_secs(5))));
        // That of a project, while "General" has none
        click("project-0", cx);
        click("general", cx);
        end(cx);
        assert_eq!(spaces(&workspace, cx), [id("한글 앱")]);
        cx.simulate_keystrokes("cmd-n");
        end(cx);
        assert_eq!((spaces(&workspace, cx), count(&workspace, cx)), (vec![None], 1));
        assert!(cx.debug_bounds("project-panel").is_some(), "what was typed is not lost");
        cx.simulate_keystrokes("escape enter");
        assert_eq!(typed(&written, 2), "\r");
        some_time_later(cx);
        cx.simulate_keystrokes("cmd-w enter");
        assert_eq!((spaces(&workspace, cx), typed(&written, 3)), (vec![None], "\r".into()));

        // One that ends at once is not opened for ever
        assert!(!cx.has_pending_prompt());
        end(cx);
        assert_eq!(cx.pending_prompt().unwrap().0, "The terminal ended right away");
        cx.simulate_prompt_answer("Try Again");
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 4), "\r");
        end(cx);
        cx.simulate_prompt_answer("Quit");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn quitting_asks_first(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        let directory = with_projects(&workspace, "quit", cx);
        cx.simulate_keystrokes("cmd-q");
        cx.simulate_keystrokes("cmd-q"); // asked only once
        assert_eq!(cx.pending_prompt().unwrap().0, "Quit Claudex Terminal?");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt() && cx.windows().len() == 1);
        assert!(!cx.simulate_close(), "the red button asks too");
        cx.simulate_prompt_answer("Quit");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// Quit while a program runs that ignores the end of its terminal.
    fn quit_with_a_stubborn_program(seconds: &str, answer: &str, cx: &mut TestAppContext) -> Vec<Process> {
        let (workspace, _, cx) = open_window(cx);
        let command = format!("nohup sleep {seconds} >/dev/null 2>&1 & sleep {seconds}");
        let (busy, _) = Session::spawn(Some(command), None, GridSize { cols: 80, rows: 24 }).unwrap();
        let root = busy.root().unwrap();
        let sleeping = || -> Vec<_> {
            let all = process::family(&[root]);
            all.into_iter().filter(|p| process::describe(std::slice::from_ref(p))[0].starts_with(&format!("sleep {seconds} ("))).collect()
        };
        let started = Instant::now();
        while sleeping().len() < 2 && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let programs = sleeping();
        assert_eq!(programs.len(), 2);
        workspace.update_in(cx, |w, window, cx| {
            w.add(id("Other"), None, (busy, futures::channel::mpsc::unbounded().1), window, cx);
            w.go(0, window, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-q");
        cx.simulate_prompt_answer("Quit");
        // Time is not real in here, but that of the programs is
        let mut asked = false;
        while !cx.windows().is_empty() && started.elapsed() < Duration::from_secs(40) {
            cx.executor().advance_clock(TICK);
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(20));
            let Some((question, detail)) = cx.pending_prompt() else { continue };
            assert!(question.ends_with("still running") && detail.contains(&format!("sleep {seconds}")), "{question} {detail}");
            assert!(!std::mem::replace(&mut asked, true));
            cx.simulate_prompt_answer(answer);
        }
        assert!(asked && cx.windows().is_empty());
        process::remaining(&programs)
    }

    #[gpui::test]
    fn programs_that_outlive_their_terminal_are_stopped(cx: &mut TestAppContext) {
        assert_eq!(quit_with_a_stubborn_program("986", "Stop and Quit", cx), []);
    }

    #[gpui::test]
    fn programs_that_outlive_their_terminal_are_left_alone(cx: &mut TestAppContext) {
        let left = quit_with_a_stubborn_program("987", "Leave Running and Quit", cx);
        assert_eq!(left.len(), 1, "the one in front ended with its terminal");
        left.iter().for_each(|p| p.signal(libc::SIGKILL));
    }

    #[gpui::test]
    fn programs_of_other_projects_are_not_forgotten(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        let directory = with_projects(&workspace, "running", cx);
        let (busy, _) = Session::spawn(Some("sleep 985".into()), None, GridSize { cols: 80, rows: 24 }).unwrap();
        // The test scheduler does not allow events from the real PTY's thread
        let busy = (busy, futures::channel::mpsc::unbounded().1);
        workspace.update_in(cx, |w, window, cx| {
            w.add(id("Other"), None, busy, window, cx);
            w.go(0, window, cx);
        });
        click("general", cx);
        cx.simulate_keystrokes("cmd-q");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn a_bell_shows_in_the_list_until_the_project_is_visited(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        let directory = with_projects(&workspace, "bell", cx);
        click("project-2", cx);
        let other = tabs(&workspace, cx);
        feed(&other, 0, "\x07", cx);
        click("general", cx);
        assert!(cx.debug_bounds("bell-2").is_none(), "it was on the screen");
        feed(&other, 0, "\x07", cx);
        assert!(cx.debug_bounds("bell-2").is_some());
        click("project-2", cx);
        assert!(cx.debug_bounds("bell-2").is_none());
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn tell(workspace: &Entity<Workspace>, terminal: EntityId, event: Event, cx: &mut VisualTestContext) {
        workspace.update_in(cx, |w, window, cx| w.tell(terminal, event, window, cx));
        cx.run_until_parked();
    }

    fn active(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> EntityId {
        workspace.read_with(cx, |w, cx| w.tabs().read(cx).active().entity_id())
    }

    fn pass(ticks: u32, cx: &mut VisualTestContext) {
        for _ in 0..ticks {
            cx.executor().advance_clock(BLINK);
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_notice_leads_to_its_terminal(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        cx.update(|window, _| window.activate_window());
        let directory = with_projects(&workspace, "notice", cx);
        click("project-2", cx); // 1
        cx.simulate_keystrokes("cmd-d"); // 2
        let right = active(&workspace, cx);
        cx.simulate_keystrokes("cmd-alt-left cmd-t"); // 3
        let front = active(&workspace, cx);

        // Not for what is on the screen
        tell(&workspace, front, Event::Asks("?".into()), cx);
        assert!(cx.debug_bounds("notice-0").is_none() && cx.debug_bounds("asks-2").is_none());

        click("general", cx);
        tell(&workspace, right, Event::Asks("Tea or coffee?".into()), cx);
        assert!(cx.debug_bounds("notice-0").is_some() && cx.debug_bounds("asks-2").is_some());
        // The list leads to the project; the notice stays until its tab is seen
        click("project-2", cx);
        assert_eq!(active(&workspace, cx), front);
        assert!(cx.debug_bounds("asks-2").is_some());
        click("general", cx);
        click("notice-0", cx);
        assert_eq!(active(&workspace, cx), right);
        assert!(cx.debug_bounds("notice-0").is_none() && cx.debug_bounds("asks-2").is_none());
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 2), "\r", "it has the keyboard");
        assert!(nothing_typed(&written));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn notices_pile_up_and_go(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        cx.update(|window, _| window.activate_window());
        let directory = with_projects(&workspace, "pile", cx);
        let mut terminals = Vec::new();
        for _ in 0..6 {
            terminals.push(active(&workspace, cx));
            cx.simulate_keystrokes("cmd-t");
        }
        click("project-0", cx);
        for terminal in &terminals {
            tell(&workspace, *terminal, Event::Finished("done".into()), cx);
        }
        let notices = |cx: &mut VisualTestContext| workspace.read_with(cx, |w, _| w.notices.iter().map(|n| (n.terminal, n.has_card())).collect::<Vec<_>>());
        assert!(cx.debug_bounds("notice-3").is_some() && cx.debug_bounds("notice-4").is_none() && cx.debug_bounds("more-notices").is_some());
        let tops = ["notice-0", "notice-1"].map(|n| cx.debug_bounds(n).unwrap().top());
        assert!(tops[0] < tops[1]);

        // Only the card goes, and the project stays marked
        click("close-notice-0", cx);
        assert_eq!(spaces(&workspace, cx).last(), Some(&id("한글 앱")));
        assert_eq!(notices(cx)[5], (terminals[5], false));
        // It goes on working
        tell(&workspace, terminals[4], Event::Works, cx);
        assert_eq!(notices(cx).len(), 5);
        tell(&workspace, terminals[0], Event::Asks("?".into()), cx);
        pass(20, cx);
        assert_eq!(notices(cx).iter().filter(|n| n.1).collect::<Vec<_>>(), [&(terminals[0], true)], "a question stays");

        // Closed terminals have nothing to say
        workspace.update_in(cx, |w, window, cx| {
            let general = w.position(None).unwrap();
            let id = w.spaces[general].tabs.entity_id();
            w.remove(id, window, cx);
        });
        cx.run_until_parked();
        assert!(notices(cx).is_empty() && cx.debug_bounds("notice-0").is_none());
        pass(1, cx);
        assert!(!workspace.read_with(cx, |w, _| w.ticking));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn a_notice_waits_for_the_window(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        cx.update(|window, _| window.activate_window());
        let terminal = active(&workspace, cx);
        cx.deactivate_window();
        tell(&workspace, terminal, Event::Finished("done".into()), cx);
        pass(40, cx);
        assert!(cx.debug_bounds("notice-0").is_some());
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(cx.debug_bounds("notice-0").is_none());
    }

    #[gpui::test]
    fn notifications_are_turned_on_in_the_settings(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        let path = std::env::temp_dir().join(format!("claudex-notify-{}.json", std::process::id()));
        std::fs::write(&path, "{\"model\": \"opus\"}").unwrap();
        cx.simulate_keystrokes("cmd-,");
        workspace.update(cx, |w, cx| {
            let Some(Panel::Settings(panel, _)) = &w.panel else { panic!() };
            panel.update(cx, |panel, _| panel.set_claude(path.clone()));
        });
        click("notify-on", cx);
        assert!(crate::claude_hooks::is_on(&path).unwrap());
        click("notify-off", cx);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\n  \"model\": \"opus\"\n}");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(path.with_extension("json.claudex-backup")).unwrap();
    }

    #[gpui::test]
    fn the_status_takes_the_place_of_a_title_bar(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        let top = |cx: &mut VisualTestContext| (cx.debug_bounds("status").unwrap(), cx.debug_bounds("sidebar"));
        let (status, _) = top(cx);
        assert_eq!((status.origin, status.size.height), (Point::default(), mac::TITLE_BAR));
        let directory = with_projects(&workspace, "status", cx);
        let (status, sidebar) = top(cx);
        assert_eq!((status.left(), status.top()), (sidebar.unwrap().right(), px(0.)));
        // The buttons of the window are over the narrowest sidebar, beside ours
        workspace.update(cx, |w, cx| {
            w.sidebar_width = MIN_SIDEBAR;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("toggle-terminals").unwrap().left() >= px(78.) && cx.debug_bounds("on-top").unwrap().right() <= MIN_SIDEBAR);
        cx.simulate_keystrokes("cmd-,");
        assert!(cx.debug_bounds("settings").unwrap().top() >= mac::TITLE_BAR);
        std::fs::remove_dir_all(directory).unwrap();
        let home = std::env::home_dir().unwrap();
        assert_eq!([short(&home), short(&home.join("a/b")), short(Path::new("/tmp"))], ["~", "~/a/b", "/tmp"]);
    }

    #[gpui::test]
    fn open_projects_stay_reachable_when_they_leave_the_list(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "gone", cx);
        click("project-0", cx);
        click("project-2", cx);
        click("general", cx);
        let list = workspace.read_with(cx, |w, _| w.projects.as_ref().unwrap().sidebar.clone());
        list.update(cx, |s, cx| {
            let mut server = s.project("Server").unwrap().clone();
            server.id = "Other".into();
            server.place = Place::Missing("/no/such".into());
            s.set_projects(vec![server], None, cx);
        });
        cx.run_until_parked();
        click("project-0", cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 2), "\r");
        click("project-1", cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 1), "\r");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn projects_can_be_dragged_into_another_order(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "order", cx);
        // The program wants every mouse event, but not those of the drag
        feed(&tabs(&workspace, cx), 0, "\x1b[?1003h\x1b[?1006h", cx);
        let source = std::fs::read(directory.join("source.db")).unwrap();
        let drag = |from: &'static str, to: Point<Pixels>, cx: &mut VisualTestContext| {
            let (left, none) = (Some(MouseButton::Left), Modifiers::default());
            let start = cx.debug_bounds(from).unwrap().center();
            cx.simulate_mouse_move(start, None, none);
            cx.simulate_mouse_down(start, MouseButton::Left, none);
            cx.simulate_mouse_move(start + point(px(0.), px(6.)), left, none);
            cx.simulate_mouse_move(to, left, none);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            cx.run_until_parked();
        };
        let at = |selector: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(selector).unwrap().center();
        let to = at("project-2", cx);
        drag("project-0", to, cx);
        assert_eq!(names(&workspace, cx), ["Server", "Other", "한글 앱"]);
        let to = at("project-0", cx);
        drag("project-1", to, cx);
        assert_eq!(names(&workspace, cx), ["Other", "Server", "한글 앱"]);
        let to = at("list-end", cx);
        drag("project-0", to, cx);
        assert_eq!(names(&workspace, cx), ["Server", "한글 앱", "Other"]);
        // Nowhere: on itself, "General", a terminal
        let own = at("project-1", cx);
        let general = at("general", cx);
        for to in [own, general, point(px(600.), px(300.))] {
            drag("project-1", to, cx);
            assert_eq!(names(&workspace, cx), ["Server", "한글 앱", "Other"]);
        }
        assert_eq!(spaces(&workspace, cx), [None], "a drag is not a click");
        assert!(nothing_typed(&written));
        // Kept, and the other app does not notice
        workspace.update_in(cx, |w, window, cx| w.load_projects(window, cx));
        assert_eq!(names(&workspace, cx), ["Server", "한글 앱", "Other"]);
        assert_eq!(std::fs::read(directory.join("source.db")).unwrap(), source);
        click("project-1", cx);
        assert_eq!(spaces(&workspace, cx), [None, id("한글 앱")]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn files_are_listed_below_their_project(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "files", cx);
        let project = directory.join("other");
        std::fs::create_dir_all(project.join("src/안쪽")).unwrap();
        std::fs::create_dir(project.join("node_modules")).unwrap();
        for file in ["src/main.rs", "it's 한글.md", ".env"] {
            std::fs::write(project.join(file), "").unwrap();
        }
        let shown = |selector: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(selector).is_some();
        let later = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(1100));
            cx.run_until_parked();
        };
        let menu = |selector: &'static str, item: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
            cx.run_until_parked();
            click(item, cx);
        };
        click("files-2", cx);
        assert_eq!(spaces(&workspace, cx), [None], "only the files are shown");
        assert!(shown("file:src", cx) && shown("file:it's 한글.md", cx) && !shown("file:main.rs", cx));
        assert!(!shown("file:.env", cx) && !shown("file:node_modules", cx));
        click("file:src", cx);
        assert!(shown("file:main.rs", cx) && shown("file:안쪽", cx));
        assert!(cx.debug_bounds("file:main.rs").unwrap().top() < cx.debug_bounds("file:it's 한글.md").unwrap().top());

        // Changes by other programs
        std::fs::write(project.join("src/new.rs"), "").unwrap();
        std::fs::File::open(project.join("src")).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
        later(cx);
        assert!(shown("file:new.rs", cx));

        // Paths for the terminal
        menu("file:it's 한글.md", "menu:Insert Path in Terminal", cx);
        let path = project.join("it's 한글.md").to_str().unwrap().replace('\'', r"'\''");
        assert_eq!(typed(&written, 0), format!("'{path}' "));
        let from = cx.debug_bounds("file:main.rs").unwrap().center();
        let to = point(px(600.), px(300.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(from + point(px(0.), px(6.)), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(typed(&written, 0), format!("{} ", project.join("src/main.rs").display()));

        // Names are typed in place, and the terminal gets nothing of it
        let write = |text: &str, cx: &mut VisualTestContext| {
            assert!(cx.debug_bounds("file-name").is_some());
            cx.simulate_input(text);
        };
        menu("file:src", "menu:Rename", cx);
        write("lib", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(project.join("lib/main.rs").exists() && shown("file:main.rs", cx), "it stays open");
        menu("file:lib", "menu:New File", cx);
        write("a.txt", cx);
        cx.simulate_keystrokes("enter");
        menu("files-2", "menu:New Folder", cx);
        write("lib", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(project.join("lib/a.txt").is_file() && project.join("lib/main.rs").exists());
        menu("file:lib", "menu:New Folder", cx);
        write("no", cx);
        cx.simulate_keystrokes("escape");
        assert!(!project.join("lib/no").exists() && !shown("file-name", cx));
        assert!(nothing_typed(&written));
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 0), "\r", "the terminal has the keyboard again");

        menu("files-2", "menu:Show Hidden Files", cx);
        assert!(shown("file:.env", cx) && shown("file:node_modules", cx));
        click("files-2", cx);
        assert!(!shown("file:lib", cx));
        click("project-2", cx);
        cx.simulate_keystrokes("cmd-shift-e");
        cx.run_until_parked();
        assert!(shown("file:lib", cx));
        // Gone with the project's folder
        std::fs::rename(&project, directory.join("moved")).unwrap();
        workspace.update_in(cx, |w, window, cx| w.load_projects(window, cx));
        cx.run_until_parked();
        assert!(!shown("files", cx));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn projects_without_a_folder_are_left_out(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        let directory = with_projects(&workspace, "away", cx);
        let away = directory.with_extension("moved");
        let reload = |cx: &mut VisualTestContext| {
            workspace.update_in(cx, |w, window, cx| w.load_projects(window, cx));
            cx.run_until_parked();
        };
        std::fs::rename(directory.join("other"), &away).unwrap();
        reload(cx);
        assert!(cx.debug_bounds("project-1").is_some() && cx.debug_bounds("project-2").is_none());
        // Back by itself with its folder, and it stays while it is open
        std::fs::rename(&away, directory.join("other")).unwrap();
        reload(cx);
        click("project-2", cx);
        std::fs::rename(directory.join("other"), &away).unwrap();
        reload(cx);
        assert!(cx.debug_bounds("project-2").is_some());
        std::fs::remove_dir_all(away).unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn the_sidebar_can_be_made_wider(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "width", cx);
        let tabs = tabs(&workspace, cx);
        // The program wants every mouse event, but not those of the drag
        feed(&tabs, 0, "\x1b[?1003h\x1b[?1006h", cx);
        let width = |cx: &mut VisualTestContext| cx.debug_bounds("sidebar").unwrap().size.width;
        let columns = |cx: &mut VisualTestContext| tabs.read_with(cx, |t, cx| t.active().read(cx).grid().cols);
        let (left, none) = (Some(MouseButton::Left), Modifiers::default());
        let edge = cx.debug_bounds("sidebar-edge").unwrap().center();
        assert_eq!((width(cx), edge.x), (px(220.), px(220.)));
        let before = columns(cx);

        cx.simulate_mouse_down(edge, MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(320.), edge.y), left, none);
        assert_eq!(width(cx), px(320.));
        assert!(columns(cx) < before);
        // Neither side can disappear
        cx.simulate_mouse_move(point(px(5.), edge.y), left, none);
        assert_eq!(width(cx), MIN_SIDEBAR);
        let window = cx.update(|window, _| window.viewport_size().width);
        cx.simulate_mouse_move(point(window - px(5.), edge.y), left, none);
        assert_eq!(width(cx), window - MIN_TERMINALS);
        cx.simulate_mouse_move(point(px(300.), edge.y), left, none);
        cx.simulate_mouse_up(point(px(300.), edge.y), MouseButton::Left, none);
        assert!(nothing_typed(&written), "mouse reached the program");
        cx.simulate_mouse_move(point(px(400.), edge.y), None, none);
        assert_eq!(width(cx), px(300.));

        // Remembered, but narrower while the window is small
        let saved = workspace.update_in(cx, |w, window, cx| w.state(window, cx));
        cx.simulate_resize(size(px(500.), px(400.)));
        assert_eq!(width(cx), px(200.));
        cx.simulate_resize(size(px(1000.), px(400.)));
        assert_eq!(width(cx), px(300.));
        let edge = cx.debug_bounds("sidebar-edge").unwrap().center();
        cx.simulate_event(MouseDownEvent { position: edge, modifiers: none, button: MouseButton::Left, click_count: 2, first_mouse: false });
        assert_eq!(width(cx), px(220.));
        workspace.update_in(cx, |w, window, cx| w.restore(&saved, window, cx));
        cx.run_until_parked();
        assert_eq!(width(cx), px(300.));
        cx.simulate_keystrokes("cmd-b");
        assert!(cx.debug_bounds("sidebar-edge").is_none());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn hidden_terminals_are_left_alone(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "hidden", cx);
        cx.simulate_resize(size(px(1000.), px(600.)));
        let tabs = tabs(&workspace, cx);
        let grid = |cx: &mut VisualTestContext| tabs.read_with(cx, |t, cx| t.active().read(cx).grid());
        let width = |cx: &mut VisualTestContext| cx.update(|window, _| window.bounds().size.width);
        // Tells the app about its new size, as the real window would
        let settle = |cx: &mut VisualTestContext| {
            let size = cx.update(|window, _| window.bounds().size);
            cx.simulate_resize(size);
        };
        let before = grid(cx);
        click("toggle-terminals", cx);
        settle(cx);
        assert_eq!((width(cx), grid(cx)), (px(220.), before));
        assert_eq!(cx.debug_bounds("sidebar").unwrap().size.width, px(220.));
        // Nothing reaches them, and they are not closed by accident
        cx.simulate_keystrokes("a enter cmd-t cmd-w cmd-d");
        assert!(nothing_typed(&written));
        assert_eq!((count(&workspace, cx), cx.windows().len()), (1, 1));
        // A bell shows, even for the project that would be in front
        feed(&tabs, 0, "\x07", cx);
        assert!(tabs.read_with(cx, |t, _| t.has_bell()));
        // The whole window is what is remembered
        let saved = workspace.update_in(cx, |w, window, cx| w.state(window, cx));
        assert!(saved.collapsed);
        let window = serde_json::to_value(saved.window.as_ref().unwrap()).unwrap();
        assert_eq!(window["bounds"][2], 1000.);

        cx.simulate_keystrokes("cmd-shift-b");
        assert!(cx.debug_bounds("sidebar-edge").is_none(), "not before the window is wide again");
        settle(cx);
        assert_eq!((width(cx), grid(cx)), (px(1000.), before));
        assert!(!tabs.read_with(cx, |t, _| t.has_bell()));
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 0), "\r");

        // Going to a project shows its terminals
        cx.simulate_keystrokes("cmd-shift-b");
        settle(cx);
        click("project-0", cx);
        settle(cx);
        assert_eq!(width(cx), px(1000.));
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 1), "\r");
        // So do the settings, which then have the keyboard
        cx.simulate_keystrokes("cmd-shift-b");
        settle(cx);
        cx.simulate_keystrokes("cmd-,");
        settle(cx);
        cx.run_until_parked();
        assert!(workspace.read_with(cx, |w, _| w.panel.is_some() && w.terminals == Terminals::Shown));
        cx.simulate_keystrokes("a escape enter");
        assert_eq!(typed(&written, 1), "\r");

        workspace.update_in(cx, |w, window, cx| w.restore(&saved, window, cx));
        settle(cx);
        assert_eq!(width(cx), px(220.));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn the_window_can_stay_on_top(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        let directory = with_projects(&workspace, "top", cx);
        let on_top = |cx: &mut VisualTestContext| workspace.update_in(cx, |w, window, cx| w.state(window, cx).on_top);
        assert!(!on_top(cx));
        click("on-top", cx);
        assert!(on_top(cx));
        click("on-top", cx);
        assert!(!on_top(cx));
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// Into the field of the project panel that has the keyboard.
    fn type_text(workspace: &Entity<Workspace>, text: &str, cx: &mut VisualTestContext) {
        let field = workspace.update_in(cx, |w, window, cx| match &w.panel {
            Some(Panel::Project(panel, _)) => panel.read(cx).focused(window, cx),
            _ => panic!("no panel"),
        });
        field.update_in(cx, |field, window, cx| field.replace_text_in_range(None, text, window, cx));
        cx.run_until_parked();
    }

    fn names(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
        workspace.read_with(cx, |w, cx| w.projects.as_ref().unwrap().sidebar.read(cx).projects().iter().map(|p| p.name.clone()).collect())
    }

    #[gpui::test]
    fn projects_in_a_folder_are_added_together(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "add", cx);
        let group = directory.join("group");
        for (name, marker) in [("one", "Cargo.toml"), ("두 번째", "CLAUDE.md"), ("sub/three", "package.json")] {
            std::fs::create_dir_all(group.join(name)).unwrap();
            std::fs::write(group.join(name).join(marker), "").unwrap();
        }
        click("new-project", cx);
        click("choose-folder", cx);
        cx.simulate_path_prompt_response(|options| {
            assert!(options.directories && options.multiple);
            Some(vec![group.clone()])
        });
        cx.run_until_parked();
        // The folder itself is offered, but only those inside are checked
        assert!(cx.debug_bounds("found-3").is_some() && cx.debug_bounds("found-4").is_none());
        assert!(cx.debug_bounds("input-name").is_none());
        click("found-1", cx); // not "one"
        click("submit", cx);
        assert!(cx.debug_bounds("project-panel").is_none());
        assert_eq!(names(&workspace, cx), ["three", "두 번째", "한글 앱", "Server", "Other"]);
        assert_eq!(spaces(&workspace, cx), [None], "several are not opened");
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 0), "\r");

        // What is there already cannot be added again; a single one opens
        workspace.update_in(cx, |w, window, cx| w.add_folders(vec![group.clone()], window, cx));
        cx.run_until_parked();
        click("found-2", cx);
        assert!(cx.debug_bounds("input-name").is_some(), "only one is left");
        cx.simulate_keystrokes("tab");
        type_text(&workspace, "새 이름", cx);
        click("icon-1", cx);
        click("color-ef4444", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(names(&workspace, cx)[0], "새 이름");
        assert_eq!(spaces(&workspace, cx).len(), 2);
        assert!(nothing_typed(&written));

        // Changed, then removed
        click("edit-0", cx);
        click("status-paused", cx);
        click("submit", cx);
        let project = workspace.read_with(cx, |w, cx| w.projects.as_ref().unwrap().sidebar.read(cx).projects()[0].clone());
        assert_eq!((project.status.as_str(), project.icon.as_str(), project.color), ("paused", "🚀", 0xef4444));
        assert!(cx.debug_bounds("edit-3").is_none(), "those of the other app cannot be changed here");
        click("edit-0", cx);
        click("remove", cx);
        cx.simulate_prompt_answer("Remove");
        cx.run_until_parked();
        assert_eq!(names(&workspace, cx).len(), 5);
        assert!(group.join("one/Cargo.toml").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn projects_can_be_created(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "create", cx);
        let places = crate::create::Places { root: directory.join("Rocos"), vault: directory.join("vault") };
        std::fs::create_dir_all(&places.root).unwrap();
        let open = |places: Option<crate::create::Places>, cx: &mut VisualTestContext| {
            cx.simulate_keystrokes("cmd-n");
            workspace.update_in(cx, |w, _, cx| match &w.panel {
                Some(Panel::Project(panel, _)) => panel.clone().update(cx, |panel, cx| panel.set_places(places, cx)),
                _ => panic!("no panel"),
            });
            cx.run_until_parked();
        };
        open(None, cx);
        assert!(cx.debug_bounds("tab-create").is_none(), "there is no place for them");
        cx.simulate_keystrokes("escape");

        open(Some(places.clone()), cx);
        click("tab-create", cx);
        assert!(cx.debug_bounds("input-folder").is_some() && cx.debug_bounds("input-client").is_none());
        cx.simulate_keystrokes("enter");
        assert!(cx.debug_bounds("problem").is_some(), "it has no name");
        type_text(&workspace, "새 도구", cx);
        assert!(cx.debug_bounds("input-name").is_none());
        click("icon-1", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(cx.debug_bounds("project-panel").is_none());
        assert_eq!(names(&workspace, cx)[0], "새 도구");
        assert_eq!(spaces(&workspace, cx).len(), 2, "it is opened");
        let path = places.root.join("internal/새 도구");
        assert!(path.join("docs/planning").is_dir() && path.join(".git").is_dir());

        // Without the disk nothing is created, and what was typed stays
        open(Some(places.clone()), cx);
        click("tab-create", cx);
        click("kind-client", cx);
        assert!(cx.debug_bounds("option-git").is_none());
        type_text(&workspace, "KRRI", cx);
        cx.simulate_keystrokes("shift-tab");
        type_text(&workspace, "2025", cx);
        cx.simulate_keystrokes("shift-tab");
        type_text(&workspace, "선로", cx);
        click("submit", cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("problem").is_some());
        assert!(!places.root.join("clients").exists());
        std::fs::create_dir_all(&places.vault).unwrap();
        click("submit", cx);
        cx.run_until_parked();
        assert_eq!(names(&workspace, cx)[0], "2025-KRRI-선로");
        assert!(places.root.join("clients/2025-KRRI-선로/_biz/contracts").is_dir());
        assert!(nothing_typed(&written));
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// Key by key, as from a keyboard without an input method.
    #[gpui::test]
    fn keys_reach_the_fields_of_the_panel(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "panel-keys", cx);
        cx.simulate_keystrokes("cmd-n");
        cx.simulate_input("x"); // no field has the keyboard
        click("tab-ssh", cx);
        cx.simulate_input("my host");
        let text = workspace.update_in(cx, |w, window, cx| match &w.panel {
            Some(Panel::Project(panel, _)) => panel.read(cx).focused(window, cx).read(cx).text().to_string(),
            _ => panic!("no panel"),
        });
        assert_eq!(text, "my host");
        assert!(nothing_typed(&written));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn cancelling_adds_nothing(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "cancel", cx);
        cx.simulate_keystrokes("cmd-n");
        click("submit", cx); // nothing is chosen
        assert!(cx.debug_bounds("project-panel").is_some());
        // A program that ends by itself does not take the keyboard away
        cx.simulate_keystrokes("escape cmd-d cmd-n");
        click("tab-ssh", cx);
        let ended = workspace.read_with(cx, |w, cx| w.tabs().read(cx).active().clone());
        ended.update(cx, |_, cx| cx.emit(TerminalEvent::Exited));
        cx.run_until_parked();
        assert!(cx.debug_bounds("project-panel").is_some());
        cx.simulate_keystrokes("a escape");
        assert!(cx.debug_bounds("project-panel").is_none());
        assert_eq!(names(&workspace, cx).len(), 3);
        assert!(nothing_typed(&written));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn projects_on_other_computers(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "ssh", cx);
        cx.simulate_keystrokes("cmd-n");
        click("tab-ssh", cx);
        type_text(&workspace, "box", cx);
        cx.simulate_keystrokes("tab");
        type_text(&workspace, "me", cx);
        cx.simulate_keystrokes("tab");
        type_text(&workspace, "x22", cx);
        click("submit", cx);
        assert!(cx.debug_bounds("problem").is_some(), "no such port");
        cx.simulate_keystrokes("shift-tab tab backspace");
        type_text(&workspace, "2222", cx);
        cx.simulate_keystrokes("tab tab");
        type_text(&workspace, "~/work/앱", cx);
        click("submit", cx);
        cx.run_until_parked();
        assert_eq!(names(&workspace, cx)[0], "앱");
        let command = typed(&written, 1);
        assert!(command.contains("'me@box'") && command.contains("'2222'") && !command.contains("claude"), "{command}");
        // Further terminals connect too, and Claude Code is not typed: it could
        // end up in a question for the password
        cx.simulate_keystrokes("cmd-t");
        assert_eq!(typed(&written, 2), command);
        click("claude-0", cx);
        assert_eq!(count(&workspace, cx), 3);
        assert!(typed(&written, 3).contains("claude"));
        click("claude-2", cx);
        assert_eq!(count(&workspace, cx), 1);
        assert!(typed(&written, 4).contains("claude"));
        cx.simulate_keystrokes("cmd-t");
        assert!(!typed(&written, 5).contains("claude"));
        assert!(nothing_typed(&written));

        // They are not connected to when the app starts
        let saved = workspace.update_in(cx, |w, window, cx| w.state(window, cx));
        assert_eq!((saved.tabs.len(), saved.active), (1, 0));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn several_folders_there_are_added_together(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "remote", cx);
        cx.simulate_keystrokes("cmd-n");
        click("tab-ssh", cx);
        type_text(&workspace, "box", cx);
        let answer = |path: &str, names: &[&str], cx: &mut VisualTestContext| {
            let listing = Listing { path: path.into(), folders: names.iter().map(|n| (n.to_string(), true)).collect() };
            workspace.update_in(cx, |w, _, cx| match &w.panel {
                Some(Panel::Project(panel, _)) => panel.update(cx, |panel, cx| panel.listed(Ok(listing), cx)),
                _ => panic!("no panel"),
            });
            cx.run_until_parked();
        };
        answer("/work", &["a", "b", "앱"], cx);
        click("choose-0", cx);
        click("choose-2", cx);
        // Kept while looking elsewhere
        answer("/", &["work", "x"], cx);
        click("choose-1", cx);
        click("choose-1", cx);
        click("submit", cx);
        let projects = workspace.read_with(cx, |w, cx| w.projects.as_ref().unwrap().sidebar.read(cx).projects()[..2].to_vec());
        let places: Vec<_> = projects.iter().map(|p| (p.name.as_str(), p.remote().unwrap().path.as_str())).collect();
        assert_eq!(places, [("a", "/work/a"), ("앱", "/work/앱")]);
        assert_eq!((names(&workspace, cx).len(), spaces(&workspace, cx).len()), (5, 1));
        assert!(nothing_typed(&written));

        // Another host has other folders; the same place is not added twice
        cx.simulate_keystrokes("cmd-n");
        click("tab-ssh", cx);
        type_text(&workspace, "bo", cx);
        answer("/work/a", &["c"], cx);
        click("choose-0", cx);
        type_text(&workspace, "x", cx);
        assert!(cx.debug_bounds("choose-0").is_none());
        click("submit", cx);
        assert!(cx.debug_bounds("problem").is_some());
        assert_eq!(names(&workspace, cx).len(), 5);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn keys_work_from_the_sidebar(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "keys", cx);
        cx.simulate_keystrokes("cmd-p cmd-t enter");
        assert_eq!((count(&workspace, cx), typed(&written, 1)), (2, "\r".into()));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn tabs_saved_before_projects_were_apart_are_grouped(cx: &mut TestAppContext) {
        let pane = r#"{"tree":{"Leaf":0},"panes":[{"directory":null,"font_size":13.0}],"focused":0,"project":"#;
        let tabs_json = ["null", "\"a\"", "null", "\"b\"", "\"a\""].map(|project| format!("{pane}{project}}}")).join(",");
        let old: State = serde_json::from_str(&format!(r#"{{"active":2,"tabs":[{tabs_json}]}}"#)).unwrap();
        let (workspace, written, cx) = open_window(cx);
        workspace.update_in(cx, |w, window, cx| w.restore(&old, window, cx));
        cx.run_until_parked();
        assert_eq!(spaces(&workspace, cx), [id("a"), id("b"), None]);
        let general = tabs(&workspace, cx);
        assert_eq!((tab_state(&general, cx), written.borrow().len()), ((1, 2), 5));
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 1), "\r");
        assert!(nothing_typed(&written));
    }

    #[gpui::test]
    fn tabs_and_panes_are_restored(cx: &mut TestAppContext) {
        let path = std::env::temp_dir().join(format!("claudex-tabs-{}.json", std::process::id()));
        let (workspace, _, cx) = open_window(cx);
        let directory = with_projects(&workspace, "restore", cx);
        workspace.update(cx, |w, _| w.save_to(path.clone()));
        cx.simulate_keystrokes("cmd-d cmd-shift-d cmd-= cmd-alt-left cmd-t cmd-t cmd-d cmd-1");
        click("project-0", cx);
        cx.simulate_keystrokes("cmd-t cmd-1");
        click("general", cx);
        let before = workspace.update_in(cx, |w, window, cx| w.state(window, cx));
        cx.simulate_keystrokes("cmd-q");
        cx.simulate_prompt_answer("Quit");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());

        let saved = State::load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(saved, before);
        assert_eq!((saved.active, saved.tabs.len(), saved.tabs[0].panes.len(), saved.tabs[0].focused), (2, 5, 1, 0));

        let (workspace, written, cx) = open_window(cx);
        workspace.update_in(cx, |w, window, cx| w.restore(&saved, window, cx));
        cx.run_until_parked();
        assert_eq!(workspace.update_in(cx, |w, window, cx| w.state(window, cx)).tabs, saved.tabs);
        assert_eq!((written.borrow().len(), spaces(&workspace, cx)), (8, vec![id("한글 앱"), None]));
        // The keyboard is where it was, and restored panes close as usual
        cx.simulate_keystrokes("enter cmd-alt-right enter cmd-w");
        assert_eq!((typed(&written, 2), typed(&written, 3)), ("\r".into(), "\r".into()));
        let saved = workspace.update_in(cx, |w, window, cx| w.state(window, cx));
        assert_eq!(saved.tabs[2].panes.len(), 2);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[gpui::test]
    fn terminals_that_fail_to_open_are_left_out(cx: &mut TestAppContext) {
        let (workspace, _, cx) = open_window(cx);
        cx.simulate_keystrokes("cmd-d cmd-shift-d cmd-t");
        let mut saved = workspace.update_in(cx, |w, window, cx| w.state(window, cx));
        saved.tabs.push(SavedTab { project: id("a"), ..saved.tabs[1].clone() });
        cx.simulate_keystrokes("cmd-q");
        let (workspace, _, cx) = open_window(cx);
        workspace.update_in(cx, |w, window, cx| {
            w.shared = Shared::new(|_, _, _| anyhow::bail!("no more terminals"));
            w.tabs().clone().update(cx, |tabs, _| tabs.set_shared(w.shared.clone()));
            w.restore(&saved, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(count(&workspace, cx), 1);
        assert_eq!(workspace.update_in(cx, |w, window, cx| w.state(window, cx)).tabs[0].panes.len(), 1);
    }

    #[gpui::test]
    fn projects_are_found_by_typing(cx: &mut TestAppContext) {
        let (workspace, written, cx) = open_window(cx);
        let directory = with_projects(&workspace, "find", cx);
        let shown = |cx: &mut VisualTestContext| (0..3).filter(|i| cx.debug_bounds(["project-0", "project-1", "project-2"][*i]).is_some()).count();
        let field = workspace.read_with(cx, |w, _| w.projects.as_ref().unwrap().sidebar.clone());
        let compose = |text: &'static str, cx: &mut VisualTestContext| {
            let field = field.read_with(cx, |s, _| s.field().clone());
            field.update_in(cx, |f, w, cx| f.replace_and_mark_text_in_range(None, text, None, w, cx));
            cx.run_until_parked();
        };
        cx.simulate_keystrokes("cmd-b");
        assert!(cx.debug_bounds("sidebar").is_none());
        cx.simulate_keystrokes("cmd-p"); // also shows the sidebar
        assert_eq!(shown(cx), 3);
        compose("하", cx);
        assert_eq!(shown(cx), 1);
        cx.simulate_keystrokes("enter");
        assert_eq!(spaces(&workspace, cx), [None, id("한글 앱")]);
        assert_eq!(shown(cx), 3, "all are shown again");
        // Arrow keys choose, and nothing was typed into a terminal
        cx.simulate_keystrokes("cmd-p down down down down enter");
        assert_eq!(spaces(&workspace, cx)[2], id("Other"));
        cx.simulate_keystrokes("cmd-p escape");
        assert_eq!(written.borrow().iter().map(|w| w.lock().unwrap().len()).sum::<usize>(), 0);
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&written, 2), "\r");
        // Remembered, together with the project of each tab
        cx.simulate_keystrokes("cmd-b");
        let saved = workspace.update_in(cx, |w, window, cx| w.state(window, cx));
        assert!(!saved.sidebar);
        assert_eq!(saved.tabs.iter().map(|t| t.project.as_deref()).collect::<Vec<_>>(), [None, Some("한글 앱"), Some("Other")]);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

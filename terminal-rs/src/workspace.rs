//! The window. It goes from project to project, each a space of its own with
//! its terminals; "General" is for everything else.

use crate::{mac, palette};
use crate::project_panel::{PanelEvent, ProjectPanel};
use crate::projects::{Project, Projects};
use crate::settings_panel::{Closed, SettingsPanel};
use crate::sidebar::{Buttons, OpenSpace, Sidebar, SidebarEvent};
use crate::state::{SavedTab, SavedWindow, State, sidebar_width};
use crate::terminal::session::GridSize;
use crate::terminal::tabs::{Opened, Shared, Tabs, TabsEvent, on_actions};
use crate::terminal::view::Quit;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::PathBuf;
use std::time::Duration;

const MIN_SIDEBAR: Pixels = px(140.);
/// Left for the terminals, however wide the sidebar is
const MIN_TERMINALS: Pixels = px(300.);
/// Easier to grab than the line that is drawn
const HANDLE: Pixels = px(8.);

actions!(workspace, [OpenSettings, ToggleSidebar, FindProject, ToggleTerminals, ToggleOnTop, NewProject]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-b", ToggleTerminals, None),
        KeyBinding::new("cmd-p", FindProject, None),
        KeyBinding::new("cmd-n", NewProject, None),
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
    _bounds: Subscription,
    panel: Option<Panel>,
    window_title: SharedString,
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
            _bounds: cx.observe_window_bounds(window, |this, window, cx| this.settle(window, cx)),
            panel: None,
            window_title: SharedString::default(),
            store: None,
            stored: None,
        };
        this.add(None, None, first, window, cx);
        this.go(0, window, cx);

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.may_close(window, cx)).unwrap_or(true)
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
        cx.notify();
    }

    /// Its last terminal was closed.
    fn remove(&mut self, tabs: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.spaces.iter().position(|s| s.tabs.entity_id() == tabs) else { return };
        if self.spaces.len() == 1 {
            return self.close(window, cx); // main() quits with the last window
        }
        self.spaces.remove(index);
        let last = self.spaces.len() - 1;
        if index > last {
            self.go(last, window, cx);
        }
        cx.notify();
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
    fn close(&mut self, window: &mut Window, cx: &App) {
        self.save(window, cx);
        self.store = None;
        window.remove_window();
    }

    /// False if the user has to be asked first; the window then closes from
    /// the answer.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Also those of projects that are not on the screen
        let running: Vec<_> = self.spaces.iter().flat_map(|s| s.tabs.read(cx).running(cx)).collect();
        if running.is_empty() {
            self.save(window, cx);
            return true;
        }
        self.shared.ask("Close the window?", &running, window, cx, |this: &mut Self, window, cx| this.close(window, cx));
        false
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.projects.as_ref().filter(|_| self.sidebar_shown).map(|p| p.sidebar.clone());
        if let Some(sidebar) = &sidebar {
            let open = self.spaces.iter().map(|space| {
                let tabs = space.tabs.read(cx);
                OpenSpace { project: space.project.clone(), label: tabs.label(), bell: tabs.has_bell() }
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
            .on_action(cx.listener(|this, _: &NewProject, window, cx| this.new_project(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleOnTop, window, cx| this.set_on_top(!this.on_top, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                if this.may_close(window, cx) {
                    this.close(window, cx);
                }
            }))
            .children(sidebar.map(|sidebar| div().flex_none().w(width).h_full().child(sidebar)))
            // An entity is laid out by its own style, so give it its place here
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .bg(rgb(palette::theme().background))
                    .when(shown, |s| s.child(self.tabs().clone())),
            )
            .children(handle)
            .children(drag_area)
            .children(self.panel.as_ref().map(Panel::view))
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
        cx.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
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

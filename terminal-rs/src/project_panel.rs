//! Adding projects, from folders on this Mac, over SSH or newly created, and
//! changing them.

use crate::create::{Kind, Places, Plan, today};
use crate::field::{Field, FieldEvent};
use crate::palette;
use crate::projects::{Place, Project};
use crate::scan::{Found, Scan, scan};
use crate::ssh::{Listing, Remote, known_hosts};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub enum PanelEvent {
    Closed,
    Add(Vec<Project>),
    Update(Project),
    Remove(Project),
}

/// Those of the Electron app
const COLORS: [u32; 8] = [0x6366f1, 0x3b82f6, 0x06b6d4, 0x22c55e, 0xeab308, 0xf97316, 0xef4444, 0xa855f7];
const ICONS: [&str; 16] = ["📁", "🚀", "💻", "🎮", "🌐", "📱", "🔧", "📊", "🎨", "📚", "🔬", "🛠", "💡", "🎯", "⚡", "🏗"];
const STATUS: [(&str, &str); 4] = [("active", "Active"), ("paused", "Paused"), ("completed", "Done"), ("archived", "Archived")];

/// A folder that can be added.
struct Row {
    found: Found,
    /// Below the chosen folder
    label: String,
    checked: bool,
    /// Is among the projects already
    known: bool,
}

/// Where the projects to add come from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Folders,
    Ssh,
    Create,
}

/// Text fields, in the order of the Tab key.
#[derive(Clone, Copy, PartialEq)]
enum Input {
    Host,
    User,
    Port,
    Key,
    Path,
    Startup,
    Name,
    Year,
    Client,
    Folder,
}
const INPUTS: [Input; 10] = [
    Input::Host,
    Input::User,
    Input::Port,
    Input::Key,
    Input::Path,
    Input::Startup,
    Input::Name,
    Input::Year,
    Input::Client,
    Input::Folder,
];

pub struct ProjectPanel {
    focus: FocusHandle,
    /// The one being changed; None while adding
    editing: Option<Project>,
    known: Vec<Project>,
    source: Source,

    rows: Vec<Row>,
    /// Folders being looked through
    scanning: usize,
    incomplete: bool,

    hosts: Vec<String>,
    /// What ssh answered last
    listing: Option<Listing>,
    connecting: bool,
    /// Counts the questions to ssh, as only the last answer matters
    asked: usize,
    /// Paths chosen there
    chosen: BTreeSet<String>,

    /// None if this Mac has no place for new projects
    places: Option<Places>,
    kind: Kind,
    data: bool,
    git: bool,
    creating: bool,
    /// Is there, but could not be added to the list
    created: Option<PathBuf>,

    fields: Vec<Entity<Field>>,
    /// The name that was filled in; it changes along until the user types one
    suggested: String,
    color: u32,
    /// None: whatever suits the folder
    icon: Option<String>,
    status: String,
    problem: Option<SharedString>,
    _events: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for ProjectPanel {}

impl Focusable for ProjectPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.editing {
            Some(_) => self.field(Input::Name).focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

fn name_of(path: &str) -> String {
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    crate::hangul::compose(if name == "~" { "" } else { name }).into_owned()
}

fn button(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    let theme = palette::theme();
    div()
        .id(id)
        .flex_none()
        .px(px(9.))
        .py(px(3.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(if selected { theme.accent } else { theme.line }))
        .map(|s| if selected { s.bg(rgb(theme.bar_active)).text_color(rgb(theme.bar_strong)) } else { s.hover(|s| s.bg(rgb(theme.bar_hover))) })
}

fn checkbox(checked: bool) -> Div {
    let theme = palette::theme();
    div()
        .flex_none()
        .size(px(14.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if checked { theme.accent } else { theme.line }))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.))
        .when(checked, |s| s.bg(rgb(theme.accent)).text_color(rgb(theme.bar)).child("✓"))
}

fn labelled(label: &'static str) -> Div {
    div().flex().items_center().gap(px(6.)).child(div().flex_none().w(px(76.)).child(label))
}

fn list(id: &'static str) -> Stateful<Div> {
    let theme = palette::theme();
    div()
        .id(id)
        .max_h(px(230.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(theme.line))
        .bg(rgb(theme.background))
        .text_color(rgb(theme.foreground))
}

fn list_row(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).flex_none().h(px(26.)).px(px(8.)).flex().items_center().gap(px(8.))
}

impl ProjectPanel {
    /// `known` are all projects there are, so that none is added twice.
    pub fn new(editing: Option<Project>, known: Vec<Project>, cx: &mut Context<Self>) -> Self {
        let mut events = Vec::new();
        let fields: Vec<_> = INPUTS
            .iter()
            .map(|input| {
                let field = cx.new(Field::new);
                events.push(cx.subscribe(&field, |panel, _, event, cx| panel.on_field(*input, event, cx)));
                field
            })
            .collect();
        let mut panel = Self {
            focus: cx.focus_handle(),
            source: Source::Folders,
            rows: Vec::new(),
            scanning: 0,
            incomplete: false,
            hosts: known_hosts(),
            listing: None,
            connecting: false,
            asked: 0,
            chosen: BTreeSet::new(),
            places: Places::here(),
            kind: Kind::Internal,
            data: false,
            git: true,
            creating: false,
            created: None,
            fields,
            suggested: String::new(),
            // The next one in turn
            color: COLORS[known.len() % COLORS.len()],
            icon: None,
            status: "active".into(),
            problem: None,
            _events: events,
            known,
            editing: None,
        };
        panel.set(Input::Year, &today()[..4], cx);
        if let Some(project) = editing {
            panel.set(Input::Name, &project.name, cx);
            match &project.place {
                Place::Folder(path) | Place::Missing(path) => panel.set(Input::Path, &path.to_string_lossy(), cx),
                Place::Ssh(remote) => {
                    panel.source = Source::Ssh;
                    panel.set(Input::Host, &remote.host, cx);
                    panel.set(Input::User, &remote.user, cx);
                    panel.set(Input::Port, &if matches!(remote.port, 0 | 22) { String::new() } else { remote.port.to_string() }, cx);
                    panel.set(Input::Key, &remote.key, cx);
                    panel.set(Input::Path, &remote.path, cx);
                    panel.set(Input::Startup, &remote.startup, cx);
                }
            }
            (panel.color, panel.icon, panel.status) = (project.color, Some(project.icon.clone()), project.status.clone());
            panel.editing = Some(project);
        }
        panel
    }

    #[cfg(test)]
    pub fn set_places(&mut self, places: Option<Places>, cx: &mut Context<Self>) {
        self.places = places;
        cx.notify();
    }

    fn field(&self, input: Input) -> &Entity<Field> {
        &self.fields[input as usize]
    }

    fn text(&self, input: Input, cx: &App) -> String {
        self.field(input).read(cx).text().trim().to_string()
    }

    fn set(&self, input: Input, text: &str, cx: &mut Context<Self>) {
        self.field(input).update(cx, |field, cx| field.set_text(text, cx));
    }

    #[cfg(test)]
    pub fn focused(&self, window: &Window, cx: &App) -> Entity<Field> {
        self.fields.iter().find(|f| f.focus_handle(cx).is_focused(window)).expect("no field has the keyboard").clone()
    }

    pub fn fail(&mut self, problem: String, cx: &mut Context<Self>) {
        self.problem = Some(problem.into());
        cx.notify();
    }

    fn on_field(&mut self, input: Input, event: &FieldEvent, cx: &mut Context<Self>) {
        self.problem = None;
        match event {
            FieldEvent::Changed if matches!(input, Input::Host | Input::User | Input::Port | Input::Key) => {
                // Those folders are on another computer
                self.asked += 1;
                (self.listing, self.connecting) = (None, false);
                self.chosen.clear();
                self.suggest(cx);
            }
            FieldEvent::Changed if input == Input::Path => self.suggest(cx),
            FieldEvent::Changed => cx.notify(),
            FieldEvent::Entered if self.source == Source::Ssh && !matches!(input, Input::Name | Input::Startup) => self.connect(cx),
            FieldEvent::Entered => self.submit(cx),
            FieldEvent::Closed => cx.emit(PanelEvent::Closed),
            FieldEvent::Older | FieldEvent::Newer => {}
        }
    }

    /// Fields that are on the screen.
    fn inputs(&self, cx: &App) -> Vec<Input> {
        let named = self.editing.is_some() || self.targets(cx).len() == 1;
        let shown = |input: &Input| match input {
            Input::Name => named && self.source != Source::Create,
            Input::Year | Input::Client => self.source == Source::Create && self.kind == Kind::Client,
            Input::Folder => self.source == Source::Create,
            _ => self.source == Source::Ssh,
        };
        INPUTS.into_iter().filter(shown).collect()
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let inputs = self.inputs(cx);
        if inputs.is_empty() {
            return;
        }
        let now = inputs.iter().position(|i| self.field(*i).focus_handle(cx).is_focused(window));
        let next = match now {
            Some(now) => (now as isize + by).rem_euclid(inputs.len() as isize) as usize,
            None => 0,
        };
        let field = self.field(inputs[next]).clone();
        field.focus_handle(cx).focus(window, cx);
        field.update(cx, |field, cx| field.select_all(cx));
    }

    /// Let the user choose folders on this Mac.
    pub fn choose_folders(&mut self, cx: &mut Context<Self>) {
        let editing = self.editing.is_some();
        let prompt = Some(if editing { "Choose" } else { "Look for Projects" }.into());
        let answer = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: !editing, prompt });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return Ok(()) };
            this.update(cx, |panel, cx| match answer {
                Ok(Some(paths)) if editing => {
                    panel.set(Input::Path, &paths[0].to_string_lossy(), cx);
                    cx.notify();
                }
                Ok(Some(paths)) => panel.look_into(paths, cx),
                Ok(None) => {}
                Err(error) => panel.fail(format!("{error:#}"), cx),
            })
        })
        .detach_and_log_err(cx);
    }

    /// List the projects in these folders.
    pub fn look_into(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.source = Source::Folders;
        self.problem = None;
        for folder in folders.into_iter().filter(|f| f.is_dir()) {
            self.scanning += 1;
            let task = cx.background_executor().spawn(async move { scan(&folder) });
            cx.spawn(async move |this, cx| {
                let scan = task.await;
                this.update(cx, |panel, cx| {
                    panel.scanning -= 1;
                    panel.found(scan, cx);
                })
            })
            .detach_and_log_err(cx);
        }
        cx.notify();
    }

    fn found(&mut self, scan: Scan, cx: &mut Context<Self>) {
        self.incomplete |= scan.incomplete;
        // The chosen folder if it is a project, else those inside of it
        let root = !scan.root.kind.is_empty() || scan.inside.is_empty();
        let base = scan.root.path.clone();
        let above = base.parent().unwrap_or(&base).to_path_buf();
        let known: Vec<PathBuf> = self.known.iter().filter_map(|p| p.folder()?.canonicalize().ok()).collect();
        for (found, checked) in std::iter::once((scan.root, root)).chain(scan.inside.into_iter().map(|f| (f, !root))) {
            if self.rows.iter().any(|r| r.found.path == found.path) {
                continue;
            }
            let label = found.path.strip_prefix(&above).unwrap_or(&found.path).to_string_lossy().into_owned();
            let known = found.path.canonicalize().is_ok_and(|p| known.contains(&p));
            self.rows.push(Row { label: crate::hangul::compose(&label).into_owned(), checked: checked && !known, known, found });
        }
        self.suggest(cx);
    }

    fn remote(&self, path: String, cx: &App) -> Remote {
        Remote {
            host: self.text(Input::Host, cx),
            user: self.text(Input::User, cx),
            port: self.text(Input::Port, cx).parse().unwrap_or(0),
            key: self.text(Input::Key, cx),
            startup: self.text(Input::Startup, cx),
            path,
        }
    }

    fn pick_host(&mut self, host: &str, cx: &mut Context<Self>) {
        self.set(Input::Host, host, cx);
        // They are in the config
        for input in [Input::User, Input::Port, Input::Key, Input::Path] {
            self.set(input, "", cx);
        }
        self.chosen.clear();
        self.connect(cx);
    }

    /// Show the folders in the one that is typed in.
    fn connect(&mut self, cx: &mut Context<Self>) {
        self.open_remote(self.text(Input::Path, cx), cx);
    }

    fn open_remote(&mut self, path: String, cx: &mut Context<Self>) {
        let remote = self.remote(String::new(), cx);
        if let Err(problem) = self.check_host(cx) {
            return self.fail(problem.into(), cx);
        }
        self.asked += 1;
        let asked = self.asked;
        (self.connecting, self.problem) = (true, None);
        let task = cx.background_executor().spawn(async move { remote.list(&path) });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |panel, cx| {
                if panel.asked == asked {
                    panel.listed(answer, cx);
                }
            })
        })
        .detach_and_log_err(cx);
        cx.notify();
    }

    pub(crate) fn listed(&mut self, answer: anyhow::Result<Listing>, cx: &mut Context<Self>) {
        self.connecting = false;
        match answer {
            Ok(listing) => {
                self.set(Input::Path, &listing.path, cx);
                self.listing = Some(listing);
                self.suggest(cx);
            }
            Err(error) => self.fail(format!("{error:#}"), cx),
        }
    }

    fn check_host(&self, cx: &App) -> Result<(), &'static str> {
        let port = self.text(Input::Port, cx);
        if self.text(Input::Host, cx).is_empty() {
            Err("Which computer? Enter a host.")
        } else if !port.is_empty() && !port.parse::<u16>().is_ok_and(|p| p > 0) {
            Err("The port must be a number from 1 to 65535.")
        } else {
            Ok(())
        }
    }

    /// What would be added, with the place, icon and name that suit each.
    fn targets(&self, cx: &App) -> Vec<Project> {
        let project = |name: String, icon: &str, place| Project {
            id: String::new(),
            name,
            icon: icon.into(),
            color: self.color,
            status: self.status.clone(),
            place,
            own: true,
        };
        if self.source == Source::Create {
            let path = self.places.as_ref().and_then(|places| self.plan(cx).path(places).ok());
            return path.map(|path| project(name_of(&path.to_string_lossy()), "📁", Place::Folder(path))).into_iter().collect();
        }
        if self.source == Source::Folders {
            let rows = self.rows.iter().filter(|r| r.checked);
            return rows.map(|r| project(name_of(&r.found.path.to_string_lossy()), r.found.icon, Place::Folder(r.found.path.clone()))).collect();
        }
        if self.text(Input::Host, cx).is_empty() {
            return Vec::new();
        }
        let paths = if self.chosen.is_empty() { vec![self.text(Input::Path, cx)] } else { self.chosen.iter().cloned().collect() };
        let named = |path: String| {
            let name = Some(name_of(&path)).filter(|n| !n.is_empty()).unwrap_or_else(|| self.text(Input::Host, cx));
            project(name, "🌐", Place::Ssh(self.remote(path, cx)))
        };
        paths.into_iter().map(named).collect()
    }

    /// The choice changed, and with it the name that is suggested.
    fn suggest(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.editing.is_some() {
            return;
        }
        let name = match &self.targets(cx)[..] {
            [only] => only.name.clone(),
            _ => String::new(),
        };
        if self.text(Input::Name, cx) == self.suggested {
            self.set(Input::Name, &name, cx);
            self.suggested = name;
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.source == Source::Ssh && let Err(problem) = self.check_host(cx) {
            return self.fail(problem.into(), cx);
        }
        let name = self.text(Input::Name, cx);
        if let Some(project) = &self.editing {
            if name.is_empty() {
                return self.fail("The project needs a name.".into(), cx);
            }
            let path = self.text(Input::Path, cx);
            let place = match &project.place {
                Place::Ssh(_) => Place::Ssh(self.remote(path, cx)),
                _ if Path::new(&path).is_dir() => Place::Folder(path.into()),
                _ => Place::Missing(path.into()),
            };
            let icon = self.icon.clone().unwrap_or_default();
            let changed = Project { name, icon, color: self.color, status: self.status.clone(), place, ..project.clone() };
            return cx.emit(PanelEvent::Update(changed));
        }
        if self.source == Source::Create && let Err(problem) = self.plan(cx).folder_name() {
            return self.fail(problem.to_string(), cx);
        }
        let mut targets = self.targets(cx);
        match &mut targets[..] {
            [] => return,
            [only] => {
                if !name.is_empty() && self.source != Source::Create {
                    only.name = name;
                }
                if let Some(icon) = &self.icon {
                    only.icon = icon.clone();
                }
            }
            many => {
                let first = COLORS.iter().position(|c| *c == self.color).unwrap_or(0);
                for (index, project) in many.iter_mut().enumerate() {
                    project.color = COLORS[(first + index) % COLORS.len()];
                }
            }
        }
        if let Some(twice) = targets.iter().find(|t| self.known.iter().any(|k| k.is_same_place(t))) {
            return self.fail(format!("{} is among the projects already.", twice.name), cx);
        }
        match (&targets[..], &self.places) {
            ([Project { place: Place::Folder(path), .. }], Some(places)) if self.source == Source::Create && self.created.as_ref() != Some(path) => {
                let (plan, places) = (self.plan(cx), places.clone());
                self.create(plan, places, targets, cx);
            }
            _ => cx.emit(PanelEvent::Add(targets)),
        }
    }

    fn plan(&self, cx: &App) -> Plan {
        Plan {
            kind: self.kind,
            year: self.text(Input::Year, cx),
            client: self.text(Input::Client, cx),
            name: self.text(Input::Folder, cx),
            data: self.data,
            git: self.git,
        }
    }

    /// Create the folder, then add its project.
    fn create(&mut self, plan: Plan, places: Places, targets: Vec<Project>, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        (self.creating, self.problem) = (true, None);
        let task = cx.background_executor().spawn(async move { plan.create(&places) });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |panel, cx| {
                panel.creating = false;
                match answer {
                    Ok(path) => {
                        panel.created = Some(path);
                        cx.emit(PanelEvent::Add(targets));
                        cx.notify();
                    }
                    Err(error) => panel.fail(format!("{error:#}"), cx),
                }
            })
        })
        .detach_and_log_err(cx);
        cx.notify();
    }

    fn input(&self, input: Input, hint: &'static str, window: &Window, cx: &Context<Self>) -> Div {
        const NAMES: [&str; 10] = ["host", "user", "port", "key", "path", "startup", "name", "year", "client", "folder"];
        let theme = palette::theme();
        let field = self.field(input);
        let focused = field.focus_handle(cx).is_focused(window);
        div()
            .debug_selector(move || format!("input-{}", NAMES[input as usize]))
            .flex_1()
            .min_w(px(0.))
            .h(px(26.))
            .px(px(8.))
            .relative()
            .rounded(px(5.))
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .border_1()
            .border_color(rgb(if focused { theme.accent } else { theme.line }))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(move |panel, _, window, cx| {
                panel.field(input).focus_handle(cx).focus(window, cx);
                cx.notify();
            }))
            .when(field.read(cx).text().is_empty(), |s| {
                s.child(div().absolute().left(px(12.)).h_full().flex().items_center().opacity(0.45).child(hint))
            })
            .child(field.clone())
    }

    fn folders(&self, cx: &mut Context<Self>) -> Div {
        let theme = palette::theme();
        let hint = if self.scanning > 0 {
            "Looking for projects…"
        } else if self.incomplete {
            "There are too many folders to look at all of them. Choose one further inside to see the rest."
        } else if self.rows.is_empty() {
            "Projects inside of it are found too. You can choose several, or drop folders on the sidebar."
        } else {
            ""
        };
        let open = self.rows.iter().filter(|r| !r.known).count();
        let all = open > 0 && self.rows.iter().all(|r| r.known || r.checked);
        let rows = self.rows.iter().enumerate().map(|(index, row)| {
            list_row(("found", index))
                .debug_selector(move || format!("found-{index}"))
                .map(|s| {
                    if row.known {
                        return s.opacity(0.5);
                    }
                    s.hover(|s| s.bg(rgb(theme.bar_hover))).on_click(cx.listener(move |panel, _, _, cx| {
                        panel.problem = None;
                        panel.rows[index].checked ^= true;
                        panel.suggest(cx);
                    }))
                })
                .child(checkbox(row.checked))
                .child(div().flex_1().min_w(px(0.)).truncate().child(format!("{} {}", row.found.icon, row.label)))
                .child(div().flex_none().text_size(px(11.)).opacity(0.7).child(if row.known { "Added" } else { row.found.kind }))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        button("choose-folder", self.rows.is_empty())
                            .debug_selector(|| "choose-folder".into())
                            .child(if self.rows.is_empty() { "Choose Folder…" } else { "Choose Another…" })
                            .on_click(cx.listener(|panel, _, _, cx| panel.choose_folders(cx))),
                    )
                    .child(div().flex_1().min_w(px(0.)).text_size(px(11.)).child(hint))
                    .when(open > 1, |s| {
                        s.child(
                            button("all", false).debug_selector(|| "all".into()).child(if all { "Select None" } else { "Select All" }).on_click(cx.listener(
                                move |panel, _, _, cx| {
                                    for row in panel.rows.iter_mut().filter(|r| !r.known) {
                                        row.checked = !all;
                                    }
                                    panel.suggest(cx);
                                },
                            )),
                        )
                    }),
            )
            .when(!rows.is_empty(), |s| s.child(list("found").children(rows)))
    }

    fn remote_folders(&self, listing: &Listing, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = palette::theme();
        let adding = self.editing.is_none();
        let base = listing.path.trim_end_matches('/').to_string();
        let up = (!base.is_empty()).then(|| base.rsplit_once('/').map(|(up, _)| if up.is_empty() { "/" } else { up }.to_string())).flatten();
        let go = |path: String| cx.listener(move |panel: &mut Self, _: &ClickEvent, _, cx| panel.open_remote(path.clone(), cx));
        let mut rows = Vec::new();
        if let Some(up) = up {
            rows.push(list_row("up").debug_selector(|| "remote-up".into()).hover(|s| s.bg(rgb(theme.bar_hover))).child("↑ ..").on_click(go(up)));
        }
        for (index, (name, project)) in listing.folders.iter().enumerate() {
            let path = format!("{base}/{name}");
            let checked = self.chosen.contains(&path);
            let choose = path.clone();
            rows.push(
                list_row(("remote", index))
                    .debug_selector(move || format!("remote-{index}"))
                    .hover(|s| s.bg(rgb(theme.bar_hover)))
                    .when(adding, |s| {
                        s.child(checkbox(checked).id(("choose", index)).debug_selector(move || format!("choose-{index}")).on_click(cx.listener(
                            move |panel, _, _, cx| {
                                cx.stop_propagation();
                                panel.problem = None;
                                if !panel.chosen.remove(&choose) {
                                    panel.chosen.insert(choose.clone());
                                }
                                panel.suggest(cx);
                            },
                        )))
                    })
                    .child(div().flex_1().min_w(px(0.)).truncate().child(format!("📁 {}", crate::hangul::compose(name))))
                    .when(*project, |s| s.child(div().flex_none().text_size(px(11.)).opacity(0.7).child("Project")))
                    .child(div().flex_none().opacity(0.6).child("›"))
                    .on_click(go(path)),
            );
        }
        if listing.folders.is_empty() {
            rows.push(list_row("none").opacity(0.6).child("No folders in here"));
        }
        list("remote").children(rows)
    }

    fn computer(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = palette::theme();
        let host = self.text(Input::Host, cx);
        let hosts = self.hosts.iter().enumerate().map(|(index, name)| {
            let pick = name.clone();
            button(("host", index), *name == host)
                .debug_selector(move || format!("host-{index}"))
                .child(name.clone())
                .on_click(cx.listener(move |panel, _, _, cx| panel.pick_host(&pick, cx)))
        });
        let hosts: Vec<_> = hosts.collect();
        let hint = match (&self.listing, self.chosen.len()) {
            _ if self.connecting => "Connecting…".to_string(),
            (None, _) => "Return connects and shows the folders there.".into(),
            (Some(_), _) if self.editing.is_some() => "Connected. Click a folder to go into it.".into(),
            (Some(_), 0) => "Connected. Go into the project's folder, or check one or more.".into(),
            (Some(_), count) => format!("{count} checked. Going elsewhere keeps them."),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!hosts.is_empty() && self.editing.is_none(), |s| {
                s.child(labelled("Known").items_start().child(div().id("hosts").flex_1().max_h(px(100.)).overflow_y_scroll().flex().flex_wrap().gap(px(5.)).children(hosts)))
            })
            .child(labelled("Host").child(self.input(Input::Host, "example.com, or a name from ~/.ssh/config", window, cx)))
            .child(
                labelled("User")
                    .child(self.input(Input::User, "as in the SSH config", window, cx))
                    .child(div().pl(px(6.)).child("Port"))
                    .child(div().flex_none().w(px(80.)).flex().child(self.input(Input::Port, "22", window, cx))),
            )
            .child(
                labelled("Key").child(self.input(Input::Key, "as in the SSH config", window, cx)).child(
                    button("browse-key", false).child("Browse…").on_click(cx.listener(|_, _, _, cx| {
                        let answer = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose Key".into()) });
                        cx.spawn(async move |this, cx| {
                            if let Ok(Ok(Some(paths))) = answer.await {
                                this.update(cx, |panel, cx| {
                                    panel.set(Input::Key, &paths[0].to_string_lossy(), cx);
                                    panel.on_field(Input::Key, &FieldEvent::Changed, cx);
                                })?;
                            }
                            anyhow::Ok(())
                        })
                        .detach_and_log_err(cx);
                    })),
                ),
            )
            .child(
                labelled("Folder").child(self.input(Input::Path, "the home folder there", window, cx)).child(
                    button("connect", false)
                        .debug_selector(|| "connect".into())
                        .child(if self.listing.is_some() { "Go" } else { "Connect" })
                        .on_click(cx.listener(|panel, _, _, cx| panel.connect(cx))),
                ),
            )
            .child(div().pl(px(82.)).text_size(px(11.)).text_color(rgb(theme.bar_text)).child(hint))
            .children(self.listing.as_ref().map(|listing| div().pl(px(82.)).when(self.connecting, |s| s.opacity(0.5)).child(self.remote_folders(listing, cx))))
            .child(labelled("At start").child(self.input(Input::Startup, "command for each new terminal, optional", window, cx)))
    }

    fn new_folder(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let kinds = [(Kind::Client, "kind-client", "Client"), (Kind::Internal, "kind-internal", "Internal"), (Kind::Study, "kind-study", "Study")];
        let kinds = kinds.map(|(kind, id, text)| {
            button(id, self.kind == kind).debug_selector(|| id.into()).child(text).on_click(cx.listener(move |panel, _, window, cx| {
                // One repository is at the top of the project; what is only tried out needs none
                (panel.kind, panel.git, panel.problem) = (kind, kind == Kind::Internal, None);
                let first = if kind == Kind::Client { Input::Client } else { Input::Folder };
                panel.field(first).focus_handle(cx).focus(window, cx);
                cx.notify();
            }))
        });
        let client = self.kind == Kind::Client;
        let option = |id: &'static str, checked: bool, text: &'static str| {
            div().id(id).debug_selector(|| id.into()).flex().items_center().gap(px(6.)).child(checkbox(checked)).child(text)
        };
        let hint = match &self.places {
            _ if self.creating => "Creating…".to_string(),
            Some(places) => match self.plan(cx).path(places) {
                Ok(path) if client => format!("Creates {}, with _biz and _data on the external disk.", path.display()),
                Ok(path) => format!("Creates {}", path.display()),
                Err(problem) => problem.to_string(),
            },
            None => String::new(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(labelled("Kind").children(kinds))
            .when(client, |s| {
                s.child(
                    labelled("Client")
                        .child(self.input(Input::Client, "KRRI", window, cx))
                        .child(div().pl(px(6.)).child("Year"))
                        .child(div().flex_none().w(px(80.)).flex().child(self.input(Input::Year, "2026", window, cx))),
                )
            })
            .child(labelled("Project").child(self.input(Input::Folder, "name of the folder", window, cx)))
            .when(!client, |s| {
                s.child(
                    labelled("Options")
                        .child(option("option-git", self.git, "Git repository").on_click(cx.listener(|panel, _, _, cx| {
                            panel.git ^= true;
                            cx.notify();
                        })))
                        .child(option("option-data", self.data, "_data on the external disk").pl(px(10.)).on_click(cx.listener(|panel, _, _, cx| {
                            panel.data ^= true;
                            cx.notify();
                        }))),
                )
            })
            .child(div().debug_selector(|| "create-hint".into()).pl(px(82.)).text_size(px(11.)).child(hint))
    }

    fn details(&self, suited: &str, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = palette::theme();
        let colors = COLORS.iter().map(|&color| {
            div()
                .id(("color", color))
                .debug_selector(move || format!("color-{color:06x}"))
                .size(px(20.))
                .rounded_full()
                .bg(rgb(color))
                .border_2()
                .border_color(rgb(if color == self.color { theme.bar_strong } else { theme.bar }))
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.color = color;
                    cx.notify();
                }))
        });
        let colors: Vec<_> = colors.collect();
        let current = self.icon.as_deref().unwrap_or(suited);
        let icons = ICONS.iter().enumerate().map(|(index, &icon)| {
            div()
                .id(("icon", index))
                .debug_selector(move || format!("icon-{index}"))
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(if icon == current { rgb(theme.accent).into() } else { transparent_black() })
                .hover(|s| s.bg(rgb(theme.bar_hover)))
                .child(icon)
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.icon = Some(icon.into());
                    cx.notify();
                }))
        });
        let icons: Vec<_> = icons.collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            // A new folder is named above
            .when(self.source != Source::Create, |s| s.child(labelled("Name").child(self.input(Input::Name, "Project name", window, cx))))
            .child(labelled("Color").child(div().flex().gap(px(6.)).children(colors)))
            .child(labelled("Icon").items_start().child(div().flex_1().flex().flex_wrap().gap(px(2.)).children(icons)))
    }
}

impl Render for ProjectPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = palette::theme();
        let targets = self.targets(cx);
        let editing = self.editing.clone();
        let tab = |id: &'static str, text: &'static str, source: Source, cx: &mut Context<Self>| {
            button(id, self.source == source).debug_selector(|| id.into()).child(text).on_click(cx.listener(move |panel, _, window, cx| {
                (panel.source, panel.problem) = (source, None);
                let focus = match source {
                    Source::Folders => panel.focus.clone(),
                    Source::Ssh => panel.field(Input::Host).focus_handle(cx),
                    Source::Create if panel.kind == Kind::Client => panel.field(Input::Client).focus_handle(cx),
                    Source::Create => panel.field(Input::Folder).focus_handle(cx),
                };
                focus.focus(window, cx);
                panel.suggest(cx);
            }))
        };
        let (title, action) = match (&editing, targets.len()) {
            (Some(_), _) => ("Edit Project", "Save".to_string()),
            (None, _) if self.source == Source::Create => ("New Project", "Create Project".into()),
            (None, 0 | 1) => ("New Project", "Add Project".into()),
            (None, count) => ("New Project", format!("Add {count} Projects")),
        };
        let ready = !self.creating && (editing.is_some() || !targets.is_empty());
        let status = editing.is_some().then(|| {
            let choices = STATUS.iter().map(|(status, text)| {
                button(*status, self.status == *status).debug_selector(|| format!("status-{status}")).child(*text).on_click(cx.listener(|panel, _, _, cx| {
                    panel.status = status.to_string();
                    cx.notify();
                }))
            });
            labelled("Status").children(choices.collect::<Vec<_>>())
        });
        let source = match &editing {
            Some(_) if self.source != Source::Ssh => labelled("Folder")
                .child(self.input(Input::Path, "", window, cx))
                .child(button("choose-folder", false).child("Choose…").on_click(cx.listener(|panel, _, _, cx| panel.choose_folders(cx)))),
            _ => match self.source {
                Source::Folders => self.folders(cx),
                Source::Ssh => self.computer(window, cx),
                Source::Create => self.new_folder(window, cx),
            },
        };
        let details = match &targets[..] {
            _ if editing.is_some() => Some(self.details("", window, cx)),
            [only] => Some(self.details(&only.icon, window, cx)),
            _ => None,
        };
        let panel = div()
            .debug_selector(|| "project-panel".into())
            .id("project-panel")
            .w(px(580.))
            .max_w(relative(0.96))
            .max_h(relative(0.96))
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
            .cursor(CursorStyle::Arrow)
            // Buttons do not take the keyboard from the field one is in
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.bar_strong)).child(title))
                    .when(editing.is_none(), |s| {
                        s.child(tab("tab-folder", "On This Mac", Source::Folders, cx))
                            .child(tab("tab-ssh", "SSH", Source::Ssh, cx))
                            .when(self.places.is_some(), |s| s.child(tab("tab-create", "Create", Source::Create, cx)))
                    }),
            )
            .child(source)
            .children(details)
            .when(targets.len() > 1 && editing.is_none(), |s| {
                s.child(div().text_size(px(11.)).child("Each gets the name of its folder. Names, colors and icons can be changed later."))
            })
            .children(status)
            .children(self.problem.clone().map(|text| div().debug_selector(|| "problem".into()).text_color(rgb(theme.bar_strong)).child(format!("⚠︎ {text}"))))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .children(editing.map(|project| {
                        button("remove", false)
                            .debug_selector(|| "remove".into())
                            .child("Remove from List…")
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Remove(project.clone()))))
                    }))
                    .child(div().flex_1())
                    .child(button("cancel", false).debug_selector(|| "cancel".into()).child("Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::Closed))))
                    .child(
                        button("submit", ready)
                            .debug_selector(|| "submit".into())
                            .when(!ready, |s| s.opacity(0.4))
                            .child(action)
                            .on_click(cx.listener(|panel, _, _, cx| panel.submit(cx))),
                    ),
            );
        div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(rgba(0x00000066))
            .track_focus(&self.focus)
            // Nothing typed here is meant for the terminal. A click beside the
            // panel does not close it, as that would lose what was typed
            .on_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                match key.key.as_str() {
                    "escape" => cx.emit(PanelEvent::Closed),
                    "enter" => panel.submit(cx),
                    "tab" => panel.step(if key.modifiers.shift { -1 } else { 1 }, window, cx),
                    _ if key.modifiers.platform => return,
                    // The system passes text on to the field only if nobody took the key
                    _ if key.key_char.is_some() && !key.modifiers.control && panel.fields.iter().any(|f| f.focus_handle(cx).is_focused(window)) => return,
                    _ => {}
                }
                cx.stop_propagation();
            }))
            .child(panel)
    }
}

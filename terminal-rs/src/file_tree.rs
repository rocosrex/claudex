//! The files of one project, below it in the sidebar. A folder is read when it
//! is opened, so the size of the project does not matter.

use crate::field::{Field, FieldEvent};
use crate::files::{self, DraggedPath, Entry, Root};
use crate::sidebar::{Ghost, Tooltip};
use crate::{hangul, palette, ssh};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime};

const ROW: Pixels = px(24.);
/// Of one folder; more would make the window slow and nobody looks at them
const MOST: usize = 500;

pub enum TreeEvent {
    /// A name is being typed
    Typing,
    /// The keyboard is no longer wanted here
    Left,
    /// Type this into the terminal
    Insert(String),
}

#[derive(Default)]
struct Listing {
    /// In full. Empty until it was read
    path: String,
    entries: Vec<Entry>,
    modified: Option<SystemTime>,
    problem: Option<SharedString>,
    /// Only the answer to the last question counts
    asked: usize,
    loading: bool,
}

enum Edit {
    Rename(String),
    New { parent: String, folder: bool },
}

struct Editing {
    edit: Edit,
    field: Entity<Field>,
    _events: [Subscription; 2],
}

struct Menu {
    at: Point<Pixels>,
    path: String,
    folder: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Open,
    NewFile,
    NewFolder,
    Insert,
    Copy,
    Reveal,
    Rename,
    Trash,
    Refresh,
    Minor,
}

enum Row {
    Folder { path: String, name: String, open: bool },
    File { path: String, name: String },
    Edit,
    /// Click to read the folder again
    Problem { folder: String, text: SharedString },
    Note(SharedString),
}

pub struct FileTree {
    root: Root,
    /// Is on the screen; else it is not kept up to date
    shown: bool,
    listings: HashMap<String, Listing>,
    open: HashSet<String>,
    /// Clicked last
    selected: Option<String>,
    /// Also hidden files and the like
    minor: bool,
    editing: Option<Editing>,
    menu: Option<Menu>,
    /// What went wrong with a change
    problem: Option<SharedString>,
    asked: usize,
}

impl EventEmitter<TreeEvent> for FileTree {}

impl FileTree {
    pub fn new(root: Root, cx: &mut Context<Self>) -> Self {
        if matches!(root, Root::Here(_)) {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let Ok(watched) = this.read_with(cx, |tree, _| tree.watched()) else { break };
                    if watched.is_empty() {
                        continue;
                    }
                    // A disk may be slow to answer
                    let changed = cx.background_executor().spawn(async move {
                        watched.into_iter().filter(|(path, modified)| files::modified(Path::new(path)) != *modified).map(|(path, _)| path).collect::<Vec<_>>()
                    });
                    let changed = changed.await;
                    let updated = this.update(cx, |tree, cx| changed.into_iter().for_each(|path| tree.load(path, cx)));
                    if updated.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        Self {
            root,
            shown: false,
            listings: HashMap::new(),
            open: HashSet::new(),
            selected: None,
            minor: false,
            editing: None,
            menu: None,
            problem: None,
            asked: 0,
        }
    }

    pub fn root(&self) -> &Root {
        &self.root
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    pub fn show(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        (self.menu, self.editing, self.problem) = (None, None, None);
        if shown {
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Read again whatever can be seen.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(self.root.path(), cx);
        for path in self.visible() {
            self.load(path, cx);
        }
    }

    /// Folders that are open, and so are those they are in.
    fn visible(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut left = vec![self.root.path()];
        while let Some(path) = left.pop() {
            let Some(listing) = self.listings.get(&path) else { continue };
            for entry in listing.entries.iter().filter(|e| e.folder && self.is_listed(e)) {
                let path = files::join(&listing.path, &entry.name);
                if self.open.contains(&path) {
                    found.push(path.clone());
                    left.push(path);
                }
            }
        }
        found
    }

    fn watched(&self) -> Vec<(String, Option<SystemTime>)> {
        if !self.shown {
            return Vec::new();
        }
        let paths = std::iter::once(self.root.path()).chain(self.visible());
        paths.filter_map(|path| self.listings.get(&path).filter(|l| !l.loading).map(|l| (path, l.modified))).collect()
    }

    fn is_listed(&self, entry: &Entry) -> bool {
        self.minor || !files::is_minor(&entry.name)
    }

    fn load(&mut self, path: String, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        let listing = self.listings.entry(path.clone()).or_default();
        (listing.asked, listing.loading) = (asked, true);
        let (root, from) = (self.root.clone(), path.clone());
        let task = cx.background_executor().spawn(async move { root.read(&from) });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |tree, cx| tree.loaded(&path, asked, answer, cx))
        })
        .detach_and_log_err(cx);
        cx.notify();
    }

    fn loaded(&mut self, path: &str, asked: usize, answer: anyhow::Result<files::Folder>, cx: &mut Context<Self>) {
        let Some(listing) = self.listings.get_mut(path).filter(|l| l.asked == asked) else { return };
        *listing = match answer {
            Ok(folder) => Listing { path: folder.path, entries: folder.entries, modified: folder.modified, asked, ..Default::default() },
            Err(error) => {
                let text = if error.is::<ssh::NoKey>() { "Log in in a terminal, then click here".into() } else { format!("{error:#}") };
                // What was there is no longer to be trusted
                Listing { problem: Some(text.into()), asked, ..Default::default() }
            }
        };
        cx.notify();
    }

    fn toggle(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.open.remove(path) {
            self.open.insert(path.into());
            self.load(path.into(), cx);
        }
        cx.notify();
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        rows.extend(self.problem.clone().map(Row::Note));
        self.add_rows(&self.root.path(), &mut rows);
        rows
    }

    fn add_rows(&self, folder: &str, rows: &mut Vec<Row>) {
        let edit = self.editing.as_ref().map(|e| &e.edit);
        if matches!(edit, Some(Edit::New { parent, .. }) if parent == folder) {
            rows.push(Row::Edit);
        }
        let Some(listing) = self.listings.get(folder) else { return };
        if let Some(text) = &listing.problem {
            return rows.push(Row::Problem { folder: folder.into(), text: text.clone() });
        }
        if listing.path.is_empty() {
            return rows.push(Row::Note(if matches!(self.root, Root::There(_)) { "Connecting…" } else { "Loading…" }.into()));
        }
        let mut count = 0;
        for entry in listing.entries.iter().filter(|e| self.is_listed(e)) {
            count += 1;
            if count > MOST {
                continue;
            }
            let path = files::join(&listing.path, &entry.name);
            let open = self.open.contains(&path);
            if matches!(edit, Some(Edit::Rename(edited)) if *edited == path) {
                rows.push(Row::Edit);
            } else if entry.folder {
                rows.push(Row::Folder { path: path.clone(), name: entry.name.clone(), open });
            } else {
                rows.push(Row::File { path: path.clone(), name: entry.name.clone() });
            }
            if entry.folder && open {
                self.add_rows(&path, rows);
            }
        }
        if count > MOST {
            rows.push(Row::Note(format!("{} more not shown", count - MOST).into()));
        } else if count == 0 {
            rows.push(Row::Note("Nothing in here".into()));
        }
    }

    /// Needed before it is drawn, see `view`.
    fn height(&self) -> Pixels {
        ROW * self.rows().len() as f32
    }

    /// Drawn again only after a change, as the window is drawn with every
    /// output of a terminal.
    pub fn view(tree: &Entity<Self>, cx: &App) -> AnyElement {
        if cfg!(test) {
            return tree.clone().into_any_element(); // else its parts are not found
        }
        let style = StyleRefinement::default().w_full().h(tree.read(cx).height()).flex_none();
        tree.clone().cached(style).into_any_element()
    }

    /// The same path as the programs there would say.
    fn full(&self, path: &str) -> String {
        let known = self.listings.get(path).map(|l| l.path.clone()).filter(|p| !p.is_empty());
        known.unwrap_or_else(|| path.into())
    }

    /// For the project itself if there is no path.
    pub fn open_menu(&mut self, target: Option<(String, bool)>, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (path, folder) = target.unwrap_or_else(|| (self.root.path(), true));
        self.selected = Some(path.clone());
        self.menu = Some(Menu { at, path, folder });
        cx.notify();
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Menu { path, folder, .. }) = self.menu.take() else { return };
        self.problem = None;
        cx.notify();
        match action {
            Action::Open => cx.open_with_system(Path::new(&path)),
            Action::NewFile | Action::NewFolder => {
                if folder && path != self.root.path() && !self.open.contains(&path) {
                    self.toggle(&path, cx);
                }
                self.edit(Edit::New { parent: path, folder: action == Action::NewFolder }, "", window, cx);
            }
            Action::Insert => cx.emit(TreeEvent::Insert(self.full(&path))),
            Action::Copy => cx.write_to_clipboard(ClipboardItem::new_string(self.full(&path))),
            Action::Reveal => cx.reveal_path(Path::new(&path)),
            Action::Rename => {
                let name = path.rsplit('/').next().unwrap_or_default().to_string();
                self.edit(Edit::Rename(path), &name, window, cx);
            }
            Action::Trash => {
                let from = path.clone();
                let task = cx.background_executor().spawn(async move { files::trash(Path::new(&from)) });
                cx.spawn(async move |this, cx| {
                    let result = task.await.map(drop);
                    this.update(cx, |tree, cx| tree.changed(&path, result, cx))
                })
                .detach_and_log_err(cx);
            }
            Action::Refresh => self.refresh(cx),
            Action::Minor => {
                self.minor ^= true;
                self.refresh(cx);
            }
        }
    }

    fn edit(&mut self, edit: Edit, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(Field::new);
        field.update(cx, |field, cx| {
            field.set_text(name, cx);
            field.select_all(cx);
        });
        let events = cx.subscribe(&field, |tree, _, event, cx| match event {
            FieldEvent::Entered => {
                tree.finish(cx);
                cx.emit(TreeEvent::Left);
            }
            FieldEvent::Closed => {
                tree.editing = None;
                cx.emit(TreeEvent::Left);
                cx.notify();
            }
            FieldEvent::Changed | FieldEvent::Older | FieldEvent::Newer => {}
        });
        let focus = field.focus_handle(cx);
        // A click elsewhere keeps the name, as in Finder
        let left = cx.on_blur(&focus, window, |tree, _, cx| tree.finish(cx));
        self.editing = Some(Editing { edit, field, _events: [events, left] });
        focus.focus(window, cx);
        cx.emit(TreeEvent::Typing);
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let Some(Editing { edit, field, .. }) = self.editing.take() else { return };
        cx.notify();
        let name = field.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        match edit {
            Edit::New { parent, folder } => {
                let path = files::join(&parent, &name);
                self.selected = Some(path.clone());
                self.changed(&path, files::create(Path::new(&parent), &name, folder), cx);
            }
            Edit::Rename(path) => {
                if hangul::compose(path.rsplit('/').next().unwrap_or_default()) == name {
                    return;
                }
                let result = files::rename(Path::new(&path), &name);
                if let (Ok(()), Some(parent)) = (&result, files::parent(&path)) {
                    // What was open inside of it stays open
                    let new = files::join(parent, &name);
                    let moved = |p: &String| match p.strip_prefix(&path) {
                        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{new}{rest}"),
                        _ => p.clone(),
                    };
                    self.open = self.open.iter().map(moved).collect();
                    self.listings.retain(|p, _| moved(p) == *p);
                    let unread: Vec<_> = self.open.iter().filter(|p| !self.listings.contains_key(*p)).cloned().collect();
                    for path in unread {
                        self.load(path, cx);
                    }
                    self.selected = Some(new);
                }
                self.changed(&path, result, cx);
            }
        }
    }

    fn changed(&mut self, path: &str, result: anyhow::Result<()>, cx: &mut Context<Self>) {
        self.problem = result.err().map(|error| format!("⚠︎ {error:#}").into());
        if let Some(parent) = files::parent(path) {
            self.load(parent.into(), cx);
        }
        cx.notify();
    }

    fn row(&self, index: usize, row: Row, depth: usize, cx: &Context<Self>) -> AnyElement {
        let theme = palette::theme();
        let base = div()
            .id(("file", index))
            .flex_none()
            .h(ROW)
            .pl(px(22. + 13. * depth as f32))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(5.))
            .rounded(px(4.))
            .text_size(px(12.));
        let (path, name, open) = match row {
            Row::Folder { path, name, open } => (path, name, Some(open)),
            Row::File { path, name } => (path, name, None),
            Row::Note(text) => return base.opacity(0.6).child(div().truncate().child(text.clone())).tooltip(move |_, cx| cx.new(|_| Tooltip(text.clone())).into()).into_any_element(),
            Row::Problem { folder, text } => {
                return base
                    .debug_selector(|| "file-problem".into())
                    .hover(|s| s.bg(rgb(theme.bar_hover)))
                    .child(div().truncate().child(format!("⚠︎ {text}")))
                    .tooltip(move |_, cx| cx.new(|_| Tooltip(text.clone())).into())
                    .on_click(cx.listener(move |tree, _, _, cx| tree.load(folder.clone(), cx)))
                    .into_any_element();
            }
            Row::Edit => {
                let field = self.editing.as_ref().map(|e| e.field.clone());
                return base
                    .child(
                        div()
                            .debug_selector(|| "file-name".into())
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(21.))
                            .px(px(4.))
                            .rounded(px(3.))
                            .bg(rgb(theme.background))
                            .text_color(rgb(theme.foreground))
                            .border_1()
                            .border_color(rgb(theme.accent))
                            .children(field),
                    )
                    .into_any_element();
            }
        };
        let label: SharedString = hangul::compose(&name).into_owned().into();
        let ghost = label.clone();
        let (clicked, menu, here) = (path.clone(), path.clone(), matches!(self.root, Root::Here(_)));
        base.debug_selector(|| format!("file:{label}"))
            .when(self.selected.as_ref() == Some(&path), |s| s.bg(rgb(theme.bar_hover)))
            .hover(|s| s.bg(rgb(theme.bar_hover)))
            .when(files::is_minor(&name), |s| s.opacity(0.6))
            .child(div().flex_none().w(px(9.)).text_size(px(9.)).child(match open {
                Some(true) => "▼",
                Some(false) => "▶",
                None => "",
            }))
            .child(div().flex_none().text_size(px(11.)).child(if open.is_some() { "📁" } else { files::icon(&name) }))
            .child(div().flex_1().min_w(px(0.)).truncate().child(label))
            .on_click(cx.listener(move |tree, event: &ClickEvent, _, cx| {
                tree.selected = Some(clicked.clone());
                if open.is_some() {
                    tree.toggle(&clicked, cx);
                } else if event.click_count() == 2 && here {
                    cx.open_with_system(Path::new(&clicked));
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |tree, event: &MouseDownEvent, _, cx| tree.open_menu(Some((menu.clone(), open.is_some())), event.position, cx)),
            )
            .on_drag(DraggedPath(path), move |_, _, _, cx| cx.new(|_| Ghost(ghost.clone())))
            .into_any_element()
    }

    /// How far each row is indented.
    fn depths(&self, rows: &[Row]) -> Vec<usize> {
        let root = self.full(&self.root.path());
        let depth = |path: &str| path.strip_prefix(root.trim_end_matches('/')).map_or(0, |rest| rest.matches('/').count().saturating_sub(1));
        let mut last = 0;
        let depths = rows.iter().map(|row| {
            let (own, next) = match row {
                // Whatever has no path of its own follows an open folder
                Row::Folder { path, open, .. } => (depth(path), depth(path) + usize::from(*open)),
                Row::File { path, .. } => (depth(path), depth(path)),
                Row::Problem { folder, .. } if *folder != self.root.path() => (depth(folder) + 1, last),
                Row::Edit => match self.editing.as_ref().map(|e| &e.edit) {
                    Some(Edit::Rename(path)) => (depth(path), depth(path) + 1),
                    Some(Edit::New { parent, .. }) if *parent != self.root.path() => (depth(parent) + 1, last),
                    _ => (0, last),
                },
                Row::Problem { .. } => (0, last),
                Row::Note(_) => (last, last),
            };
            last = next;
            own
        });
        depths.collect()
    }

    fn menu(&self, menu: &Menu, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = palette::theme();
        let here = matches!(self.root, Root::Here(_));
        let own = menu.path != self.root.path();
        // None is a line
        let items = [
            (!menu.folder && here).then_some((Action::Open, "Open")),
            (menu.folder && here).then_some((Action::NewFile, "New File")),
            (menu.folder && here).then_some((Action::NewFolder, "New Folder")),
            Some((Action::Insert, "Insert Path in Terminal")),
            Some((Action::Copy, "Copy Path")),
            here.then_some((Action::Reveal, "Reveal in Finder")),
            (own && here).then_some((Action::Rename, "Rename")),
            (own && here).then_some((Action::Trash, "Move to Trash")),
            Some((Action::Refresh, "Refresh")),
            Some((Action::Minor, if self.minor { "Leave Out Hidden Files" } else { "Show Hidden Files" })),
        ];
        let items = items.into_iter().flatten().map(|(action, text)| {
            div()
                .id(text)
                .debug_selector(|| format!("menu:{text}"))
                .px(px(10.))
                .py(px(3.))
                .rounded(px(4.))
                .hover(|s| s.bg(rgb(theme.bar_active)).text_color(rgb(theme.bar_strong)))
                // Lines between what makes, uses and changes files
                .when(matches!(action, Action::Refresh), |s| s.mt(px(5.)))
                .when(matches!(action, Action::Insert), |s| s.mt(px(5.)))
                .when(matches!(action, Action::Rename), |s| s.mt(px(5.)))
                .child(text)
                .on_click(cx.listener(move |tree, _, window, cx| tree.act(action, window, cx)))
        });
        let list = div()
            .occlude()
            .p(px(4.))
            .rounded(px(7.))
            .bg(rgb(theme.bar))
            .border_1()
            .border_color(rgb(theme.line))
            .shadow_lg()
            .text_size(px(13.))
            .text_color(rgb(theme.bar_text))
            .on_mouse_down_out(cx.listener(|tree, _, _, cx| {
                tree.menu = None;
                cx.notify();
            }))
            .children(items);
        deferred(anchored().position(menu.at).snap_to_window_with_margin(px(6.)).child(list)).with_priority(1)
    }
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        let depths = self.depths(&rows);
        let rows: Vec<_> = rows.into_iter().zip(depths).enumerate().map(|(index, (row, depth))| self.row(index, row, depth, cx)).collect();
        let menu = self.menu.as_ref().map(|menu| self.menu(menu, cx));
        div().debug_selector(|| "files".into()).w_full().flex().flex_col().children(rows).children(menu)
    }
}

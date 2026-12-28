use claudex_terminal::{mac, notices};
use claudex_terminal::projects::Projects;
use claudex_terminal::terminal::session::{GridSize, Session};
use claudex_terminal::settings::{self, Settings};
use claudex_terminal::state::State;
use claudex_terminal::terminal::tabs::{self, *};
use claudex_terminal::terminal::view::{self, *};
use claudex_terminal::workspace::{self, *};
use gpui::*;
use std::path::PathBuf;

#[derive(Default)]
struct Args {
    command: Option<String>,
    cwd: Option<PathBuf>,
    /// Keep the state here instead of in the default place
    state: Option<PathBuf>,
    settings: Option<PathBuf>,
    /// Read the projects from this database
    projects: Option<PathBuf>,
    #[cfg(feature = "snapshot")]
    snapshot: Option<PathBuf>,
    #[cfg(feature = "snapshot")]
    preedit: Option<String>,
    #[cfg(feature = "snapshot")]
    typed: Option<String>,
    #[cfg(feature = "snapshot")]
    delay_ms: u64,
    #[cfg(feature = "snapshot")]
    extra_tabs: usize,
    #[cfg(feature = "snapshot")]
    splits: usize,
    #[cfg(feature = "snapshot")]
    find: Option<String>,
    #[cfg(feature = "snapshot")]
    close_find: bool,
    #[cfg(feature = "snapshot")]
    show_settings: bool,
    /// Click here before the picture is taken
    #[cfg(feature = "snapshot")]
    click: Vec<String>,
    /// Look for projects in this folder
    #[cfg(feature = "snapshot")]
    add: Vec<PathBuf>,
    /// Typed into whatever has the keyboard, after the clicks
    #[cfg(feature = "snapshot")]
    fields: Vec<String>,
    /// Hold Command with the mouse at x,y
    #[cfg(feature = "snapshot")]
    hover: Option<String>,
    /// Drag from x,y to x,y and hold it there
    #[cfg(feature = "snapshot")]
    drag: Option<String>,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow::anyhow!("{flag} needs a value"));
        match flag.as_str() {
            "-e" | "--command" => args.command = Some(value()?),
            "--cwd" => args.cwd = Some(value()?.into()),
            "--settings" => args.settings = Some(value()?.into()),
            "--projects" => args.projects = Some(value()?.into()),
            #[cfg(feature = "snapshot")]
            "--add" => args.add.push(value()?.into()),
            #[cfg(feature = "snapshot")]
            "--field" => args.fields.push(value()?),
            "--state" => args.state = Some(value()?.into()),
            #[cfg(feature = "snapshot")]
            "--snapshot" => args.snapshot = Some(value()?.into()),
            #[cfg(feature = "snapshot")]
            "--preedit" => args.preedit = Some(value()?),
            // Committed through the input method, one character at a time
            #[cfg(feature = "snapshot")]
            "--type" => args.typed = Some(value()?),
            #[cfg(feature = "snapshot")]
            "--delay" => args.delay_ms = value()?.parse()?,
            #[cfg(feature = "snapshot")]
            "--tabs" => args.extra_tabs = value()?.parse::<usize>()?.saturating_sub(1),
            // Alternately to the right and down
            #[cfg(feature = "snapshot")]
            "--splits" => args.splits = value()?.parse()?,
            #[cfg(feature = "snapshot")]
            "--find" => args.find = Some(value()?),
            #[cfg(feature = "snapshot")]
            "--close-find" => args.close_find = true,
            #[cfg(feature = "snapshot")]
            "--show-settings" => args.show_settings = true,
            #[cfg(feature = "snapshot")]
            "--click" => args.click.push(value()?),
            #[cfg(feature = "snapshot")]
            "--hover" => args.hover = Some(value()?),
            #[cfg(feature = "snapshot")]
            "--drag" => args.drag = Some(value()?),
            other => anyhow::bail!("unknown option {other}\nusage: claudex-terminal [-e COMMAND] [--cwd DIR] [--state FILE] [--settings FILE] [--projects FILE]"),
        }
    }
    Ok(args)
}

fn main() -> anyhow::Result<()> {
    let args = parse_args()?;
    // Started for something specific: neither restore nor replace the usual tabs
    let specific = args.command.is_some() || args.cwd.is_some();
    #[cfg(feature = "snapshot")]
    let specific = specific || args.snapshot.is_some();
    let settings = args.settings.clone().or_else(Settings::default_path);
    #[cfg(feature = "snapshot")]
    let settings = settings.filter(|_| args.snapshot.is_none() || args.settings.is_some());
    let projects = match &args.projects {
        Some(source) => Some(Projects::new(source.clone(), source.with_extension("copy.db"))),
        None => Projects::default_places(),
    };
    #[cfg(feature = "snapshot")]
    let projects = projects.filter(|_| args.snapshot.is_none() || args.projects.is_some());
    let store = args.state.clone().or_else(|| if specific { None } else { State::default_path() });
    let saved = store.as_deref().and_then(State::load);
    let cwd = args.cwd.clone().or_else(|| saved.as_ref()?.tabs.first()?.panes[0].directory());
    let messages = notices::listen().inspect_err(|error| eprintln!("no notifications: {error:#}")).ok();
    let first = Session::spawn(args.command.clone(), cwd, GridSize { cols: 100, rows: 30 })?;

    gpui_platform::application().run(move |cx: &mut App| {
        settings::init(settings, cx);
        view::bind_keys(cx);
        tabs::bind_keys(cx);
        workspace::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.set_menus([
            Menu::new("Claudex Terminal").items([
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit Claudex Terminal", Quit)]),
            Menu::new("Shell").items([
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("New Project…", NewProject),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
                MenuItem::separator(),
                MenuItem::action("Close", Close),
            ]),
            Menu::new("Edit").items([
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::action("Select All", SelectAll),
                MenuItem::separator(),
                MenuItem::action("Clear", ClearScrollback),
                MenuItem::separator(),
                MenuItem::action("Find…", Find),
                MenuItem::action("Find Next", FindNewer),
                MenuItem::action("Find Previous", FindOlder),
            ]),
            Menu::new("View").items([
                MenuItem::action("Show or Hide Projects", ToggleSidebar),
                MenuItem::action("Find Project…", FindProject),
                MenuItem::action("Show or Hide Files", ToggleFiles),
                MenuItem::action("Show or Hide Terminals", ToggleTerminals),
                MenuItem::action("Always on Top", ToggleOnTop),
                MenuItem::separator(),
                MenuItem::action("Bigger", FontLarger),
                MenuItem::action("Smaller", FontSmaller),
                MenuItem::action("Default Size", FontReset),
            ]),
            Menu::new("Window").items([
                MenuItem::action("Show Next Tab", NextTab),
                MenuItem::action("Show Previous Tab", PreviousTab),
                MenuItem::separator(),
                MenuItem::action("Select Pane on Left", FocusLeft),
                MenuItem::action("Select Pane on Right", FocusRight),
                MenuItem::action("Select Pane Above", FocusUp),
                MenuItem::action("Select Pane Below", FocusDown),
            ]),
        ]);

        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1080.), px(640.)), cx))),
            ..mac::without_title_bar()
        };
        if let Some(window) = saved.as_ref().and_then(|s| s.window.as_ref()) {
            window.apply(&mut options, cx);
        }
        let opening = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(first, Session::spawn, window, cx);
                if let Some(projects) = projects {
                    workspace.show_projects(projects, window, cx);
                }
                if let Some(saved) = &saved {
                    workspace.restore(saved, window, cx);
                }
                if let Some(path) = store {
                    workspace.save_to(path);
                }
                if let Some(messages) = messages {
                    workspace.listen(messages, window, cx);
                }
                workspace
            })
        });
        cx.spawn(async move |cx| {
            let window = opening.await?;
            #[cfg(feature = "snapshot")]
            if let Some(path) = args.snapshot.clone() {
                return snapshot(window, path, args, cx).await;
            }
            let _ = window;
            cx.update(|cx| cx.activate(true));
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}

#[cfg(feature = "snapshot")]
async fn snapshot(window: WindowHandle<Workspace>, path: PathBuf, args: Args, cx: &mut AsyncApp) -> anyhow::Result<()> {
    use claudex_terminal::terminal::tree::Axis;
    use std::time::Duration;
    let Args { typed, preedit, delay_ms, extra_tabs, splits, find, close_find, show_settings, click, hover, drag, add, fields, .. } = args;
    let executor = cx.background_executor().clone();
    let wait = |ms| executor.timer(Duration::from_millis(ms));
    wait(300).await;
    for _ in 0..extra_tabs {
        window.update(cx, |w, window, cx| w.tabs().clone().update(cx, |tabs, cx| tabs.new_tab(window, cx)))?;
    }
    for i in 0..splits {
        let axis = if i % 2 == 0 { Axis::Horizontal } else { Axis::Vertical };
        window.update(cx, |w, window, cx| w.tabs().clone().update(cx, |tabs, cx| tabs.split(axis, window, cx)))?;
        wait(500).await;
    }
    wait(delay_ms.max(300)).await;
    let terminal = window.update(cx, |w, _, cx| w.tabs().read(cx).active().clone())?;
    for c in typed.iter().flat_map(|t| t.chars()) {
        window.update(cx, |_, window, cx| terminal.update(cx, |view, cx| view.replace_text_in_range(None, &c.to_string(), window, cx)))?;
        wait(15).await;
    }
    if typed.is_some() {
        wait(1200).await;
    }
    if let Some(text) = preedit {
        window.update(cx, |_, window, cx| terminal.update(cx, |view, cx| view.replace_and_mark_text_in_range(None, &text, None, window, cx)))?;
        wait(300).await;
    }
    if let Some(text) = find {
        window.update(cx, |_, window, cx| terminal.update(cx, |view, cx| view.find(&text, window, cx)))?;
        wait(3000).await;
        if close_find {
            window.update(cx, |_, window, cx| terminal.update(cx, |view, cx| view.close_search(window, cx)))?;
            wait(1500).await;
        }
    }
    for click in &click {
        // "right" in front of it for the other button
        let (button, at) = click.strip_prefix("right").map_or((MouseButton::Left, click.as_str()), |at| (MouseButton::Right, at));
        let (x, y) = at.split_once(',').ok_or_else(|| anyhow::anyhow!("--click needs x,y"))?;
        let (position, modifiers) = (point(px(x.parse()?), px(y.parse()?)), Modifiers::default());
        window.update(cx, |_, window, cx| {
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, modifiers, pressed_button: None }), cx);
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { position, modifiers, button, click_count: 1, first_mouse: false }), cx);
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { position, modifiers, button, click_count: 1 }), cx);
        })?;
        wait(delay_ms.max(300)).await;
    }
    if !add.is_empty() {
        window.update(cx, |w, window, cx| w.add_folders(add, window, cx))?;
        wait(delay_ms.max(300)).await;
    }
    for text in fields {
        // The keys must live as long as the app
        for keys in text.leak().split(' ') {
            let keystroke = Keystroke::parse(keys)?;
            // Not through the workspace: a key may draw the window at once, and
            // the workspace cannot be drawn while it is being updated
            AnyWindowHandle::from(window).update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx))?;
            wait(30).await;
        }
        wait(delay_ms.max(300)).await;
    }
    if show_settings {
        window.update(cx, |w, window, cx| w.toggle_settings(window, cx))?;
        wait(2000).await;
    }
    if let Some(drag) = drag {
        let at: Vec<f32> = drag.split(',').map(str::parse).collect::<Result<_, _>>()?;
        let [x, y, to_x, to_y] = at[..] else { anyhow::bail!("--drag needs x,y,x,y") };
        let (start, modifiers, button) = (point(px(x), px(y)), Modifiers::default(), MouseButton::Left);
        window.update(cx, |_, window, cx| {
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: start, modifiers, pressed_button: None }), cx);
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { position: start, modifiers, button, click_count: 1, first_mouse: false }), cx);
        })?;
        for position in [start + point(px(0.), px(8.)), point(px(to_x), px(to_y))] {
            window.update(cx, |_, window, cx| window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, modifiers, pressed_button: Some(button) }), cx))?;
            wait(200).await;
        }
    }
    if let Some((x, y)) = hover.as_deref().and_then(|h| h.split_once(',')) {
        let position = point(px(x.parse()?), px(y.parse()?));
        let modifiers = Modifiers { platform: true, ..Default::default() };
        window.update(cx, |_, window, cx| {
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, modifiers, pressed_button: None }), cx);
        })?;
        wait(300).await;
    }
    let result = window.update(cx, |_, window, _| window.render_to_image())?.and_then(|image| Ok(image.save(&path)?));
    if let Err(error) = &result {
        eprintln!("snapshot failed: {error:#}");
    }
    cx.update(|cx| cx.quit());
    result
}

use claudex_terminal::session::{GridSize, Session};
use claudex_terminal::view::{self, *};
use gpui::*;
use std::path::PathBuf;

#[derive(Default)]
struct Args {
    command: Option<String>,
    cwd: Option<PathBuf>,
    #[cfg(feature = "snapshot")]
    snapshot: Option<PathBuf>,
    #[cfg(feature = "snapshot")]
    preedit: Option<String>,
    #[cfg(feature = "snapshot")]
    typed: Option<String>,
    #[cfg(feature = "snapshot")]
    delay_ms: u64,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow::anyhow!("{flag} needs a value"));
        match flag.as_str() {
            "-e" | "--command" => args.command = Some(value()?),
            "--cwd" => args.cwd = Some(value()?.into()),
            #[cfg(feature = "snapshot")]
            "--snapshot" => args.snapshot = Some(value()?.into()),
            #[cfg(feature = "snapshot")]
            "--preedit" => args.preedit = Some(value()?),
            // Committed through the input method, one character at a time
            #[cfg(feature = "snapshot")]
            "--type" => args.typed = Some(value()?),
            #[cfg(feature = "snapshot")]
            "--delay" => args.delay_ms = value()?.parse()?,
            other => anyhow::bail!("unknown option {other}\nusage: claudex-terminal [-e COMMAND] [--cwd DIR]"),
        }
    }
    Ok(args)
}

fn main() -> anyhow::Result<()> {
    let args = parse_args()?;
    let (session, events) = Session::spawn(args.command.clone(), args.cwd.clone(), GridSize { cols: 100, rows: 30 })?;

    gpui_platform::application().run(move |cx: &mut App| {
        view::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.set_menus([
            Menu::new("Claudex Terminal").items([MenuItem::action("Quit Claudex Terminal", Quit)]),
            Menu::new("Edit").items([
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::action("Select All", SelectAll),
                MenuItem::separator(),
                MenuItem::action("Clear", ClearScrollback),
            ]),
            Menu::new("View").items([
                MenuItem::action("Bigger", FontLarger),
                MenuItem::action("Smaller", FontSmaller),
                MenuItem::action("Default Size", FontReset),
            ]),
        ]);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(860.), px(560.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("Claudex Terminal".into()), ..Default::default() }),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| cx.new(|cx| TerminalView::new(session, events, window, cx)));
        cx.spawn(async move |cx| {
            let window = opening.await?;
            #[cfg(feature = "snapshot")]
            if let Some(path) = args.snapshot {
                return snapshot(window, path, args.typed, args.preedit, args.delay_ms, cx).await;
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
async fn snapshot(window: WindowHandle<TerminalView>, path: PathBuf, typed: Option<String>, preedit: Option<String>, delay_ms: u64, cx: &mut AsyncApp) -> anyhow::Result<()> {
    use std::time::Duration;
    let executor = cx.background_executor().clone();
    let wait = |ms| executor.timer(Duration::from_millis(ms));
    wait(delay_ms.max(300)).await;
    for c in typed.iter().flat_map(|t| t.chars()) {
        window.update(cx, |view, window, cx| view.replace_text_in_range(None, &c.to_string(), window, cx))?;
        wait(15).await;
    }
    if typed.is_some() {
        wait(1200).await;
    }
    if let Some(text) = preedit {
        window.update(cx, |view, window, cx| view.replace_and_mark_text_in_range(None, &text, None, window, cx))?;
        wait(300).await;
    }
    let result = window.update(cx, |_, window, _| window.render_to_image())?.and_then(|image| Ok(image.save(&path)?));
    if let Err(error) = &result {
        eprintln!("snapshot failed: {error:#}");
    }
    cx.update(|cx| cx.quit());
    result
}

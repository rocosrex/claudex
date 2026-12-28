# Claudex in Rust

Claudex rebuilt as a native macOS app with [GPUI](https://crates.io/crates/gpui)
and [alacritty_terminal](https://crates.io/crates/alacritty_terminal). No web
view. It is independent of the Electron app in the parent folder, and for now
still called "Claudex Terminal".

The window (`workspace.rs`) goes from project to project. Each is a space of
its own; so far it holds the project's terminals (`terminal/`). Todos, notes
and the rest will go beside them.

```bash
./bundle.sh                            # build "target/Claudex Terminal.app"
./bundle.sh install                    # and put it in /Applications
cargo run --release                    # login shell
cargo run --release -- -e claude --cwd ~/some/project
cargo test --features snapshot         # Hangul, input method, selection, keys
```

Render to a PNG without touching the screen (needs `--features snapshot`):

```bash
cargo run --features snapshot -- -e claude --snapshot out.png --delay 8000 --type "안녕" --preedit "한"
```

## Projects

The sidebar lists the projects of the Claudex app (`projects.rs`, `sidebar.rs`).
A click puts the project on the screen with its own tabs, or opens a terminal in
its folder; "Claude" also runs Claude Code there. "General" is for terminals
that belong to no project. ⌘P finds a project, ⌘B hides the sidebar.
Drag its edge to change the width; a double click there resets it.

The buttons at the top of the sidebar hide the terminals (⇧⌘B), which makes the
window as narrow as the sidebar, and keep the window above those of other apps
(`mac.rs`). Hidden programs keep running and do not notice. Going to a project
shows the terminals again.

Programs keep running while another project is on the screen. A small dot marks
projects with terminals, a larger coloured one those where the bell rang.
Closing the last tab of a project goes back to the previous one, and after the
very last one "General" gets a new terminal. Only ⌘Q and closing the window quit
the app, and both ask first. Quitting closes the terminals; programs that go on
regardless (`nohup`, some `&` jobs) are then listed, to be stopped or left alone.

The + next to "PROJECTS" (⌘N) adds projects (`project_panel.rs`):

- On This Mac: choose one or more folders, or drop them on the sidebar. If a
  folder is not a project itself, the projects inside of it are found, up to
  four levels down (`scan.rs`), and can be added together.
- SSH: pick a name from `~/.ssh/config` or enter a host, look through the
  folders there and check one or more (`ssh.rs`). Every terminal of such a
  project connects by itself, starts in its folder and runs the start command.
  Passwords are asked for in the terminal and never kept. If the connection
  fails, the terminal stays and Return tries again. SSH terminals are not
  connected to again when the app starts.
- Create: makes a new folder by the rules of `~/Rocos` (`create.rs`), then adds
  it: `clients/YYYY-client-project`, `internal/name` or `study/name`, with their
  usual folders and `STATUS.md` or `README.md`. `_biz` and `_data` are links to
  the external disk, which must be connected for them. Internal projects become
  a Git repository unless unchecked. Only there if `~/Rocos` is.

"Edit" on a project changes or removes it; files are never touched. This works
for projects added here. Those of the Claudex app are changed there.

The database of the Claudex app is only read. A copy is taken to `claudex.db`
next to the state below whenever this window comes to the front and something
changed; `--projects FILE` reads another database. Projects added here are in
`projects.db` beside it, with the same columns. Projects whose folder is gone
are left out of the list until it is back.

The arrow in front of a project shows its files (`file_tree.rs`; ⇧⌘E for the
project on the screen). Folders are read when they are opened (`files.rs`) and
follow changes by other programs, except over SSH, where "Refresh" does it. A
double click opens a file in its app. Drag a file into a terminal, also from
Finder, to type its path. The right button has the rest: new files and folders,
renaming, the Trash. Files on other computers are only listed.

All terminals and lists of one computer share one SSH connection
(`~/.ssh/cdx-…`), which stays for two minutes after the last one is closed. So
the files of a computer that wants a password can be listed as soon as one has
logged in in a terminal.

Drag projects to put them in another order. It is kept in `projects.db`, so the
order in the Claudex app stays as it is. New projects appear at the top.

## Top row

There is no title bar. The buttons of the window are in the sidebar, or above
the terminal while the sidebar is hidden. The row above the terminals shows the
project, the folder of its terminal and what runs there. Drag either to move the
window, or double-click it to zoom (`mac.rs`).

## Notifications

"Notify" in the settings (⌘,) adds hooks to `~/.claude/settings.json`
(`claude_hooks.rs`), and "Off" removes them; the rest of the file stays, with a
copy in `settings.json.claudex-backup`. From then on Claude Code tells the app
when it is done or waits for an answer (`notices.rs`):

- A card at the top right, for up to four terminals. A click leads to the
  terminal. "Done" goes after eight seconds, a question stays until it is seen.
- 💬 or ❓ at the name of the project, which blinks: three times when Claude is
  done, and all the time while it waits.
- The number of these terminals on the icon in the Dock.

There is none for the terminal on the screen while the window is in front. It
ends when that terminal is looked at, or Claude goes on.

The hooks do nothing in other terminals: they need `CLAUDEX_TERMINAL`, the path
of a socket, which only terminals of this app have. An app started from one of
them inherits it, but not the terminal itself, which is how the app tells them
apart. `claude -p` and Claude on other computers send nothing.

## Tabs and panes

| Keys | Action |
|---|---|
| ⌘T | New tab in the current folder, next to the current tab |
| ⌘D / ⌘⇧D | Split to the right / down |
| ⌘⌥ arrows | Go to the pane in that direction |
| ⌘W / ⌘⇧W | Close the pane, or the tab if it is the only one / the window |
| ⌃Tab, ⌘⇧] / ⌃⇧Tab, ⌘⇧[ | Next / previous tab |
| ⌘1–⌘8, ⌘9 | Go to that tab, the last tab |

The bar appears with the second tab. A title shows the folder and the program
running there (`terminal/tabs.rs`, `terminal/process.rs`); a dot means that a background tab rang
the bell. Drag a tab to move it. Drag the line between panes to resize them (`terminal/tree.rs`). Closing a
pane, a tab or the window asks first if a program is still running.

## Links

Hold ⌘ to see the link under the mouse and where it leads, and click to open
it. Only web and mail addresses are opened (`terminal/links.rs`).

## Settings

⌘, opens theme, fonts, text size and the number of lines kept (`settings.rs`,
`settings_panel.rs`). Changes apply at once and are kept in `settings.json`
next to the state below; `--settings FILE` uses another file. The fonts default
to Menlo and Apple SD Gothic Neo; D2Coding also works well.

## Restoring

Tabs, panes, folders, font sizes and the window's place come back when the app
opens again (`state.rs`); programs are not restarted. The state is kept in
`~/Library/Application Support/Claudex Terminal/state.json`. With `-e` or
`--cwd` it is neither used nor changed, unless `--state FILE` is given.

## Search

⌘F searches the output and its history. Return, ↑ or ⌘⇧G goes to the older
match; ⇧Return, ↓ or ⌘G to the newer one; Esc closes. Case is ignored, and
decomposed file names are found too (`terminal/search.rs`, `field.rs`).
Full-screen programs such as vim keep their history to themselves, so there
only the visible screen can be searched. In Claude Code, ⌘F opens its
transcript and has it written to the terminal, so the whole conversation is
searched; Esc returns to the prompt (`terminal/transcript.rs`).

## Hangul

- Every syllable owns exactly two columns and is shaped on its own, so nothing
  after it drifts (`terminal/frame.rs`).
- Decomposed text (NFD, e.g. macOS file names) is composed for display, copy
  and paste (`hangul.rs`).
- Text being composed is drawn underlined at the caret and reaches the program
  only once macOS commits it (`terminal/view.rs`, `EntityInputHandler`).
- Ctrl shortcuts work with the Korean input source active (`terminal/keys.rs`).
- A UTF-8 locale is set when the app is opened from Finder (`terminal/session.rs`).


## Not done yet

Cursor blinking.
While composing in the middle of a line, the character under the caret is
covered until the syllable is committed.

## Icon

`assets/icon.svg` is the source, also of the logo in the sidebar. After a
change, make `assets/icon.icns` again (needs `brew install librsvg`):

```sh
d=$(mktemp -d)/icon.iconset; mkdir "$d"
for n in 16 32 128 256 512; do
  rsvg-convert -w $n assets/icon.svg -o "$d/icon_${n}x$n.png"
  rsvg-convert -w $((n * 2)) assets/icon.svg -o "$d/icon_${n}x$n@2x.png"
done
iconutil -c icns "$d" -o assets/icon.icns
```

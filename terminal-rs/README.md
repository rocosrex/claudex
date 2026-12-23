# Claudex Terminal (Rust prototype)

A native macOS terminal built with [GPUI](https://crates.io/crates/gpui) and
[alacritty_terminal](https://crates.io/crates/alacritty_terminal). No web view.
It is independent of the Electron app in the parent folder.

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
running there (`tabs.rs`, `process.rs`); a dot means that a background tab rang
the bell. Drag the line between panes to resize them (`tree.rs`). Closing a
pane, a tab or the window asks first if a program is still running.

## Links

Hold ⌘ to see the link under the mouse and where it leads, and click to open
it. Only web and mail addresses are opened (`links.rs`).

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
decomposed file names are found too (`search.rs`, `field.rs`).
Full-screen programs such as vim keep their history to themselves, so there
only the visible screen can be searched. In Claude Code, ⌘F opens its
transcript and has it written to the terminal, so the whole conversation is
searched; Esc returns to the prompt (`transcript.rs`).

## Hangul

- Every syllable owns exactly two columns and is shaped on its own, so nothing
  after it drifts (`frame.rs`).
- Decomposed text (NFD, e.g. macOS file names) is composed for display, copy
  and paste (`hangul.rs`).
- Text being composed is drawn underlined at the caret and reaches the program
  only once macOS commits it (`view.rs`, `EntityInputHandler`).
- Ctrl shortcuts work with the Korean input source active (`keys.rs`).
- A UTF-8 locale is set when the app is opened from Finder (`session.rs`).


## Not done yet

Reordering tabs by dragging, cursor blinking, SSH.
While composing in the middle of a line, the character under the caret is
covered until the syllable is committed.

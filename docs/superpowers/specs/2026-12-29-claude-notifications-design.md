# Notifications from Claude Code (terminal-rs)

## Goal
With Claude running in several projects, see at once which one is done or has a
question, and get there with one click.

## Decision
Hooks in the user's `~/.claude/settings.json`, added only by a switch in the
settings of the app. Rejected:
- `claude --settings` from the "Claude" button: nothing for `claude` typed by hand.
- Reading the title of the terminal: cannot tell a question from an answer, and
  is not documented.

## Path of a message
1. A hook runs `nc` with its JSON input to the socket in `CLAUDEX_TERMINAL`.
   Without the variable it ends at once.
2. The app asks the system for the sender, and goes up its parents to the first
   one with a terminal: Claude Code itself, as hooks have none.
3. That terminal is compared with those of the app. One inside another app, such
   as an editor started here, matches none and is ignored. So is `claude -p`.

| Hook | Meaning |
|---|---|
| `PermissionRequest`, `PreToolUse` for `AskUserQuestion` and `ExitPlanMode` | asks |
| `Stop`, `StopFailure` | done |
| `UserPromptSubmit`, `SessionEnd` | goes on, or gone: the notice ends |

`Notification` is not used: it came six seconds later than `PermissionRequest`.

What is received is an `Event` that knows nothing of Claude, so other agents can
be added beside `notices::claude`.

## Safety
- The file is changed only by the switch, keeps its order, permissions and link,
  and a copy is made. A file that is not understood is left alone.
- The socket is only for this user. Text from it is shown, never run.

## Out of scope
Claude on other computers (needs hooks there), the notification centre of macOS,
sounds, a history of notices.

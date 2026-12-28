# Creating projects by the Rocos folder rules (terminal-rs)

## Goal
The New Project panel can create a project folder laid out by the rules in
`~/Rocos/_docs/folder-structure/`, then list and open it.

## Decision
The layout and the templates live in the app (`terminal-rs/src/create.rs`).
Running `~/Rocos/_scripts/new-*-project.sh` was rejected: those scripts will be
deleted. Nothing in the app refers to them. If the rules change, change `create.rs`.

## Panel
A third source, "Create", beside "On This Mac" and "SSH". It is shown only when
`~/Rocos` is a folder.

| Kind | Fields | Folder |
|---|---|---|
| Client | year (this year), client, project | `clients/YYYY-client-project` |
| Internal | name, `_data` (off), git (on) | `internal/name` |
| Study | name, `_data` (off), git (off) | `study/name` |

The panel shows the path that will be created, or what is missing. Color and
icon are chosen as usual. The project is listed under its folder name.

## What is created
- Client: `STATUS.md`; `_biz/{proposals,contracts,invoices,correspondence,deliverables}`
  and `_data/{raw,processed,results,README.md}` on the vault, linked from the project.
- Internal: `docs/planning`, `docs/specs`, `STATUS.md`; optional `_data/{raw,processed,results}`.
- Study: `notes`, `examples`, `references`, `README.md`; optional `_data/{dataset,output}`.
- The vault is `/Volumes/RocosBlaze/Rocos`; its folders mirror those in `~/Rocos`.
- git: `git init -b main`, no commit. With `_data` too, `.gitignore` gets `_data`:
  the global rule `_data/` does not match a link.

## Safety
- Names must not be empty, contain `/`, `:` or control characters, or start with `.`, `-` or `_`.
- An existing project folder is never touched.
- A missing vault is reported before anything is created.
- If a later step fails, the new project folder is removed again. The vault is
  left alone, and files already there are kept.
- Errors appear in the panel, which keeps what was typed.
- If only listing the project fails, trying again does not create it twice.

## Out of scope
`content/`, `engagements/`, adding `_data` to an existing project, cloning.

## Tests
Unit tests for names, layouts, conflicts, a missing vault and rollback, and a UI
test of the panel. All use temporary folders for both `~/Rocos` and the vault.

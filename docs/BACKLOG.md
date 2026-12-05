# Backlog

Requests not yet scheduled into a milestone. Move an item to "Done" (with its commit) when it lands.

## Open

- Terminal mode, later polish: `stux rm` warns while a job runs in the shell (e.g. a dev
  server); a `"both"` default mode; a popup shell (`<leader> T`).

- M2 candidates (from SPEC §13): spec viewer, working/idle/input status via hooks,
  `stux resume`/`kill`, `stux doctor`.

## Done

- Vim copy mode (2026-12-05): `<leader> [` then `v`/`V`/`C-v` select, `y` yanks to the system
  clipboard, `<leader> ]` pastes.

- Terminal mode (2026-12-05). A session window holds up to two panes, `claude` and `shell`
  (pane option `@stux_role`), with one zoomed at a time. `@stux_id` stays on the window.
  - Keys: `<leader> t` shell, `c` claude, `o` toggle, `z` side by side.
  - Defaults: new sessions start with a shell (`default_mode = "shell"`).
  - `stux new --shell|--claude`; `--prompt`/`--resume` imply claude.
  - Board: `n` / `N` pick the mode, `t` opens the shell, `r` starts or resumes Claude.
  - Status: a `shell` status, and a `$` tab marker.

- Vim-style counts for navigation (2026-12-05): `N` before a movement key repeats it — on the
  board (`3l`, `2j`, `4w`, …) and between tabs (`<leader> 3 l`, `<leader> 2 h`).

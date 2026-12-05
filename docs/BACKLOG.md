# Backlog

Requests not yet scheduled into a milestone. Move an item to "Done" (with its commit) when it lands.

## Open

- **Terminal mode (next).** A session window holds up to two panes, `claude` and `shell`
  (pane option `@stux_role`), with one zoomed at a time. `@stux_id` stays on the window, so
  tabs, counts and `ls` keep working.
  - Keys: `<leader> t` shell, `<leader> c` claude, `<leader> o` toggle (like vim's `C-^`). Each
    one creates its pane if it is missing.
  - Defaults: `default_mode = "shell"` in config.toml. `stux new --shell|--claude` overrides it,
    and `--prompt`/`--resume` imply claude. On the board, `n` uses the default and `N` the other mode.
  - Status: a new `shell` status. The tab gets a `$` marker. `stux rm` warns while a shell job
    is running.
  - First increment: role panes, `_shell`, the t/c/o keys, `default_mode` and the flags, the
    `shell` status.

- M2 candidates (from SPEC §13): spec viewer, working/idle/input status via hooks,
  `stux resume`/`kill`, `stux doctor`.

## Done

- Vim-style counts for navigation (2026-12-05): `N` before a movement key repeats it — on the
  board (`3l`, `2j`, `4w`, …) and between tabs (`<leader> 3 l`, `<leader> 2 h`).

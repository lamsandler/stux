# stux — Spec v1.0

> A small terminal front-end for running many Claude Code sessions, each on its own
> git worktree, with a vim-driven board and a one-key spec viewer.

Status: design spec, implemented through M1 plus terminal and copy mode. For current behaviour see [USAGE.md](USAGE.md).
Target env: macOS / Linux, tmux ≥ 3.2 (dev box: tmux 3.6b), Claude Code CLI 2.1.x, git ≥ 2.20, Rust 1.96 / edition 2024.

```sh
cargo install --path .
cd myrepo && stux new fix-login --prompt "fix the login redirect"
C-] b      # board
```

---

## 1. Overview

### Goals
1. **One command → new Claude session on a new git worktree** of the repo you're in (`stux new`).
2. **Orchestrator v1**: a Claude session that can spawn child worker sessions through the `stux` CLI.
3. **Terminal-native, vim keybindings** for moving between sessions.
4. **Sessions embedded like tmux panes**: full-fidelity Claude TUI, detach/reattach, survive closing the terminal.
5. **Board**: grid of all sessions with live previews; `hjkl` to move, `Enter` to jump in.
6. **Spec viewer**: one key to open the worktree's spec/markdown file.

### Non-goals (v1)
- Writing our own terminal emulator.
- Windows, remote/SSH hosts, Claude cloud sessions.
- Auto-merging branches, PR creation, cost/token tracking.
- Nested orchestration (orchestrators spawning orchestrators).
- Auto-accepting Claude's workspace-trust dialog.
- A general tmux replacement or an nvim plugin.

---

## 2. Architecture

### 2.1 Alternatives considered

| | (a) nvim plugin | (b) tmux config + shell scripts | (c) Rust binary, own PTY + emulator | **(d) Hybrid: Rust binary drives a private tmux server** |
|---|---|---|---|---|
| Embedding engine | nvim `:terminal` (libvterm) | tmux | `portable-pty` + `vt100`/`alacritty_terminal` + `tui-term` | tmux |
| Claude TUI fidelity (alt-screen, mouse, bracketed paste, true color, wide chars) | Good, but `<Esc>` / `<C-\><C-n>` clash with Claude's own Esc usage | Excellent | **Risky**: `vt100` has gaps; we own every rendering bug | Excellent |
| Detach / survive terminal close | No (sessions die with nvim) | Yes | Needs our own daemon + client protocol | Yes (tmux server) |
| Scrollback / copy mode | nvim buffer | tmux copy-mode | Must build | tmux copy-mode |
| Board grid with live previews | Fiddly window layouts | Only `choose-tree` (list + 1 preview) | Natural | ratatui TUI using `tmux capture-pane -p -e` |
| State / worktree / orchestrator logic | Lua | Bash, gets messy fast | Rust | Rust |
| Ties user to an editor | Yes | No | No | No |
| Effort to MVP | Medium | Low (low ceiling) | **High** (weeks) | **Low–medium** |
| Runtime deps | nvim | tmux | none | tmux |

Prior art in Claude Code (verified in `claude --help`): `claude -w/--worktree [name] --tmux` and `claude --bg` / `agents` / `attach`. They give no grid board, no parent/child orchestration and no control over naming or location, so stux composes plain primitives instead.

### 2.2 Decision: (d) Hybrid

- **tmux is the embedding engine.** Each Claude session is a window in one tmux session `stux` on a private server: `tmux -L stux -f $STUX_HOME/tmux.conf`. This is isolated from the user's own tmux.
- **`stux` is the controller.** It handles the CLI, state, git worktrees and Claude launch, and runs a ratatui **board** inside a dedicated tmux window.
- **Focus view is the native tmux window.** Claude's output is never re-rendered by stux, so there is no fidelity risk.
- **User text never touches the tmux command line.** tmux only ever runs `stux _run <id>`, a shim that runs claude as its child and shows an exit menu when it ends (§7).

```
terminal ── tmux client (-L stux) ── tmux server "stux"
                                      └─ session "stux"
                                          ├─ window @stux_board → `stux _board` (ratatui)
                                          ├─ window "fix-login" → `stux _run a3f9` ─spawn→ claude (cwd = worktree)
                                          └─ …
stux CLI (user, or Claude's Bash tool) ── $STUX_HOME/state.json (file lock)
                                       └─ `tmux -L stux …`, `git worktree …`
claude hooks ── `stux hook <event>` ── $STUX_HOME/status/<id> (no global lock)
```

---

## 3. Data model

There are three concepts:

| Concept | Meaning |
|---|---|
| **Project** | A git repo known to stux. It is registered automatically the first time `stux new` runs inside it. |
| **Session** | One Claude process in one tmux window, in exactly one worktree, on one branch. It may have a `parent` session. |
| **Orchestrator** | A session with `orchestrator = true`. An "effort" is simply an orchestrator plus its children. |

```rust
// state/model.rs
struct State   { version: u32, projects: Vec<Project>, sessions: Vec<Session> }

struct Project { name: String /*dir basename, deduped*/, repo: PathBuf, base_branch: String }

struct Session {
    id: String,              // short random, e.g. "a3f9"
    name: String,            // slug, unique per project; also the branch suffix
    project: String,
    parent: Option<String>,  // session id of the orchestrator that spawned it
    orchestrator: bool,
    claude_session: Uuid,    // passed as --session-id; used for --resume
    worktree: PathBuf,
    branch: String,          // "stux/<name>"
    base: String,            // ref it forked from
    prompt: Option<String>,  // initial prompt; kept forever (fresh relaunch reuses it)
    started: bool,           // set by the UserPromptSubmit hook: a transcript exists, so resume is possible
    done: Option<String>,    // summary from `stux done`; None = not done
    // no window id: tmux reuses ids across restarts; the window is found by its @stux_id option (§7.1)
    created_at: u64,         // unix seconds
}
```

**Live status** is derived, never stored in `state.json`:

| Source | Shown as |
|---|---|
| no window has `@stux_id = <id>` | `detached` (resumable) |
| `#{pane_dead}` = 1 | `exited` |
| no `status/<id>` file yet **and** `capture-pane` contains `Accessing workspace` | `trust?` (waiting for the human, §8) |
| `$STUX_HOME/status/<id>` (written by hooks, M2) | `working` / `idle` / `input!` |
| `done` is `Some` | `done` badge, shown alongside the live status |

---

## 4. State storage

```
~/.stux/                     # $STUX_HOME
  config.toml                # optional user config
  state.json                 # projects + sessions
  state.lock                 # advisory lock
  tmux.conf                  # regenerated on every `stux` start
  sessions/<id>/prompt.md    # rendered appended-system-prompt (written by `_run`)
  status/<id>                # one line: working|idle|input + unix ts (written by hooks)
  worktrees/<project>/<name>/
```

- **Format**: JSON (`serde_json`), pretty-printed, with a `version` field. Config is TOML.
- **Concurrency**: every mutation does exclusive `std::fs::File::lock()` on `state.lock` → read → modify → write `state.json.tmp` → `rename`. Readers take a shared lock. The lock is never held across slow external commands. For example, `new`/`spawn` reserve the name and branch under the lock, run `git worktree add` unlocked, then commit or roll back under the lock. Status files are written with a temp file and `rename`, without the lock, so hooks never contend.
- **Board refresh**: the board polls `state.json` mtime and the `status/` directory once per second.

`config.toml` (everything optional):
```toml
leader = "C-]"                # focus-view prefix (C-Space is taken by macOS input switching)
alt_bindings = false          # opt-in M-h / M-l / M-b without leader
spec_viewer = "nvim -R"       # fallback chain: $STUX_SPEC_VIEWER, nvim -R, less -R
spec_globs = ["SPEC.md", "docs/SPEC.md", "spec/**/*.md", "docs/*.md", "README.md"]
claude_bin = "claude"         # resolved to an absolute path by `_run`
claude_args = []              # e.g. ["--permission-mode", "acceptEdits"]
worktree_root = "~/.stux/worktrees"
default_mode = "shell"        # new sessions start with "shell" (Claude on <leader> c) or "claude"

[projects.myrepo]
copy = [".env", ".env.local"] # M2: copied into new worktrees if present; never overwrites
```

---

## 5. UX

### 5.1 Screens

1. **Board** (`stux _board`, in the window tagged `@stux_board`). This is the home screen, and plain `stux` lands here.
   - **Lifecycle:** the board is the first window of session `stux`. `stux`, `stux new` and every server start recreate it (`new-window -b -t =stux:^`) if it was killed, and respawn it if its process died. `<leader> b` also revives a dead board with a bare `respawn-pane -k`, which works because `STUX_HOME` and `STUX_TMUX_SOCKET` are set in the server's global environment.
   - **Two levels.** The header is a breadcrumb: `stux › projects`, `stux › <project>`, or `stux › all projects (N)`.
     - **Projects level:**
       - One row per registered project: the name, the repo path (`~`-shortened and cut from the left to fit), session counts by status (`3 running · 1 exited`, or `no sessions`), and `active 5m ago`, the newest `#{window_activity}` among its windows.
       - Keys: `j`/`k`, `gg`/`G`, `Enter`/`l` (down into the project), `/` filters by name or path, `n` uses the usual new-session flow, `A` adds a project, `x` unregisters, `Tab` shows all sessions.
       - With zero projects, an empty state says "Press A to add a repo, or run `stux new` inside one".
     - **Sessions level:** one titled section per project, with cards in a grid (34×8 each, as many per row as fit). Projects without sessions still get a section with a "press n" hint. The view scrolls to keep the selection visible.
       - Going up to projects: `Esc` (after clearing an active filter), `-`, or `h` at the left edge. `h` still moves left inside a row. The project you came from stays selected.
     - **Add project (`A`):**
       - Path input starting at `~/`. `~` and bare relative paths are resolved against `$HOME`, since the board's own cwd is arbitrary.
       - `Tab` completes directories (`paths::complete_dir`, a pure function): a unique match gets a `/`, several matches extend the input to their longest common prefix and are listed above the footer, and hidden directories are offered only when the prefix starts with `.`.
       - The path must be inside a git repo; it resolves to the main checkout, which needs at least one commit (same error as `stux new`). On error the input is kept for fixing. On success the board opens the new project's sessions.
     - **Unregister (`x`):** `y/N`. Refused while the project still has sessions, and never touches the repo.
   - **Cards:** name (title, with the id on the right), live status (`running` / `trust?` / `exited` / `detached`), `created 3h ago`, branch, and a 4-line preview. The header counts the sessions in scope (`2 of 5 sessions` when scoped). M2 adds the `orch` and `done` badges.
   - **View / scope:** the source of truth is the global tmux option `@stux_scope`: `""` means the projects level, `*` means all sessions, and anything else is one project's sessions. Project names are slugs, so the encoding is unambiguous.
     - `stux` sets it from the cwd: a registered repo or one of its worktrees gives that project; anywhere else gives the projects level.
     - On a fresh server it is set in the same tmux invocation that starts the board (`start-server ; set-option … ; new-session …`), so the first frame is already right. `stux new` on a server that never had a view lands on its project.
     - In the board, `Enter`/`Esc`/`Tab` change it, and every tick re-reads it. A scope naming a removed project falls back to the projects level.
   - **Preview:** the visible pane, cropped above Claude's input box (the upper of the two `────` rules framing it), blank lines dropped, last 4 lines. Without rules, the screen's tail is used. Previews are plain text; there is no ANSI and no `ansi-to-tui`.
   - **One tmux process per tick** (tick = 1 s, plus right after every action): `list-windows -a -F … ; display -p <m0> ; show-options -gqv @stux_scope ; display -p <m1> ; capture-pane -p -t <pane> ; display -p <m2> ; …`. Markers carry a random nonce. tmux stops at the first failing command (for example a pane that just closed), so partial output is used and missing captures simply show no preview. Captured panes are the ones alive in the previous tick.
   - **Actions** reuse the CLI code paths:
     - Open: `open_session`, which spawns `_run <id> --resume` for a detached session.
     - Resume: `resume_session`, which sends `r` to the exit menu, respawns a dead pane, or opens a detached session.
     - New: `create_session`, with the repo taken from the project.
     - Remove: `rm::remove`. The board checks for a dirty worktree first and asks for a second confirmation (`F`) before forcing.
2. **Focus view**: the session's tmux window.
   - **Tab bar:** grouped by project, `◆ board │ stux: first-one try-it │ api: fix-login`.
     - **Order:** the board is always index 0. Then come the session windows grouped by project (projects in registration order, then sessions of unregistered projects; sessions by `created_at`), then untagged windows in their current order.
     - **Labels:** a tmux format can't look at the previous window, so stux sets the window option `@stux_group` to the project name on the first window of each group and unsets it elsewhere. `window-status-format` renders a dim `│ <project>: ` prefix when it is set, then `◆ ` for the board, the window name (the session name) and the `(exited)` marker. The current window is reverse/bold. `window-status-separator` is empty.
     - **`tmux::layout`:**
       - One pure planner (`layout_plan`) plus one tmux call that moves every window to `10000+i` in the desired order, runs `move-window -r`, and sets the changed labels.
       - It issues **no** command when order and labels are already right, which matters because `move-window` itself fires `window-linked`/`window-unlinked` (verified on tmux 3.6b; `-r` does not).
       - The hook re-runs `_layout` after our own moves, finds nothing to do, and stops. An integration test checks the tab list is stable.
     - **When it runs:** after `spawn_window` (new, adopt, reopening a detached session), after board recreation, after `rm`, on every `stux` start (so an existing server is regrouped at once), and from `set-hook -g window-unlinked "run-shell -b '<stux> _layout'"` for windows that close on their own. `_layout` is hidden and silent, and reads `STUX_HOME`/`STUX_TMUX_SOCKET` from the server's global env. `renumber-windows on` closes index gaps without firing link hooks.
   - **Status bar:** shows `[stux]`, the window list, and `<leader> b board · <leader> ? help`, using the **configured** leader. Nothing in stux hard-codes the leader: the tmux status line, the leader help popup, the board footer and the board's `?` help all read `leader` from config.
3. **Spec viewer**: a tmux popup (90%×90%) running the viewer on the **first** file in the session's worktree that matches `spec_globs`. If nothing matches, the popup shows a message.

### 5.2 Modes

| Mode | Where | Behaviour |
|---|---|---|
| **Board** | board window | All keys are handled by stux (vim motions). |
| **Passthrough** | focus view (default) | Every key goes to Claude. |
| **Leader** | focus view, after `C-]` | tmux key table `stux`. The next key runs one stux command, then you are back in passthrough. |
| **Scroll** | focus view, `C-] [` | tmux copy-mode, `mode-keys vi`. |

stux never binds `Esc`. Claude uses it for interrupt and rewind, and in vim input mode for leaving insert.

### 5.3 Keybindings

**Board: projects level**

| Key | Action |
|---|---|
| `j` / `k`, `gg` / `G` | move |
| `Enter` / `l` | open the project's sessions |
| `n` | new session in that project (the `n` flow below) |
| `A` | add a project (path input, `Tab` completes); sets up dir/git/initial commit as needed |
| `x` | unregister (`y/N`; refused while it has sessions) |
| `/` , `Esc` | filter by name or path, clear it |
| `Tab` / `a` | all projects' sessions |
| `?` , `q` | help, detach |

**Board: sessions level**

| Key | Action |
|---|---|
| `Esc` / `-` / `h` at the left edge | up to the projects level |
| `h` `j` `k` `l` / arrows | move in the grid. `h`/`l` stay within a row. `j`/`k` cross into the next or previous project section, keeping the column (clamped) |
| `gg` / `G` | first / last card |
| `w` / `b` | next / previous project section (`b` goes to the start of the current section first) |
| `Enter` / `i` | open the selected session; a detached one is resumed in a new window |
| `r` | resume / reopen: detached → new window; exited → `r` in its exit menu; dead pane → respawn |
| `n` | new session in the selected section's project: an inline prompt asks for the name (empty = generated); the second step is either an optional prompt or, after `Tab` (prompt ⇄ resume), a list of the project's recorded conversations (§5.5) |
| `x` | remove: `y/N`; a dirty worktree is refused, then `F` forces and any other key cancels |
| `/` , `Esc` | filter by name, branch or id (empty sections are hidden while filtering); `Esc` clears it |
| `Tab` / `a` | toggle scope: selected project ↔ all projects |
| `?` | help overlay (any key closes it) |
| `q` | detach the client |
| `s`, `p` | (M2) spec viewer, full-width preview |

**`n` → resume step** (§5.5)

| Key | Action |
|---|---|
| `j` / `k`, `gg` / `G` | move in the list |
| `f` | toggle fork (header shows `[fork]`) |
| `Enter` | create the session continuing that conversation (`--resume <uuid>`, or a fork) |
| `Tab` / `Esc` | back to the prompt step |

**Focus view** (after `C-]`)

| Key | Action |
|---|---|
| `b` | board |
| `h` / `l` | previous / next session window; with a count (`<leader> 3 l`) jumps that many, wrapping |
| `t` / `c` | the session's shell / Claude pane, created on first use (§5.4) |
| `o` | the other pane: shell ⇄ Claude (vim `Ctrl-^`) |
| `z` | both panes side by side ⇄ one zoomed |
| `p` | parent orchestrator (if any; M3, moved from `o`) |
| `s` | spec viewer for this worktree |
| `[` | copy mode: vim motions and search; `v`/`V`/`C-v` select, `y` yanks to the clipboard (`copy-command`: pbcopy, wl-copy, xclip or xsel, whichever is on PATH) |
| `]` | paste the last yank (`paste-buffer -p`) |
| `x` | kill this window (`confirm-before`) |
| `d` | detach |
| `?` | help popup |
| `C-]` | send a literal `C-]` |

### 5.4 Terminal mode (shell and Claude panes)

- **Layout:** a session window holds up to two panes in the worktree.
  - The `claude` pane runs `stux _run`; the `shell` pane runs `stux _shell`, which tags itself and execs `$SHELL` as a login shell.
  - Pane option `@stux_role` names the pane; an untagged pane is Claude (windows from before this change).
  - `@stux_id` stays on the window, so tabs, counts, grouping and `ls` see one window per session.
- **Zoom:** a new pane is split off and zoomed. `select-pane -Z` switches panes and keeps the zoom, so one terminal fills the window. Leader `z` toggles the zoom.
- **Default:** new sessions start with only the shell (`default_mode = "shell"`).
  - `--prompt`, `--resume` and `--claude` start Claude instead, and so do `default_mode = "claude"` and the board's `N`.
  - The first Claude launch sets `Session.claude`; after that, a detached session reopens with Claude rather than the shell.
- **Lifetime:** the shell pane has `remain-on-exit off`, so `exit` closes it. A window whose last pane was the shell closes, and the session becomes `detached`. Claude's pane keeps the exit menu (`s` switches to the shell; `x` closes only Claude's pane).
- **Status:** a window without a Claude pane is `shell`. Trust detection reads Claude's pane; board previews show the visible pane.
- **Leader keys:** `t`, `c` and `o` call `stux _focus <shell|claude|other> #{pane_id}` via `run-shell -b`; errors go to the status line.

### 5.5 Resuming a conversation from the board

The `n` flow's second step has two modes, toggled with `Tab`: **prompt** and **resume**.

**The list:**
- **Which conversations:** the same lookup as `stux new --resume` (§7.4): transcripts recorded for the project's main checkout, plus those whose recorded `cwd` lies under `<worktree_root>/<project>/`, its stux worktrees. Encoded dir names are ambiguous (`p-2` vs `p/2`), so the recorded cwd decides.
- **Order:** deduplicated by uuid, most recent first, at most 20.
- **Rows:** `2h ago`, the first 8 characters of the uuid, and a title, truncated to fit with `…`.
- **Title:** the first match wins:
  1. the transcript's `custom-title` (the user's rename),
  2. claude's `ai-title`,
  3. the first real user message.

  "Real" excludes `isMeta` and sidechain lines, `tool_result` blocks, and `<…>`-wrapped command or system text.
- **Reading cost:** only the first and last 64 KB of each file are read, since a rename is appended later in the file.
- **Empty list:** "no conversations recorded for <project>".

**Creating the session:** `Enter` goes through the same `create_session(…, Adopt { conversation, fork })` path as the CLI. When not forking, the board's status line then shows the don't-run-twice note.

With `alt_bindings = true`, `M-h` / `M-l` / `M-b` also work without the leader. This is off by default because `M-b`/`M-f` are word motions in Claude's input.

---

## 6. CLI surface

```
stux [<id>]                     # start server + board if needed; attach (or switch-client if inside
                                #   the stux server); focus <id> or the board
stux new [<name>] [--prompt "<text>"] [--base <ref>] [--orchestrator] [--no-attach]
                                # run in a repo: auto-registers project, creates worktree, starts claude
stux new [<name>] --resume [<uuid-or-prefix>] [--fork]
                                # same, but continue an existing conversation there (§7.4)
stux spawn <name> --task "<text>" [--from <ref>]
                                # orchestrator-only: child of $STUX_SESSION_ID; base = caller's HEAD
stux ls [--json]                # sessions with live status
stux show <id> [--json]         # details: branch, ahead/behind base, done summary
stux peek <id> [-n 50]          # last N non-chrome lines of the screen (plain text)
stux wait <id>... [--any] [--timeout 100]
                                # block until done; exit 0 = done, 2 = timeout; prints JSON summary.
                                #   default stays under Claude's 120 s default Bash timeout; callers loop
stux done "<one-line summary>" | --file <path>
                                # worker: mark own session done (Claude keeps running)
stux spec [<id>]                # spec viewer (popup inside tmux, else exec viewer)
stux resume <id>                # `_run <id> --resume`: resumes if started, else fresh relaunch with the original prompt (M2)
stux rm <id> [--force] [--delete-branch]
                                # kill window + `git worktree remove` (+ `git branch -d`)
stux kill <id>                  # kill window only (M2)
stux project add <path>         # register the repo containing <path> (main checkout); creates the dir, `git init` and an empty initial commit as needed
stux project ls [--json]        # projects with session counts
stux project rm <name>          # unregister; refused while it has sessions; repo untouched
stux doctor                     # versions, leader conflict, sandbox warning, claude_args that disable hooks
                                #   (--bare, --safe-mode, disableAllHooks) (M2)

# hidden / internal
stux _run <id> [--resume]       # tmux entrypoint (§7)
stux _board                     # board TUI
stux hook <event>               # claude hook target (M2)
```

`<id>` accepts the short id or a unique name prefix. Read commands support `--json` for orchestrators.
`spawn --orchestrator` returns an error in v1 ("nested orchestration not supported yet").

---

## 7. Claude launch

### 7.1 tmux side: ids only
```
tmux -L stux new-window -d -P -F '#{window_id}' -t stux: -n <name> -c <worktree> \
     -e STUX_SESSION_ID=<id> -e STUX_HOME=<home> \
     <abs path of current stux exe> _run <id>
```
**Session identity is the window option `@stux_id`, never the window id.** tmux reissues window ids after a server restart (`@1` comes back), so a stored id could point at another session. stux stores no window id at all. Every lookup (live status, focus, `rm`, `kill`, `resume`) runs one `tmux list-windows -a -F '#{window_id} #{@stux_id} #{pane_dead}'` and matches on `@stux_id`. A window without `@stux_id` is either still starting or not stux's, and is ignored.
`remain-on-exit on` is set **globally** in the generated `tmux.conf` as a backstop: if `_run` itself dies, the pane stays with its error visible.

**Exit menu.** `_run` does not exec claude; it spawns it and waits. When claude exits (`/exit`, crash, bad flag), `_run` restores the terminal, sets the window option `@stux_exited` (shown as `exited` by `ls` and the status line), and offers `r` resume, `s` shell in the worktree, `d` detach, `x` close window. This keeps the user from being stuck in a dead pane when the leader key is unavailable. `_run` ignores SIGINT/SIGQUIT/SIGTSTP (it shares claude's process group) and restores the defaults in its children.

**Started without hooks.** Until M2's hooks set `started`, `_run` also treats a conversation as started when its transcript `<CLAUDE_CONFIG_DIR or ~/.claude>/projects/*/<uuid>.jsonl` exists.
Resume: look up the window by `@stux_id`. If there is one, run `tmux respawn-pane -k -t <window> -c <worktree> <stux> _run <id> --resume`; if there is none, run the §7.1 `new-window` command with `_run <id> --resume`.

### 7.2 `_run` shim (`commands/run.rs`)
1. Tag its own window, as the first action: `tmux set -w -t "$TMUX_PANE" @stux_id <id>`. This uses no `-L`: inside the pane, `$TMUX` already names the right server, so it works on the real socket and on test sockets alike. The same rule applies to every tmux call made from inside a session (`spawn`, `hook`). Self-tagging from inside the pane works (verified), and it removes any race after `new-window`.
2. Load the session from state (shared lock). Render the appended system prompt (orchestrator or worker template, §9) into `sessions/<id>/prompt.md` for inspection, and read it back as a string.
3. Resolve `claude_bin` to an absolute path. As implemented in M0, this uses the pane's PATH, which comes from the tmux server's environment. To fully avoid PATH drift, `stux new` should resolve it with the caller's PATH and pass it as `-e STUX_CLAUDE=<abs>`; this is planned for M2. Prepend `dirname(current_exe())` to `PATH`, so `stux` resolves inside the session for orchestrators, workers and hooks even when the tmux server's PATH lacks `~/.cargo/bin`.
4. Choose the mode, build the argv with the pure function `claude::argv()`, and `execvp` it. `prompt` is **never cleared**; it stays in state.
   - **Fresh**: on the first run, or on `--resume` when `started == false`. A conversation that never received a prompt (for example claude exited at the trust dialog) has no transcript to resume, so `_run` relaunches it fresh with the original prompt. On such a relaunch `_run` first writes a new `claude_session` uuid (under the lock), so a rejected reuse of `--session-id` can't happen. Nothing is lost, because nothing was sent. `resume` prints `never started → fresh relaunch` when it takes this branch. If hooks never fire (`--bare`, `--safe-mode`, `disableAllHooks`), every resume takes it; the old conversation stays listed in `claude --resume`.
   - **Resume**: on `--resume` when `started == true`.

```
# fresh
<claude> --session-id <uuid> --name <project>/<name>
         [--append-system-prompt <prompt.md contents>]  # only for sessions with a role
         [--allowedTools <rule>]                         # orchestrator: "Bash(stux *)"; child worker: "Bash(stux done *)"
         [--settings <hooks json>]                       # M2
         <claude_args…>
         [-- <initial prompt>]                           # `--` always precedes the positional
# resume
<claude> --resume <uuid> [same --append-system-prompt/--allowedTools/--settings] <claude_args…>
# The repeated --append-system-prompt is intentional: it keeps one uniform argv builder,
# and snapshot mode reuses the recorded prompt anyway.
```

`--allowedTools <tools...>` is variadic in Commander. The `--` stops it, and any variadic user `claude_args` such as `--add-dir`, from swallowing the prompt, and it also protects prompts that start with `-`.
Flags verified in `claude --help` 2.1.332: `--session-id`, `-n/--name`, `--append-system-prompt`, `--allowedTools`, `-r/--resume`, `--settings`, positional `prompt`.
`--system-prompt-snapshot` is on by default, so a resumed session keeps its original appended prompt. That is acceptable.

### 7.3 Hooks (M2)
`--settings` JSON registers `<abs stux exe> hook <event>` for the events below.
- **Merging with other hooks:** the reviewer verified that `--settings` hooks merge with *project-local* `.claude/settings.local.json` hooks (both fired). The hooks docs say entries merge across settings levels. Merging with *user-level* hooks has not been tested; it is an M2 smoke check.
- **How `stux hook` works:**
  - It identifies the session from the inherited `STUX_SESSION_ID`.
  - It reads stdin to EOF and discards it (the JSON payload), so it never blocks and never parses JSON.
  - It writes `status/<id>`.

| Event | Status |
|---|---|
| `UserPromptSubmit` | working; also sets `started = true` in state (the only hook that takes the state lock, once per session) |
| `Stop`, `StopFailure`, `Notification:idle_prompt` | idle |
| `Notification:permission_prompt`, `Notification:elicitation_dialog`, `PermissionRequest` | input! |

`#{window_activity}` is **not** used as a status signal (an idle Claude TUI keeps advancing it). It feeds only the "last output Ns ago" text.

### 7.4 Adopting an existing conversation (`stux new --resume`)

Use case: continue a conversation that started outside stux (for example in the repo's main checkout) inside a stux session on a new worktree.
- **Verified (claude 2.1.332):** `--resume <uuid>` works from a different cwd; claude loads the transcript and runs in the new cwd.
- **Transcripts:** `$CLAUDE_CONFIG_DIR` (default `~/.claude`) `/projects/<encoded cwd>/<uuid>.jsonl`. In the encoded cwd, every non-alphanumeric character becomes `-` (`/Users/x/a.b` → `-Users-x-a-b`).

**Resolving which conversation:**
- **No value:** the most recently modified transcript recorded for the repo: its main checkout (both the canonical path and the path as given are tried) or one of its stux worktrees, decided by the transcript's recorded `cwd`. stux prints which conversation it picked.
- **With a value:** a uuid or unique prefix, searched across all project dirs and deduplicated by uuid. No match, or more than one, is an error.
- **Conflicts:** `--resume` cannot be combined with `--prompt`.
- **Argument order:** `--resume` takes an optional value, so the session name must come before it: `stux new my-feature --resume`.

**What stux runs:**
- **Continue (default):**
  - `claude_session` = the adopted uuid.
  - The window starts with `_run <id> --resume`, and because the transcript exists, the started check resumes it: `claude --resume <uuid>`.
  - stux warns that the conversation must not be running anywhere else at the same time.
- **Fork (`--fork`):**
  - `claude_session` = a new uuid and `fork_from` = the original.
  - `_run` launches `claude --resume <orig> --fork-session --session-id <new> --name <project>/<name>`, which leaves the original untouched.
  - Once the fork's own transcript exists, later resumes are plain `--resume <new>`. Until then a relaunch forks again into the same new id.
- **Flag check:** `--session-id` with `--resume` and without `--fork-session` is rejected by claude ("also needs --fork-session"), while the three together pass argument validation. This was checked on a throwaway server without sending a prompt. That a fork actually lands under the given id has not been verified with a real conversation, because that would cost tokens.

---

## 8. Workspace trust

When Claude starts in a directory it hasn't seen, it shows "Accessing workspace … ❯ No, exit / Yes, I trust this folder". The default answer **exits**, and hooks don't fire until the dialog is answered. Trust was not inherited from a trusted parent directory in the reviewer's test.

- **M0 spike, run 2026-11-28 with claude 2.1.332.** Claude was started in three places on a throwaway tmux server and only `capture-pane` was used; the dialog was never answered and no prompt was sent.
  - The places were: a `git worktree` of a scratch repo, that repo's main checkout, and the stux repo itself.
  - **The dialog appeared in all three.** The `Accessing workspace` marker was confirmed verbatim.
  - Whether a worktree of an *already-trusted* repo inherits trust is still **not verified**. No trusted repo with commits was available, and trusting one requires answering the dialog, which the spike rules forbid.
- **Decision: treat new worktrees as untrusted.** Every new worktree is assumed to show the dialog, so the following hold:
  - `ls` and the board detect the dialog via `capture-pane` (substring `Accessing workspace`) and show `trust?`, highlighted on the card. The check runs only on panes with no `status/<id>` file (hooks never fired), which keeps it cheap and stops it matching a conversation that merely quotes the string;
  - the initial prompt is kept in state, so answering "No, exit" by accident loses nothing: `stux resume` relaunches fresh with the prompt (§7.2);
  - the orchestrator prompt says that new workers may wait for the human to accept trust, and that it should use `stux wait` and not assume progress;
  - the README documents it: answer once per worktree in the window.
- stux **never** edits `~/.claude.json` and never auto-accepts. A future opt-in `auto_trust` must send `Down Enter`, never a bare `Enter`.

---

## 9. Orchestrator v1

An orchestrator is a normal session created by `stux new <name> --orchestrator --prompt "<goal>"`. It differs from a worker only in its appended system prompt and its `--allowedTools "Bash(stux *)"`. stux does no scheduling; Claude does all the planning, and stux only supplies the verbs.

**Orchestrator prompt** (`assets/orchestrator.md`, overridable in `$STUX_HOME/prompts/`):
> You coordinate the goal in your first message for project `<project>`, on branch `<branch>`.
> - Split the goal into independent tasks. For each one, run `stux spawn <slug> --task "<self-contained task>"`. Each worker gets its own worktree branched from your current HEAD, so commit before spawning.
> - New workers may first wait for the human to accept a workspace-trust dialog.
> - Track workers with `stux wait <ids> --any`. It returns after at most 100 s with exit code 2 when nothing finished; just run it again. Also use `stux ls --json`, `stux show <id>` and `stux peek <id>`.
> - Integrate results with `git merge stux/<slug>`.
> - Never edit files in other worktrees.

**Worker prompt** (`assets/worker.md`, used only for sessions that have a parent):
> You are worker `<name>`. Your task is in the first message. Work only in this worktree and commit to `<branch>`. When you are finished or blocked, run `stux done "<one-line summary incl. blockers>"`. For longer summaries, write a file and run `stux done --file <path>`. Never put newlines in the command. That command does not end this session.

Plain `stux new` sessions without a parent get no appended prompt and no `--allowedTools`. They are just Claude.

**Guardrail (not security)**: `rm`/`kill`, when run with `STUX_SESSION_ID` set, refuse targets that aren't children of the caller. The env var can be unset, so this only guards against mistakes.

**Sandbox**: if the user enables Claude's Bash sandbox, calls from inside a session that write to `~/.stux` or reach the tmux socket fail. `stux doctor` warns about this, and the README documents it.

---

## 10. Worktree lifecycle

- **Name**: given slug, or generated `<adjective>-<noun>`, sanitized to `[a-z0-9-]`. Names are unique per project; on collision with a session **or an existing git branch**, stux appends `-2`, `-3`, ….
- **Branch**: flat `stux/<name>`. Every stux branch has the same ref depth, so there are no `refs/heads/stux/x` vs `stux/x/y` lock collisions.
- **Path**: `<worktree_root>/<project>/<name>`.
- **Base**: `--base`/`--from`, else the spawning orchestrator's HEAD (`spawn`), else the project's `base_branch`.
- **Create**: `git -C <repo> worktree add -b stux/<name> <path> <base>`, then (M2) copy files listed in `copy` that are present and not already there. If anything later fails, stux rolls back with `git worktree remove --force` and `git branch -D` (only for the branch it just created).
- **Remove** (`stux rm`): kill window, then `git worktree remove <path>`. Git refuses if the worktree is dirty; `--force` passes `--force`. The branch is kept unless `--delete-branch` (`git branch -d`, so merged branches only).
- **Project auto-registration**: `stux new` inside a repo resolves the main checkout via `git rev-parse --git-common-dir`. It registers `name = basename` (deduped with `-2`) and `base_branch` = the main checkout's current branch.

---

## 11. Dependencies

The reviewer verified that these build together on Rust 1.96 in a scratch crate.

| Crate | Version | Why |
|---|---|---|
| `clap` (derive) | 4.6 | CLI |
| `serde` (derive), `serde_json` | 1.0 | state.json |
| `toml` | 1.2 | config.toml |
| `anyhow` | 1.0 | errors |
| `ratatui` | 0.30 | board TUI, `default-features = false, features = ["crossterm"]` (101 crates in total); use the re-exported `ratatui::crossterm`. Previews are plain text, so `ansi-to-tui` was dropped in M1. |
| `uuid` (v4) | 1.29 | `--session-id` |
| dev: `tempfile` | 3.27 | integration tests |

Not used: tokio, PTY/emulator crates, `git2` (stux shells out to `git`), `directories`, file-lock crates (`std::fs::File::lock` covers it), chrono (timestamps are unix `u64`). `execvp` is `std::os::unix::process::CommandExt::exec`.
Runtime requirements: `tmux ≥ 3.2`, `git ≥ 2.20`, `claude`.

---

## 12. Module layout

```
src/
  main.rs          # dispatch
  cli.rs           # clap definitions (hidden: _run, _board, hook)
  config.rs        # config.toml + defaults
  paths.rs         # STUX_HOME, worktree paths, slugs, collision suffixing
  state.rs         # model + with_state(|s| …) locked RMW + read_state()
  live.rs          # derive live status: tmux windows, pane_dead, trust detection, status files
  tmux.rs          # Tmux { socket } wrapper; batched capture; format parsing
  tmux_conf.rs     # generate tmux.conf (leader table, remain-on-exit, mode-keys vi, status line)
  git.rs           # worktree add/remove, branch ops, ahead/behind, repo discovery
  claude.rs        # pure argv builder (new/resume, roles, `--` placement)
  prompts.rs       # render embedded templates
  spec.rs          # first matching spec file + viewer command
  commands/        # new.rs, spawn.rs, ls.rs, show.rs, peek.rs, wait.rs, done.rs, rm.rs, run.rs, hook.rs, …
  board/
    mod.rs         # event loop: crossterm poll + 500 ms tick
    app.rs         # grid model, key → Action (pure)
    view.rs        # ratatui rendering (preview cropping lives in live.rs)
assets/
  orchestrator.md
  worker.md
```

The rules are that only `tmux.rs` spawns tmux, and only `claude.rs` builds claude argv. Both are pure where possible.

---

## 13. Milestones

| M | Scope | Done when |
|---|---|---|
| **M0** | `stux new [name] [--prompt]` (auto-registers repo), `stux` (start/attach), `stux ls`, `stux rm <id> [--force]`; `_run` shim; generated tmux.conf with leader `h`/`l`/`d`/`?` and global `remain-on-exit`; locked state file; trust spike. | `stux new foo --prompt "…"` in a repo → Claude on `stux/foo` in a fresh worktree; a prompt containing `;` and newlines arrives intact; the trust-dialog behaviour on worktrees is known and `ls` shows `trust?` if it appears; `C-] l` cycles windows; `stux rm foo` cleans up. |
| **M1** Board ✅ | Plain `stux` lands on the board (`@stux_board`, first window, recreated if killed), scoped to the cwd's project, with `Tab` for all projects. Grid of cards per project section; plain-text cropped previews in one tmux call per tick; `hjkl`/`gg`/`G`/`w`/`b`, `Enter` (also opens detached sessions), `r`, `n`, `x` (+`F` force), `/`, `Tab`, `?`, `q`; `<leader> b` from any session; example-driven `--help` with board and leader keys. | Navigate 6+ sessions by keyboard only; after `kill-server`, opening a detached session from the board resumes it. |
| **M2** Status & lifecycle | Hooks → `status/<id>`; `input!` highlighting; spec viewer (`s`, `<leader> s`, `stux spec`); `stux resume`; `kill`; `project ls/rm`; `doctor`; `copy` files. | After `kill-server`, `stux` shows sessions as `detached`, a new session that reuses window id `@1` is never mistaken for an old one, and `r` resumes started conversations (fresh relaunch with prompt for unstarted ones); the board shows working/idle/input correctly; one user-level hook still fires alongside stux's hooks. |
| **M3** Orchestrator v1 | `--orchestrator`, `spawn`, `done`, `wait`, `show`, `peek`; prompt templates; per-role `--allowedTools`; rm/kill guardrail. | An orchestrator splits a toy goal into 2 workers, `stux wait`s for them, and merges both branches. |

---

## 14. Risks & open questions

| Risk | Mitigation / fallback |
|---|---|
| Worktrees aren't trusted, so every new session needs one human keypress. | Visible `trust?` state; orchestrator prompt and README say so; a possible opt-in `auto_trust` later (`Down Enter`). |
| The leader clashes with the user's own tmux prefix or keyboard layout (`C-Space` was dropped as the default because macOS takes it for input switching). | `leader` is configurable; `doctor` and the README mention it. |
| Nested tmux. | `tmux -L stux attach` works with `$TMUX` set to another server (verified 3.6b); `switch-client` when already inside the stux server. |
| Preview cropping depends on Claude's UI (the `────` rule). | Fall back to the top region; the cropping is a single function with fixtures. |
| `Accessing workspace` string changes in a Claude release. | The match string is one constant, covered by `doctor` docs; worst case is a missing `trust?` badge, not a hang caused by stux. |
| Claude Bash sandbox blocks `stux` calls from sessions. | `doctor` warns; documented. |
| Orchestrator `Bash(stux *)` can run `rm`. | Children-only guardrail; documented as a guardrail, not security. |

Open question: whether a worktree of an already-trusted repo inherits trust (§8). It is unverified, so stux keeps the untrusted default. All other review questions are decided (see changelog).

---

## 15. Testing strategy

- **Unit**:
  - `claude::argv`: `--` is the second-to-last element whenever a prompt is present; prompts with `;`, newlines and a leading `-` are passed through untouched; role → allowedTools.
  - slugs and collision suffixes; base resolution; preview cropping and trust detection on captured fixtures.
  - board `app.rs` navigation; hook event → status mapping; config defaults.
- **Board rendering**: ratatui `TestBackend`, with asserts on buffer lines.
- **Integration (real tmux + git, no Claude)**:
  - Each test has a `tempfile` `STUX_HOME`, a throwaway repo, a unique socket, and `-f /dev/null` or the generated conf so the runner's tmux config can't leak in.
  - `claude_bin` points at a fake script that dumps its argv to a file and sleeps.
  - Cases: a prompt with `;` and newlines survives; an instantly-exiting fake shows the exit menu and `ls` says `exited`; menu `r` relaunches fresh (no transcript) or resumes (transcript present), `x` closes the window; `rm` refuses a dirty worktree; branch collision → `-2`; 10 concurrent `spawn`s leave state consistent; `kill-server` → `detached`, then a new session gets reused id `@1` and the old session stays `detached` (lookup by `@stux_id`); a fake claude that exits immediately, then `resume` → the fake's argv contains `--session-id` and the original prompt (`started == false`); with `started == true` it contains `--resume <uuid>`; the fake sees the stux exe dir on `PATH`; `stux hook` with a large stdin payload exits promptly; `wait` timeout returns exit code 2.
  - A drop guard runs `kill-server`.
- **Manual smoke test** per milestone with real `claude` (one trivial prompt).
- **CI**: GitHub Actions, `ubuntu-latest` + `macos-latest` (`brew install tmux`); `fmt --check`, `clippy -D warnings`, `test`.

---

## 16. Verification checklist (run once the tool exists)

**M0**
- [x] Trust dialog in a fresh `git worktree`: it appears and `Accessing workspace` matches (2026-11-28, claude 2.1.332). `ls` shows `trust?` (integration test with a fake claude).
- [ ] Worktree of an *already-trusted* repo: is trust inherited? Not verifiable without answering the dialog; the untrusted default stays.
- [x] A `;`/newline prompt arrives intact through `_run` → `-- <prompt>` (fake-claude integration test).
- [ ] Real claude accepts `--` before the prompt with variadic `--allowedTools`. This costs tokens, so it is left for the first manual run.
- [x] `_run` self-tagging works on test sockets (integration test) and on a manual socket.

**M1**
- [x] Board window exists after `stux` startup and is the first window; a killed board is recreated (integration tests).
- [x] Scope follows the cwd: in the repo → `project: <name>`; elsewhere → all projects (integration test).
- [x] Enter on a detached session reopens it; `n` creates a session with a `;` prompt; `x y` removes; a dirty worktree needs `F` (integration tests driving the board with `send-keys`).
- [x] Grid layout, hjkl across sections, `gg`/`G`, `w`/`b`, filter, scope toggle and scrolling (ratatui `TestBackend` and pure model tests).
- [x] `<leader> b` uses `run-shell -C 'select-window -t "#{W:#{?#{@stux_board},#{window_id},}}"'`. Verified on tmux 3.6b; `list-keys` is checked in tests.
- [ ] Manual: real terminal, real claude. Check that the preview crop is useful on Claude's current UI.

**M2**
- [ ] Hooks given through `--settings` fire alongside one user-level hook.
- [ ] `UserPromptSubmit` fires for the positional initial prompt, so `started` is set without a typed message.
- [ ] `claude --resume <uuid>` works for a started session in a respawned pane; `--session-id` + `--name` shows in the `/resume` picker.
- [ ] Fresh relaunch after "No, exit" at the trust dialog uses the new uuid and the original prompt.
- [ ] Preview crop (`────` rule) and the `Accessing workspace` string match the current Claude release.
- [ ] Release notes: sessions created in M0/M1 have `started = false` and relaunch fresh on resume.

## 17. Changelog vs review

### Round 1 (v0.1 → v0.2)

| Review item | Fix |
|---|---|
| B1 tmux splits argv on trailing `;` | tmux runs only `stux _run <id>`; the shim reads the prompt from state, renders it to `sessions/<id>/prompt.md`, resolves claude to an absolute path, and execs it (§7.1–7.2, `commands/run.rs`). |
| B2 `remain-on-exit` race | Set globally in generated `tmux.conf` (§7.1). The stored window id was replaced in v0.3 by `@stux_id` self-tagging. |
| B3 workspace-trust dialog | New §8: M0 spike, `trust?` live status via `capture-pane`, orchestrator prompt and README note, never auto-accept or edit `~/.claude.json`; in M0 "done when". |
| B4 branch ref collisions | Flat `stux/<name>`, names unique per project with `-N` suffix (also checked against existing branches); flat paths `<root>/<project>/<name>` (§10). |
| B5 variadic `--allowedTools` swallows prompt | argv always ends `-- <prompt>`; unit test asserts `--` is second-to-last (§7.2, §15). |
| B6 too many concepts | Effort removed → `Session.parent` + `orchestrator: bool`; `stux new --orchestrator`; nested orchestration rejected; auto project registration; `stux [<id>]` replaces `attach`; `board` hidden as `_board`; stored status replaced by `done: Option<String>` + live status; cut `1`–`9`, `0`/`$`, `D`-twice, `g`, default `M-` bindings; spec viewer opens first match, `spec_globs` config-only. |
| B7 M0 too big | M0 = `new`/`stux`/`ls`/`rm` + shim + tmux.conf + locked state + trust spike; `kill`/`doctor`/`project ls/rm` moved to M2; done-when adds the `;`/newline prompt and trust behaviour. |
| Non-blocking 1–12 | Status via hooks moved to M2 with `status/<id>` files (§4, §7.3); activity used only as text; cropped and batched previews (§5.1); per-role allowedTools and guardrail wording (§9); sandbox note (§9); leader note (§4, §14); nested tmux (§14); `@stux_board` recreation (M1); CI `brew install tmux` and `-f /dev/null` (§15); README three-liner (top); `stux hook` uses the env var (§7.3); `done` keeps Claude running (§9). |
| Decisions Q1–Q6 | All adopted as written: one tmux session `stux`; `~/.stux/worktrees/<project>/<name>`; inherit permission mode; `stux wait` in M3; hooks via `--settings` with the given event map; per-project `copy` in M2 with no `post_create`. |

### Round 2 (v0.2 → v0.3)

| Review item | Fix |
|---|---|
| B1 tmux reuses window ids after a restart | `Session.tmux_window` removed. All lookups go by the `@stux_id` window option through `list-windows -a`. `_run` self-tags its window as its first action, so there is no post-`new-window` `set-option` (§3, §7.1–7.2); covered by an integration test. |
| B2 prompt consumed before delivery; resume of an unstarted conversation | `prompt` kept in state; new `started` flag set by the `UserPromptSubmit` hook. `_run --resume` resumes only if `started`, else relaunches fresh with the original prompt and a new uuid (§3, §7.2, §7.3, §8); covered by an integration test. |
| N1 `stux` on PATH inside sessions | `_run` prepends `dirname(current_exe())` to `PATH`; hook commands use the absolute exe path (§7.2–7.3). |
| N2 `wait` timeout vs Claude's 120 s Bash timeout | Default `--timeout 100`; the orchestrator prompt says to loop (§6, §9). |
| N3 hooks-merge claim | Reworded to "verified with project-local; user-level is an M2 smoke check" (§7.3, M2 done-when). |
| N4 board `n` needs a project | Popup runs `stux new` with `-d <selected card's repo>` (§5.3). |
| N5 lock held across `git worktree add` | Reserve under the lock, run git unlocked, commit or roll back under the lock (§4). |
| N6 hook stdin | `stux hook` reads stdin to EOF and discards it (§7.3). |
| N7 trust-detection cost / false positives | Match only on panes with no status file yet (§3, §8). |
| N8 multi-line `stux done` vs the permission prefix rule | One-line summary or `stux done --file <path>`; the worker prompt forbids newlines (§6, §9). |

### Round 3 (v0.3 → v1.0, approved)

| Review item | Fix |
|---|---|
| N1 `_run` hard-codes `-L stux` | In-session tmux calls rely on `$TMUX` (§7.2). |
| N2 `started` depends on hooks | `resume` prints the fresh-relaunch branch; `doctor` flags hook-disabling `claude_args` (§6, §7.2); M2 release note (§16). |
| N3 repeated `--append-system-prompt` | Comment that it is intentional (§7.2). |
| N4 `list-windows` per tick | Folded into the single batched tmux call (§5.1). |

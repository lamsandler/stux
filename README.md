# stux

Run many Claude Code sessions side by side, each on its own git worktree, inside a private tmux server.

```sh
cargo install --git <repo-url> stux     # or, from a clone: cargo install --path .
cd myrepo && stux new fix-login --prompt "fix the login redirect"
stux            # the board: every session, grouped by project
```

Status: **M1**. You get the board plus `new`, `ls` and `rm`. The spec viewer, status hooks and orchestrator are planned; see [docs/SPEC.md](docs/SPEC.md).

## Requirements

- tmux 3.2 or newer
- git 2.20 or newer
- [Claude Code](https://claude.com/claude-code) (`claude` on PATH, or set `claude_bin`)
- macOS or Linux

## Quickstart

```sh
cd ~/code/myrepo
stux new fix-login --prompt "fix the login redirect"   # new worktree + branch stux/fix-login, Claude starts in it
stux new                                               # another session with a generated name
stux new docs --no-attach                              # create without switching to it
stux ls                                                # ID  NAME  PROJECT  BRANCH  STATUS
stux ls --json                                         # same, machine-readable
stux                                                   # open the board (scoped to this repo's project)
stux a3f9                                              # jump straight into one session (id or name prefix)
stux rm fix-login                                      # kill the window + remove the worktree (branch is kept)
stux rm fix-login --force                              # ... even if the worktree has uncommitted changes
tmux -L stux kill-server                               # stop everything (worktrees and branches stay)
```

### Continue an existing conversation in a worktree

Started a Claude conversation outside stux and want to keep going on its own branch? Run this in the repo where that conversation lives:

```sh
stux new my-feature --resume              # this repo's most recent conversation, continued in a new worktree
stux new my-feature --resume 3f2a         # a specific one (uuid or unique prefix)
stux new try-b --resume 3f2a --fork       # continue a copy; the original stays untouched
```

- On the board, `n`, a name, then `Tab` lists the project's recent conversations (from the main checkout and its stux worktrees) with their titles.
- Put the name **before** `--resume`, since `--resume` takes an optional value.
- Without `--fork`, exit the conversation where it is running first, so two Claudes don't write to it at once.
- `--resume` can't be combined with `--prompt`.

`rm` takes an exact id or name. `stux new` only attaches when it runs in a terminal, and never from inside a stux session.

- **Projects:** the repo you run `stux new` in is registered automatically.
- **Worktrees:** each one lives in `~/.stux/worktrees/<project>/<name>` on branch `stux/<name>`. If a name is taken, stux adds `-2`, `-3`, and so on.
- **Statuses** in `stux ls`: `running`, `exited`, `detached` (no window), `trust?`.
- **Workspace trust:** Claude asks you to trust every new worktree (`ls` shows `trust?`). Attach and choose **Yes, I trust this folder**; the default, *No, exit*, quits Claude, and stux never answers for you.

## The board

Plain `stux` opens the **board**, your home screen. It has two levels, and the header shows where you are (`stux › projects`, `stux › api`):
- **Projects:** one row per repo stux knows, with its path, session counts (`3 running · 1 exited`) and last activity.
- **Sessions:** one project's sessions as cards with branch, status, age and the last lines of Claude's output.
- **Landing:** inside a registered repo (or one of its worktrees) `stux` opens that project's sessions; anywhere else it opens the projects list.
- **Lifecycle:** the board is always the first window. If you kill it, the next `stux` brings it back.

**Projects level**

| Key | Action |
|---|---|
| `j` / `k`, `gg` / `G` | move (counts work: `3j`) |
| `Enter` / `l` | open the project's sessions |
| `n` | new session in that project (same flow as below) |
| `A` | add a project: type a path (`~` works, `Tab` completes directories); a missing directory is created, a non-repo gets `git init`, and a repo without commits gets an empty initial commit. You land in its sessions view |
| `x` | unregister the project (`y/N`; refused while it has sessions; the repo itself is never touched) |
| `/` , `Esc` | filter by name or path, clear the filter |
| `Tab` / `a` | all projects' sessions on one screen |

**Sessions level**

| Key | Action |
|---|---|
| `Esc` / `-` | up to the projects list (`Esc` clears an active filter first) |
| `h` `j` `k` `l` / arrows | move; `h` at the left edge also goes up |
| `gg` / `G` | first / last session. Movement keys take a count: `3l`, `2j`, `2w` |
| `w` / `b` | next / previous project |
| `Enter` / `i` | open the session; detached sessions (e.g. after a reboot) are resumed |
| `r` | resume or reopen a detached or exited session |
| `n` | new session in the selected project: a name, then an optional prompt, or press `Tab` to **resume** one of the project's recorded Claude conversations instead (`j`/`k` pick, `f` fork, `Enter` start, `Esc` back) |
| `x` | remove the session (asks `y/N`; a dirty worktree asks again, `F` forces) |
| `/` , `Esc` | filter, clear the filter |
| `Tab` / `a` | this project / all projects |
| `?` | help (both levels) |
| `q` | detach (both levels; everything keeps running) |

Projects from the command line: `stux project add <path>`, `stux project ls [--json]`, `stux project rm <name>`. These follow the same rules.

## Keys inside a session

stux runs its own tmux server (`tmux -L stux`), so your own tmux config is untouched.

**Tabs:** the tab bar at the bottom is grouped by project, with the board always first:

```
◆ board │ stux: first-one try-it │ api: fix-login
```

- Each group shows the project name once, followed by its sessions, oldest first.
- Windows you open yourself go at the end.
- stux keeps this order when sessions are created, reopened or removed, and when a window closes on its own.

Inside a session every key goes to Claude, including `Esc`. To run a stux command, press the **leader** (`C-]`) and then:

| Key | Action |
|---|---|
| `b` | back to the board |
| `h` / `l` | previous / next window; a count first jumps further: `3 l` = three tabs right (wraps) |
| `[` | scroll / copy mode (vi keys) |
| `d` | detach (sessions keep running) |
| `?` | help |
| `C-]` | send a literal `C-]` |

`C-]` is the default because Claude doesn't use it and macOS doesn't take it (`C-Space` switches input sources on macOS). If it's awkward on your keyboard layout, set `leader` in the config; `C-a` is a common choice. With `C-a`, Claude's own start-of-line key is shadowed; press `C-a C-a` to send it. `C-[` (Escape) is rejected because Claude needs Escape.

**When Claude exits** (`/exit`, a crash, a bad flag), the window stays open with a menu, and `ls` shows `exited`:

| Key | Action |
|---|---|
| `r` | resume the conversation (or start it fresh if it never began) |
| `s` | open a shell in the worktree; `exit` returns to the menu |
| `d` | detach |
| `x` | close the window (the worktree and branch stay; `stux rm` removes them) |

## Configuration

Settings live in `~/.stux/config.toml` (or `$STUX_HOME/config.toml`), and every field is optional:

```toml
leader = "C-]"
claude_bin = "claude"
claude_args = []                 # e.g. ["--permission-mode", "acceptEdits"]
worktree_root = "~/.stux/worktrees"
```

## Development

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

The integration tests need `tmux` and `git`. They run each test on its own tmux socket, with a temp `STUX_HOME` and a fake `claude` script.

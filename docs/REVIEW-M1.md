# stux M1 (board) + exit menu / leader — Code Review

VERDICT: APPROVED (no blockers; the nits are worth doing before a public release)

Scope reviewed: `fb63db8` (M1 board) and `b5bc013..8aeedad` (exit menu, default leader `C-]`).
`cargo test` passes (27 unit, 6 board, 14 m0) and `clippy -D warnings` is clean.

I drove the real binary on a throwaway socket (`stux-rev-m1`) with a temp `STUX_HOME`, two repos and a fake claude. Screens were captured with `capture-pane` and keys sent with `send-keys`. I did not touch `~/.stux` or the `stux` socket.

## Verified behaviour

| Area | Result |
|---|---|
| Plain `stux` | Starts the server with the board as window 0, tagged `@stux_board`. |
| Scope | Inside repo `alpha`: `@stux_scope=alpha` and only alpha's cards are shown. Outside any repo: scope "" (all projects). `Tab` toggles between the two. |
| Board screen | Header, project sections with counts, bordered cards (status · age · id, branch, preview cropped above the `────` input box), selected card highlighted, footer with key hints and `C-] b: back here`. The `?` overlay is clean. It reads like lazygit/htop. |
| `x` on a clean session | Asks `[y/N]`; `y` removes it. |
| `x` on a dirty session | `y` → "has uncommitted changes — F to force-remove (changes are lost)". Only `F` forces; any other key cancels. After `F` the worktree is gone and the branch is kept. |
| `Enter` on a detached session | Killing its window shows `detached`; `G` + `Enter` opens a new window, and the fresh relaunch path runs because no transcript exists. |
| Board recreation | After `kill-window board`, `stux` recreates it as the first window with `@stux_board`. |
| Panic restore | `ratatui::init()` installs ratatui's panic hook, which restores the terminal. `restore()` also runs on error return. |
| Exit menu | Killing claude shows "claude killed by signal 15" and the r/s/d/x menu. `ls` shows `exited`. `C-c`/`C-z` at the menu are ignored (the pane stays alive). `r` relaunches, and `ls` shows `running` again. |
| `C-z` inside claude | Not suspended, because the pane's process group is orphaned (see nit 6). The fake stayed `S+`, and `C-c` then reached the child and brought up the menu. |

## Blockers

None.

## Nits

### Dependencies
1. **Trim ratatui's default features** (`Cargo.toml`). Total normal-dependency crates are **110**, of which ratatui alone accounts for 83. With
   ```toml
   ratatui = { version = "0.30", default-features = false, features = ["crossterm"] }
   ```
   the total drops to **101**. I checked that stux builds unchanged with that line (a copy in the scratchpad). The board only uses `Block`/`Paragraph`/`Clear`/layout/style/text, so nothing is lost.
   - This is worth doing, but it is not dramatic. Most of the weight is `ratatui-core` + `crossterm` + `instability`/`darling`/`syn` (proc-macros), and those stay.
   - Going further would mean dropping ratatui for raw crossterm drawing, which the cut does not justify. Keep ratatui.
   - Also check whether `uuid`'s `serde` feature is needed (it is, for `Session.claude_session`; fine).

### Correctness
2. **A dead board is a dead end from inside tmux** (`src/tmux_conf.rs:36`). If `_board` panics or errors, `remain-on-exit` keeps a dead pane, and `C-] b` selects it. It is only respawned by running `stux` from outside. Make `b` respawn it when dead, e.g.
   `bind -T stux b run-shell -C '…select-window…' \; if -F '#{pane_dead}' 'respawn-pane'`.
   For `respawn-pane` without a command to work, give the board window its start command (it does, through `new-window … _board`).
3. **`resume_session` presses `r` into a pane** (`src/commands/mod.rs:178`) whenever `@stux_exited` is set. That includes while the user is inside the menu's `s` shell, where it types `r` at the shell prompt; zsh's `r` builtin re-runs the last command if Enter follows. Unset `@stux_exited` (or set `@stux_menu_shell`) while the shell runs, and skip the send-keys in that state.
4. **Typed-ahead keys hit the menu.** If claude crashes while the user is typing, the buffered bytes go to `read_key` (`src/commands/run.rs:212`), and `x`/`d` act immediately. Call `libc::tcflush(0, libc::TCIFLUSH)` before printing the menu (`run.rs:165`).
5. **`validate_leader` accepts `C-[`** (`src/config.rs:107`). `C-[` is Escape, which would steal `Esc` from Claude, against SPEC §5.2. Reject `C-[` and `Escape`. Also note in the README that `C-a` (the user's choice) shadows Claude's start-of-line; `C-a C-a` sends it.

### Exit-menu code (`src/commands/run.rs`)
6. **The `WIFSTOPPED` branch (`run.rs:132`) is effectively unreachable.** `_run` is the process-group leader and its parent (the tmux server) is in another session, so the group is orphaned, and the kernel discards terminal stop signals for it. I verified this: `C-z` on the fake left it `S+`. Keep the branch as a harmless fallback with a comment saying why it rarely fires, or delete it together with `kill(0, SIGCONT)`.
   - The rest is sound: `SIG_IGN` for INT/QUIT/TSTP in `_run`, `SIG_DFL` restored in `pre_exec` (both async-signal-safe), and `waitpid` retried on `EINTR`.
7. **`stty` subprocesses** (`run.rs:200-235`) are fine at this frequency, and they avoid a termios dependency. `libc::tcgetattr`/`tcsetattr` is about 10 lines with the `libc` you already pull in, and would remove three process spawns per keypress in the menu. That is optional.
8. **Cosmetic:** the first menu line rendered without its two-space indent after "claude killed by signal 15". Print `\r\n` explicitly, because claude may leave `onlcr` off until the stty restore.

### UX / help
9. **The header says "3 sessions" while scoped to a project showing 2** (`src/board/view.rs:96`). Count the visible cards, or show "2 of 3".
10. **`stux -h` prints the whole Examples + Board keys block,** because clap shows `after_help` for both `-h` and `--help` (`src/cli.rs:42`). Use `after_long_help` for the keys and leader text so that `-h` stays short, the way fzf and lazygit do it.
11. **The tmux `?` popup** (`tmux_conf.rs:41`, `-w 44 -h 14`) should be sized from the `HELP` line count, so adding `b` (now listed) never clips it.
12. **Card age is time since creation.** Label it ("created 9s") or switch it to last activity (`#{window_activity}`), which is more useful on a board.

## Cleanup
- The `stux-rev-m1` server is killed and its socket file deleted.
- The scratch copy and build dir are removed.
- No real claude was run.
- The user's `stux` socket and `~/.stux` were untouched.

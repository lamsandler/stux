# stux M0 — Code Review (round 2)

VERDICT: APPROVED

The blocker is fixed and the nits I checked are addressed. `cargo test` passes: 13 unit and 12 integration tests. M0 meets its SPEC §13 "done when" criteria, except two things that can only be checked by hand: cycling with `C-Space l`, and the trust behaviour on a real worktree. Run those in the release smoke test.

## Blocker 1: resolved

- **Reproduced the fix.** `stux new x </dev/null` (no `--no-attach`) printed the session, exited **0**, and `ls` showed exactly one running session.
- **Code** (`src/commands/new.rs:88-96`): stux attaches only when stdin is a terminal or the caller is already inside the stux server, and never when `STUX_SESSION_ID` is set. That last rule also fixes the old nit 2, where a session's Bash tool would switch the user's view.
- **Test:** `new_without_terminal_succeeds_without_attaching`.

## Nits: spot-checked

| Nit | Status |
|---|---|
| 1 `deny_unknown_fields` | Fixed. Unknown keys now produce a warning on stderr and the command exits 0 (verified with `bogus_key = 1`); covered by a test. |
| 2 `new` switches the user's client | Fixed (`STUX_SESSION_ID` check). |
| 3 `capture_many` all-or-nothing | Fixed (`live.rs:62`, `unwrap_or_default`). If the capture fails, sessions show as `running` rather than `trust?`, which is acceptable. |
| 4 `rm` accepts a prefix | Fixed. New `resolve_exact`; `stux rm f` is refused (verified); covered by a test. |
| 5 leader validation / stale binding | Fixed. `"C-x; kill-server"` is rejected with a clear error (verified). The old `bind -n` is unbound when the leader changes; covered by a test. |
| 11 marker nonce | Fixed (`tmux.rs:112`). |
| Tests | Added: clean `rm` keeps the branch, failed create rolls back (no state, branch or directory), the leader keys are bound in a live tmux, `detached` after `kill-server` stays detached even when a new session reuses a window id, non-TTY `new`, unknown config keys. |

I did not re-check nits 6–10 and 12–15 (`resolve_bin` details, symlinked repo paths, README wording). None of them was blocking, and the developer reports them done.

## Remaining (non-blocking, carry into M1)
- Manual smoke test: `C-Space l`/`h` cycling, `C-Space ?` popup rendering, and the real-worktree trust spike. Record the spike result in SPEC §8.
- When a capture fails, `trust?` drops silently. Consider logging that once per command.

Cleanup: the throwaway servers are killed and their socket files removed, the scratch directory is deleted, and no real claude was run.

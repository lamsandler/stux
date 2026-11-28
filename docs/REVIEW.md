# stux SPEC v0.3 — Tech Lead Review (round 3)

VERDICT: APPROVED

v0.3 resolves both round-2 blockers and adds no new blocking problems. The spec is small and clear: three concepts, an M0 of four commands, eight crates. Every launch-path risk I could reproduce is now covered by a concrete mechanism and an integration test. Build it.

## Round-2 blockers: status

| # | Status | Notes |
|---|---|---|
| B1 window-id reuse | Resolved | `tmux_window` is removed. Every lookup goes through `list-windows -a` and matches on `@stux_id`. `_run` tags its own window first. The M2 "done when" check and an integration test both cover the reused `@1`. |
| B2 prompt consumed / resume of an unstarted conversation | Resolved | `prompt` is never cleared, and `started` is set by `UserPromptSubmit`. An unstarted session relaunches fresh with a **new uuid**. That is correct: it does not depend on whether claude accepts a reused `--session-id`, and nothing is lost because nothing was sent. A fake-claude integration test covers both branches. |

Round-2 suggestions N1–N8 are all addressed: PATH prepend, `wait --timeout 100`, reworded hooks claim, `n` popup `-d <repo>`, lock not held across git, stdin drain, gated trust detection, one-line `done` / `--file`.

---

## Blocking issues

None.

---

## Non-blocking suggestions

1. **`_run` should not hard-code `-L stux`.** §7.2 step 1 uses `tmux -L stux set -w …`, but integration tests run on `stux-test-<pid>-<n>` sockets. Inside the pane, `$TMUX` already names the right server, so a plain `tmux set -w -t "$TMUX_PANE" @stux_id <id>` (no `-L`) works everywhere. Otherwise pass the socket through the env (`-e STUX_TMUX_SOCKET=…`). Use the same rule for any tmux call made from inside a session, such as `spawn`.
2. **`started` depends on hooks firing.** If hooks never run, for example under `--bare`, `--safe-mode`, `disableAllHooks`, or a broken sandbox, `resume` silently relaunches fresh with a new uuid. The old conversation is not deleted (it stays in `claude --resume`), but it is no longer attached to the session. Cheap fixes:
   - Have `resume` print "never started → fresh relaunch" when it takes that branch.
   - Have `doctor` flag `claude_args` that disable hooks.

   Sessions created before M2 (M0/M1, with no hooks) all have `started = false`. That is acceptable pre-1.0, but say so in the M2 release notes.
3. **Resume argv repeats `--append-system-prompt`.** This is harmless, because snapshot mode reuses the recorded prompt. It is fine to keep the argv builder uniform, but say in a comment that the repeat is intentional.
4. **`list-windows -a` on every `ls`/board tick.** This is fine. Reuse the single batched tmux call from §5.1 so one tick stays one process.

---

## Checks to run when the tool exists (not blocking)

**M0**
- Worktree trust inheritance: is a `git worktree` of a trusted repo trusted? (§8 spike)
- A `;`/newline prompt arrives intact through `_run` → `-- <prompt>`, which confirms Commander's handling of `--` and variadic `--allowedTools` end to end.
- `_run` self-tagging works on the real `stux` socket and on the test sockets (suggestion 1).

**M2**
- Hooks given through `--settings` fire alongside one **user-level** hook.
- `UserPromptSubmit` fires for the positional initial prompt, so `started` gets set without a typed message.
- `claude --resume <uuid>` works for a started session in a respawned pane; the `--session-id` + `--name` combination shows in the `/resume` picker.
- The fresh relaunch after "No, exit" at the trust dialog uses the new uuid and the original prompt.
- The preview crop (the `────` rule) and the `Accessing workspace` string still match the current Claude release.

---

## Decisions on open questions

All decided in rounds 1–2 and adopted. Nothing new is open; worktree trust inheritance is an M0 spike with a safe default (assume it is not inherited).

## Verified this round

Spec review only. No claude sessions were launched, no tmux server was started, and no files outside the repo were touched. Round-2 verifications (window-id reuse, in-pane `@stux_id` self-tagging) still apply.

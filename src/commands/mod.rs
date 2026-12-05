mod attach;
mod ls;
pub mod new;
pub mod project;
pub mod rm;
mod run;

use anyhow::{Context, Result, bail};

use crate::cli::{Cli, Cmd};
use crate::config::{Ctx, StartMode};
use crate::state::{self, Session};
use crate::tmux::{SESSION, Tmux, Window};
use crate::{git, live, tmux_conf};

pub fn dispatch(cli: Cli) -> Result<()> {
    // `_run` must not depend on anything but its session id and $TMUX.
    if let Some(Cmd::Run { id, resume }) = &cli.cmd {
        return run::run(id, *resume);
    }
    if let Some(Cmd::Shell { id }) = &cli.cmd {
        return run::shell(id);
    }
    let ctx = Ctx::load()?;
    match cli.cmd {
        None => attach::attach(&ctx, cli.id.as_deref()),
        Some(Cmd::New {
            name,
            prompt,
            base,
            resume,
            fork,
            shell,
            claude,
            no_attach,
        }) => {
            let mode = match (shell, claude) {
                (true, _) => Some(StartMode::Shell),
                (_, true) => Some(StartMode::Claude),
                _ => None,
            };
            new::new(&ctx, name, prompt, base, resume, fork, mode, no_attach)
        }
        Some(Cmd::Ls { json }) => ls::ls(&ctx, json),
        Some(Cmd::Rm { id, force }) => rm::rm(&ctx, &id, force),
        Some(Cmd::Project(cmd)) => project::run(&ctx, cmd),
        Some(Cmd::Board) => crate::board::run(&ctx),
        // Run by the `window-unlinked` hook: silent, never fails loudly.
        Some(Cmd::Layout) => {
            let _ = relayout(&ctx, &outer_tmux(&ctx));
            Ok(())
        }
        Some(Cmd::Focus { what, pane }) => {
            if let Err(e) = focus_from_key(&ctx, &what, &pane) {
                let _ = outer_tmux(&ctx).run(&["display-message", &format!("stux: {e:#}")]);
            }
            Ok(())
        }
        Some(Cmd::Run { .. } | Cmd::Shell { .. }) => unreachable!("handled above"),
    }
}

/// tmux client for the stux server, as seen from outside it.
pub fn outer_tmux(ctx: &Ctx) -> Tmux {
    Tmux::outer(&ctx.socket, ctx.home.join("tmux.conf"))
}

/// Environment every window stux creates gets, so `stux` inside it talks to the same server/home.
fn window_env(ctx: &Ctx) -> Vec<String> {
    vec![
        "-e".into(),
        format!("STUX_HOME={}", ctx.home.display()),
        "-e".into(),
        format!("STUX_TMUX_SOCKET={}", ctx.socket),
    ]
}

fn exe() -> Result<String> {
    Ok(std::env::current_exe()
        .context("locating the stux binary")?
        .to_string_lossy()
        .into_owned())
}

/// Write tmux.conf, make sure the `stux` tmux session exists, and that it has a board window.
/// On a fresh server the board starts on `initial` (set in the same tmux call that starts the
/// board, so its first frame already shows the right view).
pub fn ensure_session(ctx: &Ctx, initial: &crate::board::View) -> Result<Tmux> {
    std::fs::create_dir_all(&ctx.home)?;
    let conf = ctx.home.join("tmux.conf");
    std::fs::write(
        &conf,
        tmux_conf::render(
            &ctx.cfg.leader,
            &exe()?,
            tmux_conf::clipboard_command().as_deref(),
        ),
    )
    .with_context(|| format!("writing {}", conf.display()))?;
    let t = outer_tmux(ctx);
    let fresh = !t.has_session();
    if !fresh {
        // If the leader changed, drop the old root binding before re-sourcing.
        let old = t.run(&["show-options", "-gqv", "@stux_leader"])?;
        let old = old.trim();
        if !old.is_empty() && old != ctx.cfg.leader {
            let _ = t.run(&["unbind-key", "-n", old]);
        }
        t.run(&["source-file", &conf.to_string_lossy()])?;
        set_global_env(ctx, &t)?;
        ensure_board(ctx, &t)?;
    } else {
        let cwd = std::env::current_dir().unwrap_or_else(|_| ctx.home.clone());
        let mut args: Vec<String> = vec![
            "start-server".into(),
            ";".into(),
            "set-option".into(),
            "-g".into(),
            "@stux_scope".into(),
            initial.to_option(),
            ";".into(),
        ];
        args.extend(["new-session", "-d", "-P", "-F", "#{window_id}", "-s"].map(String::from));
        args.extend([SESSION.into(), "-n".into(), "board".into(), "-c".into()]);
        args.push(cwd.to_string_lossy().into_owned());
        args.extend(window_env(ctx));
        args.extend([exe()?, "_board".into()]);
        let w = t.run(&args)?;
        tag_board(&t, w.trim())?;
        set_global_env(ctx, &t)?;
    }
    Ok(t)
}

/// Server-wide environment, so a bare `respawn-pane` (the leader `b` binding reviving a dead
/// board) still points at the right home and socket.
fn set_global_env(ctx: &Ctx, t: &Tmux) -> Result<()> {
    t.run(&[
        "set-environment",
        "-g",
        "STUX_HOME",
        &ctx.home.to_string_lossy(),
    ])?;
    t.run(&["set-environment", "-g", "STUX_TMUX_SOCKET", &ctx.socket])?;
    // Inherited from a shell inside some stux session: not true for the server's windows.
    let _ = t.run(&["set-environment", "-g", "-u", "STUX_SESSION_ID"]);
    Ok(())
}

/// Identifies the stux binary on disk (path + mtime), so a board started by an older build
/// can be noticed and restarted after `cargo install`.
fn build_stamp() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return String::new();
    };
    let mtime = std::fs::metadata(&exe)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    format!("{}@{mtime}", exe.display())
}

fn tag_board(t: &Tmux, w: &str) -> Result<()> {
    t.run(&["set-option", "-w", "-t", w, "@stux_board", "1"])?;
    t.run(&[
        "set-option",
        "-w",
        "-t",
        w,
        "@stux_board_build",
        &build_stamp(),
    ])?;
    Ok(())
}

/// The board window's id; recreates it (as the first window) if it was killed,
/// and restarts it if its process died or it runs an older stux build.
pub fn ensure_board(ctx: &Ctx, t: &Tmux) -> Result<String> {
    const SEP: char = '\u{1f}';
    let out = t.run(&[
        "list-windows",
        "-t",
        &format!("={SESSION}"),
        "-F",
        "#{window_id}\u{1f}#{@stux_board}\u{1f}#{pane_dead}\u{1f}#{@stux_board_build}\u{1f}#{pane_id}",
    ])?;
    for line in out.lines() {
        if let [w, "1", dead, build, pane] = line.split(SEP).collect::<Vec<_>>().as_slice() {
            // Never restart the board from inside itself (e.g. its `n` creating a session).
            let is_self = std::env::var("TMUX_PANE").is_ok_and(|p| p == *pane);
            let stale = *build != build_stamp() && !is_self;
            if *dead == "1" || stale {
                let mut args: Vec<String> = vec!["respawn-pane".into(), "-k".into()];
                args.extend(["-t".into(), w.to_string()]);
                args.extend(window_env(ctx));
                args.extend([exe()?, "_board".into()]);
                t.run(&args)?;
                tag_board(t, w)?;
            }
            return Ok(w.to_string());
        }
    }
    let mut args: Vec<String> = ["new-window", "-d", "-b", "-P", "-F", "#{window_id}", "-t"]
        .map(String::from)
        .into();
    args.extend([format!("={SESSION}:^"), "-n".into(), "board".into()]);
    args.extend(window_env(ctx));
    args.extend([exe()?, "_board".into()]);
    let w = t.run(&args)?.trim().to_string();
    tag_board(t, &w)?;
    let _ = relayout(ctx, t);
    Ok(w)
}

/// Group the tab bar: board first, then session windows by project (registration order,
/// sessions by creation), then anything else (`tmux::layout`).
pub fn relayout(ctx: &Ctx, t: &Tmux) -> Result<()> {
    let st = state::read(&ctx.home)?;
    let mut order: Vec<(String, String)> = Vec::new();
    let mut projects: Vec<&str> = st.projects.iter().map(|p| p.name.as_str()).collect();
    // Sessions of an unregistered project still form a group, after the registered ones.
    for s in &st.sessions {
        if !projects.contains(&s.project.as_str()) {
            projects.push(&s.project);
        }
    }
    for p in projects {
        let mut ss: Vec<_> = st.sessions.iter().filter(|s| s.project == p).collect();
        ss.sort_by_key(|s| s.created_at);
        order.extend(ss.iter().map(|s| (s.id.clone(), s.project.clone())));
    }
    crate::tmux::layout(t, &order)
}

/// Has Claude ever run for this session (so starting it again means resuming)?
pub fn claude_used(s: &Session) -> bool {
    s.started || s.fork_from.is_some() || crate::claude::transcript_exists(s.claude_session)
}

/// `-c <worktree> -e ... <stux> _run|_shell <id>`: the tail of a new-window / split-window /
/// respawn-pane call that starts pane `mode` for session `s`. Claude resumes when it ran before.
fn pane_args(ctx: &Ctx, s: &Session, mode: StartMode) -> Result<Vec<String>> {
    let mut args: Vec<String> = vec!["-c".into(), s.worktree.to_string_lossy().into_owned()];
    args.extend(["-e".into(), format!("STUX_SESSION_ID={}", s.id)]);
    args.extend(window_env(ctx));
    // tmux only ever sees ids: user text never reaches its command parser (SPEC §7.1).
    match mode {
        StartMode::Shell => args.extend([exe()?, "_shell".into(), s.id.clone()]),
        StartMode::Claude => {
            if !s.claude {
                state::update(&ctx.home, |st| {
                    if let Some(x) = st.sessions.iter_mut().find(|x| x.id == s.id) {
                        x.claude = true;
                    }
                    Ok(())
                })?;
            }
            args.extend([exe()?, "_run".into(), s.id.clone()]);
            if claude_used(s) {
                args.push("--resume".into());
            }
        }
    }
    Ok(args)
}

/// Open a new window for a session, starting with pane `mode`; returns the window id.
pub fn spawn_window(ctx: &Ctx, t: &Tmux, s: &Session, mode: StartMode) -> Result<String> {
    let mut args: Vec<String> = ["new-window", "-d", "-P", "-F", "#{window_id}", "-t"]
        .map(String::from)
        .into();
    args.extend([format!("={SESSION}:"), "-n".into(), s.name.clone()]);
    args.extend(pane_args(ctx, s, mode)?);
    let w = t.run(&args)?.trim().to_string();
    // Window ids survive moves, so `w` stays valid.
    let _ = relayout(ctx, t);
    Ok(w)
}

/// Show pane `mode` of a session's window, creating it (split, then zoomed) when missing.
/// The window stays zoomed if it was, so one terminal fills the screen at a time.
pub fn focus(ctx: &Ctx, t: &Tmux, s: &Session, w: &Window, mode: StartMode) -> Result<()> {
    let existing = match mode {
        StartMode::Shell => &w.shell_pane,
        StartMode::Claude => &w.claude_pane,
    };
    if let Some(p) = existing {
        t.run(&["select-pane", "-Z", "-t", p])?;
        return Ok(());
    }
    let mut args: Vec<String> = ["split-window", "-h", "-P", "-F", "#{pane_id}", "-t"]
        .map(String::from)
        .into();
    args.push(w.window_id.clone());
    args.extend(pane_args(ctx, s, mode)?);
    let p = t.run(&args)?.trim().to_string();
    t.run(&["resize-pane", "-Z", "-t", &p])?;
    Ok(())
}

/// Window showing session `q`, with pane `mode` in front (`None`: whatever it shows now).
/// A detached session gets a new window: `mode`, or else Claude if it ever ran, else a shell.
pub fn open_in(ctx: &Ctx, t: &Tmux, q: &str, mode: Option<StartMode>) -> Result<String> {
    let st = state::read(&ctx.home)?;
    let s = st.resolve(q)?.clone();
    if let Some(w) = live::windows_by_id(t)?.remove(&s.id) {
        if let Some(m) = mode {
            focus(ctx, t, &s, &w, m)?;
        }
        return Ok(w.window_id);
    }
    if !s.worktree.exists() {
        bail!(
            "worktree {} is gone; remove the session with `stux rm {}`",
            s.worktree.display(),
            s.id
        );
    }
    let mode = mode.unwrap_or(if s.claude || claude_used(&s) {
        StartMode::Claude
    } else {
        StartMode::Shell
    });
    spawn_window(ctx, t, &s, mode)
}

/// Window showing session `q`; a detached session gets a new window.
pub fn open_session(ctx: &Ctx, t: &Tmux, q: &str) -> Result<String> {
    open_in(ctx, t, q, None)
}

/// Resume Claude in session `q` and bring its pane to the front: reopen if detached, start it
/// if the window only has a shell, press `r` in its exit menu if it exited, restart `_run` if
/// its pane died. Returns the window id.
pub fn resume_session(ctx: &Ctx, t: &Tmux, q: &str) -> Result<String> {
    let st = state::read(&ctx.home)?;
    let s = st.resolve(q)?.clone();
    let Some(w) = live::windows_by_id(t)?.remove(&s.id) else {
        return open_in(ctx, t, &s.id, Some(StartMode::Claude));
    };
    let Some(pane) = w.claude_pane.clone() else {
        focus(ctx, t, &s, &w, StartMode::Claude)?;
        return Ok(w.window_id);
    };
    if w.dead {
        let mut args: Vec<String> = vec!["respawn-pane".into(), "-k".into()];
        args.extend(["-t".into(), pane.clone()]);
        args.extend(pane_args(ctx, &s, StartMode::Claude)?);
        t.run(&args)?;
    } else if w.exited && w.shell {
        bail!(
            "{} has a shell open from its exit menu; exit the shell, then press r there",
            s.name
        );
    } else if w.exited {
        t.run(&["send-keys", "-t", &pane, "r"])?;
    }
    t.run(&["select-pane", "-Z", "-t", &pane])?;
    Ok(w.window_id)
}

/// `stux _focus <shell|claude|other> <pane>`, run by the leader keys t / c / o from inside a
/// session window. Errors go to the status line, since nobody sees run-shell's output.
pub fn focus_from_key(ctx: &Ctx, what: &str, pane: &str) -> Result<()> {
    let t = outer_tmux(ctx);
    let wid = t.run(&["display-message", "-p", "-t", pane, "#{window_id}"])?;
    let Some(w) = live::windows_by_id(&t)?
        .into_values()
        .find(|w| w.window_id == wid.trim())
    else {
        bail!("not a session window (open one from the board)");
    };
    let mode = match what {
        "shell" => StartMode::Shell,
        "claude" => StartMode::Claude,
        // The other one: from Claude to the shell and back (like vim's Ctrl-^).
        _ if w.claude_pane.as_deref() == Some(w.pane_id.as_str()) => StartMode::Shell,
        _ => StartMode::Claude,
    };
    let s = state::read(&ctx.home)?.session(&w.stux_id)?.clone();
    focus(ctx, &t, &s, &w, mode)
}

/// Project whose repo (or one of its worktrees) contains the current directory.
pub fn project_for_cwd(ctx: &Ctx) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let repo = git::main_checkout(&cwd).ok()?.canonicalize().ok()?;
    let st = state::read(&ctx.home).ok()?;
    st.projects
        .iter()
        .find(|p| p.repo == repo)
        .map(|p| p.name.clone())
}

/// What the board shows (stored in `@stux_scope`; see `board::View`).
pub fn set_scope(t: &Tmux, view: &crate::board::View) -> Result<()> {
    t.run(&["set-option", "-g", "@stux_scope", &view.to_option()])
        .map(|_| ())
}

/// Set the board's view only if nothing chose one yet (fresh server): the first `stux new`
/// lands the board on that project.
pub fn init_scope(t: &Tmux, view: &crate::board::View) -> Result<()> {
    if t.run(&["show-options", "-gq", "@stux_scope"])?
        .trim()
        .is_empty()
    {
        set_scope(t, view)?;
    }
    Ok(())
}

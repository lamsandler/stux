mod attach;
mod ls;
pub mod new;
pub mod rm;
mod run;

use anyhow::{Context, Result, bail};

use crate::cli::{Cli, Cmd};
use crate::config::Ctx;
use crate::state::{self, Session};
use crate::tmux::{SESSION, Tmux};
use crate::{git, live, tmux_conf};

pub fn dispatch(cli: Cli) -> Result<()> {
    // `_run` must not depend on anything but its session id and $TMUX.
    if let Some(Cmd::Run { id, resume }) = &cli.cmd {
        return run::run(id, *resume);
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
            no_attach,
        }) => new::new(&ctx, name, prompt, base, resume, fork, no_attach),
        Some(Cmd::Ls { json }) => ls::ls(&ctx, json),
        Some(Cmd::Rm { id, force }) => rm::rm(&ctx, &id, force),
        Some(Cmd::Board) => crate::board::run(&ctx),
        Some(Cmd::Run { .. }) => unreachable!("handled above"),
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
pub fn ensure_session(ctx: &Ctx) -> Result<Tmux> {
    std::fs::create_dir_all(&ctx.home)?;
    let conf = ctx.home.join("tmux.conf");
    std::fs::write(&conf, tmux_conf::render(&ctx.cfg.leader))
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
        let mut args: Vec<String> = ["new-session", "-d", "-P", "-F", "#{window_id}", "-s"]
            .map(String::from)
            .into();
        args.extend([SESSION.into(), "-n".into(), "board".into(), "-c".into()]);
        args.push(cwd.to_string_lossy().into_owned());
        args.extend(window_env(ctx));
        args.extend([exe()?, "_board".into()]);
        let w = t.run(&args)?;
        t.run(&["set-option", "-w", "-t", w.trim(), "@stux_board", "1"])?;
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
    Ok(())
}

/// The board window's id; recreates it (as the first window) if it was killed,
/// and restarts it if its process died.
pub fn ensure_board(ctx: &Ctx, t: &Tmux) -> Result<String> {
    let out = t.run(&[
        "list-windows",
        "-t",
        &format!("={SESSION}"),
        "-F",
        "#{window_id} #{@stux_board} #{pane_dead}",
    ])?;
    for line in out.lines() {
        if let [w, "1", dead] = line.split(' ').collect::<Vec<_>>().as_slice() {
            if *dead == "1" {
                let mut args: Vec<String> = vec!["respawn-pane".into(), "-k".into()];
                args.extend(["-t".into(), w.to_string()]);
                args.extend(window_env(ctx));
                args.extend([exe()?, "_board".into()]);
                t.run(&args)?;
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
    t.run(&["set-option", "-w", "-t", &w, "@stux_board", "1"])?;
    Ok(w)
}

/// Start `_run` for a session in a new window; returns the window id.
pub fn spawn_window(ctx: &Ctx, t: &Tmux, s: &Session, resume: bool) -> Result<String> {
    let mut args: Vec<String> = ["new-window", "-d", "-P", "-F", "#{window_id}", "-t"]
        .map(String::from)
        .into();
    args.extend([
        format!("={SESSION}:"),
        "-n".into(),
        s.name.clone(),
        "-c".into(),
    ]);
    args.push(s.worktree.to_string_lossy().into_owned());
    args.extend(["-e".into(), format!("STUX_SESSION_ID={}", s.id)]);
    args.extend(window_env(ctx));
    // tmux only ever sees ids: user text never reaches its command parser (SPEC §7.1).
    args.extend([exe()?, "_run".into(), s.id.clone()]);
    if resume {
        args.push("--resume".into());
    }
    Ok(t.run(&args)?.trim().to_string())
}

/// Window showing session `q`; a detached session gets a new window that resumes it.
pub fn open_session(ctx: &Ctx, t: &Tmux, q: &str) -> Result<String> {
    let st = state::read(&ctx.home)?;
    let s = st.resolve(q)?.clone();
    if let Some(w) = live::windows_by_id(t)?.remove(&s.id) {
        return Ok(w.window_id);
    }
    if !s.worktree.exists() {
        bail!(
            "worktree {} is gone; remove the session with `stux rm {}`",
            s.worktree.display(),
            s.id
        );
    }
    spawn_window(ctx, t, &s, true)
}

/// Resume session `q`: reopen if detached, press `r` in its exit menu if claude exited,
/// restart `_run` if its pane died. Returns the window id.
pub fn resume_session(ctx: &Ctx, t: &Tmux, q: &str) -> Result<String> {
    let st = state::read(&ctx.home)?;
    let s = st.resolve(q)?.clone();
    let Some(w) = live::windows_by_id(t)?.remove(&s.id) else {
        return open_session(ctx, t, &s.id);
    };
    if w.dead {
        let mut args: Vec<String> = vec!["respawn-pane".into(), "-k".into()];
        args.extend(["-t".into(), w.pane_id.clone(), "-c".into()]);
        args.push(s.worktree.to_string_lossy().into_owned());
        args.extend(["-e".into(), format!("STUX_SESSION_ID={}", s.id)]);
        args.extend(window_env(ctx));
        args.extend([exe()?, "_run".into(), s.id.clone(), "--resume".into()]);
        t.run(&args)?;
    } else if w.exited && w.shell {
        bail!(
            "{} has a shell open from its exit menu; exit the shell, then press r there",
            s.name
        );
    } else if w.exited {
        t.run(&["send-keys", "-t", &w.pane_id, "r"])?;
    }
    Ok(w.window_id)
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

/// Board scope: a project name, or "" for all projects.
pub fn set_scope(t: &Tmux, project: Option<&str>) -> Result<()> {
    t.run(&["set-option", "-g", "@stux_scope", project.unwrap_or("")])
        .map(|_| ())
}

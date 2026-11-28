use anyhow::{Context, Result, bail};
use std::io::IsTerminal;
use std::os::unix::process::CommandExt;

use super::ensure_session;
use crate::config::Ctx;
use crate::tmux::{SESSION, Tmux};
use crate::{live, state};

/// `stux [<id>]`: start the server if needed, then attach (or switch-client when already inside it).
pub fn attach(ctx: &Ctx, id: Option<&str>) -> Result<()> {
    let t = ensure_session(ctx)?;
    let window = match id {
        Some(q) => Some(window_of(ctx, &t, q)?),
        None => None,
    };
    attach_to(&t, window.as_deref())
}

/// Window currently showing session `q` (looked up by `@stux_id`, never by a stored window id).
pub fn window_of(ctx: &Ctx, t: &Tmux, q: &str) -> Result<String> {
    let st = state::read(&ctx.home)?;
    let s = st.resolve(q)?;
    match live::windows_by_id(t)?.remove(&s.id) {
        Some(w) => Ok(w.window_id),
        None => bail!("session {} ({}) has no window (detached)", s.id, s.name),
    }
}

pub fn attach_to(t: &Tmux, window: Option<&str>) -> Result<()> {
    let target = window.unwrap_or(SESSION);
    if let Some(w) = window {
        t.run(&["select-window", "-t", w])?;
    }
    if inside_this_server(t) {
        t.run(&["switch-client", "-t", target])?;
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("not attaching: stdin is not a terminal");
    }
    // Attaching from another tmux server works once $TMUX is cleared.
    let err = t
        .command()
        .args(["attach-session", "-t", &format!("={SESSION}")])
        .env_remove("TMUX")
        .exec();
    Err(err).context("exec tmux attach")
}

pub(super) fn inside_this_server(t: &Tmux) -> bool {
    let Ok(ours) = std::env::var("TMUX") else {
        return false;
    };
    let ours = ours.split(',').next().unwrap_or_default().to_string();
    t.run(&["display-message", "-p", "#{socket_path}"])
        .map(|p| p.trim() == ours)
        .unwrap_or(false)
}

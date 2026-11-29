use anyhow::{Context, Result, bail};
use std::io::IsTerminal;
use std::os::unix::process::CommandExt;

use super::{ensure_board, ensure_session, open_session, project_for_cwd, set_scope};
use crate::board::View;
use crate::config::Ctx;
use crate::tmux::{SESSION, Tmux};

/// `stux [<id>]`: start the server if needed, then attach (or switch-client when already
/// inside it) on the board — scoped to the current project — or on session `<id>`.
pub fn attach(ctx: &Ctx, id: Option<&str>) -> Result<()> {
    // Inside a registered repo: its sessions. Anywhere else: the projects view.
    let view = match project_for_cwd(ctx) {
        Some(p) => View::Project(p),
        None => View::Projects,
    };
    let t = ensure_session(ctx, &view)?;
    // Regroup the tabs of a server started by an older stux right away.
    let _ = super::relayout(ctx, &t);
    let window = match id {
        Some(q) => open_session(ctx, &t, q)?,
        None => {
            set_scope(&t, &view)?;
            ensure_board(ctx, &t)?
        }
    };
    attach_to(&t, Some(&window))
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
        bail!(
            "not attaching: stdin is not a terminal (the server is running; run `stux` in a terminal)"
        );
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

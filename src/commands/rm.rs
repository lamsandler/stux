use anyhow::{Result, bail};

use super::outer_tmux;
use crate::config::Ctx;
use crate::{git, live, state};

/// Kill the session's window and remove its worktree. The branch is kept.
pub fn rm(ctx: &Ctx, q: &str, force: bool) -> Result<()> {
    let st = state::read(&ctx.home)?;
    let s = st.resolve_exact(q)?.clone();
    let repo = match st.project(&s.project) {
        Some(p) => p.repo.clone(),
        None => bail!("session {} refers to unknown project {}", s.id, s.project),
    };
    let wt_exists = s.worktree.exists();
    // Check before killing anything, so a refused rm leaves Claude running.
    if wt_exists && !force && git::is_dirty(&s.worktree)? {
        bail!(
            "worktree {} has uncommitted changes; commit them or use `stux rm {} --force`",
            s.worktree.display(),
            s.id
        );
    }
    let t = outer_tmux(ctx);
    if let Some(w) = live::windows_by_id(&t)?.get(&s.id) {
        t.run(&["kill-window", "-t", &w.window_id])?;
    }
    if wt_exists {
        git::worktree_remove(&repo, &s.worktree, force)?;
    } else {
        git::worktree_prune(&repo)?;
    }
    state::update(&ctx.home, |st| {
        st.sessions.retain(|x| x.id != s.id);
        Ok(())
    })?;
    println!("removed {} ({}); branch {} kept", s.id, s.name, s.branch);
    Ok(())
}

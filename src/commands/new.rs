use anyhow::{Context, Result, bail};
use std::io::IsTerminal;
use std::path::Path;
use uuid::Uuid;

use super::{attach, ensure_session, spawn_window};
use crate::config::Ctx;
use crate::state::{self, Project, Session};
use crate::{git, paths};

/// `stux new`: create a session for the repo containing the current directory.
pub fn new(
    ctx: &Ctx,
    name: Option<String>,
    prompt: Option<String>,
    base: Option<String>,
    no_attach: bool,
) -> Result<()> {
    let cwd = std::env::current_dir()?;
    // Canonical, so a repo reached through a symlink (/tmp vs /private/tmp) registers once.
    let repo = git::main_checkout(&cwd)?
        .canonicalize()
        .context("resolving the repository path")?;
    let (sess, window) = create_session(ctx, &repo, name.as_deref(), prompt, base)?;
    println!(
        "{}  {}  {}  {}",
        sess.id,
        sess.name,
        sess.branch,
        sess.worktree.display()
    );
    // Never turn "created" into "failed": attach only when a human can see it.
    // From inside a stux session (e.g. Claude's Bash tool) don't move the user's view.
    let t = super::outer_tmux(ctx);
    let in_session = std::env::var_os("STUX_SESSION_ID").is_some();
    let can_attach = std::io::stdin().is_terminal() || attach::inside_this_server(&t);
    if no_attach || in_session || !can_attach {
        return Ok(());
    }
    attach::attach_to(&t, Some(&window))
}

/// Create worktree + branch + window for a new session in `repo` (registered if unknown).
/// Returns the session and its window id. Rolls everything back on failure.
pub fn create_session(
    ctx: &Ctx,
    repo: &Path,
    name: Option<&str>,
    prompt: Option<String>,
    base: Option<String>,
) -> Result<(Session, String)> {
    let wanted = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => {
            let s = paths::slugify(n);
            if s.is_empty() {
                bail!("'{n}' has no usable characters for a session name ([a-z0-9-])");
            }
            s
        }
        None => paths::generated_name(),
    };
    let prompt = prompt.filter(|p| !p.trim().is_empty());
    let root = ctx.worktree_root();

    // 1. Reserve project, name, branch and id under the lock (fast git checks only).
    let sess = state::update(&ctx.home, |st| {
        let project = register_project(st, repo)?;
        let wt_dir = root.join(&project.name);
        let name = paths::unique_name(&wanted, |n| {
            st.sessions
                .iter()
                .any(|s| s.project == project.name && s.name == n)
                || git::branch_exists(repo, &format!("stux/{n}"))
                || wt_dir.join(n).exists()
        });
        let id = paths::unique_name(&paths::short_id(), |i| {
            st.sessions.iter().any(|s| s.id == i)
        });
        let s = Session {
            id,
            branch: format!("stux/{name}"),
            worktree: wt_dir.join(&name),
            name,
            project: project.name.clone(),
            parent: None,
            orchestrator: false,
            claude_session: Uuid::new_v4(),
            base: base.clone().unwrap_or_else(|| project.base_branch.clone()),
            prompt: prompt.clone(),
            started: false,
            done: None,
            created_at: state::now(),
        };
        st.sessions.push(s.clone());
        Ok(s)
    })?;

    // 2. Slow work outside the lock; roll back the reservation on failure.
    match create(ctx, repo, &sess) {
        Ok(w) => Ok((sess, w)),
        Err(e) => {
            let _ = state::update(&ctx.home, |st| {
                st.sessions.retain(|s| s.id != sess.id);
                Ok(())
            });
            Err(e)
        }
    }
}

/// Register `repo` if unknown; returns its project.
fn register_project(st: &mut state::State, repo: &Path) -> Result<Project> {
    if let Some(p) = st.projects.iter().find(|p| p.repo == repo) {
        return Ok(p.clone());
    }
    let base = repo
        .file_name()
        .map(|n| paths::slugify(&n.to_string_lossy()))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "project".into());
    let name = paths::unique_name(&base, |n| st.project(n).is_some());
    let p = Project {
        name,
        repo: repo.to_path_buf(),
        base_branch: git::current_branch(repo)?,
    };
    st.projects.push(p.clone());
    Ok(p)
}

/// Create the worktree and the tmux window; returns the window id.
fn create(ctx: &Ctx, repo: &Path, s: &Session) -> Result<String> {
    if let Some(parent) = s.worktree.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    git::worktree_add(repo, &s.branch, &s.worktree, &s.base)?;
    let launched = ensure_session(ctx).and_then(|t| spawn_window(ctx, &t, s, false));
    if launched.is_err() {
        let _ = git::worktree_remove(repo, &s.worktree, true);
        let _ = git::branch_delete_force(repo, &s.branch);
    }
    launched
}

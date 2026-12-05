use anyhow::{Context, Result, bail};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use super::{attach, ensure_session, spawn_window};
use crate::config::{Ctx, StartMode};
use crate::state::{self, Session};
use crate::{claude, git, paths};

/// `stux new`: create a session for the repo containing the current directory.
#[allow(clippy::too_many_arguments)] // one per CLI flag
pub fn new(
    ctx: &Ctx,
    name: Option<String>,
    prompt: Option<String>,
    base: Option<String>,
    // `Some("")`: `--resume` without a value (latest conversation for this repo).
    resume: Option<String>,
    fork: bool,
    // `Some`: --shell / --claude given.
    mode: Option<StartMode>,
    no_attach: bool,
) -> Result<()> {
    let cwd = std::env::current_dir()?;
    // Canonical, so a repo reached through a symlink (/tmp vs /private/tmp) registers once.
    let repo = git::main_checkout(&cwd)?
        .canonicalize()
        .context("resolving the repository path")?;
    let adopt = match resume {
        None => None,
        Some(arg) => Some(adopt_conversation(ctx, &repo, &cwd, Some(&arg), fork)?),
    };
    // A prompt or a conversation to continue only make sense with Claude.
    let mode = if prompt.is_some() || adopt.is_some() {
        StartMode::Claude
    } else {
        mode.unwrap_or(ctx.cfg.default_mode)
    };
    let (sess, window) = create_session(ctx, &repo, name.as_deref(), prompt, base, adopt, mode)?;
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

/// An existing Claude conversation to continue in the new session.
#[derive(Debug, Clone, Copy)]
pub struct Adopt {
    pub conversation: Uuid,
    /// Fork it (new session id) instead of continuing the original.
    pub fork: bool,
}

/// Where to look for a repo's conversations: its main checkout (canonical and as given) and,
/// once registered, its stux worktrees.
pub fn conversation_scope(
    ctx: &Ctx,
    repo: &Path,
    raw: Option<PathBuf>,
) -> (Vec<PathBuf>, Option<PathBuf>) {
    let mut cwds = vec![repo.to_path_buf()];
    if let Some(raw) = raw.filter(|r| r != repo) {
        cwds.push(raw);
    }
    let worktrees = state::read(&ctx.home)
        .ok()
        .and_then(|st| {
            st.projects
                .iter()
                .find(|p| p.repo == repo)
                .map(|p| p.name.clone())
        })
        .map(|name| ctx.worktree_root().join(name));
    (cwds, worktrees)
}

/// The warning shown after adopting a conversation.
pub fn adopt_note(conversation: Uuid, fork: bool) -> String {
    if fork {
        format!("forked {conversation}; the original conversation stays untouched")
    } else {
        format!(
            "{conversation} must not be running anywhere else at the same time; \
             exit it there first, or use fork"
        )
    }
}

/// Resolve `--resume [<uuid-or-prefix>]` and tell the user what was picked.
fn adopt_conversation(
    ctx: &Ctx,
    repo: &Path,
    cwd: &Path,
    arg: Option<&str>,
    fork: bool,
) -> Result<Adopt> {
    let base = claude::config_dir().context("can't locate Claude's config dir (set HOME)")?;
    // Claude records the cwd it ran in; try the canonical repo path and the one we were given.
    let (cwds, worktrees) = conversation_scope(ctx, repo, git::main_checkout(cwd).ok());
    let conversation = claude::resolve_conversation(&base, arg, &cwds, worktrees.as_deref())?;
    if arg.is_none_or(|a| a.trim().is_empty()) {
        eprintln!(
            "stux: resuming the latest conversation for {}: {conversation}",
            repo.display()
        );
    }
    eprintln!("stux: note: {}", adopt_note(conversation, fork));
    Ok(Adopt { conversation, fork })
}

/// Create worktree + branch + window for a new session in `repo` (registered if unknown).
/// The window starts with pane `mode` (forced to Claude by a prompt or `adopt`). With `adopt`,
/// the session continues (or forks) an existing conversation instead of starting a new one.
/// Returns the session and its window id. Rolls everything back on failure.
pub fn create_session(
    ctx: &Ctx,
    repo: &Path,
    name: Option<&str>,
    prompt: Option<String>,
    base: Option<String>,
    adopt: Option<Adopt>,
    mode: StartMode,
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
    let mode = if prompt.is_some() || adopt.is_some() {
        StartMode::Claude
    } else {
        mode
    };
    let root = ctx.worktree_root();

    // 1. Reserve project, name, branch and id under the lock (fast git checks only).
    let sess = state::update(&ctx.home, |st| {
        let project = super::project::register(st, repo)?;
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
            claude_session: match adopt {
                Some(a) if !a.fork => a.conversation,
                _ => Uuid::new_v4(),
            },
            fork_from: adopt.filter(|a| a.fork).map(|a| a.conversation),
            base: base.clone().unwrap_or_else(|| project.base_branch.clone()),
            prompt: prompt.clone(),
            started: false,
            claude: false,
            done: None,
            created_at: state::now(),
        };
        st.sessions.push(s.clone());
        Ok(s)
    })?;

    // 2. Slow work outside the lock; roll back the reservation on failure.
    match create(ctx, repo, &sess, mode) {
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

/// Create the worktree and the tmux window; returns the window id.
fn create(ctx: &Ctx, repo: &Path, s: &Session, mode: StartMode) -> Result<String> {
    if let Some(parent) = s.worktree.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    git::worktree_add(repo, &s.branch, &s.worktree, &s.base)?;
    let view = crate::board::View::Project(s.project.clone());
    let launched = ensure_session(ctx, &view).and_then(|t| {
        // An already-running server that never had a view (started by an older stux) also
        // lands on this project.
        super::init_scope(&t, &view)?;
        spawn_window(ctx, &t, s, mode)
    });
    if launched.is_err() {
        let _ = git::worktree_remove(repo, &s.worktree, true);
        let _ = git::branch_delete_force(repo, &s.branch);
    }
    launched
}

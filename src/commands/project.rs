//! Projects: the git repos stux knows about. `stux project add | ls | rm`.

use anyhow::{Context, Result, bail};
use std::path::Path;

use crate::cli::ProjectCmd;
use crate::config::Ctx;
use crate::state::{self, Project};
use crate::{git, paths};

pub fn run(ctx: &Ctx, cmd: ProjectCmd) -> Result<()> {
    match cmd {
        ProjectCmd::Add { path } => {
            let cwd = std::env::current_dir()?;
            let p = cwd.join(paths::expand_tilde(&path));
            let (p, added) = add(ctx, &p)?;
            let verb = if added {
                "added"
            } else {
                "already registered:"
            };
            println!("{verb} {}  {}", p.name, p.repo.display());
        }
        ProjectCmd::Ls { json } => ls(ctx, json)?,
        ProjectCmd::Rm { name } => {
            let p = remove(ctx, &name)?;
            println!(
                "unregistered {} ({} is untouched)",
                p.name,
                p.repo.display()
            );
        }
    }
    Ok(())
}

/// Register `repo` if unknown (name = directory basename, deduplicated); returns its project.
pub fn register(st: &mut state::State, repo: &Path) -> Result<Project> {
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

/// Register the repo containing `dir` (its main checkout). Returns the project and whether it
/// was newly added.
pub fn add(ctx: &Ctx, dir: &Path) -> Result<(Project, bool)> {
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }
    let repo = git::main_checkout(dir)
        .with_context(|| format!("{} is not inside a git repository", dir.display()))?
        .canonicalize()
        .context("resolving the repository path")?;
    git::ensure_has_commits(&repo)?;
    state::update(&ctx.home, |st| {
        let existed = st.projects.iter().any(|p| p.repo == repo);
        Ok((register(st, &repo)?, !existed))
    })
}

/// Unregister a project. Refused while it still has sessions; never touches the repo.
pub fn remove(ctx: &Ctx, name: &str) -> Result<Project> {
    state::update(&ctx.home, |st| {
        let Some(i) = st.projects.iter().position(|p| p.name == name) else {
            bail!("no project named '{name}' (see `stux project ls`)");
        };
        let n = st.sessions.iter().filter(|s| s.project == name).count();
        if n > 0 {
            bail!(
                "project {name} still has {n} session{}; remove {} first (`stux rm <id>`)",
                if n == 1 { "" } else { "s" },
                if n == 1 { "it" } else { "them" }
            );
        }
        Ok(st.projects.remove(i))
    })
}

fn ls(ctx: &Ctx, json: bool) -> Result<()> {
    let st = state::read(&ctx.home)?;
    let count = |p: &Project| st.sessions.iter().filter(|s| s.project == p.name).count();
    if json {
        let rows: Vec<_> = st
            .projects
            .iter()
            .map(|p| {
                serde_json::json!({
                    "name": p.name, "repo": p.repo, "base_branch": p.base_branch,
                    "sessions": count(p),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if st.projects.is_empty() {
        println!("no projects; add one with `stux project add <path>` or run `stux new` in a repo");
        return Ok(());
    }
    let w = st
        .projects
        .iter()
        .map(|p| p.name.len())
        .max()
        .unwrap_or(4)
        .max(4);
    println!("{:<w$}  SESSIONS  REPO", "NAME");
    for p in &st.projects {
        println!("{:<w$}  {:<8}  {}", p.name, count(p), p.repo.display());
    }
    Ok(())
}

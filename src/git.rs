use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Main checkout of the repo containing `dir` (works from inside a linked worktree too).
pub fn main_checkout(dir: &Path) -> Result<PathBuf> {
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .context("not inside a git repository")?;
    let common = PathBuf::from(common);
    if common.file_name().is_some_and(|n| n == ".git")
        && let Some(parent) = common.parent()
    {
        return Ok(parent.to_path_buf());
    }
    bail!(
        "{} looks like a bare repository; stux needs a normal checkout",
        common.display()
    )
}

/// Current branch of a checkout (falls back to `HEAD` when detached).
pub fn current_branch(repo: &Path) -> Result<String> {
    git(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]).or_else(|_| Ok("HEAD".into()))
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok()
}

/// Whether `dir` is inside a git work tree.
pub fn is_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|o| o == "true")
}

pub fn init(dir: &Path) -> Result<()> {
    git(dir, &["init", "--quiet"]).map(|_| ())
}

pub fn has_commits(repo: &Path) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok()
}

/// An empty root commit, so worktrees have something to branch from. Uses the user's git
/// identity; files already in the directory are left uncommitted.
pub fn initial_commit(repo: &Path) -> Result<()> {
    git(
        repo,
        &["commit", "--quiet", "--allow-empty", "-m", "Initial commit"],
    )
    .map(|_| ())
    .context("creating an initial commit (is git user.name/user.email set?)")
}

/// stux branches from a commit, so an empty repo can't host sessions yet.
pub fn ensure_has_commits(repo: &Path) -> Result<()> {
    if git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        bail!(
            "{} has no commits yet; make a first commit so stux has something to branch from",
            repo.display()
        );
    }
    Ok(())
}

pub fn worktree_add(repo: &Path, branch: &str, path: &Path, base: &str) -> Result<()> {
    if git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{base}^{{commit}}"),
        ],
    )
    .is_err()
    {
        ensure_has_commits(repo)?;
        bail!("base '{base}' is not a commit in {}", repo.display());
    }
    let p = path.to_string_lossy();
    git(repo, &["worktree", "add", "-b", branch, &p, base]).map(|_| ())
}

pub fn worktree_remove(repo: &Path, path: &Path, force: bool) -> Result<()> {
    let p = path.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&p);
    git(repo, &args).map(|_| ())
}

pub fn worktree_prune(repo: &Path) -> Result<()> {
    git(repo, &["worktree", "prune"]).map(|_| ())
}

/// Delete a branch stux just created (rollback only).
pub fn branch_delete_force(repo: &Path, branch: &str) -> Result<()> {
    git(repo, &["branch", "-D", branch]).map(|_| ())
}

pub fn is_dirty(worktree: &Path) -> Result<bool> {
    Ok(!git(worktree, &["status", "--porcelain"])?.is_empty())
}

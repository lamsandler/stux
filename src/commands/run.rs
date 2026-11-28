//! `stux _run <id> [--resume]`: the only command tmux ever runs (SPEC §7.2).

use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

use crate::claude::{self, Launch};
use crate::config::Ctx;
use crate::state;
use crate::tmux::Tmux;

pub fn run(id: &str, resume: bool) -> Result<()> {
    // 1. Tag our own window first. Plain `tmux` (no -L): $TMUX names the right server.
    match std::env::var("TMUX_PANE") {
        Ok(pane) => {
            Tmux::inner().run(&["set-option", "-w", "-t", &pane, "@stux_id", id])?;
        }
        Err(_) => eprintln!("stux _run: TMUX_PANE not set; window not tagged"),
    }

    let ctx = Ctx::load_lenient()?;
    // 2. Decide fresh vs resume. A never-started conversation has no transcript: relaunch
    //    fresh with the original prompt under a new uuid.
    let st = state::read(&ctx.home)?;
    let mut s = st.session(id)?.clone();
    let resume = if resume && !s.started {
        eprintln!("stux: session {id} never started → fresh relaunch");
        let new_uuid = Uuid::new_v4();
        state::update(&ctx.home, |st| {
            if let Some(x) = st.sessions.iter_mut().find(|x| x.id == id) {
                x.claude_session = new_uuid;
            }
            Ok(())
        })?;
        s.claude_session = new_uuid;
        false
    } else {
        resume
    };

    // 3. Absolute claude path; our own dir first on PATH so `stux` resolves inside the session.
    let claude_bin = resolve_bin(&ctx.cfg.claude_bin)?;
    let exe_dir = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .context("locating the stux binary's directory")?;
    let path = prepend_path(&exe_dir, std::env::var_os("PATH"))?;

    // 4. Build argv and exec.
    let display = format!("{}/{}", s.project, s.name);
    let claude_str = claude_bin.to_string_lossy();
    let argv = claude::argv(&Launch {
        claude: &claude_str,
        uuid: s.claude_session,
        name: &display,
        resume,
        append_system_prompt: None,
        allowed_tools: None,
        extra_args: &ctx.cfg.claude_args,
        prompt: s.prompt.as_deref(),
    });
    let err = Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(&s.worktree)
        .env("PATH", path)
        .exec();
    // Only reached on failure; remain-on-exit keeps this message visible in the pane.
    Err(err).with_context(|| format!("exec {}", argv[0]))
}

fn resolve_bin(bin: &str) -> Result<PathBuf> {
    let p = crate::paths::expand_tilde(bin);
    if p.components().count() > 1 {
        // Resolve relative paths now: exec happens after chdir into the worktree.
        return p
            .canonicalize()
            .with_context(|| format!("claude_bin {bin:?} not found"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let c = dir.join(&p);
            if is_executable(&c) {
                return Ok(c);
            }
        }
    }
    bail!("'{bin}' not found on PATH; set claude_bin in config.toml")
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn prepend_path(dir: &Path, path: Option<OsString>) -> Result<OsString> {
    let mut dirs = vec![dir.to_path_buf()];
    if let Some(p) = path {
        dirs.extend(std::env::split_paths(&p).filter(|d| d != dir));
    }
    Ok(std::env::join_paths(dirs)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepend_path_dedups() {
        let p = prepend_path(Path::new("/x/bin"), Some("/usr/bin:/x/bin:/bin".into())).unwrap();
        assert_eq!(p, OsString::from("/x/bin:/usr/bin:/bin"));
    }
}

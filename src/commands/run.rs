//! `stux _run <id> [--resume]`: the only command tmux ever runs (SPEC §7.2).
//!
//! `_run` stays alive as claude's parent. When claude exits (`/exit`, crash, bad flag) it shows a
//! small menu instead of leaving a dead pane, so the user is never stuck without the leader key.

use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use uuid::Uuid;

use crate::claude::{self, Launch};
use crate::config::Ctx;
use crate::state;
use crate::tmux::Tmux;

pub fn run(id: &str, resume: bool) -> Result<()> {
    // 1. Tag our own window first. Plain `tmux` (no -L): $TMUX names the right server.
    let pane = std::env::var("TMUX_PANE").ok();
    match &pane {
        Some(p) => tag(p, id, "claude")?,
        None => eprintln!("stux _run: TMUX_PANE not set; window not tagged"),
    }

    let ctx = Ctx::load_lenient()?;
    // We share claude's terminal and process group: ignore the keyboard signals ourselves
    // (children get the defaults back in `spawn`), so Ctrl-C reaches claude, not us.
    for sig in JOB_SIGNALS {
        unsafe { libc::signal(sig, libc::SIG_IGN) };
    }
    let tty = stty_get();

    let mut resume = resume;
    loop {
        set_exited(pane.as_deref(), false);
        let outcome = launch(&ctx, id, resume).and_then(wait);
        stty_set(tty.as_deref());
        set_exited(pane.as_deref(), true);
        match outcome {
            // Explicit \r\n: claude may leave the terminal with output post-processing off.
            Ok(how) => print!("\r\n\x1b[1mclaude {how}\x1b[0m\r\n"),
            Err(e) => eprint!("\r\n\x1b[1mstux: {e:#}\x1b[0m\r\n"),
        }
        match menu(&ctx, pane.as_deref())? {
            Next::Resume => resume = true,
            Next::Quit => return Ok(()),
        }
    }
}

/// Tag our pane: the window gets the session id, the pane its role (`claude` / `shell`).
fn tag(pane: &str, id: &str, role: &str) -> Result<()> {
    Tmux::inner().run(&[
        "set-option",
        "-w",
        "-t",
        pane,
        "@stux_id",
        id,
        ";",
        "set-option",
        "-p",
        "-t",
        pane,
        "@stux_role",
        role,
    ])?;
    Ok(())
}

/// `stux _shell <id>`: a session's shell pane. Tags it, then becomes the user's login shell in
/// the worktree (tmux already started us there). `exit` closes the pane like any tmux pane;
/// when it was the window's last pane the session shows as detached and Enter reopens it.
pub fn shell(id: &str) -> Result<()> {
    if let Ok(p) = std::env::var("TMUX_PANE") {
        tag(&p, id, "shell")?;
        // remain-on-exit is on globally (for Claude's pane); a shell pane just goes away.
        Tmux::inner().run(&["set-option", "-p", "-t", &p, "remain-on-exit", "off"])?;
    }
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let base = Path::new(&shell)
        .file_name()
        .map_or("sh".into(), |b| b.to_string_lossy().into_owned());
    // A leading '-' in argv[0] makes it a login shell, as tmux does for its own panes.
    let err = Command::new(&shell).arg0(format!("-{base}")).exec();
    Err(err).with_context(|| format!("starting {shell}"))
}

/// Spawn claude for session `id` in its worktree.
fn launch(ctx: &Ctx, id: &str, resume: bool) -> Result<Child> {
    // Decide fresh vs resume. A conversation with no transcript can't be resumed:
    // relaunch fresh with the original prompt under a new uuid.
    let mut s = state::read(&ctx.home)?.session(id)?.clone();
    let started = s.started || claude::transcript_exists(s.claude_session);
    // An adopted fork whose own transcript doesn't exist yet: fork (again) from the original.
    let fork_from = s.fork_from.filter(|_| resume && !started);
    let resume = if fork_from.is_some() {
        true
    } else if resume && !started {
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

    // Absolute claude path; our own dir first on PATH so `stux` resolves inside the session.
    let claude_bin = resolve_bin(&ctx.cfg.claude_bin)?;
    let exe_dir = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .context("locating the stux binary's directory")?;
    let path = prepend_path(&exe_dir, std::env::var_os("PATH"))?;

    let display = format!("{}/{}", s.project, s.name);
    let claude_str = claude_bin.to_string_lossy();
    let argv = claude::argv(&Launch {
        claude: &claude_str,
        uuid: s.claude_session,
        name: &display,
        resume,
        fork_from,
        append_system_prompt: None,
        allowed_tools: None,
        extra_args: &ctx.cfg.claude_args,
        prompt: s.prompt.as_deref(),
    });
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(&s.worktree)
        .env("PATH", path);
    spawn(cmd).with_context(|| format!("starting {}", argv[0]))
}

/// Keyboard signals the terminal sends to our whole process group.
const JOB_SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP];

/// Spawn with default signal handling restored (ignored signals survive exec otherwise).
fn spawn(mut cmd: Command) -> std::io::Result<Child> {
    unsafe {
        cmd.pre_exec(|| {
            for sig in JOB_SIGNALS {
                libc::signal(sig, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    cmd.spawn()
}

/// Wait for the child to exit. No WUNTRACED/stop handling: the pane's process group is orphaned
/// (its parent, the tmux server, is in another session), so the kernel drops Ctrl-Z for it.
fn wait(child: Child) -> Result<String> {
    let pid = child.id() as libc::pid_t;
    loop {
        let mut status = 0;
        let r = unsafe { libc::waitpid(pid, &mut status, 0) };
        if r < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err).context("waiting for claude");
        }
        if libc::WIFEXITED(status) {
            return Ok(match libc::WEXITSTATUS(status) {
                0 => "exited".into(),
                c => format!("exited with status {c}"),
            });
        }
        if libc::WIFSIGNALED(status) {
            return Ok(format!("killed by signal {}", libc::WTERMSIG(status)));
        }
    }
}

enum Next {
    Resume,
    Quit,
}

const MENU: &str = "\
  r  resume this conversation
  s  switch to the session's shell (leader o comes back here)
  d  detach (everything keeps running)
  x  close Claude's pane (worktree and branch are kept; `stux rm` removes them)";

fn menu(ctx: &Ctx, pane: Option<&str>) -> Result<Next> {
    loop {
        print!("\r\n{}\r\n", MENU.replace('\n', "\r\n"));
        let _ = std::io::stdout().flush();
        // Drop keys typed while claude was dying, so they can't pick a menu entry.
        unsafe { libc::tcflush(0, libc::TCIFLUSH) };
        let Some(key) = read_key() else {
            // No terminal to read from (shouldn't happen in tmux): don't spin.
            bail!("no terminal; leaving the pane as is");
        };
        match key {
            b'r' => return Ok(Next::Resume),
            b's' => {
                if let Some(p) = pane
                    && let Err(e) = crate::commands::focus_from_key(ctx, "shell", p)
                {
                    eprint!("\r\nstux: {e:#}\r\n");
                }
            }
            b'd' => {
                let _ = Tmux::inner().run(&["detach-client"]);
            }
            b'x' => {
                // The window goes with it when this is its only pane.
                if let Some(p) = pane {
                    let _ = Tmux::inner().run(&["kill-pane", "-t", p]);
                }
                return Ok(Next::Quit);
            }
            _ => {}
        }
    }
}

/// Mark the window as "claude exited" so `ls` and the status line can say so.
fn set_exited(pane: Option<&str>, exited: bool) {
    set_flag(pane, "@stux_exited", exited);
}

/// Set (`1`) or unset a window user option on our own window.
fn set_flag(pane: Option<&str>, name: &str, on: bool) {
    let Some(p) = pane else { return };
    let args: &[&str] = if on {
        &["set-option", "-w", "-t", p, name, "1"]
    } else {
        &["set-option", "-w", "-u", "-t", p, name]
    };
    let _ = Tmux::inner().run(args);
}

/// One keypress from the terminal, without waiting for Enter. `None` if stdin is closed.
fn read_key() -> Option<u8> {
    let saved = stty_get();
    let _ = stty(&["-icanon", "-echo", "min", "1"]);
    let mut b = [0u8; 1];
    let n = std::io::stdin().read(&mut b);
    stty_set(saved.as_deref());
    match n {
        Ok(1) => Some(b[0]),
        _ => None,
    }
}

fn stty(args: &[&str]) -> Option<String> {
    let out = Command::new("stty")
        .args(args)
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn stty_get() -> Option<String> {
    stty(&["-g"])
}

/// Restore terminal settings (claude may exit with the terminal in raw mode).
fn stty_set(saved: Option<&str>) {
    match saved {
        Some(s) => stty(&[s]),
        None => stty(&["sane"]),
    };
}

fn resolve_bin(bin: &str) -> Result<PathBuf> {
    let p = crate::paths::expand_tilde(bin);
    if p.components().count() > 1 {
        // Resolve relative paths now: the child runs in the worktree.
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

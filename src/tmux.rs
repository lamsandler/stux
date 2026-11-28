//! The only module that spawns tmux.

use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::process::Command;

pub const SESSION: &str = "stux";

pub struct Tmux {
    /// `-L <socket>`; `None` means "the server named by `$TMUX`" (calls made from inside a pane).
    socket: Option<String>,
    /// `-f <conf>`, only read when this call starts the server.
    conf: Option<PathBuf>,
}

impl Tmux {
    pub fn outer(socket: &str, conf: PathBuf) -> Tmux {
        Tmux {
            socket: Some(socket.into()),
            conf: Some(conf),
        }
    }

    pub fn inner() -> Tmux {
        Tmux {
            socket: None,
            conf: None,
        }
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new("tmux");
        if let Some(s) = &self.socket {
            c.args(["-L", s]);
        }
        if let Some(f) = &self.conf {
            c.arg("-f").arg(f);
        }
        c
    }

    /// Run a tmux command; error (with tmux's stderr) on non-zero exit.
    pub fn run<S: AsRef<str>>(&self, args: &[S]) -> Result<String> {
        let out = self
            .command()
            .args(args.iter().map(|a| a.as_ref()))
            .output()
            .context("running tmux (is it installed?)")?;
        if !out.status.success() {
            bail!(
                "tmux {} failed: {}",
                args.first().map(|a| a.as_ref()).unwrap_or(""),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn has_session(&self) -> bool {
        self.command()
            .args(["has-session", "-t", &format!("={SESSION}")])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}

/// A window that carries a `@stux_id` tag.
#[derive(Debug, Clone)]
pub struct Window {
    pub window_id: String,
    pub stux_id: String,
    pub pane_id: String,
    pub dead: bool,
    /// Claude exited and `_run` is showing its exit menu (`@stux_exited`).
    pub exited: bool,
}

const SEP: &str = "\u{1f}";

/// All tagged windows on the server (empty when no server is running).
pub fn list_windows(t: &Tmux) -> Result<Vec<Window>> {
    if !t.has_session() {
        return Ok(Vec::new());
    }
    let fmt = [
        "#{window_id}",
        "#{@stux_id}",
        "#{pane_id}",
        "#{pane_dead}",
        "#{@stux_exited}",
    ]
    .join(SEP);
    let out = t.run(&["list-windows", "-a", "-F", &fmt])?;
    Ok(parse_windows(&out))
}

fn parse_windows(out: &str) -> Vec<Window> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(SEP).collect();
            match f.as_slice() {
                [w, id, p, dead, exited] if !id.is_empty() => Some(Window {
                    window_id: w.to_string(),
                    stux_id: id.to_string(),
                    pane_id: p.to_string(),
                    dead: *dead == "1",
                    exited: *exited == "1",
                }),
                _ => None,
            }
        })
        .collect()
}

/// Capture the visible text of several panes in one tmux process.
/// Returns the captures in the same order as `panes`.
pub fn capture_many(t: &Tmux, panes: &[&str]) -> Result<Vec<String>> {
    if panes.is_empty() {
        return Ok(Vec::new());
    }
    let nonce = crate::paths::short_id();
    let marker = |i: usize| format!("<<<stux-capture-{nonce}-{i}>>>");
    let mut args: Vec<String> = Vec::new();
    for (i, p) in panes.iter().enumerate() {
        if i > 0 {
            args.push(";".into());
        }
        args.extend([
            "capture-pane".into(),
            "-p".into(),
            "-t".into(),
            p.to_string(),
        ]);
        args.extend([";".into(), "display-message".into(), "-p".into(), marker(i)]);
    }
    let out = t.run(&args)?;
    let mut res = Vec::with_capacity(panes.len());
    let mut cur = String::new();
    for line in out.lines() {
        if line == marker(res.len()) {
            res.push(std::mem::take(&mut cur));
        } else {
            cur.push_str(line);
            cur.push('\n');
        }
    }
    res.resize(panes.len(), String::new());
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_skips_untagged_windows() {
        let out = format!("@1{SEP}{SEP}%0{SEP}0{SEP}\n@2{SEP}a3f9{SEP}%1{SEP}1{SEP}1\n");
        let w = parse_windows(&out);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].stux_id, "a3f9");
        assert_eq!(w[0].window_id, "@2");
        assert!(w[0].dead);
        assert!(w[0].exited);
    }
}

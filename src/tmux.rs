//! The only module that spawns tmux.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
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
    /// The exit menu's shell (`s`) is running (`@stux_shell`).
    pub shell: bool,
    /// Unix time of the window's last output (`#{window_activity}`).
    pub activity: u64,
}

const SEP: &str = "\u{1f}";

fn window_format() -> String {
    [
        "#{window_id}",
        "#{@stux_id}",
        "#{pane_id}",
        "#{pane_dead}",
        "#{@stux_exited}",
        "#{@stux_shell}",
        "#{window_activity}",
    ]
    .join(SEP)
}

/// All tagged windows on the server (empty when no server is running).
pub fn list_windows(t: &Tmux) -> Result<Vec<Window>> {
    if !t.has_session() {
        return Ok(Vec::new());
    }
    let out = t.run(&["list-windows", "-a", "-F", &window_format()])?;
    Ok(parse_windows(&out))
}

/// Everything the board needs for one tick, from a single tmux process.
#[derive(Debug, Default)]
pub struct Snapshot {
    pub windows: Vec<Window>,
    /// Value of the global `@stux_scope` option ("" = all projects).
    pub scope: String,
    /// Visible text by pane id. Panes that vanished since the last tick are simply missing.
    pub captures: HashMap<String, String>,
}

/// `list-windows ; show-options @stux_scope ; capture-pane <p> ; ...` in one process.
/// tmux stops at the first failing command (e.g. a pane that just disappeared), so each part is
/// delimited by a marker and partial output is still used.
pub fn snapshot(t: &Tmux, panes: &[String]) -> Snapshot {
    let nonce = crate::paths::short_id();
    let marker = |i: usize| format!("<<<stux-snap-{nonce}-{i}>>>");
    let mut args: Vec<String> = vec![
        "list-windows".into(),
        "-a".into(),
        "-F".into(),
        window_format(),
    ];
    let push = |args: &mut Vec<String>, cmd: &[&str], i: usize| {
        args.push(";".into());
        args.extend(cmd.iter().map(|s| s.to_string()));
        args.extend([";".into(), "display-message".into(), "-p".into(), marker(i)]);
    };
    // Marker 0 ends the window list; marker 1 ends the scope; marker 2+i ends capture i.
    args.extend([";".into(), "display-message".into(), "-p".into(), marker(0)]);
    push(&mut args, &["show-options", "-gqv", "@stux_scope"], 1);
    for (i, p) in panes.iter().enumerate() {
        push(&mut args, &["capture-pane", "-p", "-t", p], i + 2);
    }
    let Ok(out) = t.command().args(&args).output() else {
        return Snapshot::default();
    };
    let out = String::from_utf8_lossy(&out.stdout);
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for line in out.lines() {
        if line == marker(parts.len()) {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push_str(line);
            cur.push('\n');
        }
    }
    let mut snap = Snapshot::default();
    if let Some(w) = parts.first() {
        snap.windows = parse_windows(w);
    }
    if let Some(s) = parts.get(1) {
        snap.scope = s.trim().to_string();
    }
    for (i, p) in panes.iter().enumerate() {
        if let Some(c) = parts.get(i + 2) {
            snap.captures.insert(p.clone(), c.clone());
        }
    }
    snap
}

fn parse_windows(out: &str) -> Vec<Window> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(SEP).collect();
            match f.as_slice() {
                [w, id, p, dead, exited, shell, activity] if !id.is_empty() => Some(Window {
                    window_id: w.to_string(),
                    stux_id: id.to_string(),
                    pane_id: p.to_string(),
                    dead: *dead == "1",
                    exited: *exited == "1",
                    shell: *shell == "1",
                    activity: activity.parse().unwrap_or(0),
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
        let out = format!(
            "@1{SEP}{SEP}%0{SEP}0{SEP}{SEP}{SEP}5\n@2{SEP}a3f9{SEP}%1{SEP}1{SEP}1{SEP}1{SEP}1700000000\n"
        );
        let w = parse_windows(&out);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].stux_id, "a3f9");
        assert_eq!(w[0].window_id, "@2");
        assert!(w[0].dead);
        assert!(w[0].exited);
        assert!(w[0].shell);
        assert_eq!(w[0].activity, 1_700_000_000);
    }
}

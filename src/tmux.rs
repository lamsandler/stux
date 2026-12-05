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

/// A window that carries a `@stux_id` tag. It has a Claude pane (`_run`), a shell pane
/// (`_shell`), or both; pane option `@stux_role` tells them apart (untagged = Claude, as in
/// windows made before terminal mode).
#[derive(Debug, Clone, Default)]
pub struct Window {
    pub window_id: String,
    pub stux_id: String,
    /// The active (visible) pane: what previews show.
    pub pane_id: String,
    /// Claude's pane; `None` for a shell-only session.
    pub claude_pane: Option<String>,
    pub shell_pane: Option<String>,
    /// Claude's pane is dead.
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
        "#{@stux_role}",
        "#{pane_active}",
    ]
    .join(SEP)
}

/// All tagged windows on the server (empty when no server is running).
pub fn list_windows(t: &Tmux) -> Result<Vec<Window>> {
    if !t.has_session() {
        return Ok(Vec::new());
    }
    let out = t.run(&["list-panes", "-a", "-F", &window_format()])?;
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
        "list-panes".into(),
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

/// One line per pane (`list-panes -a`), folded into one `Window` per tagged window.
fn parse_windows(out: &str) -> Vec<Window> {
    let mut wins: Vec<Window> = Vec::new();
    for l in out.lines() {
        let f: Vec<&str> = l.split(SEP).collect();
        let [w, id, p, dead, exited, shell, activity, role, active] = f.as_slice() else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let i = match wins.iter().position(|x| x.window_id == *w) {
            Some(i) => i,
            None => {
                wins.push(Window {
                    window_id: w.to_string(),
                    stux_id: id.to_string(),
                    exited: *exited == "1",
                    shell: *shell == "1",
                    activity: activity.parse().unwrap_or(0),
                    ..Window::default()
                });
                wins.len() - 1
            }
        };
        let win = &mut wins[i];
        if *active == "1" || win.pane_id.is_empty() {
            win.pane_id = p.to_string();
        }
        if *role == "shell" {
            win.shell_pane.get_or_insert_with(|| p.to_string());
        } else if win.claude_pane.is_none() {
            win.claude_pane = Some(p.to_string());
            win.dead = *dead == "1";
        }
    }
    wins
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

/// A window of session `stux`, as the layout sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutWin {
    pub window_id: String,
    /// `@stux_id` ("" when untagged).
    pub stux_id: String,
    pub board: bool,
    /// Current `@stux_group` label.
    pub group: String,
}

/// What `layout` has to do.
#[derive(Debug, Default, PartialEq)]
pub struct LayoutPlan {
    /// Desired window order (ids); empty when the current order is already right.
    pub order: Vec<String>,
    /// `(window_id, label)` for labels that change ("" = unset).
    pub labels: Vec<(String, String)>,
}

/// Board first, then session windows grouped by project in `sessions` order
/// (`(stux_id, project)`, already sorted), then everything else in its current order.
/// The first window of each project group is labelled with the project name.
pub fn layout_plan(current: &[LayoutWin], sessions: &[(String, String)]) -> LayoutPlan {
    let mut desired: Vec<&LayoutWin> = current.iter().filter(|w| w.board).collect();
    let mut labelled: Vec<(&LayoutWin, String)> = Vec::new();
    let mut last_project: Option<&str> = None;
    for (id, project) in sessions {
        for w in current.iter().filter(|w| !w.board && w.stux_id == *id) {
            let label = if last_project == Some(project.as_str()) {
                String::new()
            } else {
                project.clone()
            };
            last_project = Some(project);
            desired.push(w);
            labelled.push((w, label));
        }
    }
    let placed: Vec<String> = desired.iter().map(|w| w.window_id.clone()).collect();
    desired.extend(current.iter().filter(|w| !placed.contains(&w.window_id)));

    let mut plan = LayoutPlan::default();
    let same = desired
        .iter()
        .map(|w| &w.window_id)
        .eq(current.iter().map(|w| &w.window_id));
    if !same {
        plan.order = desired.iter().map(|w| w.window_id.clone()).collect();
    }
    for w in &desired {
        let want = labelled
            .iter()
            .find(|(l, _)| l.window_id == w.window_id)
            .map_or(String::new(), |(_, label)| label.clone());
        if w.group != want {
            plan.labels.push((w.window_id.clone(), want));
        }
    }
    plan
}

/// Reorder session `stux`'s windows and set the group labels (see `layout_plan`), in one tmux
/// call. A no-op (no tmux command at all) when everything is already in place, so callers and
/// the `window-unlinked` hook (which our own moves trigger) converge instead of looping.
pub fn layout(t: &Tmux, sessions: &[(String, String)]) -> Result<()> {
    if !t.has_session() {
        return Ok(());
    }
    let fmt = [
        "#{window_id}",
        "#{@stux_id}",
        "#{@stux_board}",
        "#{@stux_group}",
    ]
    .join(SEP);
    let out = t.run(&["list-windows", "-t", &format!("={SESSION}"), "-F", &fmt])?;
    let current: Vec<LayoutWin> = out
        .lines()
        .filter_map(|l| match l.split(SEP).collect::<Vec<_>>().as_slice() {
            [w, id, board, group] => Some(LayoutWin {
                window_id: w.to_string(),
                stux_id: id.to_string(),
                board: *board == "1",
                group: group.to_string(),
            }),
            _ => None,
        })
        .collect();
    let plan = layout_plan(&current, sessions);
    let mut args: Vec<String> = Vec::new();
    let mut push = |cmd: Vec<String>| {
        if !args.is_empty() {
            args.push(";".into());
        }
        args.extend(cmd);
    };
    if !plan.order.is_empty() {
        // Park every window at a fresh high index in the desired order, then renumber.
        for (i, w) in plan.order.iter().enumerate() {
            push(vec![
                "move-window".into(),
                "-s".into(),
                w.clone(),
                "-t".into(),
                format!("={SESSION}:{}", 10_000 + i),
            ]);
        }
        push(vec![
            "move-window".into(),
            "-r".into(),
            "-t".into(),
            format!("={SESSION}"),
        ]);
    }
    for (w, label) in &plan.labels {
        push(if label.is_empty() {
            ["set-option", "-w", "-u", "-t", w, "@stux_group"]
                .map(String::from)
                .to_vec()
        } else {
            ["set-option", "-w", "-t", w, "@stux_group", label]
                .map(String::from)
                .to_vec()
        });
    }
    if !args.is_empty() {
        t.run(&args)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_skips_untagged_windows() {
        let out = format!(
            "@1{SEP}{SEP}%0{SEP}0{SEP}{SEP}{SEP}5{SEP}{SEP}1\n@2{SEP}a3f9{SEP}%1{SEP}1{SEP}1{SEP}1{SEP}1700000000{SEP}{SEP}1\n"
        );
        let w = parse_windows(&out);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].claude_pane.as_deref(), Some("%1"));
        assert_eq!(w[0].shell_pane, None);
        assert_eq!(w[0].stux_id, "a3f9");
        assert_eq!(w[0].window_id, "@2");
        assert!(w[0].dead);
        assert!(w[0].exited);
        assert!(w[0].shell);
        assert_eq!(w[0].activity, 1_700_000_000);
    }

    #[test]
    fn parse_folds_panes_by_role() {
        let row = |p: &str, dead: &str, role: &str, active: &str| {
            format!("@3{SEP}b1{SEP}{p}{SEP}{dead}{SEP}{SEP}{SEP}9{SEP}{role}{SEP}{active}\n")
        };
        // Claude + shell, shell visible.
        let w = parse_windows(&(row("%4", "1", "claude", "0") + &row("%5", "0", "shell", "1")));
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].pane_id, "%5");
        assert_eq!(w[0].claude_pane.as_deref(), Some("%4"));
        assert_eq!(w[0].shell_pane.as_deref(), Some("%5"));
        assert!(w[0].dead, "dead refers to Claude's pane");
        // Shell only.
        let w = parse_windows(&row("%5", "0", "shell", "1"));
        assert_eq!(w[0].claude_pane, None);
        assert!(!w[0].dead);
    }

    fn w(id: &str, stux: &str, board: bool, group: &str) -> LayoutWin {
        LayoutWin {
            window_id: id.into(),
            stux_id: stux.into(),
            board,
            group: group.into(),
        }
    }

    fn sessions(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn layout_groups_by_project_board_first_untagged_last() {
        // Interleaved creation order, a shell and the board somewhere in the middle.
        let cur = [
            w("@1", "a1", false, ""),
            w("@9", "", false, ""),
            w("@2", "b1", false, ""),
            w("@0", "", true, ""),
            w("@3", "a2", false, ""),
            w("@4", "b2", false, "api"), // stale label
        ];
        let order = sessions(&[("a1", "stux"), ("a2", "stux"), ("b1", "api"), ("b2", "api")]);
        let plan = layout_plan(&cur, &order);
        assert_eq!(plan.order, ["@0", "@1", "@3", "@2", "@4", "@9"]);
        assert_eq!(
            plan.labels,
            [
                ("@1".to_string(), "stux".to_string()),
                ("@2".into(), "api".into()),
                ("@4".into(), "".into()),
            ]
        );
    }

    #[test]
    fn layout_is_a_noop_when_already_in_place() {
        let cur = [
            w("@0", "", true, ""),
            w("@1", "a1", false, "stux"),
            w("@3", "a2", false, ""),
            w("@2", "b1", false, "api"),
            w("@9", "", false, ""),
        ];
        let order = sessions(&[("a1", "stux"), ("a2", "stux"), ("b1", "api")]);
        assert_eq!(layout_plan(&cur, &order), LayoutPlan::default());
        // After the first of a group closes, only the label moves.
        let cur = [
            w("@0", "", true, ""),
            w("@3", "a2", false, ""),
            w("@2", "b1", false, "api"),
        ];
        let plan = layout_plan(&cur, &order);
        assert!(plan.order.is_empty());
        assert_eq!(plan.labels, [("@3".to_string(), "stux".to_string())]);
    }
}

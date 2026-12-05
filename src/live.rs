//! Live session status, derived from tmux (never stored; SPEC §3).

use anyhow::Result;
use std::collections::HashMap;
use std::fmt;

use crate::state::Session;
use crate::tmux::{self, Tmux, Window};

/// Claude's workspace-trust dialog (verified on claude 2.1.332).
pub const TRUST_MARKER: &str = "Accessing workspace";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    Running,
    Exited,
    Detached,
    Trust,
    /// A window with only a shell: Claude was never started (or its pane was closed).
    Shell,
}

impl Live {
    pub fn as_str(self) -> &'static str {
        match self {
            Live::Running => "running",
            Live::Exited => "exited",
            Live::Detached => "detached",
            Live::Trust => "trust?",
            Live::Shell => "shell",
        }
    }
}

impl fmt::Display for Live {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl serde::Serialize for Live {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// Windows by `@stux_id`. If (unexpectedly) several windows share an id, the first wins.
pub fn windows_by_id(t: &Tmux) -> Result<HashMap<String, Window>> {
    let mut m = HashMap::new();
    for w in tmux::list_windows(t)? {
        m.entry(w.stux_id.clone()).or_insert(w);
    }
    Ok(m)
}

/// Status of one session from its window (if any) and its Claude pane's screen (if any).
pub fn status_of(w: Option<&Window>, screen: Option<&str>) -> Live {
    match w {
        None => Live::Detached,
        Some(w) if w.claude_pane.is_none() => Live::Shell,
        Some(w) if w.dead || w.exited => Live::Exited,
        Some(_) if screen.is_some_and(|c| c.contains(TRUST_MARKER)) => Live::Trust,
        Some(_) => Live::Running,
    }
}

/// Status for each session, in order. Captures all live panes in one tmux call.
pub fn statuses(t: &Tmux, sessions: &[Session]) -> Result<Vec<Live>> {
    let wins = windows_by_id(t)?;
    let alive: Vec<&str> = sessions
        .iter()
        .filter_map(|s| wins.get(&s.id).filter(|w| !w.dead && !w.exited))
        .filter_map(|w| w.claude_pane.as_deref())
        .collect();
    // A pane can vanish between list and capture (e.g. a concurrent `rm`): degrade to "running".
    let caps = tmux::capture_many(t, &alive).unwrap_or_default();
    let cap_by_pane: HashMap<&str, &String> = alive.iter().copied().zip(caps.iter()).collect();
    Ok(sessions
        .iter()
        .map(|s| {
            let w = wins.get(&s.id);
            let screen = w
                .and_then(|w| w.claude_pane.as_deref())
                .and_then(|p| cap_by_pane.get(p));
            status_of(w, screen.map(|c| c.as_str()))
        })
        .collect())
}

fn is_rule(line: &str) -> bool {
    line.contains("────")
}

/// The interesting part of a Claude screen for a preview: the last `n` non-empty lines above
/// Claude's input box. The box is framed by two `────` rules near the bottom; cut at the upper
/// one. Without rules the whole screen is used.
pub fn preview(screen: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = screen.lines().collect();
    let rules: Vec<usize> = (0..lines.len()).filter(|&i| is_rule(lines[i])).collect();
    let cut = match rules.as_slice() {
        [.., a, b] if b - a <= 8 => *a,
        [.., b] => *b,
        [] => lines.len(),
    };
    let body: Vec<&str> = lines[..cut]
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| !l.is_empty())
        .collect();
    body[body.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_cuts_above_input_box() {
        let screen = "\
⏺ Read 3 files

⏺ Fixed the redirect in login.rs
  Tests pass.

────────────────────────
> type here
────────────────────────
  ? for shortcuts
";
        assert_eq!(
            preview(screen, 2),
            ["⏺ Fixed the redirect in login.rs", "  Tests pass."]
        );
        assert_eq!(preview(screen, 10).len(), 3);
    }

    #[test]
    fn preview_without_rules_uses_tail() {
        assert_eq!(preview("a\nb\n\nc\n\n", 2), ["b", "c"]);
        assert!(preview("", 3).is_empty());
    }

    #[test]
    fn trust_only_for_live_windows() {
        let w = Window {
            window_id: "@1".into(),
            stux_id: "a".into(),
            pane_id: "%1".into(),
            claude_pane: Some("%1".into()),
            ..Window::default()
        };
        assert_eq!(
            status_of(Some(&w), Some(" Accessing workspace:")),
            Live::Trust
        );
        assert_eq!(status_of(Some(&w), None), Live::Running);
        assert_eq!(status_of(None, Some("Accessing workspace")), Live::Detached);
        let shell_only = Window {
            claude_pane: None,
            ..w
        };
        assert_eq!(status_of(Some(&shell_only), None), Live::Shell);
    }
}

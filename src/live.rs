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
}

impl Live {
    pub fn as_str(self) -> &'static str {
        match self {
            Live::Running => "running",
            Live::Exited => "exited",
            Live::Detached => "detached",
            Live::Trust => "trust?",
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

/// Status for each session, in order. Captures all live panes in one tmux call.
pub fn statuses(t: &Tmux, sessions: &[Session]) -> Result<Vec<Live>> {
    let wins = windows_by_id(t)?;
    let alive: Vec<&str> = sessions
        .iter()
        .filter_map(|s| wins.get(&s.id).filter(|w| !w.dead && !w.exited))
        .map(|w| w.pane_id.as_str())
        .collect();
    // A pane can vanish between list and capture (e.g. a concurrent `rm`): degrade to "running".
    let caps = tmux::capture_many(t, &alive).unwrap_or_default();
    let cap_by_pane: HashMap<&str, &String> = alive.iter().copied().zip(caps.iter()).collect();
    Ok(sessions
        .iter()
        .map(|s| match wins.get(&s.id) {
            None => Live::Detached,
            Some(w) if w.dead || w.exited => Live::Exited,
            Some(w) => {
                let screen = cap_by_pane.get(w.pane_id.as_str());
                if screen.is_some_and(|c| c.contains(TRUST_MARKER)) {
                    Live::Trust
                } else {
                    Live::Running
                }
            }
        })
        .collect())
}

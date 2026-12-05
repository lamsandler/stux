//! `state.json`: projects + sessions, guarded by an advisory lock on `state.lock`
//! and written atomically (temp file + rename).

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
}

impl Default for State {
    fn default() -> Self {
        State {
            version: VERSION,
            projects: Vec::new(),
            sessions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub repo: PathBuf,
    pub base_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub project: String,
    pub parent: Option<String>,
    pub orchestrator: bool,
    pub claude_session: Uuid,
    /// Adopted with `stux new --resume --fork`: the conversation `claude_session` was forked
    /// from. Used until the fork's own transcript exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_from: Option<Uuid>,
    pub worktree: PathBuf,
    pub branch: String,
    pub base: String,
    /// Initial prompt; never cleared, so a fresh relaunch can reuse it.
    pub prompt: Option<String>,
    /// A transcript exists (set by the UserPromptSubmit hook, M2).
    #[serde(default)]
    pub started: bool,
    /// Claude was launched in this session at least once (a detached session reopens with
    /// Claude then, else with its shell).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude: bool,
    pub done: Option<String>,
    pub created_at: u64,
}

impl State {
    pub fn session(&self, id: &str) -> Result<&Session> {
        self.sessions
            .iter()
            .find(|s| s.id == id)
            .with_context(|| format!("no session with id {id}"))
    }

    /// Resolve a user-supplied id: exact id, exact name, or unique name prefix.
    pub fn resolve(&self, q: &str) -> Result<&Session> {
        if let Some(s) = self.sessions.iter().find(|s| s.id == q) {
            return Ok(s);
        }
        let exact: Vec<_> = self.sessions.iter().filter(|s| s.name == q).collect();
        if exact.len() == 1 {
            return Ok(exact[0]);
        }
        let pre: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| s.name.starts_with(q))
            .collect();
        match (exact.len(), pre.len()) {
            (0, 1) => Ok(pre[0]),
            (0, 0) => bail!("no session matches '{q}'"),
            _ => bail!("'{q}' is ambiguous; use the session id (see `stux ls`)"),
        }
    }

    /// Exact id or exact name only (for destructive commands).
    pub fn resolve_exact(&self, q: &str) -> Result<&Session> {
        if let Some(s) = self.sessions.iter().find(|s| s.id == q) {
            return Ok(s);
        }
        let exact: Vec<_> = self.sessions.iter().filter(|s| s.name == q).collect();
        match exact.len() {
            1 => Ok(exact[0]),
            0 => bail!("no session with id or name '{q}' (see `stux ls`)"),
            _ => bail!("'{q}' is ambiguous; use the session id (see `stux ls`)"),
        }
    }

    pub fn project(&self, name: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.name == name)
    }
}

fn state_path(home: &Path) -> PathBuf {
    home.join("state.json")
}

fn open_lock(home: &Path) -> Result<File> {
    fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
    let p = home.join("state.lock");
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&p)
        .with_context(|| format!("opening {}", p.display()))
}

fn load_unlocked(home: &Path) -> Result<State> {
    let p = state_path(home);
    match fs::read_to_string(&p) {
        Ok(s) => {
            let st: State =
                serde_json::from_str(&s).with_context(|| format!("parsing {}", p.display()))?;
            if st.version > VERSION {
                bail!(
                    "{} has version {}, this stux understands {VERSION}",
                    p.display(),
                    st.version
                );
            }
            Ok(st)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
    }
}

fn save_unlocked(home: &Path, st: &State) -> Result<()> {
    let p = state_path(home);
    let tmp = home.join("state.json.tmp");
    let mut f = File::create(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
    f.write_all(serde_json::to_string_pretty(st)?.as_bytes())?;
    f.write_all(b"\n")?;
    f.sync_all()?;
    fs::rename(&tmp, &p).with_context(|| format!("replacing {}", p.display()))
}

/// Read a consistent snapshot under a shared lock.
pub fn read(home: &Path) -> Result<State> {
    let lock = open_lock(home)?;
    lock.lock_shared().context("locking state")?;
    load_unlocked(home)
    // lock released on drop
}

/// Locked read-modify-write. Keep `f` fast: never run slow external commands inside it.
pub fn update<R>(home: &Path, f: impl FnOnce(&mut State) -> Result<R>) -> Result<R> {
    let lock = open_lock(home)?;
    lock.lock().context("locking state")?;
    let mut st = load_unlocked(home)?;
    let r = f(&mut st)?;
    save_unlocked(home, &st)?;
    Ok(r)
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sess(id: &str, name: &str) -> Session {
        Session {
            id: id.into(),
            name: name.into(),
            project: "p".into(),
            parent: None,
            orchestrator: false,
            claude_session: Uuid::new_v4(),
            fork_from: None,
            worktree: "/w".into(),
            branch: format!("stux/{name}"),
            base: "main".into(),
            prompt: None,
            started: false,
            claude: false,
            done: None,
            created_at: 0,
        }
    }

    #[test]
    fn roundtrip_and_concurrent_updates() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path().to_path_buf();
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let h = h.clone();
                std::thread::spawn(move || {
                    update(&h, |st| {
                        st.sessions.push(sess(&format!("{i:04}"), &format!("s{i}")));
                        Ok(())
                    })
                    .unwrap()
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(read(&h).unwrap().sessions.len(), 8);
    }

    #[test]
    fn resolve_by_id_name_prefix() {
        let st = State {
            sessions: vec![
                sess("aaaa", "foo"),
                sess("bbbb", "foo-2"),
                sess("cccc", "bar"),
            ],
            ..State::default()
        };
        assert_eq!(st.resolve("bbbb").unwrap().name, "foo-2");
        assert_eq!(st.resolve("foo").unwrap().id, "aaaa");
        assert_eq!(st.resolve("ba").unwrap().id, "cccc");
        assert!(st.resolve("fo").is_err());
        assert!(st.resolve("zzz").is_err());
        assert_eq!(st.resolve_exact("foo").unwrap().id, "aaaa");
        assert!(st.resolve_exact("ba").is_err());
    }
}

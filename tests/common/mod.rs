//! Shared harness for integration tests: real tmux (unique socket) + real git, fake claude.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Fake claude: dumps argv (NUL-separated) and PATH, then runs `$TAIL`.
const FAKE: &str = r#"#!/bin/sh
out="$STUX_HOME/argv-$STUX_SESSION_ID"
for a in "$@"; do printf '%s\0' "$a"; done > "$out.tmp" && mv "$out.tmp" "$out"
printf '%s' "$PATH" > "$STUX_HOME/path-$STUX_SESSION_ID"
pwd -P > "$STUX_HOME/cwd-$STUX_SESSION_ID"
"#;

pub struct Env {
    _tmp: tempfile::TempDir,
    pub home: PathBuf,
    pub repo: PathBuf,
    pub socket: String,
}

impl Env {
    /// `tail` is the rest of the fake claude script (e.g. `exec sleep 60`).
    pub fn new(tail: &str) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        // Canonicalize: on macOS the temp dir lives behind the /var -> /private/var symlink.
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        let repo = root.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        let fake = root.join("fake-claude");
        std::fs::write(&fake, format!("{FAKE}{tail}\n")).unwrap();
        sh(&root, "chmod", &["+x", fake.to_str().unwrap()]);
        std::fs::write(
            home.join("config.toml"),
            // The tests written before terminal mode expect Claude to start right away;
            // tests/terminal.rs passes --shell or rewrites this.
            format!(
                "claude_bin = {:?}\ndefault_mode = \"claude\"\n",
                fake.to_str().unwrap()
            ),
        )
        .unwrap();
        sh(
            &root,
            "git",
            &["init", "-q", "-b", "main", repo.to_str().unwrap()],
        );
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let socket = format!(
            "stux-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        );
        Env {
            _tmp: tmp,
            home,
            repo,
            socket,
        }
    }

    pub fn stux(&self, args: &[&str]) -> Output {
        self.stux_in(&self.repo, args)
    }

    /// Run stux with `dir` as the working directory.
    pub fn stux_in(&self, dir: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_stux"))
            .args(args)
            .stdin(Stdio::null())
            .current_dir(dir)
            .env("STUX_HOME", &self.home)
            .env("STUX_TMUX_SOCKET", &self.socket)
            // Hermetic transcript lookup (`_run` checks it before resuming).
            .env("CLAUDE_CONFIG_DIR", self.home.join("claude-config"))
            // Hermetic git identity (`project add` may make an initial commit).
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            // Shell panes (`_shell`) run this; plain sh keeps them quick and quiet.
            .env("SHELL", "/bin/sh")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap()
    }

    pub fn stux_ok(&self, args: &[&str]) -> String {
        let o = self.stux(args);
        assert!(
            o.status.success(),
            "stux {args:?} failed: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }

    pub fn tmux(&self, args: &[&str]) -> String {
        let o = Command::new("tmux")
            .args(["-L", &self.socket])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// `stux ls --json` as (id, name, branch, status, worktree) rows.
    pub fn ls(&self) -> Vec<serde_json::Value> {
        serde_json::from_str(&self.stux_ok(&["ls", "--json"])).unwrap()
    }

    pub fn session(&self, name: &str) -> serde_json::Value {
        self.ls()
            .into_iter()
            .find(|s| s["name"] == name)
            .unwrap_or_else(|| panic!("no session {name}"))
    }

    pub fn wait_for_status(&self, name: &str, want: &str) -> serde_json::Value {
        wait_until(|| {
            let s = self.session(name);
            (s["status"] == want).then_some(s)
        })
    }

    pub fn argv(&self, id: &str) -> Vec<String> {
        let p = self.home.join(format!("argv-{id}"));
        let raw = wait_until(|| std::fs::read(&p).ok());
        raw.split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8(a.to_vec()).unwrap())
            .collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .args(["-L", &self.socket, "kill-server"])
            .output();
        // tmux leaves the socket file behind after kill-server.
        let tmpdir = std::env::var("TMUX_TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let uid = Command::new("id").arg("-u").output().unwrap().stdout;
        let uid = String::from_utf8_lossy(&uid).trim().to_string();
        let _ = std::fs::remove_file(format!("{tmpdir}/tmux-{uid}/{}", self.socket));
    }
}

pub fn wait_until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn sh(dir: &Path, cmd: &str, args: &[&str]) {
    let o = Command::new(cmd)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{cmd} {args:?}: {o:?}");
}

pub fn git(repo: &Path, args: &[&str]) {
    let mut full = vec!["-c", "user.name=t", "-c", "user.email=t@t"];
    full.extend_from_slice(args);
    sh(repo, "git", &full);
}

/// (window_id, pane_id) of the board window, if any.
pub fn board(e: &Env) -> Option<(String, String)> {
    e.tmux(&[
        "list-windows",
        "-t",
        "=stux",
        "-F",
        "#{@stux_board} #{window_id} #{pane_id}",
    ])
    .lines()
    .find_map(|l| match l.split(' ').collect::<Vec<_>>().as_slice() {
        ["1", w, p] => Some((w.to_string(), p.to_string())),
        _ => None,
    })
}

/// Wait until the board's screen contains all of `needles`; returns the screen.
pub fn board_shows(e: &Env, needles: &[&str]) -> String {
    let (_, pane) = wait_until(|| board(e));
    let start = std::time::Instant::now();
    loop {
        let last = e.tmux(&["capture-pane", "-p", "-t", &pane]);
        if needles.iter().all(|n| last.contains(n)) {
            return last;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "board never showed {needles:?}:\n{last}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Send tmux key names (`Enter`, `Escape`, `x`, ...) to the board, one at a time.
pub fn send(e: &Env, keys: &[&str]) {
    let (_, pane) = board(e).expect("board");
    for k in keys {
        e.tmux(&["send-keys", "-t", &pane, k]);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Type literal text into the board.
pub fn type_text(e: &Env, text: &str) {
    let (_, pane) = board(e).expect("board");
    e.tmux(&["send-keys", "-t", &pane, "-l", text]);
    std::thread::sleep(std::time::Duration::from_millis(50));
}

pub fn has_window_for(e: &Env, id: &str) -> bool {
    e.tmux(&["list-windows", "-a", "-F", "#{@stux_id}"])
        .lines()
        .any(|l| l == id)
}

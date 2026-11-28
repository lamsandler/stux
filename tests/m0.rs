//! M0 integration tests: real tmux (unique socket) + real git, fake claude.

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
"#;

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    socket: String,
}

impl Env {
    /// `tail` is the rest of the fake claude script (e.g. `exec sleep 60`).
    fn new(tail: &str) -> Env {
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
            format!("claude_bin = {:?}\n", fake.to_str().unwrap()),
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

    fn stux(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_stux"))
            .args(args)
            .stdin(Stdio::null())
            .current_dir(&self.repo)
            .env("STUX_HOME", &self.home)
            .env("STUX_TMUX_SOCKET", &self.socket)
            // Hermetic transcript lookup (`_run` checks it before resuming).
            .env("CLAUDE_CONFIG_DIR", self.home.join("claude-config"))
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap()
    }

    fn stux_ok(&self, args: &[&str]) -> String {
        let o = self.stux(args);
        assert!(
            o.status.success(),
            "stux {args:?} failed: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }

    fn tmux(&self, args: &[&str]) -> String {
        let o = Command::new("tmux")
            .args(["-L", &self.socket])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// `stux ls --json` as (id, name, branch, status, worktree) rows.
    fn ls(&self) -> Vec<serde_json::Value> {
        serde_json::from_str(&self.stux_ok(&["ls", "--json"])).unwrap()
    }

    fn session(&self, name: &str) -> serde_json::Value {
        self.ls()
            .into_iter()
            .find(|s| s["name"] == name)
            .unwrap_or_else(|| panic!("no session {name}"))
    }

    fn wait_for_status(&self, name: &str, want: &str) -> serde_json::Value {
        wait_until(|| {
            let s = self.session(name);
            (s["status"] == want).then_some(s)
        })
    }

    fn argv(&self, id: &str) -> Vec<String> {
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

fn wait_until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn sh(dir: &Path, cmd: &str, args: &[&str]) {
    let o = Command::new(cmd)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{cmd} {args:?}: {o:?}");
}

fn git(repo: &Path, args: &[&str]) {
    let mut full = vec!["-c", "user.name=t", "-c", "user.email=t@t"];
    full.extend_from_slice(args);
    sh(repo, "git", &full);
}

#[test]
fn prompt_with_semicolons_and_newlines_arrives_intact() {
    let e = Env::new("exec sleep 60");
    let prompt = "fix the bug;\nmulti\nline; -x $HOME #{window_id} ~ ;";
    e.stux_ok(&["new", "foo", "--prompt", prompt, "--no-attach"]);
    let s = e.wait_for_status("foo", "running");
    let id = s["id"].as_str().unwrap();
    assert_eq!(s["branch"], "stux/foo");

    let argv = e.argv(id);
    assert_eq!(argv[argv.len() - 2], "--");
    assert_eq!(argv[argv.len() - 1], prompt);
    assert_eq!(argv[0], "--session-id");

    // The window tagged itself with @stux_id.
    let tags = e.tmux(&["list-windows", "-a", "-F", "#{@stux_id}"]);
    assert!(tags.lines().any(|l| l == id), "tags: {tags:?}");

    // stux's own directory is first on PATH inside the session.
    let path = std::fs::read_to_string(e.home.join(format!("path-{id}"))).unwrap();
    let exe_dir = Path::new(env!("CARGO_BIN_EXE_stux")).parent().unwrap();
    assert_eq!(path.split(':').next().unwrap(), exe_dir.to_str().unwrap());
}

#[test]
fn exited_claude_shows_menu_instead_of_dead_pane() {
    let e = Env::new("echo 'claude: bad flag' >&2; exit 3");
    e.stux_ok(&["new", "boom", "--no-attach"]);
    let s = e.wait_for_status("boom", "exited");
    let id = s["id"].as_str().unwrap();
    let wins = e.tmux(&[
        "list-windows",
        "-a",
        "-F",
        "#{@stux_id} #{pane_dead} #{@stux_exited}",
    ]);
    // The pane stays alive (menu), flagged as exited.
    assert!(wins.lines().any(|l| l == format!("{id} 0 1")), "{wins:?}");
    let screen = wait_until(|| {
        let c = e.tmux(&["capture-pane", "-p", "-t", &window_of(&e, id)]);
        c.contains("resume this conversation").then_some(c)
    });
    assert!(screen.contains("exited with status 3"), "{screen}");
}

#[test]
fn menu_r_relaunches_and_x_closes_window() {
    let e = Env::new("exit 0");
    e.stux_ok(&["new", "m", "--no-attach", "--prompt", "hello"]);
    let id = e.wait_for_status("m", "exited")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let first = e.argv(&id);
    std::fs::remove_file(e.home.join(format!("argv-{id}"))).unwrap();
    let w = window_of(&e, &id);
    wait_until(|| {
        let c = e.tmux(&["capture-pane", "-p", "-t", &w]);
        c.contains("resume this conversation").then_some(())
    });

    // `r` with no transcript: fresh relaunch, new uuid, original prompt.
    e.tmux(&["send-keys", "-t", &w, "r"]);
    let second = e.argv(&id);
    assert_eq!(second[0], "--session-id");
    assert_ne!(first[1], second[1], "expected a new uuid");
    assert_eq!(second.last().unwrap(), "hello");

    // `x` closes the window; the session becomes detached, its worktree stays.
    wait_until(|| {
        let c = e.tmux(&["capture-pane", "-p", "-t", &w]);
        (c.matches("resume this conversation").count() >= 2).then_some(())
    });
    e.tmux(&["send-keys", "-t", &w, "x"]);
    let s = e.wait_for_status("m", "detached");
    assert!(Path::new(s["worktree"].as_str().unwrap()).exists());
}

#[test]
fn menu_r_resumes_when_transcript_exists() {
    let e = Env::new("exit 0");
    e.stux_ok(&["new", "t", "--no-attach"]);
    let id = e.wait_for_status("t", "exited")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let uuid = e.argv(&id)[1].clone();
    let proj = e.home.join("claude-config/projects/-some-dir");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join(format!("{uuid}.jsonl")), "{}").unwrap();
    std::fs::remove_file(e.home.join(format!("argv-{id}"))).unwrap();
    let w = window_of(&e, &id);
    wait_until(|| {
        let c = e.tmux(&["capture-pane", "-p", "-t", &w]);
        c.contains("resume this conversation").then_some(())
    });
    e.tmux(&["send-keys", "-t", &w, "r"]);
    let argv = e.argv(&id);
    assert_eq!(argv[0..2], ["--resume".to_string(), uuid]);
}

fn window_of(e: &Env, id: &str) -> String {
    wait_until(|| {
        e.tmux(&["list-windows", "-a", "-F", "#{@stux_id} #{window_id}"])
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{id} ")).map(str::to_string))
    })
}

#[test]
fn rm_refuses_dirty_worktree_unless_forced() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "dirty", "--no-attach"]);
    let s = e.wait_for_status("dirty", "running");
    let wt = PathBuf::from(s["worktree"].as_str().unwrap());
    std::fs::write(wt.join("scratch.txt"), "wip").unwrap();

    let o = e.stux(&["rm", "dirty"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("uncommitted changes"));
    assert!(wt.exists());
    assert_eq!(
        e.session("dirty")["status"],
        "running",
        "refused rm must not kill claude"
    );

    e.stux_ok(&["rm", "dirty", "--force"]);
    assert!(!wt.exists());
    assert!(e.ls().is_empty());
    let tags = e.tmux(&["list-windows", "-a", "-F", "#{@stux_id}"]);
    assert!(!tags.lines().any(|l| l == s["id"]), "window killed");
}

#[test]
fn branch_collision_gets_numeric_suffix() {
    let e = Env::new("exec sleep 60");
    git(&e.repo, &["branch", "stux/foo"]);
    e.stux_ok(&["new", "foo", "--no-attach"]);
    e.stux_ok(&["new", "foo", "--no-attach"]);
    let names: Vec<_> = e.ls().iter().map(|s| s["branch"].clone()).collect();
    assert_eq!(names, ["stux/foo-2", "stux/foo-3"]);
}

#[test]
fn trust_dialog_shows_trust_badge() {
    let e = Env::new("echo ' Accessing workspace:'; echo ' ❯ No, exit'; exec sleep 60");
    e.stux_ok(&["new", "t", "--no-attach"]);
    e.wait_for_status("t", "trust?");
    let table = e.stux_ok(&["ls"]);
    assert!(table.contains("trust?"), "{table}");
}

#[test]
fn new_from_inside_worktree_registers_main_checkout_once() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "a", "--no-attach"]);
    let wt = PathBuf::from(e.session("a")["worktree"].as_str().unwrap().to_string());
    let o = Command::new(env!("CARGO_BIN_EXE_stux"))
        .args(["new", "b", "--no-attach"])
        .current_dir(&wt)
        .env("STUX_HOME", &e.home)
        .env("STUX_TMUX_SOCKET", &e.socket)
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(e.home.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["projects"].as_array().unwrap().len(), 1);
    assert_eq!(e.ls().len(), 2);
}

#[test]
fn clean_rm_without_force_keeps_branch() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "foo", "--no-attach"]);
    let s = e.wait_for_status("foo", "running");
    let wt = PathBuf::from(s["worktree"].as_str().unwrap());
    // Prefixes are not accepted by rm.
    assert!(!e.stux(&["rm", "fo"]).status.success());
    e.stux_ok(&["rm", "foo"]);
    assert!(!wt.exists());
    assert!(e.ls().is_empty());
    sh(
        &e.repo,
        "git",
        &["show-ref", "--verify", "refs/heads/stux/foo"],
    );
}

#[test]
fn failed_create_rolls_back() {
    let e = Env::new("exec sleep 60");
    let o = e.stux(&["new", "x", "--base", "no-such-ref", "--no-attach"]);
    assert!(!o.status.success());
    assert!(e.ls().is_empty());
    let br = Command::new("git")
        .args(["show-ref", "--verify", "--quiet", "refs/heads/stux/x"])
        .current_dir(&e.repo)
        .status()
        .unwrap();
    assert!(!br.success(), "branch must not exist");
    assert!(!e.home.join("worktrees/repo/x").exists());
}

#[test]
fn leader_keys_are_bound_in_tmux() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "k", "--no-attach"]);
    let root = e.tmux(&["list-keys", "-T", "root"]);
    assert!(
        root.lines()
            .any(|l| l.contains("C-]") && l.contains("switch-client -T stux")),
        "{root}"
    );
    let table = e.tmux(&["list-keys", "-T", "stux"]);
    for (key, cmd) in [
        (" h ", "previous-window"),
        (" l ", "next-window"),
        (" d ", "detach-client"),
        (" ? ", "display-popup"),
    ] {
        assert!(
            table.lines().any(|l| l.contains(key) && l.contains(cmd)),
            "{key}{cmd} missing in:\n{table}"
        );
    }
    assert_eq!(
        e.tmux(&["show-options", "-gv", "remain-on-exit"]).trim(),
        "on"
    );

    // Changing the leader unbinds the old one on the running server.
    std::fs::write(
        e.home.join("config.toml"),
        format!(
            "{}leader = \"C-a\"\n",
            std::fs::read_to_string(e.home.join("config.toml")).unwrap()
        ),
    )
    .unwrap();
    e.stux_ok(&["new", "k2", "--no-attach"]);
    let root = e.tmux(&["list-keys", "-T", "root"]);
    assert!(
        root.lines()
            .any(|l| l.contains(" C-a ") && l.contains("switch-client"))
    );
    assert!(!root.lines().any(|l| l.contains(" C-] ")), "{root}");
}

#[test]
fn sessions_are_detached_after_kill_server() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "a", "--no-attach"]);
    e.wait_for_status("a", "running");
    e.tmux(&["kill-server"]);
    assert_eq!(e.session("a")["status"], "detached");
    // A new server reissues window ids; the old session must stay detached.
    e.stux_ok(&["new", "b", "--no-attach"]);
    e.wait_for_status("b", "running");
    assert_eq!(e.session("a")["status"], "detached");
}

#[test]
fn new_without_terminal_succeeds_without_attaching() {
    let e = Env::new("exec sleep 60");
    // No --no-attach; stdin is /dev/null.
    let o = e.stux(&["new", "tty"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(e.ls().len(), 1);
}

#[test]
fn unknown_config_keys_warn_but_do_not_fail() {
    let e = Env::new("exec sleep 60");
    let cfg = e.home.join("config.toml");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str("bogus_key = 1\n");
    std::fs::write(&cfg, text).unwrap();
    let o = e.stux(&["ls"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("bogus_key"));
}

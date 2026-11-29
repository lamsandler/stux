//! `stux new --resume [--fork]`: adopt an existing Claude conversation into a new worktree.

mod common;

use common::*;
use std::path::{Path, PathBuf};

/// Claude's project-dir name for a cwd (every non-alphanumeric char → '-').
fn encode(p: &Path) -> String {
    p.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Write a fake transcript for `uuid`, recorded under `cwd`.
fn transcript(e: &Env, cwd: &Path, uuid: &str) -> PathBuf {
    let dir = e.home.join("claude-config/projects").join(encode(cwd));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join(format!("{uuid}.jsonl"));
    std::fs::write(&f, "{}\n").unwrap();
    f
}

fn state(e: &Env) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(e.home.join("state.json")).unwrap()).unwrap()
}

const OLD: &str = "aaaa1111-1111-4111-8111-111111111111";
const NEW: &str = "bbbb2222-2222-4222-8222-222222222222";

#[test]
fn resume_without_value_adopts_latest_conversation_of_repo() {
    let e = Env::new("exec sleep 60");
    transcript(&e, &e.repo, OLD);
    std::thread::sleep(std::time::Duration::from_millis(50));
    transcript(&e, &e.repo, NEW);
    let o = e.stux(&["new", "adopted", "--resume", "--no-attach"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains(NEW), "prints the pick: {err}");
    assert!(err.contains("must not be running"), "{err}");

    let s = e.session("adopted");
    let id = s["id"].as_str().unwrap();
    assert_eq!(e.argv(id), ["--resume", NEW]);
    let cwd = std::fs::read_to_string(e.home.join(format!("cwd-{id}"))).unwrap();
    assert_eq!(
        cwd.trim(),
        s["worktree"].as_str().unwrap(),
        "claude runs in the worktree"
    );
    assert_eq!(s["branch"], "stux/adopted");
    assert_eq!(state(&e)["sessions"][0]["claude_session"], NEW);
}

#[test]
fn resume_prefix_with_fork_keeps_original() {
    let e = Env::new("exec sleep 60");
    // Recorded under some other directory: prefixes search every project dir.
    transcript(&e, Path::new("/somewhere/else"), OLD);
    let o = e.stux(&[
        "new",
        "forked",
        "--resume",
        "aaaa11",
        "--fork",
        "--no-attach",
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    let id = e.session("forked")["id"].as_str().unwrap().to_string();
    let argv = e.argv(&id);
    let st = state(&e);
    let fork = st["sessions"][0]["claude_session"].as_str().unwrap();
    assert_ne!(fork, OLD);
    assert_eq!(st["sessions"][0]["fork_from"], OLD);
    assert_eq!(
        argv,
        [
            "--resume",
            OLD,
            "--fork-session",
            "--session-id",
            fork,
            "--name",
            "repo/forked"
        ]
    );
}

#[test]
fn resume_errors_leave_nothing_behind() {
    let e = Env::new("exec sleep 60");
    transcript(&e, &e.repo, OLD);
    transcript(&e, &e.repo, "aaaa9999-9999-4999-8999-999999999999");
    // Ambiguous prefix, unknown prefix, no conversation for the repo, and --prompt.
    for (args, want) in [
        (vec!["new", "x", "--resume", "aaaa"], "matches 2"),
        (
            vec!["new", "x", "--resume", "cccc"],
            "no Claude conversation matches",
        ),
        (
            vec!["new", "x", "--resume", "--prompt", "hi"],
            "cannot be used with",
        ),
        (vec!["new", "x", "--fork"], "--resume"),
    ] {
        let o = e.stux(&args);
        assert!(!o.status.success(), "{args:?} should fail");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains(want), "{args:?}: {err}");
    }
    assert!(!e.home.join("state.json").exists() || e.ls().is_empty());
    assert!(!e.home.join("worktrees/repo/x").exists());

    // A repo with no recorded conversations.
    let e2 = Env::new("exec sleep 60");
    let o = e2.stux(&["new", "x", "--resume"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("no Claude conversations recorded"));
}

#[test]
fn board_n_tab_enter_resumes_a_recorded_conversation() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let f = transcript(&e, &e.repo, NEW);
    std::fs::write(
        &f,
        "{\"type\":\"user\",\"cwd\":\"/x\",\"message\":{\"role\":\"user\",\"content\":\"Refactor the parser\"}}\n",
    )
    .unwrap();
    board_shows(&e, &[" alpha "]);
    send(&e, &["n"]);
    type_text(&e, "moved");
    send(&e, &["Enter", "Tab"]);
    board_shows(
        &e,
        &[
            "resume a conversation in repo → moved",
            "bbbb2222",
            "Refactor the parser",
        ],
    );
    send(&e, &["Enter"]);
    let s = wait_until(|| e.ls().into_iter().find(|s| s["name"] == "moved"));
    let id = s["id"].as_str().unwrap();
    assert_eq!(e.argv(id), ["--resume", NEW]);
    let cwd = std::fs::read_to_string(e.home.join(format!("cwd-{id}"))).unwrap();
    assert_eq!(cwd.trim(), s["worktree"].as_str().unwrap());
    // Not forking: the don't-run-twice note is shown on the board.
    board_shows(&e, &["must not be running"]);
}

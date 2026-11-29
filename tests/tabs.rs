//! Tab bar grouping: board first, session windows grouped by project, labels on group heads.

mod common;

use common::*;
use std::path::Path;
use std::time::Duration;

fn git_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec![
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }
}

/// `index name group` per window of session stux, in index order.
fn tabs(e: &Env) -> Vec<String> {
    e.tmux(&[
        "list-windows",
        "-t",
        "=stux",
        "-F",
        "#{window_index} #{window_name} #{@stux_group}",
    ])
    .lines()
    .map(|l| l.trim_end().to_string())
    .collect()
}

/// Two projects with sessions created interleaved: a1, b1, a2, b2 (+ an untagged shell).
fn two_projects() -> Env {
    let e = Env::new("exec sleep 60");
    let other = e.home.join("api");
    git_repo(&other);
    e.stux_ok(&["new", "a1", "--no-attach"]);
    let o = e.stux_in(&other, &["new", "b1", "--no-attach"]);
    assert!(o.status.success(), "{o:?}");
    // A window the user opened by hand.
    e.tmux(&[
        "new-window",
        "-d",
        "-t",
        "=stux:",
        "-n",
        "shell",
        "sleep 60",
    ]);
    e.stux_ok(&["new", "a2", "--no-attach"]);
    let o = e.stux_in(&other, &["new", "b2", "--no-attach"]);
    assert!(o.status.success(), "{o:?}");
    e
}

#[test]
fn windows_are_grouped_by_project_with_board_first() {
    let e = two_projects();
    assert_eq!(
        tabs(&e),
        [
            "0 board",
            "1 a1 repo",
            "2 a2",
            "3 b1 api",
            "4 b2",
            "5 shell"
        ]
    );
    // The status format renders the group prefix on the first window of a group only.
    let fmt = |w: &str| {
        e.tmux(&[
            "display-message",
            "-p",
            "-t",
            &format!("=stux:{w}"),
            "#{E:window-status-format}",
        ])
    };
    assert!(fmt("1").contains("│ repo: "), "{}", fmt("1"));
    assert!(fmt("1").contains("a1"));
    assert!(!fmt("2").contains("│"), "{}", fmt("2"));
    assert!(fmt("0").contains("◆ "), "{}", fmt("0"));
}

#[test]
fn closing_a_group_head_moves_its_label_and_converges() {
    let e = two_projects();
    // Kill the head of the "repo" group directly in tmux: the window-unlinked hook regroups.
    e.tmux(&["kill-window", "-t", "=stux:1"]);
    wait_until(|| {
        (tabs(&e) == ["0 board", "1 a2 repo", "2 b1 api", "3 b2", "4 shell"]).then_some(())
    });
    // Our own moves fire window-unlinked too; the hook must settle, not loop.
    std::thread::sleep(Duration::from_millis(800));
    let settled = tabs(&e);
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(tabs(&e), settled, "stable");
    assert_eq!(settled.len(), 5);
}

#[test]
fn rm_and_reopen_keep_the_grouping() {
    let e = two_projects();
    e.stux_ok(&["rm", "b1"]);
    assert_eq!(
        tabs(&e),
        ["0 board", "1 a1 repo", "2 a2", "3 b2 api", "4 shell"]
    );
    // A detached session reopened later goes back into its group, not to the end.
    let id = e.session("a1")["id"].as_str().unwrap().to_string();
    e.tmux(&["kill-window", "-t", "=stux:1"]);
    e.wait_for_status("a1", "detached");
    e.stux_ok(&["new", "x", "--no-attach"]); // any stux run; then reopen a1 via `stux a1`
    let _ = e.stux(&[&id]);
    wait_until(|| {
        (tabs(&e) == ["0 board", "1 a1 repo", "2 a2", "3 x", "4 b2 api", "5 shell"]).then_some(())
    });
}

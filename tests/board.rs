//! M1 integration tests: the board window (real tmux, fake claude).

mod common;

use common::*;

#[test]
fn plain_stux_starts_server_with_board_first() {
    let e = Env::new("exec sleep 60");
    // No terminal: attaching fails, but the server and board must be up.
    let _ = e.stux(&[]);
    let (w, _) = board(&e).expect("board window");
    let first = e.tmux(&["list-windows", "-t", "=stux", "-F", "#{window_id}"]);
    assert_eq!(first.lines().next(), Some(w.as_str()));
    board_shows(&e, &["› projects", "No projects yet."]);
}

#[test]
fn board_lists_sessions_scoped_to_cwd_project() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    // From inside the repo: scoped to its project.
    let _ = e.stux(&[]);
    assert_eq!(
        e.tmux(&["show-options", "-gv", "@stux_scope"]).trim(),
        "repo"
    );
    board_shows(&e, &["stux  › repo", " alpha ", "stux/alpha"]);
    // From elsewhere: all projects.
    let _ = e.stux_in(&e.home, &[]);
    assert_eq!(e.tmux(&["show-options", "-gv", "@stux_scope"]).trim(), "");
    board_shows(&e, &["› projects", " repo ", "1 running"]);
}

#[test]
fn killed_board_is_recreated() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let (w1, _) = board(&e).expect("board");
    e.tmux(&["kill-window", "-t", &w1]);
    assert!(board(&e).is_none());
    let _ = e.stux(&[]);
    let (w2, _) = board(&e).expect("board recreated");
    assert_ne!(w1, w2);
    let first = e.tmux(&["list-windows", "-t", "=stux", "-F", "#{window_id}"]);
    assert_eq!(
        first.lines().next(),
        Some(w2.as_str()),
        "board is the first window"
    );
    board_shows(&e, &[" alpha "]);
}

#[test]
fn enter_on_detached_session_reopens_it() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let id = e.wait_for_status("alpha", "running")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let win = e
        .tmux(&["list-windows", "-a", "-F", "#{@stux_id} #{window_id}"])
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{id} ")).map(String::from))
        .unwrap();
    e.tmux(&["kill-window", "-t", &win]);
    e.wait_for_status("alpha", "detached");
    board_shows(&e, &["detached", "stux/alpha"]);
    send(&e, &["Enter"]);
    wait_until(|| has_window_for(&e, &id).then_some(()));
    e.wait_for_status("alpha", "running");
}

#[test]
fn board_creates_and_removes_sessions() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    board_shows(&e, &[" alpha "]);
    // n → name → Enter → prompt → Enter
    send(&e, &["n"]);
    type_text(&e, "beta");
    send(&e, &["Enter"]);
    type_text(&e, "do it; now");
    send(&e, &["Enter"]);
    let beta = wait_until(|| e.ls().into_iter().find(|s| s["name"] == "beta"));
    let id = beta["id"].as_str().unwrap();
    let argv = e.argv(id);
    assert_eq!(argv[argv.len() - 1], "do it; now");
    board_shows(&e, &[" beta "]);

    // x → y removes the selected (first) card.
    send(&e, &["g", "g", "x", "y"]);
    wait_until(|| (e.ls().len() == 1).then_some(()));
    assert_eq!(e.ls()[0]["name"], "beta");
}

#[test]
fn board_x_on_dirty_worktree_needs_force() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let wt = e.wait_for_status("alpha", "running")["worktree"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(std::path::Path::new(&wt).join("wip.txt"), "x").unwrap();
    board_shows(&e, &[" alpha "]);
    send(&e, &["x", "y"]);
    board_shows(&e, &["uncommitted changes"]);
    send(&e, &["n"]); // anything but F cancels
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(e.ls().len(), 1);
    send(&e, &["x", "y"]);
    board_shows(&e, &["uncommitted changes"]);
    send(&e, &["F"]);
    wait_until(|| e.ls().is_empty().then_some(()));
}

#[test]
fn dead_board_is_respawned_by_stux() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let (w, pane) = board(&e).expect("board");
    // Replace the board process with one that dies: remain-on-exit keeps a dead pane.
    e.tmux(&["respawn-pane", "-k", "-t", &pane, "exit 3"]);
    wait_until(|| {
        (e.tmux(&["display-message", "-p", "-t", &pane, "#{pane_dead}"])
            .trim()
            == "1")
            .then_some(())
    });
    let _ = e.stux(&[]);
    let (w2, _) = board(&e).expect("board");
    assert_eq!(w, w2, "same window, respawned in place");
    board_shows(&e, &[" alpha "]);
}

#[test]
fn board_r_does_not_type_into_exit_menu_shell() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let id = e.wait_for_status("alpha", "running")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let win = e
        .tmux(&["list-windows", "-a", "-F", "#{@stux_id} #{window_id}"])
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{id} ")).map(String::from))
        .unwrap();
    // Pretend claude exited and the user opened the menu's shell.
    e.tmux(&["set-option", "-w", "-t", &win, "@stux_exited", "1"]);
    e.tmux(&["set-option", "-w", "-t", &win, "@stux_shell", "1"]);
    board_shows(&e, &["exited"]);
    send(&e, &["r"]);
    board_shows(&e, &["has a shell open"]);
}

#[test]
fn short_help_is_short_long_help_has_keys() {
    let e = Env::new("exec sleep 60");
    let short = e.stux_ok(&["-h"]);
    let long = e.stux_ok(&["--help"]);
    assert!(!short.contains("Board, projects level"), "{short}");
    assert!(short.contains("stux --help"));
    for needle in [
        "Board, projects level",
        "Board, sessions level",
        "stux project add",
        "leader = \"C-a\"",
        "config.toml",
        "stux new fix-login",
    ] {
        assert!(long.contains(needle), "{needle} missing:\n{long}");
    }
    assert!(!long.contains("_run") && !long.contains("_board"));
}

#[test]
fn board_from_an_older_build_is_restarted() {
    let e = Env::new("exec sleep 60");
    let _ = e.stux(&[]);
    let (w, _) = board(&e).expect("board window");
    let pid = |e: &Env| e.tmux(&["display-message", "-p", "-t", &w, "#{pane_pid}"]);
    let before = pid(&e);
    // Same build: left alone.
    let _ = e.stux(&[]);
    assert_eq!(pid(&e), before);
    // Pretend the board was started by an older binary.
    e.tmux(&["set-option", "-w", "-t", &w, "@stux_board_build", "old"]);
    let _ = e.stux(&[]);
    wait_until(|| (pid(&e) != before).then_some(()));
    let build = e.tmux(&["show-options", "-wv", "-t", &w, "@stux_board_build"]);
    assert_ne!(build.trim(), "old");
    board_shows(&e, &["No projects yet."]);
}

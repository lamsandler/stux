//! Terminal mode: sessions start with a shell pane; Claude joins on demand (leader t / c / o).

mod common;

use common::*;

/// An Env whose config uses the real default (`default_mode = "shell"`).
fn shell_env() -> Env {
    let e = Env::new("exec sleep 60");
    let cfg = e.home.join("config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(&cfg, text.replace("default_mode = \"claude\"\n", "")).unwrap();
    e
}

/// `pane_id role active` for each pane of session `id`'s window, plus the zoom flag.
fn panes(e: &Env, id: &str) -> (Vec<(String, String, bool)>, bool) {
    let out = e.tmux(&[
        "list-panes",
        "-a",
        "-F",
        "#{@stux_id}|#{pane_id}|#{@stux_role}|#{pane_active}|#{window_zoomed_flag}",
    ]);
    let mut zoomed = false;
    let rows = out
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            (f[0] == id).then(|| {
                zoomed = f[4] == "1";
                (f[1].to_string(), f[2].to_string(), f[3] == "1")
            })
        })
        .collect();
    (rows, zoomed)
}

fn active_role(e: &Env, id: &str) -> String {
    panes(e, id)
        .0
        .into_iter()
        .find(|p| p.2)
        .map(|p| p.1)
        .unwrap_or_default()
}

fn pane_of(e: &Env, id: &str, role: &str) -> String {
    panes(e, id)
        .0
        .into_iter()
        .find(|p| p.1 == role)
        .unwrap_or_else(|| panic!("no {role} pane"))
        .0
}

fn new_session(e: &Env, name: &str, extra: &[&str]) -> String {
    let mut args = vec!["new", name, "--no-attach"];
    args.extend(extra);
    e.stux_ok(&args);
    e.session(name)["id"].as_str().unwrap().to_string()
}

#[test]
fn new_session_starts_with_a_shell_in_the_worktree() {
    let e = shell_env();
    let id = new_session(&e, "alpha", &[]);
    let s = e.wait_for_status("alpha", "shell");
    let (p, _) = panes(&e, &id);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].1, "shell");
    // The shell runs in the worktree, and Claude was not started.
    let cwd = e.tmux(&[
        "display-message",
        "-p",
        "-t",
        &p[0].0,
        "#{pane_current_path}",
    ]);
    assert_eq!(cwd.trim(), s["worktree"].as_str().unwrap());
    assert!(!e.home.join(format!("argv-{id}")).exists());
    // The tab says it's a shell.
    let w = e.tmux(&["display-message", "-p", "-t", &p[0].0, "#{window_index}"]);
    let fmt = e.tmux(&[
        "display-message",
        "-p",
        "-t",
        &format!("=stux:{}", w.trim()),
        "#{E:window-status-format}",
    ]);
    assert!(fmt.contains("alpha#[fg=colour247] $"), "{fmt}");
}

#[test]
fn leader_keys_add_claude_and_toggle_zoomed() {
    let e = shell_env();
    let id = new_session(&e, "alpha", &[]);
    e.wait_for_status("alpha", "shell");
    let shell = pane_of(&e, &id, "shell");

    // c: Claude starts in a second pane, which fills the window.
    e.stux_ok(&["_focus", "claude", &shell]);
    e.wait_for_status("alpha", "running");
    wait_until(|| e.home.join(format!("argv-{id}")).exists().then_some(()));
    let argv = e.argv(&id);
    assert!(!argv.contains(&"--resume".to_string()), "{argv:?}");
    let (p, zoomed) = panes(&e, &id);
    assert_eq!(p.len(), 2);
    assert!(zoomed);
    assert_eq!(active_role(&e, &id), "claude");

    // o toggles, staying zoomed; t / c never add more panes.
    let claude = pane_of(&e, &id, "claude");
    e.stux_ok(&["_focus", "other", &claude]);
    assert_eq!(active_role(&e, &id), "shell");
    assert!(panes(&e, &id).1);
    e.stux_ok(&["_focus", "other", &shell]);
    assert_eq!(active_role(&e, &id), "claude");
    e.stux_ok(&["_focus", "shell", &claude]);
    e.stux_ok(&["_focus", "shell", &shell]);
    assert_eq!(active_role(&e, &id), "shell");
    assert_eq!(panes(&e, &id).0.len(), 2);

    // `exit` in the shell closes just that pane; Claude keeps the window.
    e.tmux(&["send-keys", "-t", &shell, "exit", "Enter"]);
    wait_until(|| (panes(&e, &id).0.len() == 1).then_some(()));
    assert_eq!(active_role(&e, &id), "claude");
    assert_eq!(e.session("alpha")["status"], "running");
}

#[test]
fn shell_only_window_closes_on_exit_and_reopens_as_shell() {
    let e = shell_env();
    let id = new_session(&e, "alpha", &[]);
    e.wait_for_status("alpha", "shell");
    e.tmux(&[
        "send-keys",
        "-t",
        &pane_of(&e, &id, "shell"),
        "exit",
        "Enter",
    ]);
    e.wait_for_status("alpha", "detached");
    // `stux <id>` reopens it (not attaching: no terminal), still without Claude.
    let _ = e.stux(&[&id]);
    e.wait_for_status("alpha", "shell");
    assert!(!e.home.join(format!("argv-{id}")).exists());
}

#[test]
fn board_r_starts_claude_and_t_opens_the_shell() {
    let e = shell_env();
    let id = new_session(&e, "alpha", &[]);
    e.wait_for_status("alpha", "shell");
    board_shows(&e, &[" alpha ", "shell"]);
    send(&e, &["r"]);
    e.wait_for_status("alpha", "running");
    wait_until(|| (active_role(&e, &id) == "claude").then_some(()));
    // Back to the board; t brings the shell to the front.
    let (w, _) = board(&e).unwrap();
    e.tmux(&["select-window", "-t", &w]);
    send(&e, &["t"]);
    wait_until(|| (active_role(&e, &id) == "shell").then_some(()));
    // After a detach, Enter reopens with Claude, since it ran here.
    let win = e.tmux(&[
        "display-message",
        "-p",
        "-t",
        &pane_of(&e, &id, "shell"),
        "#{window_id}",
    ]);
    e.tmux(&["kill-window", "-t", win.trim()]);
    e.wait_for_status("alpha", "detached");
    e.tmux(&["select-window", "-t", &w]);
    send(&e, &["Enter"]);
    e.wait_for_status("alpha", "running");
}

#[test]
fn prompt_and_claude_flag_start_claude_and_shell_conflicts() {
    let e = shell_env();
    new_session(&e, "p", &["--prompt", "hi"]);
    e.wait_for_status("p", "running");
    new_session(&e, "c", &["--claude"]);
    e.wait_for_status("c", "running");
    let o = e.stux(&["new", "x", "--shell", "--prompt", "hi", "--no-attach"]);
    assert!(!o.status.success());
    // Config can make Claude the default; --shell still wins.
    let cfg = e.home.join("config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(&cfg, format!("{text}default_mode = \"claude\"\n")).unwrap();
    new_session(&e, "d", &[]);
    e.wait_for_status("d", "running");
    new_session(&e, "s", &["--shell"]);
    e.wait_for_status("s", "shell");
}

#[test]
fn leader_t_c_o_z_are_bound() {
    let e = shell_env();
    new_session(&e, "alpha", &[]);
    let table = e.tmux(&["list-keys", "-T", "stux"]);
    for (key, cmd) in [
        (" t ", "_focus shell '#{pane_id}'"),
        (" c ", "_focus claude '#{pane_id}'"),
        (" o ", "_focus other '#{pane_id}'"),
        (" z ", "resize-pane -Z"),
    ] {
        assert!(
            table.lines().any(|l| l.contains(key) && l.contains(cmd)),
            "{key}{cmd} missing in:\n{table}"
        );
    }
}

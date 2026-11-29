//! Projects level: landing view, adding a project from the board, `stux project add|ls|rm`.

mod common;

use common::*;
use std::path::Path;

fn git_repo(dir: &Path, commit: bool) {
    std::fs::create_dir_all(dir).unwrap();
    let ok = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .arg(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    if commit {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-C"])
            .arg(dir)
            .args(["commit", "-q", "--allow-empty", "-m", "init"])
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }
}

fn scope(e: &Env) -> String {
    e.tmux(&["show-options", "-gv", "@stux_scope"])
        .trim()
        .to_string()
}

#[test]
fn landing_is_projects_view_outside_any_repo() {
    let e = Env::new("exec sleep 60");
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let _ = e.stux_in(&e.home, &[]);
    assert_eq!(scope(&e), "");
    board_shows(&e, &["stux  › projects", " repo ", "1 running"]);
    // Inside the repo it is that project's sessions view.
    let _ = e.stux(&[]);
    assert_eq!(scope(&e), "repo");
    board_shows(&e, &["stux  › repo", " alpha "]);
}

#[test]
fn board_a_adds_a_repo_with_tab_completion_and_lands_in_it() {
    let e = Env::new("exec sleep 60");
    let code = e.home.join("code");
    git_repo(&code.join("other"), true);
    git_repo(&code.join("empty"), false);
    let _ = e.stux_in(&e.home, &[]);
    board_shows(&e, &["No projects yet."]);
    // Temp paths are long: give the board room so the footer isn't clipped.
    let (w, _) = board(&e).unwrap();
    e.tmux(&["resize-window", "-t", &w, "-x", "220", "-y", "30"]);

    // A starts with "~/"; replace it with an absolute path and complete with Tab.
    send(&e, &["A", "BSpace", "BSpace"]);
    type_text(&e, &format!("{}/co", e.home.display()));
    send(&e, &["Tab"]);
    board_shows(&e, &[&format!("path: {}/code/", e.home.display())]);
    send(&e, &["Tab"]); // ambiguous: lists the candidates
    board_shows(&e, &["empty  other"]);

    // A repo without commits is refused with a clear error, and the input is kept.
    type_text(&e, "em");
    send(&e, &["Tab", "Enter"]);
    board_shows(&e, &["has no commits yet"]);
    assert!(e.stux_ok(&["project", "ls", "--json"]).trim() == "[]");

    for _ in 0..6 {
        send(&e, &["BSpace"]);
    }
    type_text(&e, "oth");
    send(&e, &["Tab", "Enter"]);
    board_shows(&e, &["stux  › other", "no sessions — press n"]);
    assert_eq!(scope(&e), "other");
    let ls: serde_json::Value =
        serde_json::from_str(&e.stux_ok(&["project", "ls", "--json"])).unwrap();
    assert_eq!(ls[0]["name"], "other");
    assert_eq!(ls[0]["sessions"], 0);

    // Esc goes up to the projects view, with the new project listed.
    send(&e, &["Escape"]);
    board_shows(&e, &["› projects", " other ", "no sessions"]);
}

#[test]
fn project_cli_add_ls_rm_rules() {
    let e = Env::new("exec sleep 60");
    let other = e.home.join("other");
    git_repo(&other, true);
    std::fs::create_dir_all(other.join("sub")).unwrap();
    // A subdirectory resolves to the repo's main checkout.
    let out = e.stux_ok(&["project", "add", other.join("sub").to_str().unwrap()]);
    assert!(out.starts_with("added other"), "{out}");
    let out = e.stux_ok(&["project", "add", other.to_str().unwrap()]);
    assert!(out.contains("already registered"), "{out}");
    let o = e.stux(&["project", "add", e.home.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("not inside a git repository"));

    // Refused while the project has sessions; the repo is never touched.
    e.stux_ok(&["new", "alpha", "--no-attach"]);
    let o = e.stux(&["project", "rm", "repo"]);
    assert!(!o.status.success());
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("still has 1 session"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    e.stux_ok(&["rm", "alpha"]);
    e.stux_ok(&["project", "rm", "repo"]);
    e.stux_ok(&["project", "rm", "other"]);
    assert!(e.repo.join(".git").exists() && other.join(".git").exists());
    assert_eq!(e.stux_ok(&["project", "ls", "--json"]).trim(), "[]");
    assert!(!e.stux(&["project", "rm", "nope"]).status.success());
}

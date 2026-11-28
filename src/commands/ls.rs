use anyhow::Result;

use super::outer_tmux;
use crate::config::Ctx;
use crate::{live, state};

pub fn ls(ctx: &Ctx, json: bool) -> Result<()> {
    let st = state::read(&ctx.home)?;
    let statuses = live::statuses(&outer_tmux(ctx), &st.sessions)?;
    if json {
        let rows: Vec<_> = st
            .sessions
            .iter()
            .zip(&statuses)
            .map(|(s, l)| {
                serde_json::json!({
                    "id": s.id, "name": s.name, "project": s.project, "branch": s.branch,
                    "worktree": s.worktree, "status": l, "done": s.done,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if st.sessions.is_empty() {
        println!("no sessions; create one with `stux new <name>` inside a git repo");
        return Ok(());
    }
    let rows: Vec<[String; 5]> = st
        .sessions
        .iter()
        .zip(&statuses)
        .map(|(s, l)| {
            [
                s.id.clone(),
                s.name.clone(),
                s.project.clone(),
                s.branch.clone(),
                l.to_string(),
            ]
        })
        .collect();
    let header = ["ID", "NAME", "PROJECT", "BRANCH", "STATUS"].map(String::from);
    let mut w = [0usize; 5];
    for r in std::iter::once(&header).chain(&rows) {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    for r in std::iter::once(&header).chain(&rows) {
        let line: Vec<String> = r
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{c:<width$}", width = w[i]))
            .collect();
        println!("{}", line.join("  ").trim_end());
    }
    Ok(())
}

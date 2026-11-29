//! `stux _board`: the home screen, running in the board window of the stux tmux session.

mod app;
mod view;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::commands::{self, new, outer_tmux, rm};
use crate::config::Ctx;
use crate::tmux::{self, Tmux};
use crate::{live, state};
use app::{Action, App, Card, ConvRow, Mode};

const TICK: Duration = Duration::from_secs(1);

pub fn run(ctx: &Ctx) -> Result<()> {
    let t = outer_tmux(ctx);
    let mut term = ratatui::init();
    let res = event_loop(ctx, &t, &mut term);
    ratatui::restore();
    res
}

fn event_loop(ctx: &Ctx, t: &Tmux, term: &mut ratatui::DefaultTerminal) -> Result<()> {
    let mut app = App::default();
    let mut panes: Vec<String> = Vec::new();
    // Twice: the first pass learns which panes are alive, the second captures them.
    refresh(ctx, t, &mut app, &mut panes);
    refresh(ctx, t, &mut app, &mut panes);
    let mut last = Instant::now();
    loop {
        term.draw(|f| {
            app.cols = view::cols_for(f.area().width);
            view::render(f, &app, &ctx.cfg.leader);
        })?;
        if event::poll(TICK.saturating_sub(last.elapsed()))?
            && let Event::Key(k) = event::read()?
            && k.kind == KeyEventKind::Press
            && let Some(action) = app.on_key(k)
        {
            if let Err(e) = perform(ctx, t, &mut app, action) {
                app.message = Some(format!("{e:#}"));
            }
            refresh(ctx, t, &mut app, &mut panes);
            last = Instant::now();
        }
        if last.elapsed() >= TICK {
            refresh(ctx, t, &mut app, &mut panes);
            last = Instant::now();
        }
    }
}

/// Reload state and take one tmux snapshot (windows + scope + captures of `panes`).
fn refresh(ctx: &Ctx, t: &Tmux, app: &mut App, panes: &mut Vec<String>) {
    let st = match state::read(&ctx.home) {
        Ok(st) => st,
        Err(e) => {
            app.message = Some(format!("{e:#}"));
            return;
        }
    };
    let snap = tmux::snapshot(t, panes);
    let wins: HashMap<&str, &tmux::Window> = snap
        .windows
        .iter()
        .map(|w| (w.stux_id.as_str(), w))
        .collect();
    let now = state::now();
    let cards = st
        .sessions
        .iter()
        .map(|s| {
            let w = wins.get(s.id.as_str()).copied();
            let screen = w.and_then(|w| snap.captures.get(&w.pane_id));
            let status = live::status_of(w, screen.map(String::as_str));
            Card {
                id: s.id.clone(),
                name: s.name.clone(),
                project: s.project.clone(),
                branch: s.branch.clone(),
                status,
                age: now.saturating_sub(s.created_at),
                preview: match (status, screen) {
                    (live::Live::Detached, _) | (_, None) => Vec::new(),
                    (_, Some(sc)) => live::preview(sc, view::PREVIEW_LINES),
                },
            }
        })
        .collect();
    // Next tick captures every pane that has a session window (including exit menus).
    *panes = snap
        .windows
        .iter()
        .filter(|w| !w.dead && st.sessions.iter().any(|s| s.id == w.stux_id))
        .map(|w| w.pane_id.clone())
        .collect();
    let projects = st.projects.iter().map(|p| p.name.clone()).collect();
    let scope = Some(snap.scope).filter(|s| !s.is_empty());
    app.set_data(cards, projects, scope);
}

fn perform(ctx: &Ctx, t: &Tmux, app: &mut App, action: Action) -> Result<()> {
    match action {
        Action::Open(id) => {
            let w = commands::open_session(ctx, t, &id)?;
            t.run(&["select-window", "-t", &w])?;
        }
        Action::Resume(id) => {
            let w = commands::resume_session(ctx, t, &id)?;
            t.run(&["select-window", "-t", &w])?;
        }
        Action::New {
            project,
            name,
            prompt,
        } => {
            let repo = project_repo(ctx, &project)?;
            let (_, w) = new::create_session(ctx, &repo, Some(&name), Some(prompt), None, None)?;
            t.run(&["select-window", "-t", &w])?;
        }
        Action::LoadConversations { project, name } => {
            let list = conversations(ctx, &project)?;
            app.mode = Mode::NewResume {
                project,
                name,
                list,
                sel: 0,
                fork: false,
            };
        }
        Action::Adopt {
            project,
            name,
            uuid,
            fork,
        } => {
            let conversation = uuid::Uuid::parse_str(&uuid)?;
            let repo = project_repo(ctx, &project)?;
            let adopt = new::Adopt { conversation, fork };
            let (_, w) = new::create_session(ctx, &repo, Some(&name), None, None, Some(adopt))?;
            app.message = Some(new::adopt_note(conversation, fork));
            t.run(&["select-window", "-t", &w])?;
        }
        Action::Rm { id, force } => {
            if !force && rm::is_dirty(ctx, &id)? {
                let name = state::read(&ctx.home)?.resolve_exact(&id)?.name.clone();
                app.mode = Mode::ConfirmForce { id, name };
                return Ok(());
            }
            let s = rm::remove(ctx, &id, force)?;
            app.message = Some(format!("removed {}; branch {} kept", s.name, s.branch));
        }
        Action::SetScope(p) => commands::set_scope(t, p.as_deref())?,
        // Plain `tmux` resolves the client running this pane via $TMUX.
        Action::Detach => {
            Tmux::inner().run(&["detach-client"])?;
        }
    }
    Ok(())
}

fn project_repo(ctx: &Ctx, project: &str) -> Result<std::path::PathBuf> {
    state::read(&ctx.home)?
        .project(project)
        .map(|p| p.repo.clone())
        .ok_or_else(|| anyhow::anyhow!("unknown project {project}"))
}

/// Up to `MAX_CONVERSATIONS` recent conversations of a project (same lookup as
/// `stux new --resume`), with titles.
const MAX_CONVERSATIONS: usize = 20;

fn conversations(ctx: &Ctx, project: &str) -> Result<Vec<ConvRow>> {
    let repo = project_repo(ctx, project)?;
    let Some(base) = crate::claude::config_dir() else {
        return Ok(Vec::new());
    };
    let (cwds, worktrees) = new::conversation_scope(ctx, &repo, None);
    let now = std::time::SystemTime::now();
    Ok(
        crate::claude::list_conversations(&base, &cwds, worktrees.as_deref())
            .into_iter()
            .take(MAX_CONVERSATIONS)
            .map(|c| ConvRow {
                uuid: c.uuid.to_string(),
                age: now
                    .duration_since(c.modified)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                title: crate::claude::conversation_title(&c.path)
                    .unwrap_or_else(|| "(no messages)".into()),
            })
            .collect(),
    )
}

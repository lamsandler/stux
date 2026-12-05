//! `stux _board`: the home screen, running in the board window of the stux tmux session.

mod app;
mod view;

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::commands::{self, new, outer_tmux, project, rm};
use crate::config::{Ctx, StartMode};
use crate::tmux::{self, Tmux};
use crate::{live, paths, state};
pub use app::View;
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
    app.default_claude = ctx.cfg.default_mode == StartMode::Claude;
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
            // The preview shows the visible pane; the status reads Claude's (trust dialog).
            let screen = w.and_then(|w| snap.captures.get(&w.pane_id));
            let claude_screen = w
                .and_then(|w| w.claude_pane.as_ref())
                .and_then(|p| snap.captures.get(p));
            let status = live::status_of(w, claude_screen.map(String::as_str));
            Card {
                id: s.id.clone(),
                name: s.name.clone(),
                project: s.project.clone(),
                branch: s.branch.clone(),
                status,
                age: now.saturating_sub(s.created_at),
                idle: w.map(|w| now.saturating_sub(w.activity)),
                preview: match (status, screen) {
                    (live::Live::Detached, _) | (_, None) => Vec::new(),
                    (_, Some(sc)) => live::preview(sc, view::PREVIEW_LINES),
                },
            }
        })
        .collect();
    // Next tick captures the visible pane and Claude's pane of every session window
    // (including exit menus).
    *panes = snap
        .windows
        .iter()
        .filter(|w| st.sessions.iter().any(|s| s.id == w.stux_id))
        .flat_map(|w| {
            let claude = w.claude_pane.clone().filter(|_| !w.dead);
            let visible = Some(w.pane_id.clone()).filter(|p| Some(p) != claude.as_ref());
            claude.into_iter().chain(visible)
        })
        .collect();
    let projects = st.projects.iter().map(|p| p.name.clone()).collect();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    app.repos = st
        .projects
        .iter()
        .map(|p| (p.name.clone(), short_path(&p.repo, home.as_deref())))
        .collect();
    app.set_data(cards, projects, View::from_option(&snap.scope));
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
        Action::Terminal(id) => {
            let w = commands::open_in(ctx, t, &id, Some(StartMode::Shell))?;
            t.run(&["select-window", "-t", &w])?;
        }
        Action::New {
            project,
            name,
            prompt,
            claude,
        } => {
            let repo = project_repo(ctx, &project)?;
            let mode = if claude {
                StartMode::Claude
            } else {
                StartMode::Shell
            };
            let (_, w) =
                new::create_session(ctx, &repo, Some(&name), Some(prompt), None, None, mode)?;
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
            let (_, w) = new::create_session(
                ctx,
                &repo,
                Some(&name),
                None,
                None,
                Some(adopt),
                StartMode::Claude,
            )?;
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
        Action::SetScope(v) => commands::set_scope(t, &v)?,
        Action::Complete(path) => {
            let (path, hints) = paths::complete_dir(&path, &home_dir());
            app.mode = Mode::AddProject { path, hints };
        }
        Action::AddProject(path) => {
            let dir = paths::resolve_input(&path, &home_dir());
            match project::add(ctx, &dir) {
                Ok((p, added, setup)) => {
                    if let Some(a) = app.open_project(&p.name) {
                        perform(ctx, t, app, a)?;
                    }
                    let mut msg = if added {
                        format!("added project {} ({})", p.name, p.repo.display())
                    } else {
                        format!("{} was already registered", p.name)
                    };
                    if !setup.is_empty() {
                        msg = format!("{msg}; {}", setup.join(", "));
                    }
                    app.message = Some(msg);
                }
                Err(e) => {
                    // Keep the input so a typo can be fixed.
                    app.mode = Mode::AddProject {
                        path,
                        hints: Vec::new(),
                    };
                    return Err(e);
                }
            }
        }
        Action::RmProject(name) => {
            let p = project::remove(ctx, &name)?;
            app.message = Some(format!(
                "unregistered {} ({} is untouched)",
                p.name,
                p.repo.display()
            ));
        }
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

fn home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

/// `/Users/x/code/api` → `~/code/api`.
fn short_path(p: &std::path::Path, home: Option<&std::path::Path>) -> String {
    match home.and_then(|h| p.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

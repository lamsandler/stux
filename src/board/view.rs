//! Board rendering: header, project sections with a grid of cards, footer.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use super::app::{App, ConvRow, Mode, ProjectRow};
use crate::live::Live;

pub const CARD_W: u16 = 34;
pub const CARD_H: u16 = 8;
/// Preview lines inside a card (height minus borders, status line and branch line).
pub const PREVIEW_LINES: usize = (CARD_H - 4) as usize;
const EMPTY_H: u16 = 1;

pub fn cols_for(width: u16) -> usize {
    (width / CARD_W).max(1) as usize
}

fn status_style(s: Live) -> Style {
    match s {
        Live::Running => Style::new().fg(Color::Green),
        Live::Trust => Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        Live::Exited => Style::new().fg(Color::Red),
        Live::Shell => Style::new().fg(Color::Cyan),
        Live::Detached => Style::new().fg(Color::DarkGray),
    }
}

pub fn age(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

pub fn render(f: &mut Frame, app: &App, leader: &str) {
    let area = f.area();
    if area.height < 3 {
        return;
    }
    let header = Rect { height: 1, ..area };
    // The footer wraps (a long prompt or path grows upwards, like Claude Code's input box), up to
    // a third of the screen; past that the last rows stay visible, so the cursor never scrolls off.
    let mut rows = wrap_line(footer_line(app, leader), area.width);
    let max_rows = (area.height / 3).max(1) as usize;
    if rows.len() > max_rows {
        rows.drain(..rows.len() - max_rows);
    }
    let footer_h = rows.len() as u16;
    let footer = Rect {
        y: area.bottom() - footer_h,
        height: footer_h,
        ..area
    };
    let body = Rect {
        y: area.y + 1,
        height: area.height - 1 - footer_h,
        ..area
    };
    f.render_widget(Paragraph::new(header_line(app)), header);
    f.render_widget(Paragraph::new(rows), footer);

    if app.projects_view || app.projects.is_empty() {
        render_projects(f, app, body);
    } else {
        render_sections(f, app, body);
    }
    if let Mode::AddProject { hints, .. } = &app.mode
        && !hints.is_empty()
        && body.height > 0
    {
        let r = Rect {
            y: body.bottom() - 1,
            height: 1,
            ..body
        };
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(format!("  {}", hints.join("  "))).style(Style::new().fg(Color::Cyan)),
            r,
        );
    }
    if app.mode == Mode::Help {
        render_help(f, area, leader);
    }
    if let Mode::NewResume {
        project,
        name,
        list,
        sel,
        fork,
    } = &app.mode
    {
        render_resume(f, body, project, name, list, *sel, *fork);
    }
}

/// The resume step of `n`: recent conversations of the project, most recent first.
fn render_resume(
    f: &mut Frame,
    body: Rect,
    project: &str,
    name: &str,
    list: &[ConvRow],
    sel: usize,
    fork: bool,
) {
    let w = body.width.saturating_sub(4).clamp(20, 100);
    let h = (list.len().max(1) as u16 + 2).min(body.height);
    let r = Rect {
        x: body.x + (body.width.saturating_sub(w)) / 2,
        y: body.y,
        width: w,
        height: h,
    };
    let name = if name.is_empty() { "<generated>" } else { name };
    let title = Line::from(vec![
        Span::styled(
            format!(" resume a conversation in {project} → {name} "),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if fork { "[fork] " } else { "" },
            Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
    ]);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(Color::Cyan))
        .title(title);
    f.render_widget(Clear, r);
    if list.is_empty() {
        f.render_widget(
            Paragraph::new(format!(" no conversations recorded for {project}"))
                .style(Style::new().fg(Color::DarkGray))
                .block(block),
            r,
        );
        return;
    }
    // Scroll so the selection stays visible.
    let rows = h.saturating_sub(2) as usize;
    let first = sel.saturating_sub(rows.saturating_sub(1));
    let inner = w.saturating_sub(2) as usize;
    let lines: Vec<Line> = list
        .iter()
        .enumerate()
        .skip(first)
        .take(rows)
        .map(|(i, c)| {
            let head = format!(
                " {:>8}  {}  ",
                format!("{} ago", age(c.age)),
                &c.uuid[..8.min(c.uuid.len())]
            );
            let room = inner.saturating_sub(head.chars().count());
            let title: String = if c.title.chars().count() > room {
                c.title
                    .chars()
                    .take(room.saturating_sub(1))
                    .chain(['…'])
                    .collect()
            } else {
                c.title.clone()
            };
            let style = if i == sel {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            };
            Line::from(vec![
                Span::styled(head, style.fg(Color::DarkGray)),
                Span::styled(title, style),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines).block(block), r);
}

fn header_line(app: &App) -> Line<'static> {
    let stux = Span::styled(" stux ", Style::new().add_modifier(Modifier::REVERSED));
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let dim = Style::new().fg(Color::DarkGray);
    let filter = (!app.filter.is_empty()).then(|| {
        Span::styled(
            format!("  filter: /{}", app.filter),
            Style::new().fg(Color::Yellow),
        )
    });
    if app.projects_view {
        let mut spans = vec![
            stux,
            Span::styled(" › projects ", bold),
            Span::raw(format!(
                "· {} projects · {} sessions",
                app.projects.len(),
                app.cards.len()
            )),
        ];
        spans.extend(filter);
        return Line::from(spans);
    }
    let total = app.cards.len();
    let shown = app
        .cards
        .iter()
        .filter(|c| app.scope.as_ref().is_none_or(|s| *s == c.project))
        .count();
    let count = if shown == total {
        format!("{total} sessions")
    } else {
        format!("{shown} of {total} sessions")
    };
    let crumb = match &app.scope {
        Some(p) => format!(" › {p} "),
        None => format!(" › all projects ({}) ", app.projects.len()),
    };
    let toggle = if app.scope.is_some() {
        "Tab: all projects · Esc: projects"
    } else {
        "Tab: this project · Esc: projects"
    };
    let mut spans = vec![
        stux,
        Span::styled(crumb, bold),
        Span::raw(format!("· {count} · ")),
        Span::styled(toggle, dim),
    ];
    spans.extend(filter);
    Line::from(spans)
}

/// Shorten `s` to `w` chars, keeping the end (`…/code/api`): paths read best from the right.
fn tail(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    std::iter::once('…')
        .chain(s.chars().skip(n - (w - 1)))
        .collect()
}

fn counts_text(r: &ProjectRow) -> String {
    let parts: Vec<String> = ["running", "trust?", "shell", "exited", "detached"]
        .iter()
        .zip(r.counts)
        .filter(|(_, n)| *n > 0)
        .map(|(label, n)| format!("{n} {label}"))
        .collect();
    if parts.is_empty() {
        "no sessions".into()
    } else {
        parts.join(" · ")
    }
}

/// The projects level: one row per project.
fn render_projects(f: &mut Frame, app: &App, body: Rect) {
    let rows = app.project_rows();
    if app.projects.is_empty() {
        let hint = vec![
            Line::from(""),
            Line::from(Span::styled(
                "No projects yet.",
                Style::new().add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from("Press A to add a repo, or run `stux new` inside one."),
        ];
        f.render_widget(Paragraph::new(hint).centered(), body);
        return;
    }
    if rows.is_empty() {
        f.render_widget(
            Paragraph::new(format!("  no projects match /{}", app.filter))
                .style(Style::new().fg(Color::DarkGray)),
            body,
        );
        return;
    }
    let width = body.width as usize;
    let name_w = rows
        .iter()
        .map(|r| r.name.chars().count())
        .max()
        .unwrap_or(0)
        .min(24);
    let sel = app.proj_cursor();
    let height = body.height as usize;
    let first = (sel + 1).saturating_sub(height);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(i, r)| {
            let left = format!(" {:<name_w$}  ", tail(&r.name, name_w));
            let right = format!(
                "  {}{} ",
                counts_text(r),
                r.last
                    .map_or(String::new(), |l| format!(" · active {} ago", age(l)))
            );
            let room = width.saturating_sub(left.chars().count() + right.chars().count());
            let repo = format!("{:<room$}", tail(&r.repo, room));
            let base = if i == sel {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            };
            let running = if r.counts[0] > 0 {
                Color::Green
            } else {
                Color::DarkGray
            };
            Line::from(vec![
                Span::styled(left, base.add_modifier(Modifier::BOLD)),
                Span::styled(repo, base.fg(Color::DarkGray)),
                Span::styled(right, base.fg(running)),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), body);
}

/// Hard-wrap a styled line into rows of at most `width` columns, keeping each span's style.
/// Wraps at any character (like a terminal input box), and `\n` starts a new row.
fn wrap_line(line: Line<'static>, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width.max(1));
    let mut rows = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for span in line.spans {
        let style = span.style;
        let mut buf = String::new();
        for ch in span.content.chars() {
            if ch == '\n' {
                row.push(Span::styled(std::mem::take(&mut buf), style));
                rows.push(Line::from(std::mem::take(&mut row)));
                used = 0;
                continue;
            }
            let w = Span::raw(ch.to_string()).width();
            if used + w > width {
                row.push(Span::styled(std::mem::take(&mut buf), style));
                rows.push(Line::from(std::mem::take(&mut row)));
                used = 0;
            }
            buf.push(ch);
            used += w;
        }
        if !buf.is_empty() {
            row.push(Span::styled(buf, style));
        }
    }
    rows.push(Line::from(row));
    rows
}

fn footer_line(app: &App, leader: &str) -> Line<'static> {
    let dim = Style::new().fg(Color::DarkGray);
    let ask = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
    if let Some(m) = &app.message {
        return Line::from(Span::styled(format!(" {m}"), ask));
    }
    if app.count() > 0 && matches!(app.mode, Mode::Normal) {
        return Line::from(vec![
            Span::styled(format!(" {}", app.count()), ask),
            Span::styled("  (count: then h j k l / w b · Esc cancels)", dim),
        ]);
    }
    match &app.mode {
        Mode::Filter => Line::from(format!(" /{}▏  (Enter keep · Esc clear)", app.filter)),
        Mode::NewName { project, name } => Line::from(vec![
            Span::styled(format!(" new session in {project} — name: "), ask),
            Span::raw(format!("{name}▏")),
            Span::styled("  (empty = generated · Enter next · Esc cancel)", dim),
        ]),
        Mode::NewPrompt { name, prompt, .. } => Line::from(vec![
            Span::styled(
                if app.new_claude() || !prompt.trim().is_empty() {
                    " claude ·"
                } else {
                    " shell ·"
                },
                dim,
            ),
            Span::styled(
                format!(
                    " {} — prompt: ",
                    if name.is_empty() { "<generated>" } else { name }
                ),
                ask,
            ),
            Span::raw(format!("{prompt}▏")),
            Span::styled(
                if app.new_claude() {
                    "  (optional · Enter start · Tab: prompt ⇄ resume · Esc cancel)"
                } else {
                    "  (empty: shell, Claude later via leader c · a prompt starts Claude · Tab: resume · Esc cancel)"
                },
                dim,
            ),
        ]),
        Mode::NewResume { .. } => Line::from(vec![
            Span::styled(" resume: ", ask),
            Span::styled(
                "j/k move · Enter start · f fork · Tab: prompt ⇄ resume · Esc back",
                dim,
            ),
        ]),
        Mode::ConfirmRm { name, .. } => Line::from(Span::styled(
            format!(
                " remove {name}? kills the window and deletes the worktree; the branch is kept [y/N]"
            ),
            ask,
        )),
        Mode::ConfirmForce { name, .. } => Line::from(Span::styled(
            format!(
                " {name} has uncommitted changes — F to force-remove (changes are lost), any other key cancels"
            ),
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        )),
        Mode::AddProject { path, .. } => Line::from(vec![
            Span::styled(" add project — path: ", ask),
            Span::raw(format!("{path}▏")),
            Span::styled(
                "  (a git repo · Tab complete · Enter add · Esc cancel)",
                dim,
            ),
        ]),
        Mode::ConfirmUnregister { name } => Line::from(Span::styled(
            format!(" unregister project {name}? the repo itself is untouched [y/N]"),
            ask,
        )),
        Mode::Normal | Mode::Help if app.projects_view => Line::from(Span::styled(
            format!(
                " ⏎ open  n new  A add  x unregister  / filter  ? keys  q detach │ {leader} b: back here"
            ),
            dim,
        )),
        Mode::Normal | Mode::Help => Line::from(Span::styled(
            format!(
                " ⏎ open  t shell  r claude  n new  x rm  / filter  ? keys  q detach │ {leader} b: back here"
            ),
            dim,
        )),
    }
}

/// Vertical layout of the body: section headers and card rows at virtual y positions.
struct Placed {
    y: u16,
    h: u16,
    kind: Kind,
}

enum Kind {
    Header(String, usize),
    Card {
        card: usize,
        col: u16,
        selected: bool,
    },
    Empty,
}

fn layout(app: &App) -> (Vec<Placed>, u16, u16) {
    let cols = app.cols.max(1);
    let (cur_sec, cur_idx) = app.cursor();
    let mut items = Vec::new();
    let (mut y, mut sel_top, mut sel_bottom) = (0u16, 0u16, 0u16);
    for (si, s) in app.sections().iter().enumerate() {
        let header_y = y;
        items.push(Placed {
            y,
            h: 1,
            kind: Kind::Header(s.project.clone(), s.cards.len()),
        });
        y += 1;
        if s.cards.is_empty() {
            items.push(Placed {
                y,
                h: EMPTY_H,
                kind: Kind::Empty,
            });
            if si == cur_sec {
                (sel_top, sel_bottom) = (header_y, y + EMPTY_H);
            }
            y += EMPTY_H;
        }
        for (ci, &card) in s.cards.iter().enumerate() {
            let row_y = y + (ci / cols) as u16 * CARD_H;
            let selected = si == cur_sec && ci == cur_idx;
            if selected {
                // Keep the section header visible when the first row is selected.
                let top = if ci < cols { header_y } else { row_y };
                (sel_top, sel_bottom) = (top, row_y + CARD_H);
            }
            items.push(Placed {
                y: row_y,
                h: CARD_H,
                kind: Kind::Card {
                    card,
                    col: (ci % cols) as u16,
                    selected,
                },
            });
        }
        y += s.cards.len().div_ceil(cols) as u16 * CARD_H;
        y += 1; // gap between sections
    }
    (items, sel_top, sel_bottom)
}

fn render_sections(f: &mut Frame, app: &App, body: Rect) {
    let (items, sel_top, sel_bottom) = layout(app);
    // Scroll just enough to keep the selection in view.
    let offset = sel_bottom.saturating_sub(body.height).min(sel_top);
    for it in items {
        if it.y < offset || it.y + it.h - offset > body.height {
            continue;
        }
        let y = body.y + it.y - offset;
        match it.kind {
            Kind::Header(project, n) => {
                let r = Rect {
                    y,
                    height: 1,
                    ..body
                };
                let title = Line::from(vec![
                    Span::styled(
                        format!(" {project} "),
                        Style::new().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("({n}) "), Style::new().fg(Color::DarkGray)),
                ]);
                f.render_widget(
                    Block::new()
                        .borders(Borders::TOP)
                        .border_style(Style::new().fg(Color::DarkGray))
                        .title(title),
                    r,
                );
            }
            Kind::Empty => {
                let r = Rect {
                    y,
                    height: EMPTY_H,
                    ..body
                };
                f.render_widget(
                    Paragraph::new("  no sessions — press n to create one")
                        .style(Style::new().fg(Color::DarkGray)),
                    r,
                );
            }
            Kind::Card {
                card,
                col,
                selected,
            } => {
                let x = body.x + col * CARD_W;
                if x + CARD_W > body.right() {
                    continue;
                }
                let r = Rect {
                    x,
                    y,
                    width: CARD_W,
                    height: CARD_H,
                };
                render_card(f, app, card, selected, r);
            }
        }
    }
}

fn render_card(f: &mut Frame, app: &App, i: usize, selected: bool, r: Rect) {
    let c = &app.cards[i];
    let border = if selected {
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let block = Block::bordered()
        .border_type(if selected {
            BorderType::Thick
        } else {
            BorderType::Rounded
        })
        .border_style(border)
        .title(Span::styled(
            format!(" {} ", c.name),
            Style::new().add_modifier(Modifier::BOLD),
        ))
        .title(
            Line::from(Span::styled(
                format!(" {} ", c.id),
                Style::new().fg(Color::DarkGray),
            ))
            .right_aligned(),
        );
    let dim = Style::new().fg(Color::DarkGray);
    let mut lines = vec![
        Line::from(vec![
            Span::styled(format!("● {}", c.status), status_style(c.status)),
            Span::styled(format!(" · created {} ago", age(c.age)), dim),
        ]),
        Line::from(Span::styled(c.branch.clone(), dim)),
    ];
    lines.extend(c.preview.iter().map(|l| Line::from(l.clone())));
    f.render_widget(Paragraph::new(lines).block(block), r);
}

fn render_help(f: &mut Frame, area: Rect, leader: &str) {
    let text = [
        "Projects".to_string(),
        "  j / k, gg / G      move (counts work: 3j)".into(),
        "  Enter / l          open the project's sessions".into(),
        "  n                  new session in that project".into(),
        "  A                  add a project; new dirs get git init (Tab completes)".into(),
        "  x                  unregister (only without sessions)".into(),
        "Sessions".into(),
        "  h j k l / arrows   move (h at the left edge: up); 3l, 2j, 2w …".into(),
        "  Esc / -            up to projects".into(),
        "  w / b, gg / G      next / previous project, first / last".into(),
        "  Enter / i          open session (detached: reopen)".into(),
        "  t shell · r Claude (start / resume) · x remove".into(),
        "  n new (shell; a prompt starts Claude) · N new with Claude".into(),
        "  Tab / a            this project <-> all projects".into(),
        "Everywhere:  / filter · ? help · q detach".into(),
        String::new(),
        format!("Inside a session press {leader}, then:"),
        "  b board · h / l windows (3l: three right) · [ scroll · d detach".into(),
        "  t shell · c Claude · o toggle · z both side by side".into(),
        String::new(),
        "any key closes this help".into(),
    ];
    let w = 60.min(area.width);
    let h = (text.len() as u16 + 2).min(area.height);
    let r = Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    };
    f.render_widget(Clear, r);
    let lines: Vec<Line> = text.into_iter().map(Line::from).collect();
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" stux keys ")),
        r,
    );
}

#[cfg(test)]
mod tests {
    use super::super::app::{App, Card, View};
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn card(project: &str, name: &str) -> Card {
        Card {
            id: format!("{name}0"),
            name: name.into(),
            project: project.into(),
            branch: format!("stux/{name}"),
            status: if name == "t" {
                Live::Trust
            } else {
                Live::Running
            },
            age: 3700,
            idle: Some(90),
            preview: vec![format!("preview of {name}")],
        }
    }

    fn draw(app: &mut App, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        app.cols = cols_for(w);
        term.draw(|f| render(f, app, "C-a")).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    fn row_of(lines: &[String], needle: &str) -> usize {
        lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} not on screen:\n{}", lines.join("\n")))
    }

    #[test]
    fn grid_groups_by_project() {
        let mut app = App::default();
        app.set_data(
            vec![
                card("api", "a1"),
                card("api", "a2"),
                card("api", "a3"),
                card("web", "w1"),
            ],
            vec!["api".into(), "web".into()],
            View::All,
        );
        // 80 columns → 2 cards per row.
        let s = draw(&mut app, 80, 40);
        assert!(s[0].contains("› all projects (2)"), "{}", s[0]);
        assert!(s[0].contains("4 sessions"));
        let (a1, a2, a3, w1) = (
            row_of(&s, " a1 "),
            row_of(&s, " a2 "),
            row_of(&s, " a3 "),
            row_of(&s, " w1 "),
        );
        assert_eq!(a1, a2, "a1 and a2 share a row");
        assert_eq!(a3, a1 + CARD_H as usize, "a3 wraps to the next row");
        assert!(row_of(&s, " api ") < a1 && a3 < row_of(&s, " web ") && row_of(&s, " web ") < w1);
        assert!(s.iter().any(|l| l.contains("● running · created 1h ago")));
        assert!(s[a1].contains(" a10 "), "id in the card title: {}", s[a1]);
        assert!(s.iter().any(|l| l.contains("preview of a2")));
        assert!(
            s[s.len() - 2..].concat().contains("C-a b: back here"),
            "footer shows the configured leader"
        );
        // Selected card is drawn with a thick border.
        assert!(s[a1].starts_with("┏"), "{}", s[a1]);
    }

    #[test]
    fn long_prompt_wraps_instead_of_running_off_screen() {
        let mut app = App::default();
        app.set_data(
            vec![card("api", "a1")],
            vec!["api".into()],
            View::Project("api".into()),
        );
        let prompt = "refactor the session launcher so that it reads prompts from files and \
                      supports very long multi sentence instructions END";
        app.mode = Mode::NewPrompt {
            project: "api".into(),
            name: "fix".into(),
            prompt: prompt.into(),
        };
        let s = draw(&mut app, 40, 30);
        let text: String = s.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("");
        assert!(
            text.contains("END▏"),
            "whole prompt and cursor visible:\n{}",
            s.join("\n")
        );
        let first = row_of(&s, "fix — prompt:");
        assert!(
            first < 29 && first > 20,
            "footer grew upwards over several rows"
        );
        assert!(
            s[29].contains("Esc cancel"),
            "hint at the bottom: {}",
            s[29]
        );
        // Every row fits the width (nothing is cut off at the right edge).
        assert!(s.iter().all(|l| l.chars().count() == 40));

        // Capped at a third of the screen; the end (cursor) stays visible.
        app.mode = Mode::NewPrompt {
            project: "api".into(),
            name: "fix".into(),
            prompt: format!("{}END", "x".repeat(2000)),
        };
        let s = draw(&mut app, 40, 30);
        assert!(s.iter().any(|l| l.contains("END▏")));
        assert!(
            !s.iter().any(|l| l.contains("fix — prompt:")),
            "start scrolled away"
        );
        assert!(s[0].contains("api"), "header still shown: {}", s[0]);
    }

    #[test]
    fn wrap_line_keeps_styles_and_breaks_on_newlines() {
        let l = Line::from(vec![
            Span::raw("ab"),
            Span::styled("cdef", Style::new().bold()),
        ]);
        let rows = wrap_line(l, 3);
        let text: Vec<String> = rows.iter().map(|r| r.to_string()).collect();
        assert_eq!(text, ["abc", "def"]);
        assert!(rows[1].spans[0].style.add_modifier.contains(Modifier::BOLD));
        let rows = wrap_line(Line::from(vec![Span::raw(String::from("a\nb"))]), 10);
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn scoped_header_and_empty_project() {
        let mut app = App::default();
        app.set_data(vec![], vec!["api".into()], View::Project("api".into()));
        let s = draw(&mut app, 80, 12);
        assert!(s[0].contains("stux  › api"), "breadcrumb: {}", s[0]);
        assert!(s[0].contains("0 sessions"));
        assert!(s[0].contains("Tab: all projects"));
        assert!(
            s.iter()
                .any(|l| l.contains("no sessions — press n to create one"))
        );
    }

    #[test]
    fn scoped_header_counts_visible_sessions() {
        let mut app = App::default();
        app.set_data(
            vec![card("api", "a1"), card("api", "a2"), card("web", "w1")],
            vec!["api".into(), "web".into()],
            View::Project("api".into()),
        );
        let s = draw(&mut app, 80, 20);
        assert!(s[0].contains("2 of 3 sessions"), "{}", s[0]);
    }

    #[test]
    fn empty_state_hint() {
        let mut app = App::default();
        let s = draw(&mut app, 80, 12);
        assert!(s[0].contains("› projects"), "{}", s[0]);
        assert!(s.iter().any(|l| l.contains("No projects yet.")));
        assert!(
            s.iter()
                .any(|l| l.contains("Press A to add a repo, or run `stux new`"))
        );
    }

    #[test]
    fn scrolls_to_keep_selection_visible() {
        let mut app = App::default();
        let cards = (0..8).map(|i| card("api", &format!("c{i}"))).collect();
        app.set_data(cards, vec!["api".into()], View::All);
        app.cols = 1;
        // Move to the last card with G, then render in a short terminal.
        app.on_key(ratatui::crossterm::event::KeyEvent::from(
            ratatui::crossterm::event::KeyCode::Char('G'),
        ));
        let s = draw(&mut app, 40, 20);
        row_of(&s, " c7 ");
        assert!(!s.iter().any(|l| l.contains(" c0 ")));
    }

    #[test]
    fn help_overlay_uses_leader() {
        let mut app = App::default();
        app.mode = Mode::Help;
        let s = draw(&mut app, 80, 30);
        row_of(&s, "Inside a session press C-a");
    }

    #[test]
    fn resume_list_renders_rows_fork_and_empty() {
        let mut app = App::default();
        app.set_data(vec![card("api", "a1")], vec!["api".into()], View::All);
        let row = |i: u64, t: &str| ConvRow {
            uuid: format!("{i}abcdef0-0000-4000-8000-000000000000"),
            age: 7200 * i,
            title: t.into(),
        };
        app.mode = Mode::NewResume {
            project: "api".into(),
            name: "feat".into(),
            list: vec![
                row(1, "fix the login redirect"),
                row(2, &"long title ".repeat(20)),
            ],
            sel: 1,
            fork: true,
        };
        let s = draw(&mut app, 80, 20);
        row_of(&s, "resume a conversation in api → feat [fork]");
        let r1 = row_of(&s, "1abcdef0");
        assert!(s[r1].contains("2h ago") && s[r1].contains("fix the login redirect"));
        let r2 = row_of(&s, "2abcdef0");
        assert!(s[r2].contains("…"), "long titles are truncated: {}", s[r2]);
        assert!(s.last().unwrap().contains("Tab: prompt ⇄ resume"));

        app.mode = Mode::NewResume {
            project: "api".into(),
            name: "".into(),
            list: vec![],
            sel: 0,
            fork: false,
        };
        let s = draw(&mut app, 80, 20);
        row_of(&s, "no conversations recorded for api");
        assert!(!s.iter().any(|l| l.contains("[fork]")));
    }

    #[test]
    fn projects_view_rows_and_add_hints() {
        let mut app = App::default();
        let mut exited = card("api", "a2");
        exited.status = Live::Exited;
        app.set_data(
            vec![card("api", "a1"), exited, card("web", "w1")],
            vec!["api".into(), "web".into(), "docs".into()],
            View::Projects,
        );
        app.repos.insert("api".into(), "~/code/api".into());
        let s = draw(&mut app, 100, 12);
        assert!(
            s[0].contains("› projects · 3 projects · 3 sessions"),
            "{}",
            s[0]
        );
        let api = row_of(&s, " api ");
        assert!(s[api].contains("~/code/api"));
        assert!(
            s[api].contains("1 running · 1 exited · active 1m ago"),
            "{}",
            s[api]
        );
        assert!(s[row_of(&s, " docs ")].contains("no sessions"));
        assert!(s.last().unwrap().contains("A add"));

        app.mode = Mode::AddProject {
            path: "~/code/a".into(),
            hints: vec!["alpha".into(), "alps".into()],
        };
        let s = draw(&mut app, 100, 12);
        assert!(s.last().unwrap().contains("add project — path: ~/code/a"));
        assert!(s[s.len() - 2].contains("alpha  alps"), "{}", s[s.len() - 2]);

        // Filter with no match.
        app.mode = Mode::Normal;
        app.filter = "zzz".into();
        let s = draw(&mut app, 100, 12);
        row_of(&s, "no projects match /zzz");
    }

    #[test]
    fn tail_keeps_the_end() {
        assert_eq!(tail("~/code/api", 20), "~/code/api");
        assert_eq!(tail("/very/long/path/to/api", 8), "…/to/api");
        assert_eq!(tail("abc", 0), "");
    }
}

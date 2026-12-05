//! Board model: cards grouped into project sections, vim navigation, modes. Pure — no I/O.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashMap;

use crate::live::Live;

#[derive(Debug, Clone)]
pub struct Card {
    pub id: String,
    pub name: String,
    pub project: String,
    pub branch: String,
    pub status: Live,
    /// Seconds since the session was created.
    pub age: u64,
    /// Seconds since its window last had output (None without a window).
    pub idle: Option<u64>,
    pub preview: Vec<String>,
}

/// What the board shows. Stored in the tmux option `@stux_scope` so `stux` can pick the
/// landing view: "" = projects, "*" = all sessions, otherwise one project's sessions.
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    Projects,
    All,
    Project(String),
}

impl View {
    pub fn to_option(&self) -> String {
        match self {
            View::Projects => String::new(),
            View::All => "*".into(),
            View::Project(p) => p.clone(),
        }
    }

    pub fn from_option(s: &str) -> View {
        match s.trim() {
            "" => View::Projects,
            "*" => View::All,
            p => View::Project(p.to_string()),
        }
    }
}

/// One line of the projects view.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRow {
    pub name: String,
    /// Repo path for display (`~`-shortened).
    pub repo: String,
    /// Session counts: running, trust?, shell, exited, detached.
    pub counts: [usize; 5],
    /// Seconds since the most recent output in any of its sessions.
    pub last: Option<u64>,
}

impl ProjectRow {
    pub fn sessions(&self) -> usize {
        self.counts.iter().sum()
    }
}

/// A recorded Claude conversation offered by the resume step of `n`.
#[derive(Debug, Clone, PartialEq)]
pub struct ConvRow {
    pub uuid: String,
    /// Seconds since the transcript was last written.
    pub age: u64,
    pub title: String,
}

/// One project section: its name and indexes into `App::cards`.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub project: String,
    pub cards: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    Filter,
    NewName {
        project: String,
        name: String,
    },
    NewPrompt {
        project: String,
        name: String,
        prompt: String,
    },
    /// Second step of `n`, resume flavour: pick a recorded conversation.
    NewResume {
        project: String,
        name: String,
        list: Vec<ConvRow>,
        sel: usize,
        fork: bool,
    },
    ConfirmRm {
        id: String,
        name: String,
    },
    /// `A`: type a path to a git repo; Tab completes directories.
    AddProject {
        path: String,
        hints: Vec<String>,
    },
    ConfirmUnregister {
        name: String,
    },
    ConfirmForce {
        id: String,
        name: String,
    },
    Help,
}

/// Something the board loop must do (I/O lives there, not here).
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Open(String),
    Resume(String),
    /// Open the session with its shell in front.
    Terminal(String),
    New {
        project: String,
        name: String,
        prompt: String,
        /// Start Claude (a prompt, or `n`/`N` picked Claude); otherwise a shell.
        claude: bool,
    },
    /// Load the project's conversations, then switch to `Mode::NewResume`.
    LoadConversations {
        project: String,
        name: String,
    },
    /// Create a session that continues (or forks) conversation `uuid`.
    Adopt {
        project: String,
        name: String,
        uuid: String,
        fork: bool,
    },
    Rm {
        id: String,
        force: bool,
    },
    SetScope(View),
    /// Tab in the add-project input: complete this path.
    Complete(String),
    AddProject(String),
    RmProject(String),
    Detach,
}

#[derive(Debug)]
pub struct App {
    pub cards: Vec<Card>,
    /// All registered projects, in registration order.
    pub projects: Vec<String>,
    /// Display paths of the projects' repos.
    pub repos: HashMap<String, String>,
    /// Showing the projects level instead of sessions.
    pub projects_view: bool,
    /// Sessions level: `Some(project)`: only that project; `None`: all projects.
    pub scope: Option<String>,
    pub filter: String,
    pub mode: Mode,
    /// One-line status message (errors, confirmations); cleared on the next key.
    pub message: Option<String>,
    /// Cards per row; set by the view from the terminal width.
    pub cols: usize,
    sec: usize,
    idx: usize,
    proj_sel: usize,
    pending_g: bool,
    /// Vim-style count typed before a movement key (`3l`); 0 = none.
    count: usize,
    /// config.toml `default_mode = "claude"`: `n` starts Claude, `N` a shell (else the reverse).
    pub default_claude: bool,
    /// The session being created starts Claude even without a prompt (`n` vs `N`).
    new_claude: bool,
}

impl Default for App {
    fn default() -> Self {
        App {
            cards: Vec::new(),
            projects: Vec::new(),
            repos: HashMap::new(),
            projects_view: true,
            scope: None,
            filter: String::new(),
            mode: Mode::Normal,
            message: None,
            cols: 1,
            sec: 0,
            idx: 0,
            proj_sel: 0,
            pending_g: false,
            count: 0,
            default_claude: false,
            new_claude: false,
        }
    }
}

impl App {
    /// Replace the data, keeping the selection on the same session when it still exists.
    pub fn set_data(&mut self, cards: Vec<Card>, projects: Vec<String>, view: View) {
        let keep = self.selected().map(|c| c.id.clone());
        let keep_project = self.selected_row().map(|r| r.name);
        self.cards = cards;
        self.projects = projects;
        match view {
            View::Projects => self.projects_view = true,
            View::All => (self.projects_view, self.scope) = (false, None),
            // A project that no longer exists falls back to the projects view.
            View::Project(p) if self.projects.contains(&p) => {
                (self.projects_view, self.scope) = (false, Some(p))
            }
            View::Project(_) => self.projects_view = true,
        }
        self.reselect(keep.as_deref());
        self.select_project(keep_project.as_deref());
    }

    /// The current view, as stored in `@stux_scope`.
    #[cfg(test)]
    pub fn view(&self) -> View {
        match (&self.projects_view, &self.scope) {
            (true, _) => View::Projects,
            (false, None) => View::All,
            (false, Some(p)) => View::Project(p.clone()),
        }
    }

    /// Projects level rows, filtered by name or repo path.
    pub fn project_rows(&self) -> Vec<ProjectRow> {
        let f = self.filter.to_lowercase();
        self.projects
            .iter()
            .map(|p| {
                let mut counts = [0; 5];
                let mut last: Option<u64> = None;
                for c in self.cards.iter().filter(|c| c.project == *p) {
                    counts[match c.status {
                        Live::Running => 0,
                        Live::Trust => 1,
                        Live::Shell => 2,
                        Live::Exited => 3,
                        Live::Detached => 4,
                    }] += 1;
                    if let Some(i) = c.idle {
                        last = Some(last.map_or(i, |l| l.min(i)));
                    }
                }
                ProjectRow {
                    name: p.clone(),
                    repo: self.repos.get(p).cloned().unwrap_or_default(),
                    counts,
                    last,
                }
            })
            .filter(|r| {
                f.is_empty()
                    || r.name.to_lowercase().contains(&f)
                    || r.repo.to_lowercase().contains(&f)
            })
            .collect()
    }

    pub fn proj_cursor(&self) -> usize {
        self.proj_sel
    }

    pub fn selected_row(&self) -> Option<ProjectRow> {
        self.project_rows().get(self.proj_sel).cloned()
    }

    fn select_project(&mut self, name: Option<&str>) {
        let rows = self.project_rows();
        if let Some(i) = name.and_then(|n| rows.iter().position(|r| r.name == n)) {
            self.proj_sel = i;
        }
        self.proj_sel = self.proj_sel.min(rows.len().saturating_sub(1));
    }

    /// Up from sessions to projects, selecting the project we came from.
    fn go_up(&mut self) -> Option<Action> {
        let from = self.selected_project();
        self.projects_view = true;
        self.filter.clear();
        self.select_project(from.as_deref());
        Some(Action::SetScope(View::Projects))
    }

    /// Down from projects into one project's sessions.
    pub fn open_project(&mut self, name: &str) -> Option<Action> {
        self.projects_view = false;
        self.scope = Some(name.to_string());
        self.filter.clear();
        (self.sec, self.idx) = (0, 0);
        Some(Action::SetScope(View::Project(name.to_string())))
    }

    /// Visible sections: scope, then filter. Empty sections are kept only when not filtering
    /// (so `n` works for a project without sessions).
    pub fn sections(&self) -> Vec<Section> {
        let f = self.filter.to_lowercase();
        self.projects
            .iter()
            .filter(|p| self.scope.as_ref().is_none_or(|s| s == *p))
            .map(|p| Section {
                project: p.clone(),
                cards: (0..self.cards.len())
                    .filter(|&i| {
                        let c = &self.cards[i];
                        c.project == *p
                            && (f.is_empty()
                                || c.name.to_lowercase().contains(&f)
                                || c.branch.to_lowercase().contains(&f)
                                || c.id.contains(&f))
                    })
                    .collect(),
            })
            .filter(|s| f.is_empty() || !s.cards.is_empty())
            .collect()
    }

    /// (section, index within section) of the selection.
    pub fn cursor(&self) -> (usize, usize) {
        (self.sec, self.idx)
    }

    pub fn selected(&self) -> Option<&Card> {
        let secs = self.sections();
        let i = *secs.get(self.sec)?.cards.get(self.idx)?;
        self.cards.get(i)
    }

    /// Project of the selected section (also when it has no cards).
    pub fn selected_project(&self) -> Option<String> {
        self.sections().get(self.sec).map(|s| s.project.clone())
    }

    fn reselect(&mut self, id: Option<&str>) {
        let secs = self.sections();
        if let Some(id) = id {
            for (si, s) in secs.iter().enumerate() {
                if let Some(ci) = s.cards.iter().position(|&i| self.cards[i].id == id) {
                    (self.sec, self.idx) = (si, ci);
                    return;
                }
            }
        }
        self.clamp(&secs);
    }

    fn clamp(&mut self, secs: &[Section]) {
        if secs.is_empty() {
            (self.sec, self.idx) = (0, 0);
            return;
        }
        self.sec = self.sec.min(secs.len() - 1);
        self.idx = self.idx.min(secs[self.sec].cards.len().saturating_sub(1));
    }

    fn cols(&self) -> usize {
        self.cols.max(1)
    }

    fn move_left(&mut self) {
        if !self.idx.is_multiple_of(self.cols()) {
            self.idx -= 1;
        }
    }

    fn move_right(&mut self, secs: &[Section]) {
        let len = secs.get(self.sec).map_or(0, |s| s.cards.len());
        if self.idx % self.cols() < self.cols() - 1 && self.idx + 1 < len {
            self.idx += 1;
        }
    }

    fn move_down(&mut self, secs: &[Section]) {
        let Some(s) = secs.get(self.sec) else { return };
        let cols = self.cols();
        let (row, col) = (self.idx / cols, self.idx % cols);
        let rows = s.cards.len().div_ceil(cols);
        if row + 1 < rows {
            self.idx = ((row + 1) * cols + col).min(s.cards.len() - 1);
        } else if self.sec + 1 < secs.len() {
            self.sec += 1;
            self.idx = col.min(secs[self.sec].cards.len().saturating_sub(1));
        }
    }

    fn move_up(&mut self, secs: &[Section]) {
        let cols = self.cols();
        let (row, col) = (self.idx / cols, self.idx % cols);
        if row > 0 {
            self.idx -= cols;
        } else if self.sec > 0 {
            self.sec -= 1;
            let len = secs[self.sec].cards.len();
            let last_row = len.saturating_sub(1) / cols;
            self.idx = (last_row * cols + col).min(len.saturating_sub(1));
        }
    }

    /// Handle one key; returns an action for the loop to perform.
    pub fn on_key(&mut self, k: KeyEvent) -> Option<Action> {
        self.message = None;
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return None;
        }
        match self.mode.clone() {
            Mode::Help => {
                self.mode = Mode::Normal;
                None
            }
            Mode::Filter => {
                let keep = self.selected().map(|c| c.id.clone());
                let keep_project = self.selected_row().map(|r| r.name);
                match k.code {
                    KeyCode::Esc => {
                        self.filter.clear();
                        self.mode = Mode::Normal;
                    }
                    KeyCode::Enter => self.mode = Mode::Normal,
                    KeyCode::Backspace => {
                        self.filter.pop();
                    }
                    KeyCode::Char(c) => self.filter.push(c),
                    _ => {}
                }
                self.reselect(keep.as_deref());
                self.select_project(keep_project.as_deref());
                None
            }
            Mode::AddProject { mut path, .. } => match k.code {
                KeyCode::Esc => {
                    self.mode = Mode::Normal;
                    None
                }
                KeyCode::Enter => {
                    self.mode = Mode::Normal;
                    (!path.trim().is_empty()).then_some(Action::AddProject(path))
                }
                KeyCode::Tab => Some(Action::Complete(path)),
                KeyCode::Backspace => {
                    path.pop();
                    self.mode = Mode::AddProject {
                        path,
                        hints: Vec::new(),
                    };
                    None
                }
                KeyCode::Char(c) => {
                    path.push(c);
                    self.mode = Mode::AddProject {
                        path,
                        hints: Vec::new(),
                    };
                    None
                }
                _ => None,
            },
            Mode::ConfirmUnregister { name } => {
                self.mode = Mode::Normal;
                matches!(k.code, KeyCode::Char('y' | 'Y')).then_some(Action::RmProject(name))
            }
            Mode::NewName { project, mut name } => {
                match k.code {
                    KeyCode::Esc => self.mode = Mode::Normal,
                    KeyCode::Enter => {
                        self.mode = Mode::NewPrompt {
                            project,
                            name,
                            prompt: String::new(),
                        }
                    }
                    KeyCode::Backspace => {
                        name.pop();
                        self.mode = Mode::NewName { project, name };
                    }
                    KeyCode::Char(c) => {
                        name.push(c);
                        self.mode = Mode::NewName { project, name };
                    }
                    _ => {}
                }
                None
            }
            Mode::NewPrompt {
                project,
                name,
                mut prompt,
            } => match k.code {
                KeyCode::Esc => {
                    self.mode = Mode::Normal;
                    None
                }
                KeyCode::Enter => {
                    self.mode = Mode::Normal;
                    let claude = self.new_claude || !prompt.trim().is_empty();
                    Some(Action::New {
                        project,
                        name,
                        prompt,
                        claude,
                    })
                }
                KeyCode::Tab => {
                    self.mode = Mode::NewPrompt {
                        project: project.clone(),
                        name: name.clone(),
                        prompt,
                    };
                    Some(Action::LoadConversations { project, name })
                }
                KeyCode::Backspace => {
                    prompt.pop();
                    self.mode = Mode::NewPrompt {
                        project,
                        name,
                        prompt,
                    };
                    None
                }
                KeyCode::Char(c) => {
                    prompt.push(c);
                    self.mode = Mode::NewPrompt {
                        project,
                        name,
                        prompt,
                    };
                    None
                }
                _ => None,
            },
            Mode::NewResume {
                project,
                name,
                list,
                mut sel,
                mut fork,
            } => {
                let back = Mode::NewPrompt {
                    project: project.clone(),
                    name: name.clone(),
                    prompt: String::new(),
                };
                match k.code {
                    KeyCode::Esc | KeyCode::Tab => {
                        self.mode = back;
                        return None;
                    }
                    KeyCode::Enter => {
                        let row = list.get(sel)?;
                        let uuid = row.uuid.clone();
                        self.mode = Mode::Normal;
                        return Some(Action::Adopt {
                            project,
                            name,
                            uuid,
                            fork,
                        });
                    }
                    KeyCode::Char('j') | KeyCode::Down => {
                        sel = (sel + 1).min(list.len().saturating_sub(1))
                    }
                    KeyCode::Char('k') | KeyCode::Up => sel = sel.saturating_sub(1),
                    KeyCode::Char('g') => sel = 0,
                    KeyCode::Char('G') => sel = list.len().saturating_sub(1),
                    KeyCode::Char('f') => fork = !fork,
                    _ => {}
                }
                self.mode = Mode::NewResume {
                    project,
                    name,
                    list,
                    sel,
                    fork,
                };
                None
            }
            Mode::ConfirmRm { id, .. } => {
                self.mode = Mode::Normal;
                matches!(k.code, KeyCode::Char('y' | 'Y'))
                    .then_some(Action::Rm { id, force: false })
            }
            Mode::ConfirmForce { id, .. } => {
                self.mode = Mode::Normal;
                matches!(k.code, KeyCode::Char('F')).then_some(Action::Rm { id, force: true })
            }
            Mode::Normal => {
                // Digits build a count (a leading 0 is not one, as in vim).
                if let KeyCode::Char(d @ '0'..='9') = k.code
                    && (d != '0' || self.count > 0)
                {
                    let d = d.to_digit(10).unwrap_or(0) as usize;
                    self.count = (self.count * 10 + d).min(999);
                    return None;
                }
                // Esc with a pending count only cancels the count.
                if k.code == KeyCode::Esc && std::mem::take(&mut self.count) > 0 {
                    return None;
                }
                let n = std::mem::take(&mut self.count).max(1);
                if self.projects_view {
                    self.projects_key(k.code, n)
                } else {
                    self.normal_key(k.code, n)
                }
            }
        }
    }

    fn add_project_mode(&mut self) {
        self.mode = Mode::AddProject {
            path: "~/".into(),
            hints: Vec::new(),
        };
    }

    /// Whether the session being created (`n` / `N`) starts Claude without a prompt.
    pub fn new_claude(&self) -> bool {
        self.new_claude
    }

    /// The pending count, for the footer (0 = none).
    pub fn count(&self) -> usize {
        self.count
    }

    /// `n`: the count typed before the key (1 without one); repeats the movement keys.
    fn projects_key(&mut self, code: KeyCode, n: usize) -> Option<Action> {
        let rows = self.project_rows();
        let was_g = std::mem::take(&mut self.pending_g);
        let last = rows.len().saturating_sub(1);
        match code {
            KeyCode::Char('j') | KeyCode::Down => self.proj_sel = (self.proj_sel + n).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.proj_sel = self.proj_sel.saturating_sub(n),
            KeyCode::Char('g') if was_g => self.proj_sel = 0,
            KeyCode::Char('g') => self.pending_g = true,
            KeyCode::Char('G') => self.proj_sel = last,
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                let name = rows.get(self.proj_sel)?.name.clone();
                return self.open_project(&name);
            }
            KeyCode::Char(c @ ('n' | 'N')) => match rows.get(self.proj_sel) {
                Some(r) => {
                    self.new_claude = self.default_claude == (c == 'n');
                    self.mode = Mode::NewName {
                        project: r.name.clone(),
                        name: String::new(),
                    }
                }
                None => self.message = Some("no project yet: press A to add a repo".into()),
            },
            KeyCode::Char('A') => self.add_project_mode(),
            KeyCode::Char('x') => {
                if let Some(r) = rows.get(self.proj_sel) {
                    if r.sessions() > 0 {
                        self.message = Some(format!(
                            "{} still has {} session(s); remove them first (x in its sessions view)",
                            r.name,
                            r.sessions()
                        ));
                    } else {
                        self.mode = Mode::ConfirmUnregister {
                            name: r.name.clone(),
                        };
                    }
                }
            }
            KeyCode::Char('/') => self.mode = Mode::Filter,
            KeyCode::Esc => {
                let keep = rows.get(self.proj_sel).map(|r| r.name.clone());
                self.filter.clear();
                self.select_project(keep.as_deref());
            }
            KeyCode::Tab | KeyCode::Char('a') => {
                self.projects_view = false;
                self.scope = None;
                self.filter.clear();
                return Some(Action::SetScope(View::All));
            }
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Char('q') => return Some(Action::Detach),
            _ => {}
        }
        None
    }

    fn normal_key(&mut self, code: KeyCode, n: usize) -> Option<Action> {
        let secs = self.sections();
        let was_g = std::mem::take(&mut self.pending_g);
        match code {
            // `h` at the leftmost column (nothing further left) goes up to the projects view.
            KeyCode::Char('h') | KeyCode::Left if self.idx.is_multiple_of(self.cols()) => {
                return self.go_up();
            }
            KeyCode::Char('-') => return self.go_up(),
            KeyCode::Char('A') => self.add_project_mode(),
            // With a count, `h` stops at the left edge instead of leaving the view.
            KeyCode::Char('h') | KeyCode::Left => (0..n).for_each(|_| self.move_left()),
            KeyCode::Char('l') | KeyCode::Right => (0..n).for_each(|_| self.move_right(&secs)),
            KeyCode::Char('j') | KeyCode::Down => (0..n).for_each(|_| self.move_down(&secs)),
            KeyCode::Char('k') | KeyCode::Up => (0..n).for_each(|_| self.move_up(&secs)),
            KeyCode::Char('g') if was_g => (self.sec, self.idx) = (0, 0),
            KeyCode::Char('g') => self.pending_g = true,
            KeyCode::Char('G') => {
                self.sec = secs.len().saturating_sub(1);
                self.idx = secs.last().map_or(0, |s| s.cards.len().saturating_sub(1));
            }
            KeyCode::Char('w') => {
                for _ in 0..n {
                    if self.sec + 1 < secs.len() {
                        (self.sec, self.idx) = (self.sec + 1, 0);
                    }
                }
            }
            KeyCode::Char('b') => {
                for _ in 0..n {
                    if self.idx > 0 {
                        self.idx = 0;
                    } else if self.sec > 0 {
                        (self.sec, self.idx) = (self.sec - 1, 0);
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char('i') => {
                return self.selected().map(|c| Action::Open(c.id.clone()));
            }
            KeyCode::Char('r') => return self.selected().map(|c| Action::Resume(c.id.clone())),
            KeyCode::Char('t') => return self.selected().map(|c| Action::Terminal(c.id.clone())),
            KeyCode::Char(c @ ('n' | 'N')) => match self.selected_project() {
                Some(project) => {
                    self.new_claude = self.default_claude == (c == 'n');
                    self.mode = Mode::NewName {
                        project,
                        name: String::new(),
                    }
                }
                None => {
                    self.message =
                        Some("no project yet: run `stux new <name>` inside a git repo".into())
                }
            },
            KeyCode::Char('x') => {
                if let Some(c) = self.selected() {
                    self.mode = Mode::ConfirmRm {
                        id: c.id.clone(),
                        name: c.name.clone(),
                    };
                }
            }
            KeyCode::Char('/') => self.mode = Mode::Filter,
            KeyCode::Esc if self.filter.is_empty() => return self.go_up(),
            KeyCode::Esc => {
                let keep = self.selected().map(|c| c.id.clone());
                self.filter.clear();
                self.reselect(keep.as_deref());
            }
            KeyCode::Tab | KeyCode::Char('a') => {
                let next = match self.scope {
                    Some(_) => None,
                    None => self.selected_project(),
                };
                let keep = self.selected().map(|c| c.id.clone());
                self.scope = next.clone();
                self.reselect(keep.as_deref());
                return Some(Action::SetScope(match next {
                    Some(p) => View::Project(p),
                    None => View::All,
                }));
            }
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Char('q') => return Some(Action::Detach),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(project: &str, name: &str) -> Card {
        Card {
            id: format!("{project}-{name}"),
            name: name.into(),
            project: project.into(),
            branch: format!("stux/{name}"),
            status: Live::Running,
            age: 60,
            idle: None,
            preview: vec![],
        }
    }

    /// p1: a b c d e (2 rows at cols=3), p2: x y, p3: (empty)
    fn app() -> App {
        let mut a = App {
            cols: 3,
            ..App::default()
        };
        let mut cards: Vec<Card> = "abcde"
            .chars()
            .map(|c| card("p1", &c.to_string()))
            .collect();
        cards.extend(["x", "y"].map(|n| card("p2", n)));
        a.set_data(
            cards,
            vec!["p1".into(), "p2".into(), "p3".into()],
            View::All,
        );
        a
    }

    #[test]
    fn counts_repeat_movement() {
        let mut a = app();
        a.projects_view = false;
        key(&mut a, "2l");
        assert_eq!((a.sec, a.idx), (0, 2));
        key(&mut a, "5h"); // stops at the left edge, stays in the sessions view
        assert_eq!((a.sec, a.idx), (0, 0));
        assert!(!a.projects_view);
        key(&mut a, "2j"); // row 2 of p1, then p2
        assert_eq!((a.sec, a.idx), (1, 0));
        key(&mut a, "2b");
        assert_eq!((a.sec, a.idx), (0, 0));
        key(&mut a, "12w"); // clamps at the last project
        assert_eq!(a.sec, a.sections().len() - 1);
        key(&mut a, "3\x1b"); // Esc cancels the count, doesn't go up
        assert_eq!(a.count(), 0);
        assert!(!a.projects_view);
        key(&mut a, "0l"); // a leading 0 is not a count
        assert_eq!(a.count(), 0);
    }

    #[test]
    fn counts_in_projects_view() {
        let mut a = app();
        a.projects_view = true;
        key(&mut a, "9j");
        assert_eq!(a.proj_sel, a.project_rows().len() - 1);
        key(&mut a, "2k");
        assert_eq!(a.proj_sel, a.project_rows().len() - 3);
    }

    fn key(a: &mut App, keys: &str) -> Option<Action> {
        let mut last = None;
        for c in keys.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                '\t' => KeyCode::Tab,
                c => KeyCode::Char(c),
            };
            last = a.on_key(KeyEvent::from(code));
        }
        last
    }

    fn sel(a: &App) -> String {
        a.selected().map_or("-".into(), |c| c.name.clone())
    }

    #[test]
    fn hjkl_within_and_across_sections() {
        let mut a = app();
        assert_eq!(sel(&a), "a");
        key(&mut a, "l");
        assert_eq!(sel(&a), "b");
        key(&mut a, "ll"); // row end: stays on c
        assert_eq!(sel(&a), "c");
        key(&mut a, "j"); // row 2 is "d e": clamps to e
        assert_eq!(sel(&a), "e");
        key(&mut a, "h");
        assert_eq!(sel(&a), "d");
        key(&mut a, "j"); // into p2, same column
        assert_eq!((sel(&a).as_str(), a.cursor()), ("x", (1, 0)));
        key(&mut a, "j"); // into empty p3
        assert_eq!((sel(&a).as_str(), a.cursor()), ("-", (2, 0)));
        key(&mut a, "j"); // bottom: stays
        assert_eq!(a.cursor(), (2, 0));
        key(&mut a, "kk"); // p2 → p1 last row, column 0
        assert_eq!(sel(&a), "d");
        key(&mut a, "k");
        assert_eq!(sel(&a), "a");
        key(&mut a, "k"); // top: stays
        assert_eq!(sel(&a), "a");
    }

    #[test]
    fn gg_g_w_b() {
        let mut a = app();
        key(&mut a, "G");
        assert_eq!(a.cursor(), (2, 0));
        key(&mut a, "gg");
        assert_eq!(sel(&a), "a");
        key(&mut a, "w");
        assert_eq!(sel(&a), "x");
        key(&mut a, "l");
        assert_eq!(sel(&a), "y");
        key(&mut a, "b"); // start of section first
        assert_eq!(sel(&a), "x");
        key(&mut a, "b");
        assert_eq!(sel(&a), "a");
        key(&mut a, "ww");
        assert_eq!(a.cursor(), (2, 0));
    }

    #[test]
    fn filter_narrows_and_esc_clears() {
        let mut a = app();
        key(&mut a, "/y");
        assert_eq!(a.mode, Mode::Filter);
        assert_eq!(
            a.sections().len(),
            1,
            "empty sections hidden while filtering"
        );
        assert_eq!(sel(&a), "y");
        key(&mut a, "\n");
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(a.filter, "y");
        key(&mut a, "\x1b");
        assert_eq!(a.filter, "");
        assert_eq!(a.sections().len(), 3);
        assert_eq!(sel(&a), "y", "selection kept");
    }

    #[test]
    fn scope_toggle_uses_selected_project() {
        let mut a = app();
        key(&mut a, "w");
        assert_eq!(
            key(&mut a, "\t"),
            Some(Action::SetScope(View::Project("p2".into())))
        );
        assert_eq!(a.sections().len(), 1);
        assert_eq!(sel(&a), "x");
        assert_eq!(key(&mut a, "a"), Some(Action::SetScope(View::All)));
        assert_eq!(a.sections().len(), 3);
        assert_eq!(sel(&a), "x");
        // Scope from outside (the `stux` command) is applied on refresh.
        let cards = a.cards.clone();
        let projects = a.projects.clone();
        a.set_data(cards, projects, View::Project("p1".into()));
        assert_eq!(a.sections()[0].project, "p1");
        assert_eq!(sel(&a), "a");
    }

    #[test]
    fn actions() {
        let mut a = app();
        assert_eq!(key(&mut a, "\n"), Some(Action::Open("p1-a".into())));
        assert_eq!(key(&mut a, "r"), Some(Action::Resume("p1-a".into())));
        assert_eq!(key(&mut a, "q"), Some(Action::Detach));
        // x asks; anything but y cancels.
        assert_eq!(key(&mut a, "xn"), None);
        assert_eq!(
            key(&mut a, "xy"),
            Some(Action::Rm {
                id: "p1-a".into(),
                force: false
            })
        );
        a.mode = Mode::ConfirmForce {
            id: "p1-a".into(),
            name: "a".into(),
        };
        assert_eq!(
            key(&mut a, "F"),
            Some(Action::Rm {
                id: "p1-a".into(),
                force: true
            })
        );
        // n: name, Enter, prompt, Enter.
        assert_eq!(
            key(&mut a, "nfoo\nfix it;\n"),
            Some(Action::New {
                project: "p1".into(),
                name: "foo".into(),
                prompt: "fix it;".into(),
                claude: true,
            })
        );
        // n on an empty project section still knows the project.
        key(&mut a, "G");
        assert_eq!(
            key(&mut a, "n\n\n"),
            Some(Action::New {
                project: "p3".into(),
                name: "".into(),
                prompt: "".into(),
                claude: false,
            })
        );
        // N: the other mode (Claude, since the default is a shell).
        assert_eq!(
            key(&mut a, "N\n\n"),
            Some(Action::New {
                project: "p3".into(),
                name: "".into(),
                prompt: "".into(),
                claude: true,
            })
        );
        a.default_claude = true;
        assert!(matches!(
            key(&mut a, "N\n\n"),
            Some(Action::New { claude: false, .. })
        ));
        key(&mut a, "gg");
        assert_eq!(key(&mut a, "t"), Some(Action::Terminal("p1-a".into())));
    }

    #[test]
    fn selection_survives_refresh() {
        let mut a = app();
        key(&mut a, "w");
        let mut cards = a.cards.clone();
        cards.insert(0, card("p2", "new"));
        let projects = a.projects.clone();
        a.set_data(cards, projects, View::All);
        assert_eq!(sel(&a), "x");
    }

    fn rows(n: usize) -> Vec<ConvRow> {
        (0..n)
            .map(|i| ConvRow {
                uuid: format!("{i}0000000-0000-4000-8000-000000000000"),
                age: 60 * i as u64,
                title: format!("conversation {i}"),
            })
            .collect()
    }

    fn resume_mode(list: Vec<ConvRow>) -> Mode {
        Mode::NewResume {
            project: "p1".into(),
            name: "foo".into(),
            list,
            sel: 0,
            fork: false,
        }
    }

    #[test]
    fn n_tab_switches_prompt_and_resume() {
        let mut a = app();
        assert_eq!(
            key(&mut a, "nfoo\n\t"),
            Some(Action::LoadConversations {
                project: "p1".into(),
                name: "foo".into()
            })
        );
        // The loop loads the list and switches mode.
        a.mode = resume_mode(rows(3));
        key(&mut a, "jjj"); // clamps at the last row
        key(&mut a, "kf");
        assert!(
            matches!(
                a.mode,
                Mode::NewResume {
                    sel: 1,
                    fork: true,
                    ..
                }
            ),
            "{:?}",
            a.mode
        );
        assert_eq!(
            key(&mut a, "\n"),
            Some(Action::Adopt {
                project: "p1".into(),
                name: "foo".into(),
                uuid: "10000000-0000-4000-8000-000000000000".into(),
                fork: true
            })
        );
        assert_eq!(a.mode, Mode::Normal);

        // Tab / Esc go back to the prompt step; Enter on an empty list does nothing.
        a.mode = resume_mode(vec![]);
        assert_eq!(key(&mut a, "\n"), None);
        key(&mut a, "\t");
        assert!(matches!(a.mode, Mode::NewPrompt { .. }));
        assert_eq!(
            key(&mut a, "hi\n"),
            Some(Action::New {
                project: "p1".into(),
                name: "foo".into(),
                prompt: "hi".into(),
                claude: true,
            })
        );
        a.mode = resume_mode(rows(1));
        key(&mut a, "\x1b");
        assert!(matches!(a.mode, Mode::NewPrompt { .. }));
    }

    /// Projects level over the same data as `app()`.
    fn projects_app() -> App {
        let mut a = app();
        a.set_data(a.cards.clone(), a.projects.clone(), View::Projects);
        a.repos.insert("p2".into(), "~/code/two".into());
        a
    }

    fn row(a: &App) -> String {
        a.selected_row().map_or("-".into(), |r| r.name)
    }

    #[test]
    fn projects_level_lists_counts_and_opens_sessions() {
        let mut a = projects_app();
        assert!(a.projects_view);
        let rows = a.project_rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].counts, [5, 0, 0, 0, 0]);
        assert_eq!(rows[2].sessions(), 0);
        key(&mut a, "j");
        assert_eq!(row(&a), "p2");
        key(&mut a, "G");
        assert_eq!(row(&a), "p3");
        key(&mut a, "gg");
        assert_eq!(row(&a), "p1");
        key(&mut a, "j");
        // Enter (or l) opens that project's sessions.
        assert_eq!(
            key(&mut a, "\n"),
            Some(Action::SetScope(View::Project("p2".into())))
        );
        assert!(!a.projects_view);
        assert_eq!(a.view(), View::Project("p2".into()));
        assert_eq!(sel(&a), "x");
        // `l` at the projects level opens too.
        a.set_data(a.cards.clone(), a.projects.clone(), View::Projects);
        assert_eq!(
            key(&mut a, "l"),
            Some(Action::SetScope(View::Project("p2".into())))
        );
    }

    #[test]
    fn up_to_projects_with_esc_dash_and_h_at_left_edge() {
        let mut a = projects_app();
        key(&mut a, "\n"); // open p1 (cols = 3: a b c / d e)
        key(&mut a, "l");
        assert_eq!(sel(&a), "b");
        // h moves left inside the grid first...
        assert_eq!(key(&mut a, "h"), None);
        assert_eq!(sel(&a), "a");
        // ...and goes up only at the left edge, selecting the project we came from.
        assert_eq!(key(&mut a, "h"), Some(Action::SetScope(View::Projects)));
        assert!(a.projects_view);
        assert_eq!(row(&a), "p1");
        key(&mut a, "j\n");
        assert_eq!(key(&mut a, "-"), Some(Action::SetScope(View::Projects)));
        assert_eq!(row(&a), "p2");
        // Esc clears a filter first, then goes up.
        key(&mut a, "\n/y\n");
        assert_eq!(a.filter, "y");
        assert_eq!(key(&mut a, "\x1b"), None);
        assert!(!a.projects_view);
        assert_eq!(key(&mut a, "\x1b"), Some(Action::SetScope(View::Projects)));
    }

    #[test]
    fn projects_filter_n_x_and_tab() {
        let mut a = projects_app();
        key(&mut a, "/two\n");
        assert_eq!(
            a.project_rows().len(),
            1,
            "filter matches the repo path too"
        );
        assert_eq!(row(&a), "p2");
        key(&mut a, "\x1b");
        assert_eq!(a.project_rows().len(), 3);
        assert_eq!(row(&a), "p2", "selection kept");
        // x refuses while the project has sessions; allowed for an empty one.
        assert_eq!(key(&mut a, "x"), None);
        assert!(
            a.message
                .as_deref()
                .unwrap()
                .contains("still has 2 session")
        );
        assert_eq!(a.mode, Mode::Normal);
        key(&mut a, "G");
        assert_eq!(key(&mut a, "xy"), Some(Action::RmProject("p3".into())));
        // n starts the usual new-session flow in the selected project.
        key(&mut a, "n");
        assert!(matches!(&a.mode, Mode::NewName { project, .. } if project == "p3"));
        key(&mut a, "\x1b");
        // Tab shows all projects' sessions.
        assert_eq!(key(&mut a, "\t"), Some(Action::SetScope(View::All)));
        assert_eq!(a.view(), View::All);
    }

    #[test]
    fn add_project_input() {
        let mut a = projects_app();
        key(&mut a, "A");
        assert!(matches!(&a.mode, Mode::AddProject { path, .. } if path == "~/"));
        key(&mut a, "co");
        assert_eq!(key(&mut a, "\t"), Some(Action::Complete("~/co".into())));
        // The loop answers with the completion.
        a.mode = Mode::AddProject {
            path: "~/code/".into(),
            hints: vec!["api".into(), "web".into()],
        };
        assert_eq!(
            key(&mut a, "api\n"),
            Some(Action::AddProject("~/code/api".into()))
        );
        assert_eq!(a.mode, Mode::Normal);
        key(&mut a, "A");
        assert_eq!(key(&mut a, "\x1b"), None);
        assert_eq!(a.mode, Mode::Normal);
    }

    #[test]
    fn view_option_roundtrip() {
        for v in [View::Projects, View::All, View::Project("api".into())] {
            assert_eq!(View::from_option(&v.to_option()), v);
        }
        // A scope naming a project that is gone falls back to the projects view.
        let mut a = app();
        a.set_data(
            a.cards.clone(),
            a.projects.clone(),
            View::Project("gone".into()),
        );
        assert!(a.projects_view);
    }
}

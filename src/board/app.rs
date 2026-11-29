//! Board model: cards grouped into project sections, vim navigation, modes. Pure — no I/O.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
    pub preview: Vec<String>,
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
    New {
        project: String,
        name: String,
        prompt: String,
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
    SetScope(Option<String>),
    Detach,
}

#[derive(Debug)]
pub struct App {
    pub cards: Vec<Card>,
    /// All registered projects, in registration order.
    pub projects: Vec<String>,
    /// `Some(project)`: only that project; `None`: all projects.
    pub scope: Option<String>,
    pub filter: String,
    pub mode: Mode,
    /// One-line status message (errors, confirmations); cleared on the next key.
    pub message: Option<String>,
    /// Cards per row; set by the view from the terminal width.
    pub cols: usize,
    sec: usize,
    idx: usize,
    pending_g: bool,
}

impl Default for App {
    fn default() -> Self {
        App {
            cards: Vec::new(),
            projects: Vec::new(),
            scope: None,
            filter: String::new(),
            mode: Mode::Normal,
            message: None,
            cols: 1,
            sec: 0,
            idx: 0,
            pending_g: false,
        }
    }
}

impl App {
    /// Replace the data, keeping the selection on the same session when it still exists.
    pub fn set_data(&mut self, cards: Vec<Card>, projects: Vec<String>, scope: Option<String>) {
        let keep = self.selected().map(|c| c.id.clone());
        self.cards = cards;
        self.projects = projects;
        self.scope = scope.filter(|s| self.projects.contains(s));
        self.reselect(keep.as_deref());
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
                None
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
                    Some(Action::New {
                        project,
                        name,
                        prompt,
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
            Mode::Normal => self.normal_key(k.code),
        }
    }

    fn normal_key(&mut self, code: KeyCode) -> Option<Action> {
        let secs = self.sections();
        let was_g = std::mem::take(&mut self.pending_g);
        match code {
            KeyCode::Char('h') | KeyCode::Left => self.move_left(),
            KeyCode::Char('l') | KeyCode::Right => self.move_right(&secs),
            KeyCode::Char('j') | KeyCode::Down => self.move_down(&secs),
            KeyCode::Char('k') | KeyCode::Up => self.move_up(&secs),
            KeyCode::Char('g') if was_g => (self.sec, self.idx) = (0, 0),
            KeyCode::Char('g') => self.pending_g = true,
            KeyCode::Char('G') => {
                self.sec = secs.len().saturating_sub(1);
                self.idx = secs.last().map_or(0, |s| s.cards.len().saturating_sub(1));
            }
            KeyCode::Char('w') => {
                if self.sec + 1 < secs.len() {
                    (self.sec, self.idx) = (self.sec + 1, 0);
                }
            }
            KeyCode::Char('b') => {
                if self.idx > 0 {
                    self.idx = 0;
                } else if self.sec > 0 {
                    (self.sec, self.idx) = (self.sec - 1, 0);
                }
            }
            KeyCode::Enter | KeyCode::Char('i') => {
                return self.selected().map(|c| Action::Open(c.id.clone()));
            }
            KeyCode::Char('r') => return self.selected().map(|c| Action::Resume(c.id.clone())),
            KeyCode::Char('n') => match self.selected_project() {
                Some(project) => {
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
                return Some(Action::SetScope(next));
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
        a.set_data(cards, vec!["p1".into(), "p2".into(), "p3".into()], None);
        a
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
        assert_eq!(key(&mut a, "\t"), Some(Action::SetScope(Some("p2".into()))));
        assert_eq!(a.sections().len(), 1);
        assert_eq!(sel(&a), "x");
        assert_eq!(key(&mut a, "a"), Some(Action::SetScope(None)));
        assert_eq!(a.sections().len(), 3);
        assert_eq!(sel(&a), "x");
        // Scope from outside (the `stux` command) is applied on refresh.
        let cards = a.cards.clone();
        let projects = a.projects.clone();
        a.set_data(cards, projects, Some("p1".into()));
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
                prompt: "fix it;".into()
            })
        );
        // n on an empty project section still knows the project.
        key(&mut a, "G");
        assert_eq!(
            key(&mut a, "n\n\n"),
            Some(Action::New {
                project: "p3".into(),
                name: "".into(),
                prompt: "".into()
            })
        );
    }

    #[test]
    fn selection_survives_refresh() {
        let mut a = app();
        key(&mut a, "w");
        let mut cards = a.cards.clone();
        cards.insert(0, card("p2", "new"));
        let projects = a.projects.clone();
        a.set_data(cards, projects, None);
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
                prompt: "hi".into()
            })
        );
        a.mode = resume_mode(rows(1));
        key(&mut a, "\x1b");
        assert!(matches!(a.mode, Mode::NewPrompt { .. }));
    }
}

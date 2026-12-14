//! The app: its two tabs, the keys that work everywhere (switching tabs and
//! panes, finding, going back, help), and the frame around them.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Tabs};

use crate::classes::ClassesTab;
use crate::data::Data;
use crate::details::{Action, Details};
use crate::packages::PackagesTab;
use crate::preview::Player;
use crate::ui::{DIM, HEADING, SELECTED, pane};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Packages,
    Classes,
}

/// A place to go back to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    tab: Tab,
    path: String,
}

pub struct App {
    pub data: Data,
    pub tab: Tab,
    pub packages: PackagesTab,
    pub classes: ClassesTab,
    player: Player,
    /// What's being typed after `/`, while it's being typed.
    search: Option<String>,
    /// The filter being typed after `f`, while it's being typed.
    filtering: Option<String>,
    /// The last thing searched for, for `n`.
    last_search: String,
    /// Whether it wasn't found.
    not_found: bool,
    help: bool,
    /// Whether the details pane takes up the whole screen. Only while it
    /// has the focus.
    pub maximized: bool,
    /// A message for the status line, until the next key.
    message: Option<String>,
    history: Vec<Place>,
    pub quit: bool,
}

const HELP: &[(&str, &str)] = &[
    ("1 2", "Packages, Classes"),
    ("Tab Shift-Tab", "next, previous pane"),
    ("↑↓", "move; PgUp PgDn, Home End"),
    ("← →", "fold, unfold; → or Enter opens a package"),
    (
        "Enter",
        "details; follow a reference; go to an import or export",
    ),
    ("Backspace", "back to where you were"),
    ("/ n", "find in the list or tree; next match"),
    ("f", "filter the list or tree (Esc clears it)"),
    ("A", "expand everything in the list or tree"),
    ("s", "sort the list or tree: natural, alphabetical, size"),
    ("[ ]", "the details' tabs"),
    ("z", "maximize the details, or restore them"),
    ("t", "properties as T3D, or as a table"),
    ("a", "show editable, set, or all properties"),
    ("Space", "play or stop a sound"),
    ("? q", "this help; quit"),
];

impl App {
    pub fn new(data: Data) -> App {
        let packages = PackagesTab::new(&data);
        App {
            data,
            tab: Tab::Packages,
            packages,
            classes: ClassesTab::default(),
            player: Player::default(),
            search: None,
            filtering: None,
            last_search: String::new(),
            not_found: false,
            help: false,
            maximized: false,
            message: None,
            history: Vec::new(),
            quit: false,
        }
    }

    fn location(&self) -> Option<Place> {
        let path = match self.tab {
            Tab::Packages => self.packages.location()?,
            Tab::Classes => self.classes.location(&self.data)?,
        };
        Some(Place {
            tab: self.tab,
            path,
        })
    }

    /// Shows the object at `place`, with the focus on it in its tree; or
    /// with the details maximized, on its details, still maximized.
    fn go(&mut self, place: &Place) -> Result<(), String> {
        let maximized = self.maximized && self.in_details();
        self.tab = place.tab;
        match place.tab {
            Tab::Packages => self.packages.open(&self.data, &place.path)?,
            Tab::Classes => self.classes.open(&self.data, &place.path)?,
        }
        if maximized {
            match place.tab {
                Tab::Packages => self.packages.focus = crate::packages::Pane::Details,
                Tab::Classes => self.classes.focus = crate::classes::Pane::Details,
            }
        }
        Ok(())
    }

    /// Shows the object at `path`, remembering where we were.
    pub fn open(&mut self, path: &str) {
        let here = self.location();
        match self.go(&Place {
            tab: Tab::Packages,
            path: path.to_string(),
        }) {
            Ok(()) => self.history.extend(here),
            Err(why) => self.message = Some(why),
        }
    }

    fn back(&mut self) {
        match self.history.pop() {
            Some(place) => {
                if let Err(why) = self.go(&place) {
                    self.message = Some(why);
                }
            }
            None => self.message = Some("nowhere to go back to".to_string()),
        }
    }

    fn switch(&mut self, tab: Tab) {
        self.tab = tab;
        if tab == Tab::Classes {
            self.classes.build(&self.data);
        }
    }

    fn find(&mut self, here: bool) {
        let query = self.last_search.clone();
        let found = match self.tab {
            Tab::Packages => self.packages.find(&self.data, &query, here),
            Tab::Classes => self.classes.find(&self.data, &query, here),
        };
        self.not_found = !found && !query.is_empty();
        if self.not_found {
            self.message = Some(format!("{} isn't found here", query));
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        self.handle(key);
        // Maximized only while the details have the focus: once they lose
        // it, they're restored.
        if !self.in_details() {
            self.maximized = false;
        }
    }

    fn handle(&mut self, key: KeyEvent) {
        self.message = None;
        if self.help {
            self.help = false;
            return;
        }
        if let Some(filter) = &mut self.filtering {
            match key.code {
                KeyCode::Enter => self.filtering = None,
                KeyCode::Esc => {
                    filter.clear();
                    self.filtering = None;
                    self.set_filter("");
                }
                KeyCode::Backspace => {
                    filter.pop();
                    let filter = filter.clone();
                    self.set_filter(&filter);
                }
                KeyCode::Char(c) => {
                    filter.push(c);
                    let filter = filter.clone();
                    self.set_filter(&filter);
                }
                _ => {}
            }
            return;
        }
        if let Some(search) = &mut self.search {
            match key.code {
                KeyCode::Enter | KeyCode::Esc => {
                    self.search = None;
                    if self.not_found {
                        self.message = Some(format!("{} isn't found here", self.last_search));
                    }
                }
                KeyCode::Backspace => {
                    search.pop();
                    self.last_search = search.clone();
                    self.find(true);
                }
                KeyCode::Char(c) => {
                    search.push(c);
                    self.last_search = search.clone();
                    self.find(true);
                }
                _ => {}
            }
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => self.quit = true,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('1') => self.switch(Tab::Packages),
            KeyCode::Char('2') => self.switch(Tab::Classes),
            KeyCode::Tab | KeyCode::BackTab => {
                let back = key.code == KeyCode::BackTab;
                match self.tab {
                    Tab::Packages => self.packages.next_pane(back),
                    Tab::Classes => self.classes.next_pane(),
                }
            }
            KeyCode::Char('z') => {
                if self.in_details() {
                    self.maximized = !self.maximized;
                } else {
                    self.message = Some("only the details can be maximized".to_string());
                }
            }
            KeyCode::Char('/') => self.search = Some(String::new()),
            KeyCode::Char('f') => {
                let current = match self.tab {
                    Tab::Packages => self.packages.filter(),
                    Tab::Classes => self.classes.filter(),
                };
                match current {
                    Some(current) => self.filtering = Some(current.to_string()),
                    None => self.message = Some("only a list or tree can be filtered".to_string()),
                }
            }
            KeyCode::Char('n') => self.find(false),
            KeyCode::Char('s') => {
                let sorted = match self.tab {
                    Tab::Packages => self.packages.next_sort(),
                    Tab::Classes => self.classes.next_sort(),
                };
                if !sorted {
                    self.message = Some("only a list or tree can be sorted".to_string());
                }
            }
            KeyCode::Char('A') => {
                let expanded = match self.tab {
                    Tab::Packages => self.packages.expand_all(&self.data),
                    Tab::Classes => self.classes.expand_all(&self.data),
                };
                if !expanded {
                    self.message = Some("only a list or tree can be expanded".to_string());
                }
            }
            KeyCode::Backspace => self.back(),
            _ => {
                let action = match self.tab {
                    Tab::Packages => self.packages.key(&self.data, key),
                    Tab::Classes => Ok(self.classes.key(&self.data, key)),
                };
                match action {
                    Ok(Action::None) => {}
                    Ok(Action::Open(path)) => self.open(&path),
                    Ok(Action::Play(wav)) => self.play(&wav),
                    Err(why) => self.message = Some(why),
                }
            }
        }
    }

    /// Whether the details pane of the tab that's showing has the focus.
    fn in_details(&self) -> bool {
        match self.tab {
            Tab::Packages => self.packages.focus == crate::packages::Pane::Details,
            Tab::Classes => self.classes.focus == crate::classes::Pane::Details,
        }
    }

    /// Filters the focused pane of the tab that's showing.
    fn set_filter(&mut self, filter: &str) {
        match self.tab {
            Tab::Packages => self.packages.set_filter(&self.data, filter),
            Tab::Classes => self.classes.set_filter(&self.data, filter),
        }
    }

    fn play(&mut self, wav: &[u8]) {
        if self.player.playing() {
            self.player.stop();
            self.message = Some("stopped".to_string());
            return;
        }
        self.message = Some(match self.player.play(wav) {
            Ok(player) => format!("playing with {}", player),
            Err(why) => why,
        });
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let [header, body, status] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        self.draw_header(frame, header);
        let maximized = self.maximized && self.in_details();
        match self.tab {
            Tab::Packages => self.packages.draw(frame, body, maximized),
            Tab::Classes => self.classes.draw(frame, body, maximized),
        }
        self.draw_status(frame, status);
        if self.help {
            self.draw_help(frame);
        }
    }

    fn draw_header(&self, frame: &mut Frame, area: Rect) {
        let [title, tabs, hint] = Layout::horizontal([
            Constraint::Length(self.data.game.name().len() as u16 + 10),
            Constraint::Fill(1),
            Constraint::Length(18),
        ])
        .areas(area);
        frame.render_widget(
            Paragraph::new(format!(" usagi ─ {} ", self.data.game.name())).style(HEADING),
            title,
        );
        frame.render_widget(
            Tabs::new(["1 Packages", "2 Classes"])
                .select(match self.tab {
                    Tab::Packages => 0,
                    Tab::Classes => 1,
                })
                .highlight_style(SELECTED),
            tabs,
        );
        frame.render_widget(
            Paragraph::new("/ find  ? help ").style(DIM).right_aligned(),
            hint,
        );
    }

    fn draw_status(&self, frame: &mut Frame, area: Rect) {
        let line = if let Some(filter) = &self.filtering {
            Line::from(vec![
                Span::raw("filter: "),
                Span::raw(filter.clone()),
                Span::raw("▏"),
                Span::styled("  Enter keeps it, Esc clears it", DIM),
            ])
        } else if let Some(search) = &self.search {
            let mut spans = vec![Span::raw("/"), Span::raw(search.clone()), Span::raw("▏")];
            if self.not_found {
                spans.push(Span::raw("  not found").red());
            }
            Line::from(spans)
        } else if let Some(message) = &self.message {
            Line::from(message.clone()).yellow()
        } else {
            let details: &Details = match self.tab {
                Tab::Packages => &self.packages.details,
                Tab::Classes => &self.classes.details,
            };
            let hints = match (self.in_details(), self.maximized) {
                (true, false) => format!("{}  z maximize", details.hints()),
                (true, true) => format!("{}  z restore", details.hints()),
                (false, _) => "↑↓ move  ←→ fold  Enter open".to_string(),
            };
            Line::styled(format!(" {}  Tab pane  Backspace back  q quit", hints), DIM)
        };
        frame.render_widget(Paragraph::new(line), area);
    }

    fn draw_help(&self, frame: &mut Frame) {
        let width = 64;
        let height = HELP.len() as u16 + 2;
        let [area] = Layout::horizontal([Constraint::Length(width)])
            .flex(Flex::Center)
            .areas(frame.area());
        let [area] = Layout::vertical([Constraint::Length(height)])
            .flex(Flex::Center)
            .areas(area);
        frame.render_widget(Clear, area);
        let lines: Vec<Line> = HELP
            .iter()
            .map(|(keys, what)| {
                Line::from(vec![
                    Span::styled(format!(" {:<15}", keys), HEADING),
                    Span::raw(*what),
                ])
            })
            .collect();
        frame.render_widget(Paragraph::new(lines).block(pane(" Keys ", true)), area);
    }
}

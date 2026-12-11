//! The Classes tab: every class in the game's script packages, by its
//! superclass, and the selected class's details.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use usagi_runtime::ClassIndex;

use crate::data::Data;
use crate::details::{Action, Details};
use crate::model::Filter;
use crate::tree::{Sort, Tree};
use crate::ui::{Units, details_pane, draw_tree, titled, tree_pane};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Tree,
    Details,
}

pub struct ClassesTab {
    /// Each node's class, by its index in the [`ClassIndex`]. Empty until
    /// the tab is first shown.
    pub tree: Tree<usize>,
    pub details: Details,
    pub focus: Pane,
    built: bool,
    /// How many classes couldn't be read.
    errors: usize,
    shown: Option<usize>,
    /// Which properties classes' details show, kept from one class to the
    /// next.
    property_filter: Filter,
    /// Which tab each kind of details was last showing.
    tabs: HashMap<String, usize>,
}

impl Default for ClassesTab {
    fn default() -> Self {
        ClassesTab {
            tree: Tree::default(),
            details: Details::Empty("Choose a class.".to_string()),
            focus: Pane::Tree,
            built: false,
            errors: 0,
            shown: None,
            property_filter: Filter::default(),
            tabs: HashMap::new(),
        }
    }
}

impl ClassesTab {
    /// Builds the tree from the game's classes, the first time.
    pub fn build(&mut self, data: &Data) {
        if self.built {
            return;
        }
        self.built = true;
        let index = data.index();
        self.tree = class_tree(index);
        self.errors = index.errors().len();
        self.show(data);
    }

    pub fn show(&mut self, data: &Data) {
        let node = self.tree.selected();
        if node == self.shown {
            return;
        }
        self.shown = node;
        if let Some(filter) = self.details.property_filter() {
            self.property_filter = filter;
        }
        if let Some(kind) = self.details.tab_kind() {
            self.tabs.insert(kind, self.details.tab());
        }
        let Some(node) = node else { return };
        let path = &data.index().classes()[self.tree.node(node).data].path;
        self.details = match data.classes.find_class(path) {
            Some(scope) => Details::object(data, scope, self.property_filter),
            None => Details::Empty(format!("{} can't be found", path)),
        };
        if let Some(kind) = self.details.tab_kind()
            && let Some(&tab) = self.tabs.get(&kind)
        {
            self.details.set_tab(tab);
        }
    }

    /// Selects the class at `path` (`Engine.Actor`).
    pub fn open(&mut self, data: &Data, path: &str) -> Result<(), String> {
        self.build(data);
        let class = data
            .index()
            .find(path)
            .ok_or_else(|| format!("{} isn't a class in the game's script packages", path))?;
        if let Some(node) = (0..self.tree.len()).find(|&n| self.tree.node(n).data == class) {
            self.tree.select(node);
        }
        self.focus = Pane::Tree;
        self.show(data);
        Ok(())
    }

    pub fn location(&self, data: &Data) -> Option<String> {
        let node = self.tree.selected()?;
        Some(
            data.index().classes()[self.tree.node(node).data]
                .path
                .clone(),
        )
    }

    pub fn key(&mut self, data: &Data, key: KeyEvent) -> Action {
        match self.focus {
            Pane::Tree => {
                if let Some(delta) = crate::details::movement(key) {
                    self.tree.move_by(delta);
                } else {
                    match key.code {
                        KeyCode::Right => self.tree.right(),
                        KeyCode::Left => self.tree.left(),
                        KeyCode::Enter => self.focus = Pane::Details,
                        _ => {}
                    }
                }
                self.show(data);
                Action::None
            }
            Pane::Details => self.details.key(key),
        }
    }

    /// Draws the tab in `area`; only the details, in all of it, if
    /// `maximized`.
    pub fn draw(&mut self, frame: &mut Frame, area: Rect, maximized: bool) {
        if maximized {
            details_pane(frame, area, &mut self.details, None, true);
            return;
        }
        let [tree, details] =
            Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
                .areas(area);
        let mut title = format!("Classes ({})", self.tree.len());
        if self.errors > 0 {
            title = format!("Classes ({}, {} unreadable)", self.tree.len(), self.errors);
        }
        let title = titled(&title, self.tree.filter());
        let block = tree_pane(title, self.focus == Pane::Tree, self.tree.sort());
        let inner = block.inner(tree);
        frame.render_widget(block, tree);
        draw_tree(
            frame,
            inner,
            &mut self.tree,
            self.focus == Pane::Tree,
            Units::default(),
        );
        details_pane(
            frame,
            details,
            &mut self.details,
            None,
            self.focus == Pane::Details,
        );
    }

    pub fn next_pane(&mut self) {
        self.focus = match self.focus {
            Pane::Tree => Pane::Details,
            Pane::Details => Pane::Tree,
        };
    }

    /// Expands everything in the class tree, if it's focused: whether
    /// it is.
    pub fn expand_all(&mut self, data: &Data) -> bool {
        if self.focus != Pane::Tree {
            return false;
        }
        self.tree.expand_all();
        self.show(data);
        true
    }

    /// Sorts the class tree the next way, if it's focused: whether it is.
    pub fn next_sort(&mut self) -> bool {
        if self.focus != Pane::Tree {
            return false;
        }
        self.tree.next_sort();
        true
    }

    /// The focused pane's filter; `None` if it can't be filtered.
    pub fn filter(&self) -> Option<&str> {
        match self.focus {
            Pane::Tree => Some(self.tree.filter()),
            Pane::Details => None,
        }
    }

    /// Filters the focused pane, if it can be.
    pub fn set_filter(&mut self, data: &Data, filter: &str) {
        if self.focus == Pane::Tree {
            self.tree.set_filter(filter);
            self.show(data);
        }
    }

    pub fn find(&mut self, data: &Data, query: &str, here: bool) -> bool {
        let found = match self.focus {
            Pane::Tree => self.tree.find(query, here),
            Pane::Details => self.details.find(query, here),
        };
        self.show(data);
        found
    }
}

/// The classes, each under its superclass, in the index's order; the tops of
/// the trees expanded.
pub fn class_tree(index: &ClassIndex) -> Tree<usize> {
    let mut tree = Tree::default();
    let mut stack: Vec<(usize, Option<usize>)> =
        index.roots().into_iter().rev().map(|c| (c, None)).collect();
    let mut roots = Vec::new();
    let mut added = vec![false; index.classes().len()];
    while let Some((class, parent)) = stack.pop() {
        if std::mem::replace(&mut added[class], true) {
            continue;
        }
        let path = &index.classes()[class].path;
        let (package, name) = path.split_once('.').unwrap_or(("", path));
        let node = tree.add(parent, name.to_string(), package.to_string(), class);
        tree.set_order(node, class);
        if parent.is_none() {
            roots.push(node);
        }
        stack.extend(
            index
                .subclasses(class)
                .iter()
                .rev()
                .map(|&c| (c, Some(node))),
        );
    }
    tree.set_sort(Sort::Natural);
    for root in roots {
        tree.set_expanded(root, true);
    }
    tree.refresh();
    tree
}

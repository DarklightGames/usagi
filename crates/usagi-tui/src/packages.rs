//! The Packages tab: the game's packages, grouped by kind; the selected
//! package's objects, by their outers; and the details of what's selected.

use std::collections::HashMap;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use usagi_runtime::usagi_pkg::{ObjectRef, Package, Scope, package_name};

use crate::data::{Data, class_path, find_export};
use crate::details::{Action, Details};
use crate::model::Filter;
use crate::tree::Tree;
use crate::ui::{draw_tree, pane, titled};

/// Which pane has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    List,
    Tree,
    Details,
}

/// A row of the package list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// A kind of package (`Textures`).
    Group,
    /// A package file, by its index in [`Data::files`].
    File(usize),
}

/// A node of the object tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Package,
    Export(usize),
}

pub struct PackagesTab {
    pub list: Tree<Entry>,
    pub tree: Tree<Item>,
    /// The package in the tree, and its file.
    pub package: Option<(Arc<Package>, usize)>,
    pub details: Details,
    pub focus: Pane,
    /// The node whose details are showing.
    shown: Option<usize>,
    /// Which properties objects' details show, kept from one object to the
    /// next.
    property_filter: Filter,
    /// Which tab each kind of details was last showing.
    tabs: HashMap<String, usize>,
}

/// What a kind of package is called, by its extension.
fn kind(extension: &str) -> String {
    match extension.to_ascii_lowercase().as_str() {
        "u" => "Scripts".into(),
        "utx" => "Textures".into(),
        "usx" => "Static meshes".into(),
        "ukx" => "Animations".into(),
        "uax" => "Sounds".into(),
        "uvx" => "Videos".into(),
        "rom" | "ut2" | "unr" | "kfm" => "Maps".into(),
        other => format!(".{} files", other),
    }
}

impl PackagesTab {
    pub fn new(data: &Data) -> PackagesTab {
        let mut list = Tree::default();
        let mut groups: HashMap<String, usize> = HashMap::new();
        for (i, file) in data.files.iter().enumerate() {
            let extension = file
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            let label = kind(&extension);
            let group = *groups
                .entry(label.clone())
                .or_insert_with(|| list.add(None, label, String::new(), Entry::Group));
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            list.add(
                Some(group),
                name.into_owned(),
                String::new(),
                Entry::File(i),
            );
        }
        // Scripts open; the rest folded.
        if let Some(&scripts) = groups.get("Scripts") {
            list.set_expanded(scripts, true);
        }
        list.refresh();
        PackagesTab {
            list,
            tree: Tree::default(),
            package: None,
            details: Details::Empty(
                "Choose a package on the left: Enter or → opens it.".to_string(),
            ),
            focus: Pane::List,
            shown: None,
            property_filter: Filter::default(),
            tabs: HashMap::new(),
        }
    }

    /// Opens a package file in the tree, unless it's open already.
    pub fn open_file(&mut self, data: &Data, file: usize) -> Result<(), String> {
        if self.package.as_ref().is_some_and(|(_, f)| *f == file) {
            return Ok(());
        }
        let path = &data.files[file];
        let package = data
            .packages()
            .get(&package_name(path))
            .ok_or_else(|| format!("{} can't be read", path.display()))?;
        // The filter stays on for the next package.
        let filter = self.tree.filter().to_string();
        self.tree = object_tree(&package);
        self.tree.set_filter(&filter);
        self.package = Some((package, file));
        self.shown = None;
        self.show(data);
        Ok(())
    }

    /// Shows the details of the selected node.
    pub fn show(&mut self, data: &Data) {
        let Some((package, file)) = &self.package else {
            return;
        };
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
        self.details = match node.map(|n| self.tree.node(n).data) {
            Some(Item::Export(export)) => Details::object(
                data,
                Scope {
                    package: Arc::clone(package),
                    export,
                },
                self.property_filter,
            ),
            _ => Details::package(
                Arc::clone(package),
                &data.files[*file].display().to_string(),
            ),
        };
        if let Some(kind) = self.details.tab_kind()
            && let Some(&tab) = self.tabs.get(&kind)
        {
            self.details.set_tab(tab);
        }
    }

    /// Shows the object at `path` (`Package.Group.Name`), or the package
    /// if it's a package's name.
    pub fn open(&mut self, data: &Data, path: &str) -> Result<(), String> {
        let package = path.split('.').next().unwrap_or_default();
        let file = data
            .files
            .iter()
            .position(|f| package_name(f).eq_ignore_ascii_case(package))
            .ok_or_else(|| format!("{} isn't on the game's paths", package))?;
        if let Some(row) =
            (0..self.list.len()).find(|&n| self.list.node(n).data == Entry::File(file))
        {
            self.list.select(row);
        }
        self.open_file(data, file)?;
        let (package, _) = self.package.as_ref().expect("just opened");
        let target = match find_export(package, path) {
            Some(export) => Item::Export(export),
            None if !path.contains('.') => Item::Package,
            None => return Err(format!("{} isn't in {}", path, package.name)),
        };
        if let Some(node) = (0..self.tree.len()).find(|&n| self.tree.node(n).data == target) {
            self.tree.select(node);
        }
        self.focus = Pane::Tree;
        self.show(data);
        Ok(())
    }

    /// Where the selection is, as a path to [`open`](PackagesTab::open).
    pub fn location(&self) -> Option<String> {
        let (package, _) = self.package.as_ref()?;
        match self.tree.node(self.tree.selected()?).data {
            Item::Export(e) => package.full_path(ObjectRef::Export(e)),
            Item::Package => Some(package.name.clone()),
        }
    }

    /// Handles a key; what the app should do.
    pub fn key(&mut self, data: &Data, key: KeyEvent) -> Result<Action, String> {
        match self.focus {
            Pane::List => {
                if let Some(delta) = crate::details::movement(key) {
                    self.list.move_by(delta);
                    return Ok(Action::None);
                }
                match key.code {
                    KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                        match self.list.selected().map(|n| self.list.node(n).data) {
                            Some(Entry::File(file)) => {
                                self.open_file(data, file)?;
                                self.focus = Pane::Tree;
                            }
                            Some(Entry::Group) if key.code == KeyCode::Enter => self.list.toggle(),
                            Some(Entry::Group) => self.list.right(),
                            None => {}
                        }
                    }
                    KeyCode::Left | KeyCode::Char('h') => self.list.left(),
                    _ => {}
                }
            }
            Pane::Tree => {
                if let Some(delta) = crate::details::movement(key) {
                    self.tree.move_by(delta);
                } else {
                    match key.code {
                        KeyCode::Right | KeyCode::Char('l') => self.tree.right(),
                        KeyCode::Left | KeyCode::Char('h') => self.tree.left(),
                        // A group has nothing to show but what's in it.
                        KeyCode::Enter if self.selected_is_group() => self.tree.toggle(),
                        KeyCode::Enter => self.focus = Pane::Details,
                        _ => {}
                    }
                }
                self.show(data);
            }
            Pane::Details => return Ok(self.details.key(key)),
        }
        Ok(Action::None)
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let [list, tree, details] = Layout::horizontal([
            Constraint::Percentage(20),
            Constraint::Percentage(30),
            Constraint::Percentage(50),
        ])
        .areas(area);
        let block = pane(
            titled("Packages", self.list.filter()),
            self.focus == Pane::List,
        );
        let inner = block.inner(list);
        frame.render_widget(block, list);
        draw_tree(frame, inner, &mut self.list, self.focus == Pane::List);

        let title = match &self.package {
            Some((package, _)) => format!("{} ({} objects)", package.name, package.exports().len()),
            None => "Objects".to_string(),
        };
        let title = titled(&title, self.tree.filter());
        let block = pane(title, self.focus == Pane::Tree);
        let inner = block.inner(tree);
        frame.render_widget(block, tree);
        draw_tree(frame, inner, &mut self.tree, self.focus == Pane::Tree);

        let block = pane(" Details ", self.focus == Pane::Details);
        let inner = block.inner(details);
        frame.render_widget(block, details);
        self.details.draw(frame, inner);
    }

    pub fn next_pane(&mut self, back: bool) {
        self.focus = match (self.focus, back) {
            (Pane::List, false) | (Pane::Details, true) => Pane::Tree,
            (Pane::Tree, false) | (Pane::List, true) => Pane::Details,
            (Pane::Details, false) | (Pane::Tree, true) => Pane::List,
        };
    }

    /// Finds the next row of the focused list or tree whose label contains
    /// `query`.
    /// Whether the selected object is a group (`Core.Package`).
    fn selected_is_group(&self) -> bool {
        let (Some((package, _)), Some(node)) = (&self.package, self.tree.selected()) else {
            return false;
        };
        match self.tree.node(node).data {
            Item::Export(e) => class_path(package, e).eq_ignore_ascii_case("Core.Package"),
            Item::Package => false,
        }
    }

    /// The focused pane's filter; `None` if it can't be filtered.
    pub fn filter(&self) -> Option<&str> {
        match self.focus {
            Pane::List => Some(self.list.filter()),
            Pane::Tree => Some(self.tree.filter()),
            Pane::Details => None,
        }
    }

    /// Filters the focused pane, if it can be.
    pub fn set_filter(&mut self, data: &Data, filter: &str) {
        match self.focus {
            Pane::List => self.list.set_filter(filter),
            Pane::Tree => self.tree.set_filter(filter),
            Pane::Details => return,
        }
        self.show(data);
    }

    pub fn find(&mut self, data: &Data, query: &str, here: bool) -> bool {
        let found = match self.focus {
            Pane::List => self.list.find(query, here),
            Pane::Tree => self.tree.find(query, here),
            Pane::Details => self.details.find(query, here),
        };
        self.show(data);
        found
    }
}

/// A package's objects, under the package, each under its outer, in order
/// of name.
pub fn object_tree(package: &Package) -> Tree<Item> {
    let mut tree = Tree::default();
    let root = tree.add(None, package.name.clone(), "package".into(), Item::Package);
    let exports = package.exports();
    let mut nodes: Vec<Option<usize>> = vec![None; exports.len()];
    for e in 0..exports.len() {
        // Its outers first, outermost first.
        let mut chain = vec![e];
        while let ObjectRef::Export(outer) = exports[*chain.last().expect("not empty")].outer {
            if nodes[outer].is_some() || chain.contains(&outer) || chain.len() > exports.len() {
                break;
            }
            chain.push(outer);
        }
        for &export in chain.iter().rev() {
            if nodes[export].is_some() {
                continue;
            }
            let parent = match exports[export].outer {
                ObjectRef::Export(outer) => nodes[outer].unwrap_or(root),
                _ => root,
            };
            let label = package.name(exports[export].object_name).to_string();
            let note = package.class_name(&exports[export]).to_string();
            nodes[export] = Some(tree.add(Some(parent), label, note, Item::Export(export)));
        }
    }
    tree.sort_by_key(|node| node.label.to_lowercase());
    tree.set_expanded(root, true);
    tree
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind("U"), "Scripts");
        assert_eq!(kind("rom"), "Maps");
        assert_eq!(kind("xyz"), ".xyz files");
    }
}

//! The Packages tab: the game's packages, in their folders; the selected
//! package's objects, by their outers; and the details of what's selected.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use usagi_runtime::usagi_pkg::{ObjectRef, Package, Scope, package_name};

use crate::data::{Data, class_path, find_export, native_size};
use crate::details::{Action, Details};
use crate::model::Filter;
use crate::tree::{Sort, Tree};
use crate::ui::{Units, details_pane, draw_tree, titled, tree_pane};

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
    /// A folder, by its path from the game's root.
    Folder,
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
    /// How sizes are shown.
    pub units: Units,
    /// The node whose details are showing.
    shown: Option<usize>,
    /// Which properties objects' details show, kept from one object to the
    /// next.
    property_filter: Filter,
    /// Which tab each kind of details was last showing.
    tabs: HashMap<String, usize>,
}

impl PackagesTab {
    pub fn new(data: &Data) -> PackagesTab {
        let list = package_list(data);
        PackagesTab {
            list,
            tree: Tree::default(),
            package: None,
            details: Details::Empty(
                "Choose a package on the left: Enter or → opens it.".to_string(),
            ),
            focus: Pane::List,
            units: Units::default(),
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
        // The filter and the sort stay for the next package.
        let filter = self.tree.filter().to_string();
        let sort = self.tree.sort();
        self.tree = object_tree(&package);
        self.tree.set_sort(sort);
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
                    KeyCode::Enter | KeyCode::Right => {
                        match self.list.selected().map(|n| self.list.node(n).data) {
                            Some(Entry::File(file)) => {
                                self.open_file(data, file)?;
                                self.focus = Pane::Tree;
                            }
                            Some(Entry::Folder) if key.code == KeyCode::Enter => self.list.toggle(),
                            Some(Entry::Folder) => self.list.right(),
                            None => {}
                        }
                    }
                    KeyCode::Left => self.list.left(),
                    _ => {}
                }
            }
            Pane::Tree => {
                if let Some(delta) = crate::details::movement(key) {
                    self.tree.move_by(delta);
                } else {
                    match key.code {
                        KeyCode::Right => self.tree.right(),
                        KeyCode::Left => self.tree.left(),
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

    /// Draws the tab in `area`; only the details, in all of it, if
    /// `maximized`.
    pub fn draw(&mut self, frame: &mut Frame, area: Rect, maximized: bool) {
        if maximized {
            let size = self.details_size();
            details_pane(frame, area, &mut self.details, size, true);
            return;
        }
        let [list, tree, details] = Layout::horizontal([
            Constraint::Percentage(20),
            Constraint::Percentage(30),
            Constraint::Percentage(50),
        ])
        .areas(area);
        let block = tree_pane(
            titled("Packages", self.list.filter()),
            self.focus == Pane::List,
            self.list.sort(),
        );
        let inner = block.inner(list);
        frame.render_widget(block, list);
        draw_tree(
            frame,
            inner,
            &mut self.list,
            self.focus == Pane::List,
            self.units,
        );

        let title = match &self.package {
            Some((package, _)) => format!("{} ({} objects)", package.name, package.exports().len()),
            None => "Objects".to_string(),
        };
        let title = titled(&title, self.tree.filter());
        let block = tree_pane(title, self.focus == Pane::Tree, self.tree.sort());
        let inner = block.inner(tree);
        frame.render_widget(block, tree);
        draw_tree(
            frame,
            inner,
            &mut self.tree,
            self.focus == Pane::Tree,
            self.units,
        );

        let size = self.details_size();
        details_pane(
            frame,
            details,
            &mut self.details,
            size,
            self.focus == Pane::Details,
        );
    }

    /// The size of the native data of the object the details show.
    fn details_size(&self) -> Option<String> {
        let size = match (&self.package, self.shown.map(|n| self.tree.node(n).data)) {
            (Some((package, _)), Some(Item::Export(e))) => native_size(package, e),
            _ => None,
        };
        size.map(|size| self.units.format(size))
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

    /// Expands everything in the focused list or tree: whether the focused
    /// pane is one.
    pub fn expand_all(&mut self, data: &Data) -> bool {
        match self.focus {
            Pane::List => self.list.expand_all(),
            Pane::Tree => self.tree.expand_all(),
            Pane::Details => return false,
        }
        self.show(data);
        true
    }

    /// Sorts the focused list or tree the next way: whether it's one.
    pub fn next_sort(&mut self) -> bool {
        match self.focus {
            Pane::List => self.list.next_sort(),
            Pane::Tree => self.tree.next_sort(),
            Pane::Details => return false,
        }
        true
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
            let node = tree.add(Some(parent), label, note, Item::Export(export));
            tree.set_order(node, export + 1);
            if let Some(size) = native_size(package, export) {
                tree.set_size(node, size);
            }
            nodes[export] = Some(node);
        }
    }
    tree.set_sort(Sort::Natural);
    tree.set_expanded(root, true);
    tree
}

/// The game's package files in their folders, nested as they are on disk
/// from the game's root (or from the root of the file system, for one
/// outside it): folders first, then files, each in order of name. The
/// folders leading to a `System` folder are unfolded to start with.
pub fn package_list(data: &Data) -> Tree<Entry> {
    let mut list = Tree::default();
    let mut folders: HashMap<Vec<String>, usize> = HashMap::new();
    for (i, file) in data.files.iter().enumerate() {
        let file = lexical(file);
        let root = lexical(&data.game.root);
        let relative = file.strip_prefix(&root).unwrap_or(&file);
        let mut key: Vec<String> = Vec::new();
        let mut parent = None;
        for part in folder_names(relative) {
            key.push(part.to_lowercase());
            let node = *folders
                .entry(key.clone())
                .or_insert_with(|| list.add(parent, part.clone(), String::new(), Entry::Folder));
            parent = Some(node);
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let node = list.add(parent, name.into_owned(), String::new(), Entry::File(i));
        if let Ok(metadata) = std::fs::metadata(&data.files[i]) {
            list.set_size(node, metadata.len());
        }
    }
    // A folder's size is what's in it.
    for id in (0..list.len()).rev() {
        if list.node(id).data == Entry::Folder {
            let total = list
                .children(id)
                .iter()
                .filter_map(|&c| list.node(c).size)
                .sum();
            list.set_size(id, total);
        }
    }
    for key in folders.keys() {
        if key.last().is_some_and(|name| name == "system") {
            for depth in 1..=key.len() {
                list.set_expanded(folders[&key[..depth]], true);
            }
        }
    }
    list.refresh();
    list
}

/// A path with its `.` and `..` worked out from the names alone, as the
/// game's `Paths` (`../Textures/*.utx`) lead to files.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The names of the folders a file's path goes through, outermost first.
fn folder_names(path: &Path) -> Vec<String> {
    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    parent
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}

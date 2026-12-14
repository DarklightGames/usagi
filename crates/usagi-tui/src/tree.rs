//! A tree that can be folded and searched, whose visible rows are a list:
//! the exports of a package by their outers, and the classes by their
//! superclasses.

/// A node of a [`Tree`].
#[derive(Debug, Clone)]
pub struct Node<T> {
    /// What the row shows.
    pub label: String,
    /// Shown dimmed after the label (an export's class, a class's package).
    pub note: String,
    /// A size in bytes, shown dimmed at the right of the row.
    pub size: Option<u64>,
    pub data: T,
    /// Its place in the natural order: as the data has it.
    order: usize,
    parent: Option<usize>,
    children: Vec<usize>,
    expanded: bool,
}

/// The order a [`Tree`]'s siblings are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    /// As the data has them: packages as they're found, objects in the
    /// export table's order, classes in the index's.
    #[default]
    Natural,
    /// By name, in any case.
    Alphabetical,
    /// Largest first; those with no size last.
    Size,
}

impl Sort {
    pub fn name(self) -> &'static str {
        match self {
            Sort::Natural => "natural",
            Sort::Alphabetical => "alphabetical",
            Sort::Size => "size",
        }
    }
}

/// A row of a [`Tree`] as it's shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub node: usize,
    pub depth: usize,
    /// Whether its children are shown below it.
    pub open: bool,
}

/// What a filter does to a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keep {
    /// Shown, and folded or expanded as it's set: it matches, or it's
    /// inside one that does, or there's no filter.
    All,
    /// Shown, and open, with only its children that are shown: something
    /// inside it matches.
    Path,
    Hidden,
}

/// A tree of nodes, its rows (the nodes whose parents are all expanded, in
/// order) and which row is selected.
#[derive(Debug, Clone)]
pub struct Tree<T> {
    nodes: Vec<Node<T>>,
    roots: Vec<usize>,
    rows: Vec<Row>,
    selected: usize,
    /// The first row shown.
    pub offset: usize,
    /// The nodes [`find`](Tree::find) expanded to show what it found,
    /// which it folds again before it looks for the next.
    found_expanded: Vec<usize>,
    /// The filter, as typed: empty for none.
    filter: String,
    /// What the filter does to each node.
    keep: Vec<Keep>,
    sort: Sort,
}

impl<T> Default for Tree<T> {
    fn default() -> Self {
        Tree {
            nodes: Vec::new(),
            roots: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            offset: 0,
            found_expanded: Vec::new(),
            filter: String::new(),
            keep: Vec::new(),
            sort: Sort::Natural,
        }
    }
}

impl<T> Tree<T> {
    /// Adds a node under `parent` (a root if `None`); its index. Children
    /// stay in the order they're added.
    pub fn add(&mut self, parent: Option<usize>, label: String, note: String, data: T) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            label,
            note,
            size: None,
            data,
            order: id,
            parent,
            children: Vec::new(),
            expanded: false,
        });
        self.keep.push(Keep::All);
        match parent {
            Some(parent) => self.nodes[parent].children.push(id),
            None => self.roots.push(id),
        }
        id
    }

    /// Sets a node's place in the natural order (its index, if not set).
    pub fn set_order(&mut self, id: usize, order: usize) {
        self.nodes[id].order = order;
    }

    pub fn sort(&self) -> Sort {
        self.sort
    }

    /// Puts every node's children, and the roots, in `sort`'s order,
    /// keeping the selected node selected.
    pub fn set_sort(&mut self, sort: Sort) {
        self.sort = sort;
        match sort {
            Sort::Natural => self.sort_by_key(|node| node.order),
            Sort::Alphabetical => self.sort_by_key(|node| (node.label.to_lowercase(), node.order)),
            Sort::Size => self.sort_by_key(|node| {
                (
                    std::cmp::Reverse(node.size.map_or(0, |s| s + 1)),
                    node.order,
                )
            }),
        }
        self.refresh();
    }

    /// The next sort after this one: natural, alphabetical, then size if
    /// any node has one.
    pub fn next_sort(&mut self) {
        let next = match self.sort {
            Sort::Natural => Sort::Alphabetical,
            Sort::Alphabetical if self.nodes.iter().any(|n| n.size.is_some()) => Sort::Size,
            Sort::Alphabetical | Sort::Size => Sort::Natural,
        };
        self.set_sort(next);
    }

    /// Sorts every node's children (and the roots) by `key`.
    fn sort_by_key<K: Ord>(&mut self, mut key: impl FnMut(&Node<T>) -> K) {
        let keys: Vec<K> = self.nodes.iter().map(&mut key).collect();
        self.roots.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        for node in &mut self.nodes {
            node.children.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        }
    }

    pub fn node(&self, id: usize) -> &Node<T> {
        &self.nodes[id]
    }

    /// Sets the size a node shows at the right of its row.
    pub fn set_size(&mut self, id: usize, size: u64) {
        self.nodes[id].size = Some(size);
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn children(&self, id: usize) -> &[usize] {
        &self.nodes[id].children
    }

    pub fn has_children(&self, id: usize) -> bool {
        !self.nodes[id].children.is_empty()
    }

    /// The filter: empty for none.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Shows only the nodes whose label or note contains `filter` in any
    /// case, with what's inside them and the nodes they're inside; an empty
    /// one shows every node.
    pub fn set_filter(&mut self, filter: &str) {
        self.filter = filter.to_string();
        let query = filter.to_lowercase();
        let matches = |node: &Node<T>| {
            query.is_empty()
                || node.label.to_lowercase().contains(&query)
                || node.note.to_lowercase().contains(&query)
        };
        let order = self.order();
        // Whether it, or something inside it, matches: children first.
        let mut leads = vec![false; self.nodes.len()];
        for &node in order.iter().rev() {
            leads[node] =
                matches(&self.nodes[node]) || self.nodes[node].children.iter().any(|&c| leads[c]);
        }
        // Parents first: whether it or a parent matches.
        let mut in_match = vec![false; self.nodes.len()];
        for &node in &order {
            in_match[node] = !query.is_empty()
                && (matches(&self.nodes[node])
                    || self.nodes[node].parent.is_some_and(|p| in_match[p]));
            self.keep[node] = if query.is_empty() || in_match[node] {
                Keep::All
            } else if leads[node] {
                Keep::Path
            } else {
                Keep::Hidden
            };
        }
        self.refresh();
    }

    /// Whether a node's children are shown.
    fn is_open(&self, id: usize) -> bool {
        self.keep[id] == Keep::Path || self.nodes[id].expanded
    }

    /// The rows, once [`refresh`](Tree::refresh)ed.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The selected row's index.
    pub fn selected_row(&self) -> usize {
        self.selected
    }

    /// The selected node.
    pub fn selected(&self) -> Option<usize> {
        self.rows.get(self.selected).map(|row| row.node)
    }

    /// Works the rows out again, keeping the selected node selected if it's
    /// still shown.
    pub fn refresh(&mut self) {
        let selected = self.selected();
        self.rows.clear();
        let shown = |keep: &[Keep], node: usize| keep[node] != Keep::Hidden;
        let mut stack: Vec<(usize, usize)> = self
            .roots
            .iter()
            .rev()
            .filter(|&&r| shown(&self.keep, r))
            .map(|&r| (r, 0))
            .collect();
        while let Some((node, depth)) = stack.pop() {
            let open = self.is_open(node) && self.has_children(node);
            self.rows.push(Row { node, depth, open });
            if open {
                stack.extend(
                    self.nodes[node]
                        .children
                        .iter()
                        .rev()
                        .filter(|&&c| shown(&self.keep, c))
                        .map(|&c| (c, depth + 1)),
                );
            }
        }
        self.selected = selected
            .and_then(|node| self.rows.iter().position(|row| row.node == node))
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
    }

    /// Expands or folds a node. Once a node is expanded or folded by hand,
    /// what [`find`](Tree::find) expanded stays so.
    pub fn set_expanded(&mut self, id: usize, expanded: bool) {
        self.found_expanded.clear();
        self.nodes[id].expanded = expanded;
        self.refresh();
    }

    /// Moves the selection by `delta` rows, stopping at either end.
    pub fn move_by(&mut self, delta: isize) {
        let last = self.rows.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    /// Selects a node, expanding its parents to show it. A node the filter
    /// hides isn't selected.
    pub fn select(&mut self, id: usize) {
        if self.keep[id] == Keep::Hidden {
            return;
        }
        let mut parent = self.nodes[id].parent;
        while let Some(p) = parent {
            self.nodes[p].expanded = true;
            parent = self.nodes[p].parent;
        }
        self.refresh();
        if let Some(row) = self.rows.iter().position(|row| row.node == id) {
            self.selected = row;
        }
    }

    /// Right: expands the selected node, or if it is already, moves to its
    /// first child.
    pub fn right(&mut self) {
        let Some(id) = self.selected() else { return };
        if !self.has_children(id) {
            return;
        }
        if self.is_open(id) {
            self.move_by(1);
        } else {
            self.set_expanded(id, true);
        }
    }

    /// Left: folds the selected node, or if it is already (or has no
    /// children, or is held open by the filter), moves to its parent.
    pub fn left(&mut self) {
        let Some(id) = self.selected() else { return };
        if self.keep[id] == Keep::All && self.nodes[id].expanded {
            self.set_expanded(id, false);
        } else if let Some(parent) = self.nodes[id].parent {
            self.select(parent);
        }
    }

    /// Expands every node, keeping the selected one selected.
    pub fn expand_all(&mut self) {
        self.found_expanded.clear();
        for node in &mut self.nodes {
            node.expanded = true;
        }
        self.refresh();
    }

    /// Expands or folds the selected node.
    pub fn toggle(&mut self) {
        if let Some(id) = self.selected()
            && self.has_children(id)
            && self.keep[id] == Keep::All
        {
            let expanded = self.nodes[id].expanded;
            self.set_expanded(id, !expanded);
        }
    }

    /// The nodes in the order they're shown when everything is expanded.
    fn order(&self) -> Vec<usize> {
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(node) = stack.pop() {
            order.push(node);
            stack.extend(self.nodes[node].children.iter().rev());
        }
        order
    }

    /// Selects the next node after the selected one, in the order they're
    /// shown when everything is expanded and wrapping round, whose label is
    /// `query` in any case; or failing that, starts with it; or failing
    /// that, contains it. Expands its parents to show it. With `here`,
    /// the selected node itself counts. Whether one was found.
    pub fn find(&mut self, query: &str, here: bool) -> bool {
        if query.is_empty() {
            return false;
        }
        let query = query.to_lowercase();
        let mut order = self.order();
        order.retain(|&node| self.keep[node] != Keep::Hidden);
        let start = self
            .selected()
            .and_then(|node| order.iter().position(|&n| n == node))
            .map_or(0, |i| if here { i } else { i + 1 });
        // The nearest exact match, else the nearest that starts with it,
        // else the nearest that has it anywhere.
        let wrapped = || (0..order.len()).map(|k| order[(start + k) % order.len()]);
        let label = |node: usize| self.nodes[node].label.to_lowercase();
        let found = wrapped()
            .find(|&node| label(node) == query)
            .or_else(|| wrapped().find(|&node| label(node).starts_with(&query)))
            .or_else(|| wrapped().find(|&node| label(node).contains(&query)));
        let Some(node) = found else {
            return false;
        };
        for id in std::mem::take(&mut self.found_expanded) {
            self.nodes[id].expanded = false;
        }
        let mut parent = self.nodes[node].parent;
        while let Some(p) = parent {
            if !self.nodes[p].expanded {
                self.found_expanded.push(p);
            }
            parent = self.nodes[p].parent;
        }
        let found_expanded = std::mem::take(&mut self.found_expanded);
        self.select(node);
        self.found_expanded = found_expanded;
        true
    }

    /// Keeps the selected row within `height` rows from `offset`.
    pub fn scroll_into_view(&mut self, height: usize) {
        self.offset = scroll(self.offset, self.selected, height);
    }
}

/// The first row to show so that `selected` is among the `height` shown
/// from it, moving `offset` as little as it takes.
pub fn scroll(offset: usize, selected: usize, height: usize) -> usize {
    if height == 0 {
        offset
    } else if selected < offset {
        selected
    } else if selected >= offset + height {
        selected + 1 - height
    } else {
        offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a (b (d), c), e
    fn sample() -> Tree<()> {
        let mut tree = Tree::default();
        let a = tree.add(None, "a".into(), String::new(), ());
        let b = tree.add(Some(a), "b".into(), String::new(), ());
        tree.add(Some(a), "c".into(), String::new(), ());
        tree.add(Some(b), "Deep".into(), String::new(), ());
        tree.add(None, "e".into(), String::new(), ());
        tree.refresh();
        tree
    }

    fn labels(tree: &Tree<()>) -> Vec<&str> {
        tree.rows()
            .iter()
            .map(|row| tree.node(row.node).label.as_str())
            .collect()
    }

    #[test]
    fn rows_follow_what_is_expanded() {
        let mut tree = sample();
        assert_eq!(labels(&tree), ["a", "e"]);
        tree.right();
        assert_eq!(labels(&tree), ["a", "b", "c", "e"]);
        // Right again moves into it; then left goes back to the parent.
        tree.right();
        assert_eq!(tree.selected(), Some(1));
        tree.left();
        assert_eq!(tree.selected(), Some(0));
        tree.left();
        assert_eq!(labels(&tree), ["a", "e"]);
        tree.toggle();
        assert_eq!(labels(&tree), ["a", "b", "c", "e"]);
    }

    #[test]
    fn finding_expands_and_wraps() {
        let mut tree = sample();
        let selected = |tree: &Tree<()>| tree.node(tree.selected().unwrap()).label.clone();
        // Part of a name, anywhere: its parents are expanded to show it.
        assert!(tree.find("ee", false));
        assert_eq!(selected(&tree), "Deep");
        assert_eq!(labels(&tree), ["a", "b", "Deep", "c", "e"]);
        // A whole name before one that starts with it, and that before
        // one that has it anywhere.
        tree.add(None, "eel".into(), String::new(), ());
        tree.refresh();
        tree.select(0);
        assert!(tree.find("E", false));
        assert_eq!(selected(&tree), "e");
        assert!(tree.find("e", false));
        assert_eq!(selected(&tree), "e");
        assert!(tree.find("ee", false));
        assert_eq!(selected(&tree), "eel");
        // Round from the end; and the selected node itself, with `here`.
        assert!(tree.find("ee", false));
        assert_eq!(selected(&tree), "eel");
        assert!(tree.find("deep", false));
        assert_eq!(selected(&tree), "Deep");
        assert!(tree.find("Deep", true));
        assert_eq!(selected(&tree), "Deep");
        assert!(!tree.find("nothing", false));
        assert!(!tree.find("", false));
    }

    #[test]
    fn finding_folds_what_it_expanded() {
        let mut tree = sample();
        assert!(tree.find("Deep", false));
        assert_eq!(labels(&tree), ["a", "b", "Deep", "c", "e"]);
        // The next match is outside: what was expanded for "Deep" folds.
        assert!(tree.find("e", true));
        assert_eq!(labels(&tree), ["a", "e"]);
        // Unless something was expanded or folded by hand meanwhile.
        assert!(tree.find("Deep", false));
        tree.set_expanded(4, false);
        assert!(tree.find("e", true));
        assert_eq!(labels(&tree), ["a", "b", "Deep", "c", "e"]);
    }

    #[test]
    fn filtering() {
        let mut tree = sample();
        // A match deep inside: the nodes it's in, open, and nothing else.
        tree.set_filter("DEE");
        assert_eq!(tree.filter(), "DEE");
        assert_eq!(labels(&tree), ["a", "b", "Deep"]);
        assert!(tree.rows()[0].open);
        // Left from a node held open moves to its parent; it can't fold.
        tree.select(1);
        tree.left();
        assert_eq!(tree.selected(), Some(0));
        tree.toggle();
        assert_eq!(labels(&tree), ["a", "b", "Deep"]);
        // A matching node keeps what's inside it, folded as it was.
        tree.set_filter("b");
        assert_eq!(labels(&tree), ["a", "b"]);
        tree.select(1);
        tree.right();
        assert_eq!(labels(&tree), ["a", "b", "Deep"]);
        // Finding looks only at what the filter shows: "e" (a root) is
        // hidden, so it finds "Deep".
        assert!(tree.find("e", false));
        assert_eq!(tree.node(tree.selected().unwrap()).label, "Deep");
        // Hidden nodes can't be selected.
        tree.select(4);
        assert_ne!(tree.selected(), Some(4));
        // Notes match too.
        let mut noted = Tree::default();
        noted.add(None, "Stone".into(), "Texture".into(), ());
        noted.add(None, "Hit".into(), "Sound".into(), ());
        noted.refresh();
        noted.set_filter("texture");
        assert_eq!(noted.rows().len(), 1);
        // No filter: everything, as it was.
        tree.set_filter("");
        assert_eq!(labels(&tree), ["a", "b", "Deep", "c", "e"]);
        tree.set_filter("nothing");
        assert!(tree.rows().is_empty());
        assert_eq!(tree.selected(), None);
    }

    #[test]
    fn expanding_everything() {
        let mut tree = sample();
        tree.select(4);
        tree.expand_all();
        assert_eq!(labels(&tree), ["a", "b", "Deep", "c", "e"]);
        assert_eq!(tree.node(tree.selected().unwrap()).label, "e");
    }

    #[test]
    fn sorting() {
        let mut tree = sample();
        // Natural: by order, as it's set.
        tree.set_order(0, 9);
        tree.set_sort(Sort::Natural);
        assert_eq!(labels(&tree), ["e", "a"]);
        assert_eq!(tree.sort().name(), "natural");
        // Alphabetical, in any case; then size, with no size last.
        tree.set_expanded(0, true);
        tree.set_expanded(1, true);
        tree.next_sort();
        assert_eq!(tree.sort(), Sort::Alphabetical);
        assert_eq!(labels(&tree), ["a", "b", "Deep", "c", "e"]);
        // No sizes: size is skipped.
        tree.next_sort();
        assert_eq!(tree.sort(), Sort::Natural);
        tree.set_size(2, 5);
        tree.set_size(4, 10);
        tree.set_size(1, 0);
        tree.next_sort();
        tree.next_sort();
        assert_eq!(tree.sort().name(), "size");
        assert_eq!(labels(&tree), ["e", "a", "c", "b", "Deep"]);
        assert_eq!(Sort::Alphabetical.name(), "alphabetical");
        tree.next_sort();
        assert_eq!(tree.sort(), Sort::Natural);
    }

    #[test]
    fn moving() {
        let mut tree = sample();
        tree.move_by(-5);
        assert_eq!(tree.selected_row(), 0);
        tree.move_by(5);
        assert_eq!(tree.selected_row(), 1);
    }

    #[test]
    fn scrolling() {
        assert_eq!(scroll(0, 3, 10), 0);
        assert_eq!(scroll(5, 3, 10), 3);
        assert_eq!(scroll(0, 12, 10), 3);
        assert_eq!(scroll(4, 12, 0), 4);
    }
}

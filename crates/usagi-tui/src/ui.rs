//! Styles and widgets the panes share.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};

use crate::tree::Tree;

pub const DIM: Style = Style::new().fg(Color::DarkGray);
pub const HEADING: Style = Style::new().add_modifier(Modifier::BOLD);
pub const SELECTED: Style = Style::new().add_modifier(Modifier::REVERSED);
/// The selection in a pane that doesn't have the focus.
pub const SELECTED_UNFOCUSED: Style = Style::new().add_modifier(Modifier::UNDERLINED);

/// A pane's border and title; brighter when it has the focus.
pub fn pane(title: impl Into<Line<'static>>, focused: bool) -> Block<'static> {
    let block = Block::bordered().title(title);
    if focused {
        block
            .border_type(BorderType::Thick)
            .border_style(Style::new().fg(Color::Cyan))
    } else {
        block.border_style(DIM)
    }
}

/// A pane's title, with its filter if it has one.
pub fn titled(title: &str, filter: &str) -> String {
    if filter.is_empty() {
        format!(" {} ", title)
    } else {
        format!(" {} [filter: {}] ", title, filter)
    }
}

/// Draws a tree's rows that fit in `area`, keeping the selected one in view.
pub fn draw_tree<T>(frame: &mut Frame, area: Rect, tree: &mut Tree<T>, focused: bool) {
    let height = area.height as usize;
    tree.scroll_into_view(height);
    let selected = tree.selected_row();
    let lines: Vec<Line> = tree
        .rows()
        .iter()
        .enumerate()
        .skip(tree.offset)
        .take(height)
        .map(|(i, row)| {
            let node = tree.node(row.node);
            let marker = if !tree.has_children(row.node) {
                "  "
            } else if row.open {
                "▾ "
            } else {
                "▸ "
            };
            let mut spans = vec![
                Span::raw("  ".repeat(row.depth)),
                Span::raw(marker),
                Span::raw(node.label.clone()),
            ];
            if !node.note.is_empty() {
                spans.push(Span::styled(format!("  {}", node.note), DIM));
            }
            let line = Line::from(spans);
            match (i == selected, focused) {
                (true, true) => line.style(SELECTED),
                (true, false) => line.style(SELECTED_UNFOCUSED),
                _ => line,
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

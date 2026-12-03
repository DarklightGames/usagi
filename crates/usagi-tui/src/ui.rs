//! Styles and widgets the panes share.

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};

use crate::details::Details;
use crate::tree::{Sort, Tree};

pub const DIM: Style = Style::new().fg(Color::DarkGray);
pub const HEADING: Style = Style::new().add_modifier(Modifier::BOLD);
pub const SELECTED: Style = Style::new().add_modifier(Modifier::REVERSED);
/// The selection in a pane that doesn't have the focus.
/// The part of a name that matches a pane's filter.
pub const MATCH: Style = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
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

/// The details pane, titled with what it shows, and `size` at the right of
/// its first line.
pub fn details_pane(
    frame: &mut Frame,
    area: Rect,
    details: &mut Details,
    size: Option<String>,
    focused: bool,
) {
    let title = details.title().unwrap_or_else(|| "Details".to_string());
    let block = pane(format!(" {} ", title), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    details.draw(frame, inner);
    if let Some(size) = size {
        let width = (size.len() as u16 + 1).min(inner.width);
        let corner = Rect::new(inner.right() - width, inner.y, width, inner.height.min(1));
        frame.render_widget(
            Paragraph::new(size).style(DIM).alignment(Alignment::Right),
            corner,
        );
    }
}

/// A tree's pane: [`pane`], with its sort and the key that changes it in
/// the bottom border.
pub fn tree_pane(title: impl Into<Line<'static>>, focused: bool, sort: Sort) -> Block<'static> {
    pane(title, focused)
        .title_bottom(Line::from(format!(" s sort: {} ", sort.name())).right_aligned())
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
pub fn draw_tree<T>(
    frame: &mut Frame,
    area: Rect,
    tree: &mut Tree<T>,
    focused: bool,
    units: Units,
) {
    let height = area.height as usize;
    tree.scroll_into_view(height);
    let selected = tree.selected_row();
    let filter = tree.filter().to_string();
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
            let mut spans = vec![Span::raw("  ".repeat(row.depth)), Span::raw(marker)];
            spans.extend(highlighted(&node.label, &filter, Style::new()));
            if !node.note.is_empty() {
                spans.push(Span::styled("  ", DIM));
                spans.extend(highlighted(&node.note, &filter, DIM));
            }
            if let Some(size) = node.size {
                let aside = units.format(size);
                // The size stays in view: what's before it is cut short.
                let width = area.width as usize;
                let room = width.saturating_sub(aside.len() + 1);
                spans = clipped(spans, room);
                let used: usize = spans.iter().map(|span| span.width()).sum();
                spans.push(Span::raw(
                    " ".repeat(width.saturating_sub(used + aside.len())),
                ));
                spans.push(Span::styled(aside, DIM));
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

/// `spans` cut to `width` characters.
fn clipped(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let mut left = width;
    let mut out = Vec::new();
    for span in spans {
        if left == 0 {
            break;
        }
        let count = span.content.chars().count();
        if count <= left {
            left -= count;
            out.push(span);
        } else {
            let text: String = span.content.chars().take(left).collect();
            out.push(Span::styled(text, span.style));
            left = 0;
        }
    }
    out
}

/// How sizes are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Units {
    /// In binary units, to a tenth: `527 B`, `12.4 KiB`, `3.0 MiB`.
    #[default]
    Binary,
    /// Exactly, in bytes: `12,698 B`.
    Bytes,
}

impl Units {
    pub fn format(self, n: u64) -> String {
        match self {
            Units::Binary => binary(n),
            Units::Bytes => bytes(n),
        }
    }
}

/// A number of bytes in binary units, to a tenth: `12.4 KiB`.
pub fn binary(n: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if n < 1024 {
        return format!("{} B", n);
    }
    let mut value = n as f64 / 1024.0;
    let mut unit = 0;
    // Rounded to a tenth, 1024 of a unit is one of the next.
    while value >= 1023.95 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{:.1} {}", value, UNITS[unit])
}

/// A number of bytes, exactly, with its thousands separated: `12,698 B`.
pub fn bytes(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out + " B"
}

/// `text` in `style`, with every part of it that is `query` in any case in
/// [`MATCH`].
pub fn highlighted(text: &str, query: &str, style: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut rest = 0;
    if !query.is_empty() {
        let lower = text.to_lowercase();
        let query = query.to_lowercase();
        // Lowercasing can change a text's length: then nothing is marked.
        if lower.len() == text.len() {
            let mut from = 0;
            while let Some(at) = lower[from..].find(&query) {
                let start = from + at;
                let end = start + query.len();
                if start > rest {
                    spans.push(Span::styled(text[rest..start].to_string(), style));
                }
                spans.push(Span::styled(text[start..end].to_string(), MATCH));
                rest = end;
                from = end;
            }
        }
    }
    if rest < text.len() || spans.is_empty() {
        spans.push(Span::styled(text[rest..].to_string(), style));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(text: &str, query: &str) -> Vec<(String, bool)> {
        highlighted(text, query, DIM)
            .into_iter()
            .map(|span| (span.content.into_owned(), span.style == MATCH))
            .collect()
    }

    #[test]
    fn clipping() {
        let spans = vec![Span::raw("abc"), Span::styled("def", DIM)];
        let text = |spans: Vec<Span>| {
            spans
                .iter()
                .map(|s| s.content.to_string())
                .collect::<String>()
        };
        assert_eq!(text(clipped(spans.clone(), 10)), "abcdef");
        assert_eq!(text(clipped(spans.clone(), 4)), "abcd");
        assert_eq!(text(clipped(spans.clone(), 3)), "abc");
        assert_eq!(text(clipped(spans, 0)), "");
    }

    #[test]
    fn binary_units() {
        assert_eq!(binary(0), "0 B");
        assert_eq!(binary(1023), "1023 B");
        assert_eq!(binary(1024), "1.0 KiB");
        assert_eq!(binary(12_698), "12.4 KiB");
        assert_eq!(binary(1024 * 1024 - 1), "1.0 MiB");
        assert_eq!(binary(3 * 1024 * 1024), "3.0 MiB");
        assert_eq!(binary(5 << 30), "5.0 GiB");
        assert_eq!(binary(u64::MAX), "16777216.0 TiB");
        assert_eq!(Units::default().format(2048), "2.0 KiB");
        assert_eq!(Units::Bytes.format(2048), "2,048 B");
    }

    #[test]
    fn byte_counts() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1000), "1,000 B");
        assert_eq!(bytes(12_698_123), "12,698,123 B");
    }

    #[test]
    fn highlighting() {
        let s = |text: &str, hit| (text.to_string(), hit);
        assert_eq!(marked("Light", ""), [s("Light", false)]);
        assert_eq!(marked("Light", "x"), [s("Light", false)]);
        assert_eq!(
            marked("PawnLighting", "LIGHT"),
            [s("Pawn", false), s("Light", true), s("ing", false)]
        );
        assert_eq!(marked("abab", "ab"), [s("ab", true), s("ab", true)]);
        // A text whose length changes when lowercased isn't marked.
        assert_eq!(marked("İx", "x"), [s("İx", false)]);
    }
}

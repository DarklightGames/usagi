//! The colours, each with one meaning on every screen.

use ratatui::style::{Color, Modifier, Style};

/// Ours: its changes, counts and choices.
pub const OURS: Color = Color::Rgb(0x61, 0xaf, 0xef);
/// Theirs.
pub const THEIRS: Color = Color::Rgb(0xe5, 0xa5, 0x50);
/// A conflict, or a broken reference.
pub const BAD: Color = Color::Rgb(0xe0, 0x6c, 0x75);
/// Resolved, or merged automatically.
pub const OK: Color = Color::Rgb(0x98, 0xc3, 0x79);
/// Needs attention: a rebuild, a download.
pub const WARN: Color = Color::Rgb(0xe5, 0xc0, 0x7b);
/// Unchanged, ignored, labels.
pub const DIM: Color = Color::Rgb(0x7f, 0x84, 0x8e);
/// Keys to press, and the border of the pane with the focus.
pub const KEY: Color = Color::Rgb(0x56, 0xb6, 0xc2);
/// The row under the cursor.
pub const CURSOR_BG: Color = Color::Rgb(0x2f, 0x38, 0x46);

pub fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

pub fn bold(color: Color) -> Style {
    Style::new().fg(color).add_modifier(Modifier::BOLD)
}

pub fn dim() -> Style {
    fg(DIM)
}

pub fn key() -> Style {
    bold(KEY)
}

pub fn side(side: crate::Side) -> Color {
    match side {
        crate::Side::Ours => OURS,
        crate::Side::Theirs => THEIRS,
    }
}

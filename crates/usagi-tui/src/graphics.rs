//! How images are drawn: with the terminal's graphics protocol where it has
//! one (Kitty, Sixel or iTerm2), or with half-block characters.
//!
//! The terminal is recognised by its environment rather than asked: asking
//! means reading its answer from standard input, and a terminal that never
//! answers (tmux, often) leaves the reader waiting there, taking the first
//! key pressed.

use ratatui_image::FontSize;
use ratatui_image::picker::{Picker, ProtocolType};

/// Which way to draw images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Graphics {
    /// The terminal's own, if it's recognised; half-blocks otherwise.
    #[default]
    Auto,
    Kitty,
    Sixel,
    Iterm2,
    /// Two pixels a character, with `▀` and colours: any terminal.
    Halfblocks,
}

/// The protocol a terminal has, from its environment variables (`env`
/// gives a variable's value). Half-blocks inside tmux, which passes
/// graphics through only when it's set up to.
pub fn detect(env: impl Fn(&str) -> Option<String>) -> ProtocolType {
    let set = |name: &str| env(name).is_some_and(|v| !v.is_empty());
    let term = env("TERM").unwrap_or_default().to_lowercase();
    let program = env("TERM_PROGRAM").unwrap_or_default().to_lowercase();
    if set("TMUX") || term.starts_with("tmux") || term.starts_with("screen") {
        ProtocolType::Halfblocks
    } else if set("KONSOLE_VERSION") {
        // Konsole's Kitty graphics don't do Unicode placeholders, which
        // ratatui-image draws with, and its Sixel is unreliable (as
        // ratatui-image's own detection finds).
        ProtocolType::Halfblocks
    } else if set("KITTY_WINDOW_ID")
        || term.contains("kitty")
        || term.contains("ghostty")
        || program == "ghostty"
    {
        ProtocolType::Kitty
    } else if program == "iterm.app" || set("WEZTERM_EXECUTABLE") {
        ProtocolType::Iterm2
    } else if ["foot", "mlterm", "contour"]
        .iter()
        .any(|name| term.contains(name))
    {
        ProtocolType::Sixel
    } else {
        ProtocolType::Halfblocks
    }
}

/// Deletes every Kitty graphics image and placement the terminal has, and
/// frees their data (`a=d,d=A`). A terminal without Kitty graphics ignores
/// it.
pub fn delete_images(out: &mut impl std::io::Write) -> std::io::Result<()> {
    out.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\")?;
    out.flush()
}

/// The size of a character cell in pixels, from the terminal's size in
/// pixels and in cells; `None` if the terminal doesn't say.
pub fn font_size(columns: u16, rows: u16, width: u16, height: u16) -> Option<FontSize> {
    if columns == 0 || rows == 0 || width == 0 || height == 0 {
        return None;
    }
    Some(FontSize::new(width / columns, height / rows))
}

/// The picker for `choice`. A graphics protocol needs the cell size in
/// pixels; a terminal that doesn't give it gets half-blocks.
pub fn picker(choice: Graphics) -> Picker {
    let protocol = match choice {
        Graphics::Auto => detect(|name| std::env::var(name).ok()),
        Graphics::Kitty => ProtocolType::Kitty,
        Graphics::Sixel => ProtocolType::Sixel,
        Graphics::Iterm2 => ProtocolType::Iterm2,
        Graphics::Halfblocks => ProtocolType::Halfblocks,
    };
    let size = crossterm::terminal::window_size()
        .ok()
        .and_then(|s| font_size(s.columns, s.rows, s.width, s.height));
    match (protocol, size) {
        (ProtocolType::Halfblocks, _) | (_, None) => Picker::halfblocks(),
        (protocol, Some(size)) => {
            // Deprecated in favour of asking the terminal, which is what
            // this avoids (see above).
            #[allow(deprecated)]
            let mut picker = Picker::from_fontsize(size);
            picker.set_protocol_type(protocol);
            picker
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect_with(vars: &[(&str, &str)]) -> ProtocolType {
        detect(|name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn terminals() {
        assert_eq!(
            detect_with(&[("KITTY_WINDOW_ID", "1")]),
            ProtocolType::Kitty
        );
        assert_eq!(detect_with(&[("TERM", "xterm-kitty")]), ProtocolType::Kitty);
        assert_eq!(
            detect_with(&[("KONSOLE_VERSION", "250800")]),
            ProtocolType::Halfblocks
        );
        assert_eq!(
            detect_with(&[("WEZTERM_EXECUTABLE", "/usr/bin/wezterm")]),
            ProtocolType::Iterm2
        );
        assert_eq!(
            detect_with(&[("TERM_PROGRAM", "ghostty")]),
            ProtocolType::Kitty
        );
        assert_eq!(
            detect_with(&[("TERM_PROGRAM", "iTerm.app")]),
            ProtocolType::Iterm2
        );
        assert_eq!(detect_with(&[("TERM", "foot")]), ProtocolType::Sixel);
        assert_eq!(
            detect_with(&[("TERM", "xterm-256color")]),
            ProtocolType::Halfblocks
        );
        assert_eq!(detect_with(&[]), ProtocolType::Halfblocks);
        // Inside tmux, whatever is outside it.
        assert_eq!(
            detect_with(&[("TMUX", "/tmp/tmux"), ("KITTY_WINDOW_ID", "1")]),
            ProtocolType::Halfblocks
        );
        assert_eq!(
            detect_with(&[("TERM", "screen-256color")]),
            ProtocolType::Halfblocks
        );
        // An empty variable isn't set.
        assert_eq!(
            detect_with(&[("KONSOLE_VERSION", "")]),
            ProtocolType::Halfblocks
        );
    }

    #[test]
    fn font_sizes() {
        let size = |c, r, w, h| font_size(c, r, w, h).map(|s| (s.width, s.height));
        assert_eq!(size(100, 50, 1000, 1000), Some((10, 20)));
        assert_eq!(size(100, 50, 0, 0), None);
        assert_eq!(size(0, 0, 1000, 1000), None);
    }

    #[test]
    fn deleting_images() {
        let mut out = Vec::new();
        delete_images(&mut out).unwrap();
        assert_eq!(out, b"\x1b_Ga=d,d=A,q=2\x1b\\");
    }

    #[test]
    fn halfblocks_when_asked() {
        assert_eq!(
            picker(Graphics::Halfblocks).protocol_type(),
            ProtocolType::Halfblocks
        );
    }
}

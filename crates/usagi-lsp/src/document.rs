//! An open document's text, kept up to date from the editor's changes, and
//! conversions between byte offsets and LSP positions.
//!
//! LSP positions count lines from 0 and columns in UTF-16 code units, the
//! only position encoding every client supports. A line ends at `\n`, `\r\n`
//! or a lone `\r`, as the protocol defines it.

use lsp_types::{Position, Range, TextDocumentContentChangeEvent};

use crate::edits::Edits;

pub struct Document {
    pub text: String,
    pub version: i32,
    /// The byte offset where each line starts.
    lines: Vec<usize>,
}

impl Document {
    pub fn new(text: String, version: i32) -> Self {
        let lines = line_starts(&text);
        Document {
            text,
            version,
            lines,
        }
    }

    /// Applies the editor's changes, in order, and takes its new version.
    /// Records each in `edits`: the bytes it replaced, in the text as it was
    /// then, and how long the new text is.
    pub fn apply(
        &mut self,
        changes: Vec<TextDocumentContentChangeEvent>,
        version: i32,
        edits: &mut Edits,
    ) {
        for change in changes {
            let replaced = match change.range {
                Some(range) => {
                    let start = self.offset(range.start);
                    start..self.offset(range.end).max(start)
                }
                None => 0..self.text.len(),
            };
            edits.push(replaced.clone(), change.text.len());
            self.text.replace_range(replaced, &change.text);
            self.lines = line_starts(&self.text);
        }
        self.version = version;
    }

    /// The byte offset of `position`. A column past the end of its line is
    /// the line's end, and a line past the last is the end of the text.
    pub fn offset(&self, position: Position) -> usize {
        let Some(&start) = self.lines.get(position.line as usize) else {
            return self.text.len();
        };
        let line = &self.text[start..self.line_end(position.line as usize)];
        let mut units = 0;
        for (i, c) in line.char_indices() {
            if units >= position.character as usize {
                return start + i;
            }
            units += c.len_utf16();
        }
        start + line.len()
    }

    /// The position of the byte offset `offset`, which is clamped to the text
    /// and moved back to the start of the character it falls in.
    pub fn position(&self, offset: usize) -> Position {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        let line = self.lines.partition_point(|&start| start <= offset) - 1;
        let character = self.text[self.lines[line]..offset]
            .chars()
            .map(char::len_utf16)
            .sum::<usize>();
        Position::new(line as u32, character as u32)
    }

    pub fn range(&self, span: std::ops::Range<usize>) -> Range {
        Range::new(self.position(span.start), self.position(span.end))
    }

    /// The range of the whole text.
    pub fn full_range(&self) -> Range {
        self.range(0..self.text.len())
    }

    /// Where line `line` ends, before its line break.
    fn line_end(&self, line: usize) -> usize {
        let end = self.lines.get(line + 1).copied().unwrap_or(self.text.len());
        let content = &self.text[self.lines[line]..end];
        let content = content.strip_suffix('\n').unwrap_or(content);
        let content = content.strip_suffix('\r').unwrap_or(content);
        self.lines[line] + content.len()
    }
}

/// The byte offset where each line of `text` starts.
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut lines = vec![0];
    for (i, &b) in bytes.iter().enumerate() {
        let breaks = b == b'\n' || (b == b'\r' && bytes.get(i + 1) != Some(&b'\n'));
        if breaks {
            lines.push(i + 1);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Document {
        /// Applies `changes`, checking the edits it records against the
        /// text before and after.
        fn apply_all(&mut self, changes: Vec<TextDocumentContentChangeEvent>, version: i32) {
            let before = self.text.clone();
            let mut edits = Edits::default();
            self.apply(changes, version, &mut edits);
            // What's left of the text before is where the edits say.
            for (i, c) in before.char_indices() {
                if let Some(now) = edits.forward(i) {
                    assert_eq!(self.text[now..].chars().next(), Some(c));
                }
            }
        }
    }

    fn change(
        range: Option<((u32, u32), (u32, u32))>,
        text: &str,
    ) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range: range.map(|((l1, c1), (l2, c2))| {
                Range::new(Position::new(l1, c1), Position::new(l2, c2))
            }),
            range_length: None,
            text: text.to_string(),
        }
    }

    #[test]
    fn positions_count_utf16_units() {
        // 'é' is 2 bytes and 1 unit; '𝄞' is 4 bytes and 2 units.
        let doc = Document::new("aé𝄞b\nc".to_string(), 1);
        assert_eq!(doc.position(0), Position::new(0, 0));
        assert_eq!(doc.position(1), Position::new(0, 1));
        assert_eq!(doc.position(3), Position::new(0, 2));
        assert_eq!(doc.position(7), Position::new(0, 4));
        assert_eq!(doc.position(9), Position::new(1, 0));
        assert_eq!(doc.offset(Position::new(0, 4)), 7);
        assert_eq!(doc.offset(Position::new(1, 1)), 10);
    }

    #[test]
    fn offsets_inside_a_character_move_back() {
        let doc = Document::new("𝄞".to_string(), 1);
        assert_eq!(doc.position(2), Position::new(0, 0));
        assert_eq!(doc.position(99), Position::new(0, 2));
    }

    #[test]
    fn positions_past_the_end_are_clamped() {
        let doc = Document::new("ab\r\ncd".to_string(), 1);
        assert_eq!(doc.offset(Position::new(0, 9)), 2);
        assert_eq!(doc.offset(Position::new(5, 0)), 6);
        assert_eq!(doc.offset(Position::new(1, 9)), 6);
    }

    #[test]
    fn every_line_break_starts_a_line() {
        let doc = Document::new("a\r\nb\rc\nd".to_string(), 1);
        assert_eq!(doc.position(3), Position::new(1, 0));
        assert_eq!(doc.position(5), Position::new(2, 0));
        assert_eq!(doc.position(7), Position::new(3, 0));
        // The end of a line is before its break, whichever it is.
        assert_eq!(doc.offset(Position::new(0, 5)), 1);
        assert_eq!(doc.offset(Position::new(1, 5)), 4);
        assert_eq!(doc.offset(Position::new(2, 5)), 6);
        assert_eq!(doc.full_range().end, Position::new(3, 1));
    }

    #[test]
    fn changes_apply_in_order() {
        let mut doc = Document::new("class A;\n".to_string(), 1);
        doc.apply_all(
            vec![
                change(Some(((0, 6), (0, 7))), "Bé"),
                change(Some(((1, 0), (1, 0))), "var int X;\n"),
                change(Some(((0, 7), (0, 8))), ""),
            ],
            2,
        );
        assert_eq!(doc.text, "class B;\nvar int X;\n");
        assert_eq!(doc.version, 2);
        assert_eq!(doc.position(doc.text.len()), Position::new(2, 0));
    }

    #[test]
    fn a_change_without_a_range_replaces_the_text() {
        let mut doc = Document::new("old".to_string(), 1);
        doc.apply_all(vec![change(None, "new\ntext")], 3);
        assert_eq!(doc.text, "new\ntext");
        assert_eq!(doc.position(8), Position::new(1, 4));
    }

    #[test]
    fn a_reversed_range_deletes_nothing() {
        let mut doc = Document::new("abc".to_string(), 1);
        doc.apply_all(vec![change(Some(((0, 2), (0, 1))), "X")], 2);
        assert_eq!(doc.text, "abXc");
    }
}

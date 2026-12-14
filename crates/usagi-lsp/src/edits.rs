//! The edits made to a document since its last tree, to move offsets in the
//! text the tree is of to the text as it is now, and back.
//!
//! A tree is kept while the text doesn't parse (see `docs/LANGUAGE_SERVER.md`),
//! but its spans are offsets in the text it was parsed from. Every change
//! moves the text after it, so a span found in the tree has to be moved by
//! each edit since, in order, and an offset in the text as it is now moved
//! back before it's looked up in the tree. What an edit replaced is gone:
//! an offset in it has no place in the other text.

use std::ops::Range;

/// One change: `old` bytes of the text as it was replaced by `new_len`
/// bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edit {
    start: usize,
    old_end: usize,
    new_len: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edits {
    /// In the order they were made, each in the text as it was then.
    edits: Vec<Edit>,
}

impl Edits {
    /// Whether the text is as the tree has it.
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Records that `old` (bytes of the text as it is) was replaced by
    /// `new_len` bytes.
    pub fn push(&mut self, old: Range<usize>, new_len: usize) {
        self.edits.push(Edit {
            start: old.start,
            old_end: old.end,
            new_len,
        });
    }

    /// Where the character at `offset`, in the text before the edits, is
    /// now: `None` if an edit replaced it. Text inserted where it is goes
    /// before it.
    #[cfg(test)]
    pub fn forward(&self, offset: usize) -> Option<usize> {
        self.edits.iter().try_fold(offset, |offset, edit| {
            if offset < edit.start {
                Some(offset)
            } else if offset >= edit.old_end {
                Some(offset - (edit.old_end - edit.start) + edit.new_len)
            } else {
                None
            }
        })
    }

    /// Where the character at `offset`, in the text as it is now, was
    /// before the edits: `None` if an edit inserted it.
    pub fn backward(&self, offset: usize) -> Option<usize> {
        self.edits.iter().rev().try_fold(offset, |offset, edit| {
            if offset < edit.start {
                Some(offset)
            } else if offset >= edit.start + edit.new_len {
                Some(offset - edit.new_len + (edit.old_end - edit.start))
            } else {
                None
            }
        })
    }

    /// Where the character at `offset`, in the text as it is now, was
    /// before the edits, or near it: one an edit inserted is taken back to
    /// where the edit was made.
    pub fn backward_near(&self, offset: usize) -> usize {
        self.edits.iter().rev().fold(offset, |offset, edit| {
            if offset < edit.start {
                offset
            } else if offset >= edit.start + edit.new_len {
                offset - edit.new_len + (edit.old_end - edit.start)
            } else {
                edit.start
            }
        })
    }

    /// Where `span`, in the text before the edits, is now, taking in what
    /// edits have changed inside it or at its edges: an end an edit
    /// replaced moves to the edit's own edge.
    pub fn forward_near(&self, span: Range<usize>) -> Range<usize> {
        self.edits.iter().fold(span, |span, edit| {
            let removed = edit.old_end - edit.start;
            let start = if span.start < edit.start {
                span.start
            } else if span.start >= edit.old_end {
                span.start - removed + edit.new_len
            } else {
                edit.start
            };
            let end = if span.end <= edit.start {
                span.end
            } else if span.end >= edit.old_end {
                span.end - removed + edit.new_len
            } else {
                edit.start + edit.new_len
            };
            start..end
        })
    }

    /// Where `span`, in the text before the edits, is now: `None` if an edit
    /// changed any of it, or inserted something inside it.
    pub fn forward_span(&self, span: Range<usize>) -> Option<Range<usize>> {
        self.edits.iter().try_fold(span, |span, edit| {
            let replaced = edit.start < span.end && span.start < edit.old_end;
            let inserted = span.start < edit.start && edit.start < span.end;
            if replaced || inserted {
                return None;
            }
            if span.end <= edit.start {
                Some(span)
            } else {
                let moved = |o: usize| o - (edit.old_end - edit.start) + edit.new_len;
                Some(moved(span.start)..moved(span.end))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "abcdef" -> "abXYef" (`cd` replaced) -> "Zab XYef" (`Z` inserted at
    /// 0, ` ` at 2).
    fn edits() -> Edits {
        let mut edits = Edits::default();
        edits.push(2..4, 2);
        edits.push(0..0, 1);
        edits.push(3..3, 1);
        edits
    }

    #[test]
    fn offsets_move_with_the_edits() {
        let edits = edits();
        let now = "Zab XYef";
        let then = "abcdef";
        // `a`, `b`, `e`, `f`.
        for (old, new) in [(0, 1), (1, 2), (4, 6), (5, 7), (6, 8)] {
            assert_eq!(edits.forward(old), Some(new), "{old}");
            assert_eq!(edits.backward(new), Some(old), "{new}");
            assert_eq!(then[old..].chars().next(), now[new..].chars().next());
        }
        // `c` and `d` were replaced.
        assert_eq!(edits.forward(2), None);
        assert_eq!(edits.forward(3), None);
        // `Z`, ` `, `X` and `Y` were inserted.
        for new in [0, 3, 4, 5] {
            assert_eq!(edits.backward(new), None, "{new}");
        }
        // Near: where each was inserted, and `X` and `Y` where `cd` was.
        let near: Vec<usize> = (0..=8).map(|new| edits.backward_near(new)).collect();
        assert_eq!(near, [0, 0, 1, 2, 2, 2, 4, 5, 6]);
    }

    #[test]
    fn spans_move_unless_an_edit_touches_them() {
        let edits = edits();
        // `ef`, after every edit; `a`, before the replacement.
        assert_eq!(edits.forward_span(4..6), Some(6..8));
        assert_eq!(edits.forward_span(0..1), Some(1..2));
        // `bc` overlaps the replacement.
        assert_eq!(edits.forward_span(1..3), None);
        // Text inserted at either end of a span is outside it: `Z` before
        // `ab`, and ` ` after it.
        assert_eq!(edits.forward_span(0..2), Some(1..3));
        assert_eq!(edits.forward_span(0..0), Some(0..0));
        // Text inserted inside it changes it.
        let mut inside = Edits::default();
        inside.push(1..1, 1);
        assert_eq!(inside.forward_span(0..2), None);
    }

    #[test]
    fn spans_stretch_over_edits_near_them() {
        let edits = edits();
        // `ef` and `a` move as with `forward_span`.
        assert_eq!(edits.forward_near(4..6), 6..8);
        assert_eq!(edits.forward_near(0..1), 1..2);
        // `bcde` holds the replacement, and the ` ` inserted before `XY`.
        assert_eq!(edits.forward_near(1..5), 2..7);
        // `c` starts and `d` ends in the replacement: the span takes its
        // edges.
        assert_eq!(edits.forward_near(2..3), 4..6);
        assert_eq!(edits.forward_near(3..6), 4..8);
    }
}

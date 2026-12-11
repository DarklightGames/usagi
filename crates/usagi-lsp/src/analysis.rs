//! Parsing a document and choosing what to report, as `usagi lint` would for
//! the same file.

use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use usagi_core::ast::AstSpan;
use usagi_core::source::comment_ranges;
use usagi_core::{
    ParseMode, ParseOptions, ParsingError, ProgramError, ProgramErrorSeverity, ProgramResult,
    check_file_name, parse_program_with_precedences,
};

use usagi_config::Settings;

/// What a parse of a document found.
pub struct Analysis {
    /// The problems to report: recovered problems, and the problems of the
    /// lints selected for the file. Their spans are byte offsets into the
    /// text that was parsed.
    pub problems: Vec<ProgramError>,
    /// The tree, if the text parsed.
    pub tree: Option<ProgramResult>,
}

/// Parses `text`, the document at `path` (if it's a file), with `settings`.
pub fn analyse(text: &str, path: Option<&Path>, settings: &Settings) -> Analysis {
    let mode = if settings.strict {
        ParseMode::Strict
    } else {
        ParseMode::Permissive
    };
    let parsed = panic::catch_unwind(AssertUnwindSafe(|| {
        parse_program_with_precedences(text, &ParseOptions { mode }, &settings.precedences)
    }));
    let failed = |message: String, span: Range<usize>| Analysis {
        problems: vec![error(message, span)],
        tree: None,
    };
    match parsed {
        Ok(Ok(mut result)) => {
            if let Some(stem) = path.and_then(Path::file_stem).and_then(|s| s.to_str()) {
                check_file_name(&mut result, text, stem);
            }
            let enabled = |lint| match path {
                Some(path) => settings.is_enabled(path, lint),
                None => settings.selection.is_enabled(lint),
            };
            let problems = result
                .errors
                .iter()
                .filter(|e| e.lint.is_none_or(enabled))
                .cloned()
                .collect();
            Analysis {
                problems,
                tree: Some(result),
            }
        }
        Ok(Err(ParsingError::Strict(errors))) => Analysis {
            problems: errors
                .into_iter()
                .map(|e| ProgramError {
                    severity: ProgramErrorSeverity::Error,
                    ..e
                })
                .collect(),
            tree: None,
        },
        Ok(Err(ParsingError::PestError(e))) => {
            let position = match e.location {
                pest::error::InputLocation::Pos(p) => p,
                pest::error::InputLocation::Span((start, _)) => start,
            };
            failed(
                e.variant.message().to_string(),
                syntax_error_span(text, position),
            )
        }
        Ok(Err(other)) => failed(format!("{other:?}"), 0..0),
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "the parser panicked".to_string());
            failed(format!("the parser panicked: {message}"), 0..0)
        }
    }
}

fn error(message: String, span: Range<usize>) -> ProgramError {
    ProgramError {
        message,
        span: AstSpan {
            start: span.start,
            end: span.end,
            line: None,
        },
        severity: ProgramErrorSeverity::Error,
        lint: None,
        fix: None,
        choices: Vec::new(),
    }
}

/// Where to show a syntax error that the parser found at `position`, the
/// furthest it got. When only whitespace and comments, over at least one line
/// break, separate it from the token before, the mistake is almost always at
/// the end of that token (a missing `;`), so the error marks that token's
/// last character. Otherwise it marks the character at `position`.
pub fn syntax_error_span(text: &str, position: usize) -> Range<usize> {
    let comments = comment_ranges(text);
    let mut previous = position;
    loop {
        previous = text[..previous].trim_end().len();
        match comments
            .iter()
            .find(|c| c.end == previous && c.start < previous)
        {
            Some(comment) => previous = comment.start,
            None => break,
        }
    }
    if previous > 0 && text[previous..position].contains(['\n', '\r']) {
        let last = text[..previous]
            .chars()
            .next_back()
            .map_or(0, char::len_utf8);
        return previous - last..previous;
    }
    let next = text[position..]
        .chars()
        .next()
        .filter(|c| *c != '\n' && *c != '\r')
        .map_or(0, char::len_utf8);
    position..position + next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        let dir = std::env::temp_dir();
        let config = usagi_config::load(None, true, &dir).unwrap();
        Settings::new(&config, usagi_config::Overrides::default(), &dir).unwrap()
    }

    fn span_text(text: &str, position: usize) -> &str {
        &text[syntax_error_span(text, position)]
    }

    #[test]
    fn a_missing_semicolon_marks_the_end_of_the_line_before() {
        let text = "var int X\n\nvar int Y;";
        assert_eq!(span_text(text, text.find("var int Y").unwrap()), "X");
        let text = "var int X // note\n/* a */ var int Y;";
        assert_eq!(span_text(text, text.find("var int Y").unwrap()), "X");
    }

    #[test]
    fn an_error_on_its_own_line_marks_where_it_is() {
        let text = "x = 1 +* 2;";
        assert_eq!(span_text(text, text.find('*').unwrap()), "*");
        // At the start of the text, or of a line, or at its end.
        assert_eq!(span_text("}", 0), "}");
        assert_eq!(span_text("a\n", 1), "");
        assert_eq!(span_text("a", 1), "");
        assert_eq!(span_text("\n\nb", 2), "b");
    }

    #[test]
    fn a_tree_and_the_selected_problems() {
        let text = "class Foo extends Actor;\nfunction F()\n{\n    Self.Health = 1;\n}\n";
        let analysis = analyse(text, Some(Path::new("/x/Foo.uc")), &settings());
        assert!(analysis.tree.is_some());
        let lints: Vec<_> = analysis.problems.iter().map(|p| p.lint).collect();
        assert_eq!(lints, vec![Some(usagi_core::Lint::RedundantSelf)]);
        // The file's name is checked against the class's.
        let analysis = analyse(text, Some(Path::new("/x/Bar.uc")), &settings());
        assert_eq!(analysis.problems.len(), 2);
        // Without a path, there's no name to check.
        let analysis = analyse(text, None, &settings());
        assert_eq!(analysis.problems.len(), 1);
    }

    #[test]
    fn a_syntax_error_is_the_only_problem() {
        let text = "class Foo extends Actor;\nvar int X\nvar int Y;\n";
        let analysis = analyse(text, None, &settings());
        assert!(analysis.tree.is_none());
        assert_eq!(analysis.problems.len(), 1);
        let span = analysis.problems[0].span;
        assert_eq!(&text[span.start..span.end], "X");
    }
}

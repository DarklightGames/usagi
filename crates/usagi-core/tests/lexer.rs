//! The lexer on a body of real UnrealScript. Ignored: run it with
//! `USAGI_LEXER_CORPUS=<folder> cargo test -p usagi-core --test lexer -- --ignored`.

use std::path::Path;

use usagi_core::lexer::{TokenKind, lex};
use usagi_core::source::comment_ranges;

fn files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, found);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
        {
            found.push(path);
        }
    }
}

/// Every file's tokens cover it exactly, and its comments are those
/// `comment_ranges` finds (which the formatter keeps).
#[test]
#[ignore]
fn corpus() {
    let root = std::env::var("USAGI_LEXER_CORPUS").expect("USAGI_LEXER_CORPUS is set");
    let mut paths = Vec::new();
    files(Path::new(&root), &mut paths);
    assert!(!paths.is_empty(), "no .uc files in {root}");
    let mut differences = Vec::new();
    for path in &paths {
        let text = usagi_core::decode(&std::fs::read(path).unwrap());
        let tokens = lex(&text);
        let mut end = 0;
        for token in &tokens {
            assert_eq!(token.span.start, end, "{}", path.display());
            end = token.span.end;
        }
        assert_eq!(end, text.len(), "{}", path.display());
        let comments: Vec<_> = tokens
            .iter()
            .filter(|t| matches!(t.kind, TokenKind::LineComment | TokenKind::BlockComment))
            .map(|t| t.span.clone())
            .collect();
        // `comment_ranges` ends a `//` comment after a CRLF's `\r`; the lexer
        // before it.
        let expected: Vec<_> = comment_ranges(&text)
            .into_iter()
            .map(|c| match text[c.clone()].ends_with('\r') {
                true => c.start..c.end - 1,
                false => c,
            })
            .collect();
        if comments != expected {
            let first = comments
                .iter()
                .zip(&expected)
                .find(|(a, b)| a != b)
                .map(|(a, b)| (a.clone(), b.clone()));
            differences.push(format!("{}: {:?}", path.display(), first));
        }
    }
    println!("{} files", paths.len());
    assert!(
        differences.is_empty(),
        "{} files differ:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

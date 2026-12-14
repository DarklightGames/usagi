//! A class's text as UCC takes it in (`UClassFactoryUC::FactoryCreateText`,
//! `Editor/Src/UnEdFact.cpp`): the `ScriptText` that is compiled and saved
//! with the class, the text of its `defaultproperties` and its `cpptext`.

/// What importing a `.uc` file makes of its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassText {
    /// The class's script text: every line with CR/LF line ends, but for the
    /// `defaultproperties` block, and the `cpptext` block, whose lines
    /// become `// (cpptext)` comments.
    pub script_text: String,
    /// The `defaultproperties` block's lines, without comments.
    pub default_properties: String,
    /// The `cpptext` block's lines.
    pub cpp_text: String,
}

/// `ParseLine`'s `MaxLen`: a longer line is read as more than one.
const MAX_LINE: usize = 4095;

/// The lines of `text` as `ParseLine( ..., Exact )` reads them: up to a CR
/// or LF, then one CR, then one LF; and no more than [`MAX_LINE`] at a time.
fn lines(text: &str) -> Vec<Vec<char>> {
    let chars: Vec<char> = text.chars().collect();
    let mut lines = Vec::new();
    let mut at = 0;
    loop {
        let mut line = Vec::new();
        let mut got = false;
        while at < chars.len() && chars[at] != '\n' && chars[at] != '\r' && line.len() < MAX_LINE {
            line.push(chars[at]);
            at += 1;
            got = true;
        }
        if at < chars.len() && chars[at] == '\r' {
            at += 1;
        }
        if at < chars.len() && chars[at] == '\n' {
            at += 1;
        }
        // It returns whether there was more, or something was read.
        if at >= chars.len() && !got {
            // A line end at the very end reads one more, empty line only
            // if the stream wasn't done before it.
            break;
        }
        lines.push(line);
        if at >= chars.len() {
            break;
        }
    }
    lines
}

fn find(line: &[char], pattern: &str) -> i64 {
    let pattern: Vec<char> = pattern.chars().collect();
    if pattern.len() > line.len() {
        return -1;
    }
    (0..=line.len() - pattern.len())
        .find(|&i| line[i..i + pattern.len()] == pattern[..])
        .map_or(-1, |i| i as i64)
}

fn left(line: &[char], n: i64) -> Vec<char> {
    line[..(n.max(0) as usize).min(line.len())].to_vec()
}

fn mid(line: &[char], n: i64) -> Vec<char> {
    line[(n.max(0) as usize).min(line.len())..].to_vec()
}

/// `ParseCommand`: the line starts, after spaces and tabs, with `word` in any
/// case, and not followed by a letter or digit.
fn is_command(line: &[char], word: &str) -> bool {
    let start = line
        .iter()
        .position(|c| *c != ' ' && *c != '\t')
        .unwrap_or(line.len());
    let word: Vec<char> = word.chars().collect();
    let rest = &line[start..];
    rest.len() >= word.len()
        && rest[..word.len()]
            .iter()
            .zip(&word)
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
        && !rest.get(word.len()).is_some_and(|c| c.is_alphanumeric())
}

/// Whether the line, after `ParseNext`, starts with `}`.
fn starts_with_brace(line: &[char]) -> bool {
    let start = line
        .iter()
        .position(|c| *c != ' ' && *c != '\t')
        .unwrap_or(line.len());
    line.get(start) == Some(&'}')
}

/// Where the comments in a line are, and what is left of it: the shared
/// part of both loops. `string_end` finds the end of the string the line
/// starts, as the loop it's in does. Returns `None` if the loop `continue`s.
fn strip(
    mut line: Vec<char>,
    comment_dim: &mut i64,
    process: &mut bool,
    string_end: impl Fn(&[char], i64) -> i64,
) -> Option<Vec<char>> {
    let str_begin = find(&line, "\"");
    let str_end = if str_begin >= 0 {
        string_end(&line, str_begin)
    } else {
        -1
    };
    let mut pos = find(&line, "//");
    if pos >= 0 {
        if str_begin == -1 || pos < str_begin || pos > str_end {
            line = left(&line, pos);
        }
        if line.is_empty() {
            return None;
        }
    }
    pos = find(&line, "/*");
    let mut end_pos = find(&line, "*/");
    if pos >= 0 {
        if str_begin == -1 || pos < str_begin || pos > str_end {
            if end_pos != -1 && (end_pos < str_begin || end_pos > str_end) {
                let mut joined = left(&line, pos);
                joined.extend(mid(&line, end_pos + 2));
                line = joined;
                end_pos = -1;
            } else {
                line = left(&line, pos);
                *comment_dim += 1;
            }
        }
        *process = *comment_dim <= 1;
    }
    if end_pos >= 0 {
        if str_begin == -1 || end_pos < str_begin || end_pos > str_end {
            line = mid(&line, end_pos + 2);
            *comment_dim -= 1;
        }
        *process = *comment_dim <= 0;
    }
    Some(line)
}

/// Imports a class's text.
pub fn class_text(text: &str) -> ClassText {
    let mut script = String::new();
    let mut defaults = String::new();
    let mut cpp = String::new();
    let mut comment_dim: i64 = 0;
    let all = lines(text);
    let mut next = 0;
    let read = |next: &mut usize| -> Option<Vec<char>> {
        let line = all.get(*next).cloned();
        *next += 1;
        line
    };
    let push = |into: &mut String, line: &[char]| {
        into.extend(line);
        into.push_str("\r\n");
    };
    while let Some(line) = read(&mut next) {
        let mut process = comment_dim <= 0;
        if is_command(&line, "cpptext") && process {
            script.push_str("// (cpptext)\r\n// (cpptext)\r\n");
            // The line with the opening brace.
            read(&mut next);
            while let Some(line) = read(&mut next) {
                script.push_str("// (cpptext)\r\n");
                if line.first() == Some(&'}') {
                    break;
                }
                push(&mut cpp, &line);
            }
        } else if is_command(&line, "defaultproperties") && process {
            while let Some(line) = read(&mut next) {
                process = comment_dim <= 0;
                let Some(line) = strip(line, &mut comment_dim, &mut process, |line, begin| {
                    let rest = mid(line, begin + 1);
                    find(&rest, "\"") + begin + 1
                }) else {
                    continue;
                };
                if starts_with_brace(&line) && process {
                    break;
                }
                if !process || line.is_empty() {
                    continue;
                }
                push(&mut defaults, &line);
            }
        } else {
            push(&mut script, &line);
            let _ = strip(line, &mut comment_dim, &mut process, |line, begin| {
                // The end of the string, taking care of escapes.
                let mut end = begin;
                for _ in 0..line.len() + 1 {
                    let rest = mid(line, end + 1);
                    let next_end = find(&rest, "\"") + end + 1;
                    let escaped = next_end >= 2
                        && line.get((next_end - 1) as usize) == Some(&'\\')
                        && line.get((next_end - 2) as usize) != Some(&'\\');
                    if next_end == end {
                        break;
                    }
                    end = next_end;
                    if !escaped {
                        break;
                    }
                }
                end
            });
        }
    }
    ClassText {
        script_text: script,
        default_properties: defaults,
        cpp_text: cpp,
    }
}

/// Where a class's `replication` block starts, as UCC records it in the
/// class (`Line` and `TextPos`): the line and the offset in UTF-16 units
/// just past the block's `{`, in the class's script text (what
/// [`class_text`] gives). `None` if there's no block.
pub fn replication_position(script_text: &str) -> Option<(i32, i32)> {
    let chars: Vec<char> = script_text.chars().collect();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    let (mut i, mut depth, mut line, mut units) = (0, 0usize, 1, 0i32);
    // Moves past one character, keeping the line and the offset.
    macro_rules! step {
        () => {{
            let c = chars[i];
            units += c.len_utf16() as i32;
            if c == '\n' {
                line += 1;
            }
            i += 1;
        }};
    }
    while i < chars.len() {
        let c = chars[i];
        if c == '/' && at(i + 1) == '/' {
            while i < chars.len() && chars[i] != '\n' {
                step!();
            }
        } else if c == '/' && at(i + 1) == '*' {
            step!();
            step!();
            while i < chars.len() && !(chars[i] == '*' && at(i + 1) == '/') {
                step!();
            }
            for _ in 0..2.min(chars.len() - i) {
                step!();
            }
        } else if c == '"' || c == '\'' {
            step!();
            while i < chars.len() && chars[i] != c && chars[i] != '\n' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    step!();
                }
                step!();
            }
            if i < chars.len() && chars[i] == c {
                step!();
            }
        } else if c == '{' {
            depth += 1;
            step!();
        } else if c == '}' {
            depth = depth.saturating_sub(1);
            step!();
        } else if c.is_alphabetic() || c == '_' {
            let mut word = String::new();
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                word.push(chars[i]);
                step!();
            }
            if depth == 0 && word.eq_ignore_ascii_case("replication") {
                // Whitespace, then the brace.
                let mut j = i;
                while at(j).is_whitespace() {
                    j += 1;
                }
                if at(j) == '{' {
                    while i <= j {
                        step!();
                    }
                    return Some((line, units));
                }
            }
        } else {
            step!();
        }
    }
    None
}

/// Where UCC says a function's or state's code starts (`Line` and
/// `TextPos`): just past `offset` (a byte offset in the `original` source,
/// after the `{` of a body or the `;` of a declaration), and past the rest
/// of that line when nothing is on it, in the class's `script_text`. The
/// offset is in UTF-16 units; the line is 1-based.
pub fn code_position(original: &str, script_text: &str, offset: usize) -> (i32, i32) {
    Positions::new(original, script_text).code(offset)
}

/// Like [`code_position`], for the start of a token: one at the start of a
/// line is on that line, not at the end of the one before.
pub fn token_position(original: &str, script_text: &str, offset: usize) -> (i32, i32) {
    Positions::new(original, script_text).token(offset)
}

/// [`code_position`] and [`token_position`] for one source and its script
/// text, worked out once for any number of offsets.
///
/// A position is found by how many characters that aren't line ends come
/// before the offset in the source: the script text has the same, with its
/// own line ends (and lines too long cut in two).
pub struct Positions {
    /// Each character of the source: its byte offset, and how many
    /// characters before it aren't line ends. Then the source's length and
    /// their count.
    source: Vec<(usize, usize)>,
    /// The script text's characters, with their offsets in UTF-16 units.
    chars: Vec<(usize, char)>,
    /// The index in `chars` just past its `k`th character that isn't a line
    /// end (`0` for none).
    after: Vec<usize>,
    /// How many line feeds come before each index in `chars` (and its end).
    lines: Vec<usize>,
    /// The script text's length in UTF-16 units.
    length: usize,
}

impl Positions {
    pub fn new(original: &str, script_text: &str) -> Positions {
        let mut source = Vec::with_capacity(original.len() + 1);
        let mut count = 0;
        for (at, c) in original.char_indices() {
            source.push((at, count));
            if !matches!(c, '\n' | '\r') {
                count += 1;
            }
        }
        source.push((original.len(), count));
        let mut chars = Vec::with_capacity(script_text.len());
        let mut after = vec![0];
        let mut lines = vec![0];
        let mut length = 0;
        for c in script_text.chars() {
            chars.push((length, c));
            length += c.len_utf16();
            if !matches!(c, '\n' | '\r') {
                after.push(chars.len());
            }
            lines.push(lines.last().copied().unwrap_or(0) + usize::from(c == '\n'));
        }
        Positions {
            source,
            chars,
            after,
            lines,
            length,
        }
    }

    /// [`code_position`] of `offset`.
    pub fn code(&self, offset: usize) -> (i32, i32) {
        self.position(offset, false)
    }

    /// [`token_position`] of `offset`.
    pub fn token(&self, offset: usize) -> (i32, i32) {
        self.position(offset, true)
    }

    fn position(&self, offset: usize, token: bool) -> (i32, i32) {
        let offset = offset.min(self.source.last().map_or(0, |(at, _)| *at));
        let wanted = match self.source.binary_search_by_key(&offset, |(at, _)| *at) {
            Ok(i) => self.source[i].1,
            // Not at a character: the count up to the one it's in.
            Err(i) => self.source[i.saturating_sub(1)].1,
        };
        let mut index = self.after.get(wanted).copied().unwrap_or(self.chars.len());
        let mut line = self.lines[index];
        while token && index < self.chars.len() && matches!(self.chars[index].1, '\r' | '\n') {
            if self.chars[index].1 == '\n' {
                line += 1;
            }
            index += 1;
        }
        let pos = self.chars.get(index).map_or(self.length, |(at, _)| *at);
        (line as i32 + 1, pos as i32)
    }
}

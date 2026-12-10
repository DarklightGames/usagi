//! Text imported as values, as the engine imports it: a class's
//! `defaultproperties` (`ImportProperties` in `Editor/Src/UnEditor.cpp`) and
//! each property's text (`ImportText` in `Core/Src/UnProp.cpp`).
//!
//! The engine reads the text a character at a time, and what it accepts is
//! what this accepts: `X=1.5` sets an `int` to 1, an enum value it doesn't
//! know leaves the value as it was, a struct's members are changed in place,
//! so `Pos=(Y=2)` keeps the `X` it inherits, and a dynamic array given whole
//! is replaced. Names it finds in the world (objects, classes, functions) are
//! looked up by a [`Resolve`].

use std::ops::Range;
use std::sync::Arc;

use crate::types::{Layout, Type};
use crate::value::{ObjectPath, Value, Values};

/// What looking a name up found.
#[derive(Debug, Clone, PartialEq)]
pub enum Found<T> {
    Is(T),
    /// There's no such thing: the engine sets the value to none.
    Missing,
    /// Whether there is can't be told: the value is unknown.
    Unknown,
}

/// What importing finds by name, outside the values.
pub trait Resolve {
    /// The object at `path` (`Package.Group.Name`, or a bare name), of the
    /// class named `class` if the text gave one (`Texture'...'`), as
    /// `StaticFindObject` (with `ANY_PACKAGE`) or `StaticLoadObject` finds
    /// it.
    fn object(&self, class: Option<&str>, path: &str) -> Found<ObjectPath>;

    /// A delegate's value: the class or object named `object`, and its
    /// function named `function`, by the name it was declared with.
    fn delegate(&self, object: &str, function: &str) -> Found<(ObjectPath, String)>;
}

/// A line of `defaultproperties` that assigns a property of the object
/// itself: not one in a `Begin Object` block, which is a subobject's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    /// Where the line is in the text, from its first character that isn't a
    /// space to the end of what's read of it (before a `//` comment).
    pub span: Range<usize>,
    pub name: String,
    /// The subscript, `(1)` or `[1]`, read as a number as `appAtoi` reads
    /// it (`(SomeName)` is 0); `None` without one.
    pub index: Option<i32>,
    /// The value's text, without the spaces after `=` and the `;`, spaces and
    /// tabs at the end.
    pub value: String,
}

/// A `Begin Object` block of `defaultproperties`: a subobject, of the class
/// named `class`, named `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subobject {
    pub class: Option<String>,
    pub name: Option<String>,
    /// The block's own assignments (not those of blocks inside it, which are
    /// blocks of their own).
    pub assignments: Vec<Assignment>,
}

/// The lines of `defaultproperties`, as the engine reads them: the
/// object's own assignments, and its subobjects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultProperties {
    pub assignments: Vec<Assignment>,
    pub subobjects: Vec<Subobject>,
}

impl DefaultProperties {
    /// Reads the text of a `defaultproperties` block, between its braces.
    /// `/* */` comments are removed (as `UClassFactoryUC` does), and each
    /// line read as `ParseLine` reads it: to a `//` comment, and `|` starts
    /// a new line, except in double quotes.
    pub fn parse(text: &str) -> DefaultProperties {
        let mut parsed = DefaultProperties::default();
        let mut depth = 0usize;
        // The blocks open, innermost last (as indexes of `subobjects`).
        let mut open: Vec<usize> = Vec::new();
        for (start, line) in lines(text) {
            let trimmed = line.trim_start_matches([' ', '\t']);
            let start = start + (line.len() - trimmed.len());
            if let Some(rest) = begin(trimmed, "Object") {
                parsed.subobjects.push(Subobject {
                    class: attribute(rest, "Class="),
                    name: attribute(rest, "Name="),
                    assignments: Vec::new(),
                });
                depth += 1;
                open.push(parsed.subobjects.len() - 1);
                continue;
            }
            if depth > 0 {
                if begin_word(trimmed, "End")
                    .is_some_and(|rest| begin_word(rest, "Object").is_some())
                {
                    depth -= 1;
                    open.pop();
                } else if let Some(assignment) = assignment(trimmed, start) {
                    parsed.subobjects[*open.last().expect("a block is open")]
                        .assignments
                        .push(assignment);
                }
                continue;
            }
            if begin_word(trimmed, "End").is_some_and(|rest| {
                begin_word(rest, "DefaultProperties").is_some()
                    || begin_word(rest, "Actor").is_some()
            }) {
                break;
            }
            if let Some(assignment) = assignment(trimmed, start) {
                parsed.assignments.push(assignment);
            }
        }
        parsed
    }
}

/// The lines of `text` as the engine imports them, each with where it
/// starts in `text`.
///
/// First as `UClassFactoryUC` captures `defaultproperties`: each line is
/// cut at a `//` comment, and one `/* */` comment is removed from it (or
/// begins a comment that runs to a later line's `*/`), unless the comment is
/// in the line's first double-quoted string; empty lines are dropped, and a
/// line that starts with `}` ends the block. Then as `ParseLine` reads what
/// was captured: to a `//` comment, with `|` starting a new line, outside
/// double quotes.
fn lines(text: &str) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    let mut depth = 0i32;
    let mut offset = 0;
    for physical in text.split_inclusive('\n') {
        let start = offset;
        offset += physical.len();
        let mut line = physical.trim_end_matches(['\r', '\n']).to_string();
        // Where the kept text starts in the original, while nothing before
        // it has been removed.
        let mut origin = Some(start);
        let process = depth <= 0;
        // The first double-quoted string, which comments can't start in.
        let string = line.find('"').map(|begin| {
            let end = line[begin + 1..]
                .find('"')
                .map_or(usize::MAX, |end| begin + 1 + end);
            (begin, end)
        });
        let outside = |at: usize| string.is_none_or(|(begin, end)| at < begin || at > end);
        if let Some(at) = line.find("//")
            && outside(at)
        {
            line.truncate(at);
            if line.is_empty() {
                continue;
            }
        }
        let mut process = process;
        let comment = line.find("/*");
        let mut end = line.find("*/");
        if let Some(at) = comment {
            if outside(at) {
                match end.filter(|&end| outside(end)) {
                    Some(close) if close >= at => {
                        line = format!("{}{}", &line[..at], &line[close + 2..]);
                        end = None;
                    }
                    _ => {
                        line.truncate(at);
                        depth += 1;
                    }
                }
            }
            process = depth <= 1;
        }
        if let Some(close) = end
            && outside(close)
        {
            line = line[close + 2..].to_string();
            origin = None;
            depth -= 1;
            process = depth <= 0;
        }
        if line.trim_start_matches([' ', '\t']).starts_with('}') && process {
            break;
        }
        if !process || line.is_empty() {
            continue;
        }
        // `ParseLine`.
        let mut piece = String::new();
        let mut piece_start = 0;
        let mut quoted = false;
        let mut ignore = false;
        let mut chars = line.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if !quoted && c == '/' && chars.peek().map(|&(_, c)| c) == Some('/') {
                ignore = true;
            }
            if !quoted && !ignore && c == '|' {
                lines.push((
                    origin.map_or(start, |o| o + piece_start),
                    std::mem::take(&mut piece),
                ));
                piece_start = i + 1;
                continue;
            }
            quoted ^= c == '"';
            if !ignore {
                piece.push(c);
            }
        }
        lines.push((origin.map_or(start, |o| o + piece_start), piece));
    }
    lines
}

/// The rest of `line` after the word `word`, in any case, and the spaces
/// after it, if it starts with it as a word.
fn begin_word<'l>(line: &'l str, word: &str) -> Option<&'l str> {
    let head = line.get(..word.len())?;
    let rest = &line[word.len()..];
    if !head.eq_ignore_ascii_case(word)
        || rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    Some(rest.trim_start_matches([' ', '\t']))
}

/// `GetBEGIN`: the rest of a `Begin <kind>` line.
fn begin<'l>(line: &'l str, kind: &str) -> Option<&'l str> {
    begin_word(begin_word(line, "Begin")?, kind)
}

/// `Parse(Str, "Name=", ...)`: the value after `key` on the line.
fn attribute(line: &str, key: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let at = lower.find(&key.to_ascii_lowercase())?;
    let value: String = line[at + key.len()..]
        .chars()
        .take_while(|c| !matches!(c, ' ' | '\t' | ',' | ')'))
        .collect();
    (!value.is_empty()).then_some(value)
}

/// An assignment line, as `ImportProperties` reads it; `None` for a line
/// that isn't one (no `=`, or a subscript without its end).
fn assignment(line: &str, start: usize) -> Option<Assignment> {
    let end = line.find(['=', '(', '['])?;
    let name = line[..end].trim_end_matches([' ', '\t']).to_string();
    let mut rest = &line[end..];
    let mut index = None;
    if rest.starts_with(['(', '[']) {
        index = Some(atoi(&rest[1..]));
        let close = rest.find([')', ']'])?;
        rest = &rest[close + 1..];
    }
    rest = rest.trim_start_matches([' ', '\t']);
    rest = rest.strip_prefix('=')?;
    let value = rest
        .trim_start_matches([' ', '\t'])
        .trim_end_matches([';', ' ', '\t'])
        .to_string();
    Some(Assignment {
        span: start..start + line.trim_end_matches([' ', '\t']).len(),
        name,
        index,
        value,
    })
}

/// What importing an assignment did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// It set (or tried to set) property `property`.
    Property(usize),
    /// No property of the class has its name.
    Unknown,
    /// The same property and subscript were assigned before: the engine
    /// reports "redundant data" and skips it.
    Again,
    /// A static array's subscript is out of its bounds.
    OutOfBounds,
    /// A property named `Name`, which the engine never imports.
    Name,
}

/// Imports a class's own `defaultproperties` into its values (which hold
/// what it inherits), in order, as `ImportProperties` does, and says what
/// each assignment did. `class` is the class's name, for delegates.
pub fn import_properties(
    values: &mut Values,
    assignments: &[Assignment],
    class: &str,
    resolve: &dyn Resolve,
) -> Vec<Applied> {
    let layout = values.layout().clone();
    let mut defined: Vec<(usize, i32)> = Vec::new();
    let mut applied = Vec::with_capacity(assignments.len());
    for assignment in assignments {
        let result = import_assignment(values, &layout, assignment, class, resolve, &mut defined);
        applied.push(result);
    }
    applied
}

/// The property an assignment names, as `ImportProperties` finds it: the
/// property, or the delegate (`__Name__Delegate`).
pub fn find_property(layout: &Layout, name: &str) -> Option<usize> {
    layout.find(name).or_else(|| {
        let delegate = format!("__{}__Delegate", name);
        layout
            .find(&delegate)
            .filter(|&i| layout.properties()[i].ty == Type::Delegate)
    })
}

fn import_assignment(
    values: &mut Values,
    layout: &Layout,
    assignment: &Assignment,
    class: &str,
    resolve: &dyn Resolve,
    defined: &mut Vec<(usize, i32)>,
) -> Applied {
    let Some(i) = find_property(layout, &assignment.name) else {
        return Applied::Unknown;
    };
    let property = &layout.properties()[i];
    let index = assignment.index.unwrap_or(-1);
    let is_array = matches!(property.ty, Type::Array(_));
    if !is_array && index >= property.array_dim as i32 {
        return Applied::OutOfBounds;
    }
    if defined.contains(&(i, index)) {
        return Applied::Again;
    }
    defined.push((i, index));
    if property.name.eq_ignore_ascii_case("Name") {
        return Applied::Name;
    }
    let text = assignment.value.as_str();
    match &property.ty {
        // A dynamic array's element, which grows the array to hold it.
        Type::Array(inner) if index > -1 => {
            // An array whose value is unknown stays so.
            if let Some(Value::Array(elements)) = values.get_mut(i, 0) {
                let index = index as usize;
                if elements.len() <= index {
                    elements.resize(index + 1, Value::zero(inner));
                }
                import(inner, text, &mut elements[index], resolve);
            }
        }
        Type::Delegate => {
            let index = index.max(0) as usize;
            let text = if !text.contains('.') && !text.eq_ignore_ascii_case("None") {
                format!("{}.{}", class, text)
            } else {
                text.to_string()
            };
            if let Some(slot) = values.get_mut(i, index) {
                *slot = Value::zero(&Type::Delegate);
                import(&Type::Delegate, &text, slot, resolve);
            }
        }
        ty => {
            let index = index.max(0) as usize;
            if let Some(slot) = values.get_mut(i, index) {
                import(ty, text, slot, resolve);
            }
        }
    }
    Applied::Property(i)
}

/// Imports `text` into `value`, a value of type `ty`, as its property's
/// `ImportText` does with `PPF_Delimited`: what's left of the text after the
/// value, or `None` if the engine fails. A failure can leave part of a
/// struct or array changed, as it does in the engine.
pub fn import<'t>(
    ty: &Type,
    text: &'t str,
    value: &mut Value,
    resolve: &dyn Resolve,
) -> Option<&'t str> {
    match ty {
        Type::Byte(enumeration) => {
            let mut text = text;
            if let Some(enumeration) = enumeration {
                let (token, rest) = read_token(text, false)?;
                if let Some(i) = enumeration.value(&token) {
                    *value = Value::Byte(i);
                    return Some(rest);
                }
                text = rest;
            }
            if !text.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            *value = Value::Byte(atoi(text) as u8);
            Some(text.trim_start_matches(|c: char| c.is_ascii_digit()))
        }
        Type::Int | Type::Pointer => {
            if text.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
                *value = Value::Int(atoi(text));
            }
            Some(text.trim_start_matches(|c: char| c == '-' || c.is_ascii_digit()))
        }
        Type::Bool => {
            let (token, rest) = read_token(text, false)?;
            let b = if token == "1" || token.eq_ignore_ascii_case("True") {
                true
            } else if token == "0" || token.eq_ignore_ascii_case("False") {
                false
            } else {
                return None;
            };
            *value = Value::Bool(b);
            Some(rest)
        }
        Type::Float => {
            *value = Value::Float(atof(text) as f32);
            let end = text.find([',', ')', '\r', '\n']).unwrap_or(text.len());
            Some(&text[end..])
        }
        Type::Object { class, .. } => {
            let (token, rest) = read_token(text, true)?;
            if token.eq_ignore_ascii_case("None") {
                *value = Value::Object(None);
                return Some(rest);
            }
            let after = rest.trim_start_matches(' ');
            let (found, rest) = match after.strip_prefix('\'') {
                Some(quoted) => {
                    let (path, rest) = read_token(quoted, true)?;
                    let rest = rest.strip_prefix('\'')?;
                    (resolve.object(Some(&token), &path), rest)
                }
                // Without a class, the engine looks for an object of the
                // property's class (`UObjectProperty::ImportText`,
                // `Core/Src/UnProp.cpp`): a class property's is a class,
                // whatever else has that name.
                None => {
                    let is_class = class
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case("Core.Class"));
                    let class = is_class.then_some("Class");
                    (resolve.object(class, &token), rest)
                }
            };
            match found {
                Found::Is(object) => {
                    *value = Value::Object(Some(object));
                    Some(rest)
                }
                Found::Missing => {
                    *value = Value::Object(None);
                    None
                }
                Found::Unknown => {
                    *value = Value::Unknown;
                    Some(rest)
                }
            }
        }
        Type::Name => {
            let (token, rest) = read_token(text, false)?;
            // `FName(TEXT(""))` is `None`.
            *value = Value::Name(if token.is_empty() {
                "None".to_string()
            } else {
                token
            });
            Some(rest)
        }
        Type::Str => {
            let (token, rest) = parse_token(text);
            *value = Value::Str(token);
            Some(rest)
        }
        Type::Delegate => {
            let (object, function) = text.split_once('.').unwrap_or((text, ""));
            // There's no object named `None`.
            let found = if object.eq_ignore_ascii_case("None") {
                Found::Missing
            } else {
                resolve.delegate(object, function)
            };
            *value = match found {
                Found::Is((object, function)) => Value::Delegate {
                    object: Some(object),
                    function,
                },
                Found::Missing => Value::zero(ty),
                Found::Unknown => Value::Unknown,
            };
            Some("")
        }
        Type::Array(inner) => import_array(inner, text, value, resolve),
        Type::Struct(layout) => import_struct(layout, text, value, resolve),
        Type::Map => Some(text),
        Type::Unknown => {
            *value = Value::Unknown;
            Some(skip_value(text)?)
        }
    }
}

/// `UArrayProperty::ImportText`: `(a,,c)`, which replaces the array; an
/// empty element is zero.
fn import_array<'t>(
    inner: &Type,
    text: &'t str,
    value: &mut Value,
    resolve: &dyn Resolve,
) -> Option<&'t str> {
    let mut text = text.strip_prefix('(')?;
    let mut elements = Vec::new();
    let result = (|| {
        while !text.starts_with(')') {
            // The array was emptied, so each element is a new one.
            while let Some(rest) = text.strip_prefix(',') {
                text = rest;
                elements.push(Value::zero(inner));
                if let Some(rest) = text.strip_prefix(')') {
                    return Some(rest);
                }
            }
            elements.push(Value::zero(inner));
            let last = elements.len() - 1;
            text = import(inner, text, &mut elements[last], resolve)?;
            match text.strip_prefix(',') {
                Some(rest) => text = rest,
                None => break,
            }
        }
        text.strip_prefix(')')
    })();
    *value = Value::Array(elements);
    result
}

/// `UStructProperty::ImportText`: `(X=1,Y[1]=2)`, which changes the members
/// it names and keeps the rest.
fn import_struct<'t>(
    layout: &Arc<Layout>,
    text: &'t str,
    value: &mut Value,
    resolve: &dyn Resolve,
) -> Option<&'t str> {
    let mut text = text.strip_prefix('(')?;
    // A struct whose value is unknown stays so, but its text is read.
    let mut scratch;
    let slots = match value {
        Value::Struct(slots) if slots.len() == layout.slots() => slots,
        _ => {
            *value = Value::Unknown;
            scratch = Values::zero(Arc::clone(layout)).into_slots();
            &mut scratch
        }
    };
    while !text.starts_with(')') {
        let end = text.find(['=', '[']).unwrap_or(text.len());
        let name = &text[..end];
        text = &text[end..];
        let mut element = 0;
        if let Some(rest) = text.strip_prefix('[') {
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            element = atoi(rest) as usize;
            text = rest[digits..].strip_prefix(']')?;
        }
        text = text.strip_prefix('=')?;
        let member = layout
            .properties()
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name) && p.is_ported());
        match member {
            Some(i) => {
                let property = &layout.properties()[i];
                if element >= property.array_dim {
                    return None;
                }
                if !text.starts_with([',', ')']) {
                    let slot = layout.slot(i, element).expect("in bounds");
                    text = import(&property.ty, text, &mut slots[slot], resolve)?;
                }
            }
            None => text = skip_value(text)?,
        }
        match text.strip_prefix(',') {
            Some(rest) => text = rest,
            None if text.starts_with(')') => {}
            None => return None,
        }
    }
    Some(&text[1..])
}

/// Skips a struct member's value the struct doesn't have, as the engine
/// does: to the `,` or `)` that ends it, past parentheses; `None` if its
/// parentheses aren't closed. The engine means to skip quoted strings too,
/// but its loop stops at the opening quote, so a `,` in one ends the value.
fn skip_value(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len()
        && !matches!(bytes[i], b'\n' | b'\r')
        && (depth > 0 || !matches!(bytes[i], b')' | b','))
    {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then(|| &text[i..])
}

/// `ReadToken`: a double-quoted string (with `\\` and `\XX` hex escapes),
/// a name (letters, digits, `_` and `-`, and `.` if `dotted`), or else the
/// one character, which isn't consumed. `None` for a quoted string that
/// isn't closed.
pub fn read_token(text: &str, dotted: bool) -> Option<(String, &str)> {
    if let Some(quoted) = text.strip_prefix('"') {
        let mut token = String::new();
        let mut chars = quoted.char_indices().peekable();
        while let Some(&(i, c)) = chars.peek() {
            match c {
                '"' => return Some((token, &quoted[i + 1..])),
                '\r' | '\n' => return None,
                '\\' => {
                    chars.next();
                    if chars.peek().map(|&(_, c)| c) == Some('\\') {
                        token.push('\\');
                        chars.next();
                    } else {
                        let hi = chars.next().map_or(0, |(_, c)| hex_digit(c));
                        let lo = chars.next().map_or(0, |(_, c)| hex_digit(c));
                        token.push(char::from(hi * 16 + lo));
                    }
                }
                c => {
                    token.push(c);
                    chars.next();
                }
            }
        }
        return None;
    }
    let is_name =
        |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-' || (dotted && c == '.');
    if text.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        let end = text.find(|c: char| !is_name(c)).unwrap_or(text.len());
        return Some((text[..end].to_string(), &text[end..]));
    }
    Some((
        text.chars().next().map(String::from).unwrap_or_default(),
        text,
    ))
}

/// `HexDigit`: a hexadecimal digit's value, 0 for anything else.
fn hex_digit(c: char) -> u8 {
    c.to_digit(16).map_or(0, |d| d as u8)
}

/// `ParseToken` with escapes: after spaces and tabs, a double-quoted string
/// (where `\` takes the next character as it is) or the text up to a space
/// or tab.
pub fn parse_token(text: &str) -> (String, &str) {
    let text = text.trim_start_matches([' ', '\t']);
    let mut token = String::new();
    if let Some(quoted) = text.strip_prefix('"') {
        let mut chars = quoted.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return (token, &quoted[i + 1..]),
                '\\' => match chars.next() {
                    Some((_, c)) => token.push(c),
                    None => return (token, ""),
                },
                c => token.push(c),
            }
        }
        return (token, "");
    }
    let end = text.find([' ', '\t']).unwrap_or(text.len());
    (text[..end].to_string(), &text[end..])
}

/// `appAtoi` (`atoi`): spaces, a sign and digits, clamped to an `int`; 0
/// without digits.
pub fn atoi(text: &str) -> i32 {
    let text = text.trim_start();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let mut n: i64 = 0;
    for c in digits.bytes().take_while(u8::is_ascii_digit) {
        n = (n * 10 + i64::from(c - b'0')).min(i64::from(i32::MAX) + 1);
    }
    let n = if negative { -n } else { n };
    n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `appAtof` (`atof`): spaces, then the longest prefix that's a decimal
/// number (`1.5`, `-.5e3`, `1.f` is 1); 0 without one.
pub fn atof(text: &str) -> f64 {
    let text = text.trim_start();
    let bytes = text.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end += 1;
    }
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let whole = digits(end);
    end += whole;
    let mut fraction = 0;
    if bytes.get(end) == Some(&b'.') {
        fraction = digits(end + 1);
        end += 1 + fraction;
    }
    if whole + fraction == 0 {
        return 0.0;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut exp = end + 1;
        if matches!(bytes.get(exp), Some(b'+' | b'-')) {
            exp += 1;
        }
        let n = digits(exp);
        if n > 0 {
            end = exp + n;
        }
    }
    // What's matched is a number Rust reads too, once a `.` that ends it is
    // gone (`1.`).
    text[..end].trim_end_matches('.').parse().unwrap_or(0.0)
}

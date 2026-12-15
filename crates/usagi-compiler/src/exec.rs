//! `#exec` lines, and the commands they give UCC's editor.
//!
//! UCC runs a class's `#exec`, `#AlwaysExec` and `#ForceExec` lines as it
//! parses the class, when it's making the package from scratch, as `ucc make`
//! does (`FScriptCompiler::CompileDirective`, `Editor/Src/UnScrCom.cpp:3730`).
//! The rest of the line, up to a `//` or `/*` comment (`GetRawToken`), goes
//! to `UEditorEngine::SafeExec` (`Editor/Src/UnEdSrv.cpp:387`), with the
//! class's package as the parent context. [`command`] reads a line as
//! `SafeExec` does: which command it is, and its arguments, found by the
//! same rules as the engine's `ParseCommand` and `Parse`
//! (`Core/Src/UnMisc.cpp`).

use std::path::{Path, PathBuf};

/// `RF_Public` and `RF_Standalone` (`Core/Inc/UnObjBas.h`): the flags of an
/// object `NEW` makes, unless it says otherwise.
const RF_PUBLIC: u32 = 0x0000_0004;
const RF_STANDALONE: u32 = 0x0008_0000;

/// `NAME_SIZE` (`Core/Inc/UnName.h`): a name is at most 63 characters.
const NAME_SIZE: usize = 64;

/// An `#exec` line of a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecLine {
    /// Its line in the file, from 1.
    pub line: usize,
    /// The directive as written, for messages (`#exec OBJ LOAD FILE=...`).
    pub text: String,
    /// The command line it gives the editor: what follows the directive,
    /// without the comment or the spaces at its end.
    pub command: String,
}

/// What `SafeExec` does with a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `LOAD` (and `OBJ LOAD`): loads the package file `file`, into the
    /// package named `package` if there is one.
    Load {
        file: String,
        package: Option<String>,
    },
    /// `NEW` (and `AUDIO IMPORT`, `FONT IMPORT`, `OBJ IMPORT`): makes an
    /// object of `class`, or with the factory class `class`, from `file`,
    /// named `name`, in `package` (a path: `Pkg.Group`).
    New {
        class: String,
        flags: u32,
        package: String,
        file: String,
        name: String,
        /// The rest of the line after the class, which a factory reads its
        /// properties from (`UObject::ParseParms`).
        parameters: String,
    },
    /// `TEXTURE IMPORT` (`UnEdSrv.cpp:532`): a texture named `name`, made
    /// from `file`, in `package` (a path: `Pkg.Group`), with `GROUP=`
    /// already appended to it.
    TextureImport {
        package: String,
        file: String,
        name: String,
        options: TextureOptions,
    },
    /// A command UCC runs that isn't one of the above: its words
    /// (`MESH IMPORT`).
    Other(String),
    /// A line UCC runs nothing for, and why.
    Nothing(String),
}

/// The options of `TEXTURE IMPORT`, read as it reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextureOptions {
    /// `MIPS=`, on unless it's off.
    pub mips: bool,
    /// `LODSET=`, a number (`Parse` of a `BYTE`).
    pub lod_set: Option<u8>,
    /// `ALPHA=` or `ALPHATEXTURE=`.
    pub alpha: bool,
    /// `NORMALLOD=`, 0 unless it's given.
    pub normal_lod: i32,
    pub masked: bool,
    pub modulated: bool,
    pub additive: bool,
    /// `NEXT=`, the texture that follows in an animation.
    pub next: Option<String>,
    /// `DXT=`: 1, 3, or 5 for anything else.
    pub dxt: Option<u8>,
    pub alpha_trick: bool,
    /// `UCLAMPMODE=` and `VCLAMPMODE=`: `Some(true)` for `CLAMP`,
    /// `Some(false)` for `WRAP`, in any case; anything else is ignored.
    pub u_clamp: Option<bool>,
    pub v_clamp: Option<bool>,
}

/// The `#exec` lines of `text`: the directives the lexer finds, so that one
/// in a comment or a string isn't taken, named `exec`, `alwaysexec` or
/// `forceexec` in any case.
pub fn exec_lines(text: &str) -> Vec<ExecLine> {
    use usagi_core::lexer::{TokenKind, lex};
    let lines = usagi_core::LineIndex::new(text);
    let mut out = Vec::new();
    for token in lex(text) {
        if token.kind != TokenKind::Directive {
            continue;
        }
        let directive = &text[token.span.clone()];
        let rest = directive[1..].trim_start_matches([' ', '\t']);
        let word_end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let word = &rest[..word_end];
        if !["exec", "alwaysexec", "forceexec"]
            .iter()
            .any(|w| word.eq_ignore_ascii_case(w))
        {
            continue;
        }
        let command = &rest[word_end..];
        let command = command.find("/*").map_or(command, |at| &command[..at]);
        out.push(ExecLine {
            line: lines.line(token.span.start),
            text: directive.trim_end().to_string(),
            command: command.trim_matches([' ', '\t']).to_string(),
        });
    }
    out
}

/// What `SafeExec` does with `line`, a command given while package `parent`
/// is compiled.
pub fn command(line: &str, parent: &str) -> Command {
    let mut s = line;
    let nothing = || Command::Nothing("UCC runs nothing for it".to_string());
    // The words of a command UCC runs, as written in upper case.
    let other = |words: &[&str]| Command::Other(words.join(" ").to_ascii_uppercase());
    // A command whose sub-commands are `subs`: one of them, or nothing.
    let sub = |s: &mut &str, word: &str, subs: &[&str]| {
        for name in subs {
            if parse_command(s, name) {
                return other(&[word, name]);
            }
        }
        nothing()
    };
    if parse_command(&mut s, "MACRO") || parse_command(&mut s, "EXEC") {
        return other(&["MACRO"]);
    }
    // `NODECA` is 1 (`UnEdSrv.cpp:13`): these are `ANIM` and `MESH`.
    if parse_command(&mut s, "DECAANIM") {
        return command(&format!("ANIM {s}"), parent);
    }
    if parse_command(&mut s, "DECAMESH") {
        return command(&format!("MESH {s}"), parent);
    }
    if parse_command(&mut s, "STATICMESH") {
        return sub(&mut s, "STATICMESH", &["IMPORT"]);
    }
    if parse_command(&mut s, "NEW") {
        return new(s, parent);
    }
    if parse_command(&mut s, "LOAD") {
        let Some(file) = parse(s, "FILE=", 256) else {
            return Command::Nothing("UCC warns \"Missing filename\"".to_string());
        };
        return Command::Load {
            file,
            package: parse(s, "Package=", 256),
        };
    }
    if parse_command(&mut s, "Texture") {
        if parse_command(&mut s, "Import") {
            return texture_import(s, parent);
        }
        return nothing();
    }
    if parse_command(&mut s, "FONT") {
        if parse_command(&mut s, "IMPORT") {
            return command(&format!("NEW FONTFACTORY {s}"), parent);
        }
        return sub(&mut s, "FONT", &["INFO", "UPDATE"]);
    }
    if parse_command(&mut s, "OBJ") {
        if parse_command(&mut s, "LOAD") {
            return command(&format!("LOAD {s}"), parent);
        }
        if parse_command(&mut s, "IMPORT")
            && let Some(class) = parse(s, "TYPE=", NAME_SIZE)
        {
            return command(&format!("NEW STANDALONE {class} {s}"), parent);
        }
        return nothing();
    }
    if parse_command(&mut s, "MESHMAP") {
        return sub(&mut s, "MESHMAP", &["SCALE", "SETTEXTURE"]);
    }
    if parse_command(&mut s, "ANIM") {
        return sub(&mut s, "ANIM", &["IMPORT", "SEQUENCE", "NOTIFY", "DIGEST"]);
    }
    if parse_command(&mut s, "MESH") {
        return sub(
            &mut s,
            "MESH",
            &[
                "SCALE",
                "SETTEXTURE",
                "MODELIMPORT",
                "FLIPFACES",
                "LODMODEL",
                "IMPORT",
                "DROPFRAMES",
                "ATTACHNAME",
                "DEFAULTANIM",
                "LODPARAMS",
                "ORIGIN",
                "BOUNDINGBOX",
                "SEQUENCE",
                "NOTIFY",
            ],
        );
    }
    if parse_command(&mut s, "AUDIO") {
        if parse_command(&mut s, "IMPORT") {
            return command(&audio_import(s, parent), parent);
        }
        return nothing();
    }
    if parse_command(&mut s, "PREFAB") {
        return sub(&mut s, "PREFAB", &["IMPORT"]);
    }
    nothing()
}

/// `NEW [STANDALONE|PUBLIC|PRIVATE] <class> ...` (`UnEdSrv.cpp:436`).
fn new(mut s: &str, parent: &str) -> Command {
    let mut flags = RF_PUBLIC | RF_STANDALONE;
    if parse_command(&mut s, "STANDALONE") {
    } else if parse_command(&mut s, "PUBLIC") {
        flags = RF_PUBLIC;
    } else if parse_command(&mut s, "PRIVATE") {
        flags = 0;
    }
    let class = parse_token(&mut s, 1024);
    let package = parse(s, "Package=", 4096).unwrap_or_else(|| parent.to_string());
    let file = parse(s, "File=", 4096).unwrap_or_default();
    let name = match parse(s, "Name=", 4096) {
        Some(name) => name,
        // Deduced from the file's name: past its last folder, up to its
        // first dot.
        None => {
            let base = file.rsplit(['\\', '/']).next().unwrap_or_default();
            base.split('.').next().unwrap_or_default().to_string()
        }
    };
    Command::New {
        class,
        flags,
        package,
        file,
        name,
        parameters: s.to_string(),
    }
}

/// The properties of a `TrueTypeFontFactory` that a `NEW` line's
/// `parameters` set, as `UObject::ParseParms` sets a factory's: each
/// property's `Name=` found as `Parse` finds it, its text read by the
/// property's type.
pub(crate) fn true_type_options(parameters: &str) -> usagi_io::TrueTypeOptions {
    let mut options = usagi_io::TrueTypeOptions::default();
    for name in usagi_io::TrueTypeOptions::property_names() {
        if let Some(text) = parse(parameters, &format!("{name}="), 4096) {
            options.import_text(name, &text);
        }
    }
    options
}

/// `TEXTURE IMPORT` (`UnEdSrv.cpp:532`). Its package, file and group are
/// read before the texture is made, and the options after.
fn texture_import(s: &str, parent: &str) -> Command {
    let package = parse(s, "Package=", NAME_SIZE).unwrap_or_else(|| parent.to_string());
    let file = parse(s, "File=", 256);
    let (Some(file), false) = (file, is_none(&package)) else {
        return Command::Nothing("UCC warns \"Missing file or name\"".to_string());
    };
    let name = match parse(s, "Name=", NAME_SIZE) {
        Some(name) => name,
        // Deduced from the file's name: past its last folder, up to its
        // first dot.
        None => {
            let base = file.rsplit(['\\', '/']).next().unwrap_or_default();
            let base: String = base.chars().take(NAME_SIZE - 1).collect();
            base.split('.').next().unwrap_or_default().to_string()
        }
    };
    let package = match parse(s, "GROUP=", NAME_SIZE).filter(|group| !is_none(group)) {
        Some(group) => format!("{package}.{group}"),
        None => package,
    };
    let clamp = |key: &str| {
        parse(s, key, 4096).and_then(|mode| match mode.to_ascii_uppercase().as_str() {
            "CLAMP" => Some(true),
            "WRAP" => Some(false),
            _ => None,
        })
    };
    let options = TextureOptions {
        mips: parse_ubool(s, "Mips=").unwrap_or(true),
        lod_set: find(s, "LODSet=").map(|at| atoi(&s[at + "LODSet=".len()..]) as u8),
        alpha: parse_ubool(s, "Alpha=") == Some(true)
            || parse_ubool(s, "ALPHATEXTURE=") == Some(true),
        normal_lod: find(s, "NormalLOD=").map_or(0, |at| atoi(&s[at + "NormalLOD=".len()..])),
        masked: parse_ubool(s, "MASKED=") == Some(true),
        modulated: parse_ubool(s, "MODULATED=") == Some(true),
        additive: parse_ubool(s, "ADDITIVE=") == Some(true),
        next: parse(s, "NEXT=", 4096),
        dxt: find(s, "DXT=").map(|at| match atoi(&s[at + "DXT=".len()..]) {
            1 => 1,
            3 => 3,
            _ => 5,
        }),
        alpha_trick: parse_ubool(s, "ALPHATRICK=") == Some(true),
        u_clamp: clamp("UCLAMPMODE="),
        v_clamp: clamp("VCLAMPMODE="),
    };
    Command::TextureImport {
        package,
        file,
        name,
        options,
    }
}

/// Whether a name read with `Parse( ..., FName& )` is `NAME_None`: empty,
/// or `None` in any case.
fn is_none(name: &str) -> bool {
    name.is_empty() || name.eq_ignore_ascii_case("None")
}

/// `ParseUBOOL`: the value after `key`, if there is one, as on if it's
/// `On`, `True` or `1` in any case (`GTrue` is `True`).
fn parse_ubool(s: &str, key: &str) -> Option<bool> {
    let value = parse(s, key, 16)?;
    Some(
        ["On", "True", "1"]
            .iter()
            .any(|on| value.eq_ignore_ascii_case(on)),
    )
}

/// `appAtoi` (`atoi`): the number at the start of `s`, after spaces and
/// tabs, with a sign; 0 if there's none. It wraps as a C compiler's does.
fn atoi(s: &str) -> i32 {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r']);
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let value = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i32, |n, d| {
            n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
        });
    if negative {
        value.wrapping_neg()
    } else {
        value
    }
}

/// The `NEW SOUND` line `AUDIO IMPORT` runs (`UnEdSrv.cpp:1444`). The file
/// is written back unquoted, and `GROUP=` is appended to the package.
fn audio_import(s: &str, parent: &str) -> String {
    let file = parse(s, "FILE=", 4096).unwrap_or_default();
    let package = parse(s, "PACKAGE=", 4096).unwrap_or_else(|| parent.to_string());
    let mut line = format!("NEW SOUND FILE={file} PACKAGE={package}");
    if let Some(group) = parse(s, "GROUP=", 4096) {
        line = format!("{line}.{group}");
    }
    if let Some(name) = parse(s, "NAME=", 4096) {
        line = format!("{line} NAME={name}");
    }
    line
}

/// `ParseCommand`: whether `s` starts, after spaces and tabs, with `word` in
/// any case and then a character that isn't a letter or digit; if it does,
/// moves `s` past it and the spaces and tabs after it.
fn parse_command(s: &mut &str, word: &str) -> bool {
    let rest = s.trim_start_matches([' ', '\t']);
    let matched = rest
        .get(..word.len())
        .is_some_and(|w| w.eq_ignore_ascii_case(word))
        && !rest[word.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if matched {
        *s = rest[word.len()..].trim_start_matches([' ', '\t']);
    } else {
        *s = rest;
    }
    matched
}

/// `appStrfind`: where `find` first is in `s`, in any case, at the start of
/// a word (not just after a letter or digit).
fn find(s: &str, find: &str) -> Option<usize> {
    let mut after_alnum = false;
    for (at, c) in s.char_indices() {
        if !after_alnum
            && s.get(at..at + find.len())
                .is_some_and(|w| w.eq_ignore_ascii_case(find))
        {
            return Some(at);
        }
        after_alnum = c.is_ascii_alphanumeric();
    }
    None
}

/// `Parse( Stream, Match, Value, MaxLen )`: the value after `key` in `s`,
/// no longer than `max - 1` characters. A quoted value runs to the closing
/// quote, with `\\` and `\"` escaped; any other ends at a space, tab, line
/// end or comma.
fn parse(s: &str, key: &str, max: usize) -> Option<String> {
    let start = &s[find(s, key)? + key.len()..];
    let limit = max - 1;
    if let Some(quoted) = start.strip_prefix('"') {
        let mut value = String::new();
        let mut chars = quoted.chars().peekable();
        while value.chars().count() < limit {
            let Some(mut c) = chars.next() else { break };
            if c == '"' {
                break;
            }
            if c == '\\' && matches!(chars.peek(), Some('\\' | '"')) {
                c = chars.next().expect("peeked");
            }
            value.push(c);
        }
        return Some(value);
    }
    let value: String = start.chars().take(limit).collect();
    let end = value
        .find([' ', '\r', '\n', '\t', ','])
        .unwrap_or(value.len());
    Some(value[..end].to_string())
}

/// `ParseToken( Str, UseEscape=0 )`: the next word of `s`, or the quoted
/// text, no longer than `max - 1` characters; moves `s` past it.
fn parse_token(s: &mut &str, max: usize) -> String {
    let rest = s.trim_start_matches([' ', '\t']);
    let (token, after) = match rest.strip_prefix('"') {
        Some(quoted) => {
            let end = quoted.find('"').unwrap_or(quoted.len());
            let after = quoted[end..].strip_prefix('"').unwrap_or(&quoted[end..]);
            (&quoted[..end], after)
        }
        None => {
            let end = rest.find([' ', '\t']).unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        }
    };
    *s = after;
    token.chars().take(max - 1).collect()
}

/// `appFExt`: a file's extension, after its last dot, past any drive and
/// `/` folders (not `\` ones: a dot in one makes the rest the extension).
pub fn file_extension(file: &str) -> &str {
    let file = file.split_once(':').map_or(file, |(_, rest)| rest);
    let file = file.rsplit('/').next().unwrap_or(file);
    file.rsplit('.').next().unwrap_or(file)
}

/// The file `file` names (`..\Pkg\Sounds\A.wav`, split on `\` and `/`),
/// from `folder`, as Windows finds it: each part in any case. `None` if
/// there's no such file.
pub fn resolve(folder: &Path, file: &str) -> Option<PathBuf> {
    walk(folder, file).filter(|p| p.is_file())
}

/// What `file` names from `folder`, each part in any case, if it's there.
fn walk(folder: &Path, file: &str) -> Option<PathBuf> {
    let mut at = folder.to_path_buf();
    for part in file.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => at.push(".."),
            _ if at.join(part).exists() => at.push(part),
            _ => {
                let lower = part.to_lowercase();
                let entry = std::fs::read_dir(&at)
                    .ok()?
                    .flatten()
                    .find(|e| e.file_name().to_string_lossy().to_lowercase() == lower)?;
                at.push(entry.file_name());
            }
        }
    }
    Some(at)
}

/// The files whose characters a `TrueTypeFontFactory` draws: those in
/// folder `path` (from `folder`, as [`resolve`] finds it) that `wildcard`
/// matches (`*` and `?`, in any case), in name order. None if either is
/// empty or the folder isn't there.
pub fn character_files(folder: &Path, path: &str, wildcard: &str) -> Vec<PathBuf> {
    if path.is_empty() || wildcard.is_empty() {
        return Vec::new();
    }
    let Some(dir) = walk(folder, path).filter(|p| p.is_dir()) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let pattern: Vec<char> = wildcard.to_lowercase().chars().collect();
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter(|e| {
            let name: Vec<char> = e
                .file_name()
                .to_string_lossy()
                .to_lowercase()
                .chars()
                .collect();
            wildcard_matches(&pattern, &name)
        })
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// Whether `name` matches `pattern`, with `*` any run of characters and
/// `?` any one.
fn wildcard_matches(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| wildcard_matches(rest, &name[i..])),
        Some((&p, rest)) => name
            .split_first()
            .is_some_and(|(&n, tail)| (p == '?' || p == n) && wildcard_matches(rest, tail)),
    }
}

/// Whether `package` (`PACKAGE=` of an `OBJ LOAD`: `Pkg`, or `Pkg.Group`)
/// is in package `name`.
pub(crate) fn is_this_package(package: &str, name: &str) -> bool {
    let first = package.split('.').next().unwrap_or_default();
    first.eq_ignore_ascii_case(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_files_are_matched_by_wildcard_in_any_case() {
        let dir = tempfile::tempdir().unwrap();
        let chars = dir.path().join("Chars");
        std::fs::create_dir(&chars).unwrap();
        for name in ["b.TXT", "a.txt", "c.int", "ab"] {
            std::fs::write(chars.join(name), "x").unwrap();
        }
        let package = dir.path().join("Pkg");
        std::fs::create_dir(&package).unwrap();
        let names = |path: &str, wildcard: &str| -> Vec<String> {
            character_files(&package, path, wildcard)
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(names("..\\chars", "*.txt"), ["a.txt", "b.TXT"]);
        assert_eq!(names("../Chars", "a?"), ["ab"]);
        assert_eq!(names("../Chars", "*"), ["a.txt", "ab", "b.TXT", "c.int"]);
        assert!(names("../Missing", "*").is_empty());
        assert!(names("../Chars", "").is_empty());
        // A file is not a folder.
        assert!(names("../Chars/a.txt", "*").is_empty());
    }

    /// `super::command`, without the parameters a `NEW` keeps (which
    /// `new_keeps_its_parameters_for_the_factory` checks).
    fn command(line: &str, parent: &str) -> Command {
        match super::command(line, parent) {
            Command::New {
                class,
                flags,
                package,
                file,
                name,
                ..
            } => Command::New {
                class,
                flags,
                package,
                file,
                name,
                parameters: String::new(),
            },
            other => other,
        }
    }

    #[test]
    fn new_keeps_its_parameters_for_the_factory() {
        let line = r#"new TrueTypeFontFactory Name=Bahn72 FontName="Bahnschrift SemiLight Condensed" Height=72 AntiAlias=1 XPad=2 Kerning=0 UnicodeRange="2100-214F,25A0-26FF" Style=700 Chars="0123456789:/|-+£""#;
        let Command::New { parameters, .. } = super::command(line, "P") else {
            panic!("not NEW");
        };
        assert!(parameters.starts_with(" Name=Bahn72"), "{parameters}");
        let options = true_type_options(&parameters);
        assert_eq!(options.font_name, "Bahnschrift SemiLight Condensed");
        assert_eq!(
            (options.height, options.x_pad, options.style),
            (72.0, 2, 700)
        );
        assert!(options.anti_alias);
        assert_eq!(options.unicode_range, "2100-214F,25A0-26FF");
        assert_eq!(options.chars, "0123456789:/|-+£");
        // What isn't given is the factory's default.
        assert_eq!((options.u_size, options.y_pad), (256, 1));
        assert!(options.mipmaps);
        // usagi's own `Mipmaps`, read as the factory's properties are.
        assert!(!true_type_options(" Name=F Compression=8 Mipmaps=0").mipmaps);
        // `Name=` is the object's, not a property; `FontName=` isn't found
        // in `XFontName=`.
        let options = true_type_options(" XFontName=A Height=9");
        assert_eq!(options.font_name, "MS Sans Serif");
    }

    fn new(class: &str, flags: u32, package: &str, file: &str, name: &str) -> Command {
        Command::New {
            class: class.into(),
            flags,
            package: package.into(),
            file: file.into(),
            name: name.into(),
            parameters: String::new(),
        }
    }

    #[test]
    fn lines_are_found_by_the_lexer() {
        let text = "class A extends Object;\n\
            #exec OBJ LOAD FILE=A.utx // a comment\n\
            // #exec OBJ LOAD FILE=B.utx\n\
            /* #exec OBJ LOAD FILE=C.utx */\n\
            \t#ForceExec AUDIO IMPORT FILE=D.wav /* inline */ \n\
            #AlwaysExec   new sound file=E.wav\n\
            #error nope\n\
            #execute nope\n";
        let lines = exec_lines(text);
        let got: Vec<_> = lines.iter().map(|l| (l.line, l.command.as_str())).collect();
        assert_eq!(
            got,
            [
                (2, "OBJ LOAD FILE=A.utx"),
                (5, "AUDIO IMPORT FILE=D.wav"),
                (6, "new sound file=E.wav"),
            ]
        );
        assert_eq!(lines[0].text, "#exec OBJ LOAD FILE=A.utx");
    }

    #[test]
    fn loads() {
        for (line, file, package) in [
            ("OBJ LOAD FILE=UT2003Fonts.utx", "UT2003Fonts.utx", None),
            ("obj load file=\"UT2003Fonts.utx\"", "UT2003Fonts.utx", None),
            (
                r"OBJ LOAD FIlE=..\KFMod254\Textures\2K4Menus.utx",
                r"..\KFMod254\Textures\2K4Menus.utx",
                None,
            ),
            (
                r#"obj load file="..\Textures\TurboGUI.utx" package=KFTurboGUI"#,
                r"..\Textures\TurboGUI.utx",
                Some("KFTurboGUI"),
            ),
            // `LOAD` matches before `OBJ`, and `FILE=` is found anywhere.
            ("load obj FILE=JWAssaultMeshes", "JWAssaultMeshes", None),
            ("OBJ LOAD FILE=\"\"", "", None),
        ] {
            assert_eq!(
                command(line, "P"),
                Command::Load {
                    file: file.into(),
                    package: package.map(Into::into)
                },
                "{line}"
            );
        }
        assert_eq!(
            command("OBJ LOAD PACKAGE=A", "P"),
            Command::Nothing("UCC warns \"Missing filename\"".into())
        );
    }

    #[test]
    fn audio_import_is_new_sound() {
        assert_eq!(
            command(
                r#"AUDIO IMPORT FILE="..\DH_AdminMenuMutator\Sounds\Submarine-Klaxon.wav" NAME="Klaxon""#,
                "DH_AdminMenuMutator"
            ),
            new(
                "SOUND",
                RF_PUBLIC | RF_STANDALONE,
                "DH_AdminMenuMutator",
                r"..\DH_AdminMenuMutator\Sounds\Submarine-Klaxon.wav",
                "Klaxon"
            )
        );
        assert_eq!(
            command(
                r#"AUDIO IMPORT FILE="Sounds\Cow\walknc.WAV" NAME="walknc" GROUP="Cow""#,
                "SkaarjPack"
            ),
            new(
                "SOUND",
                RF_PUBLIC | RF_STANDALONE,
                "SkaarjPack.Cow",
                r"Sounds\Cow\walknc.WAV",
                "walknc"
            )
        );
        // No name: the file's, up to its first dot.
        assert_eq!(
            command(r"AUDIO IMPORT FILE=Sounds\a.b.wav PACKAGE=Q", "P"),
            new(
                "SOUND",
                RF_PUBLIC | RF_STANDALONE,
                "Q",
                r"Sounds\a.b.wav",
                "a"
            )
        );
        // The file is written back unquoted, so a space ends it.
        assert_eq!(
            command(r#"AUDIO IMPORT FILE="My Sound.wav""#, "P"),
            new("SOUND", RF_PUBLIC | RF_STANDALONE, "P", "My", "My")
        );
        assert!(matches!(command("AUDIO EXPORT", "P"), Command::Nothing(_)));
    }

    #[test]
    fn new_takes_flags_class_and_names() {
        assert_eq!(
            command(
                r#"new TrueTypeFontFactory Name=Bahn72 FontName="Bahnschrift SemiLight" Height=72"#,
                "Fonts"
            ),
            new(
                "TrueTypeFontFactory",
                RF_PUBLIC | RF_STANDALONE,
                "Fonts",
                "",
                "Bahn72"
            )
        );
        assert_eq!(
            command(r#"NEW StaticMesh File="models\TexPropCube.Ase""#, "P"),
            new(
                "StaticMesh",
                RF_PUBLIC | RF_STANDALONE,
                "P",
                r"models\TexPropCube.Ase",
                "TexPropCube"
            )
        );
        assert_eq!(
            command("NEW PUBLIC Sound FILE=a/b.wav", "P"),
            new("Sound", RF_PUBLIC, "P", "a/b.wav", "b")
        );
        assert_eq!(
            command("NEW PRIVATE \"Sound\" FILE=a.wav", "P"),
            new("Sound", 0, "P", "a.wav", "a")
        );
        assert_eq!(
            command("NEW STANDALONE Sound", "P"),
            new("Sound", RF_PUBLIC | RF_STANDALONE, "P", "", "")
        );
        // `FONT IMPORT` and `OBJ IMPORT` are `NEW`s too.
        assert_eq!(
            command(
                r#"Font Import File=Textures\SmallFont.bmp Name="DefaultFont""#,
                "Engine"
            ),
            new(
                "FONTFACTORY",
                RF_PUBLIC | RF_STANDALONE,
                "Engine",
                r"Textures\SmallFont.bmp",
                "DefaultFont"
            )
        );
        assert_eq!(
            command("OBJ IMPORT TYPE=Sound FILE=a.wav", "P"),
            new("Sound", RF_PUBLIC | RF_STANDALONE, "P", "a.wav", "a")
        );
        assert!(matches!(
            command("OBJ IMPORT FILE=a.wav", "P"),
            Command::Nothing(_)
        ));
        assert!(matches!(command("OBJ SAVE", "P"), Command::Nothing(_)));
    }

    #[test]
    fn texture_import_reads_its_options_as_unrealed_does() {
        let texture = |line: &str| match command(line, "P") {
            Command::TextureImport {
                package,
                file,
                name,
                options,
            } => (package, file, name, options),
            other => panic!("{line}: {other:?}"),
        };
        // Named after the file, up to its first dot; mipmaps unless off.
        let (package, file, name, options) = texture("Texture Import File=Textures\\Bad.x.pcx");
        assert_eq!(
            (package.as_str(), file.as_str(), name.as_str()),
            ("P", "Textures\\Bad.x.pcx", "Bad")
        );
        assert_eq!(
            options,
            TextureOptions {
                mips: true,
                ..TextureOptions::default()
            }
        );
        let (package, _, name, options) = texture(
            "TEXTURE IMPORT NAME=\"T\" FILE=a/b.tga PACKAGE=Q GROUP=Skins MIPS=Off \
             LODSET=3 ALPHATEXTURE=true NORMALLOD=-2 MASKED=1 MODULATED=On ADDITIVE=1 \
             NEXT=U DXT=3 ALPHATRICK=1 UCLAMPMODE=clamp VCLAMPMODE=Wrap",
        );
        assert_eq!((package.as_str(), name.as_str()), ("Q.Skins", "T"));
        assert_eq!(
            options,
            TextureOptions {
                mips: false,
                lod_set: Some(3),
                alpha: true,
                normal_lod: -2,
                masked: true,
                modulated: true,
                additive: true,
                next: Some("U".into()),
                dxt: Some(3),
                alpha_trick: true,
                u_clamp: Some(true),
                v_clamp: Some(false),
            }
        );
        // `ALPHA=`; a `LODSET=` with no number is 0; a `DXT=` other than 1
        // or 3 is 5; a clamp mode that's neither is left; a group of `None`
        // is none.
        let (package, _, _, options) = texture(
            "TEXTURE IMPORT FILE=a.pcx ALPHA=1 LODSET=x DXT=1 UCLAMPMODE=Mirror GROUP=None",
        );
        assert_eq!(package, "P");
        assert!(options.alpha);
        assert_eq!(
            (options.lod_set, options.dxt, options.u_clamp),
            (Some(0), Some(1), None)
        );
        assert_eq!(texture("TEXTURE IMPORT FILE=a.pcx DXT=2").3.dxt, Some(5));
        // No file, or a package of `None`: UCC warns and makes nothing.
        for line in [
            "TEXTURE IMPORT NAME=A",
            "TEXTURE IMPORT FILE=a.pcx PACKAGE=None",
        ] {
            assert!(matches!(command(line, "P"), Command::Nothing(_)), "{line}");
        }
        assert_eq!(atoi("+12x"), 12);
        assert_eq!(atoi(" \t7"), 7);
    }

    #[test]
    fn other_commands_are_named() {
        for (line, words) in [
            (
                "MESH IMPORT MESH=A ANIVFILE=x_a.3d DATAFILE=x_d.3d",
                "MESH IMPORT",
            ),
            ("MESH ORIGIN MESH=A X=0", "MESH ORIGIN"),
            ("MESHMAP SCALE MESHMAP=A X=1", "MESHMAP SCALE"),
            ("STATICMESH IMPORT NAME=A FILE=a.lwo", "STATICMESH IMPORT"),
            (
                "DECAMESH MODELIMPORT MESH=A MODELFILE=a.psk",
                "MESH MODELIMPORT",
            ),
            ("DECAANIM DIGEST ANIM=A", "ANIM DIGEST"),
            ("ANIM IMPORT ANIM=A ANIMFILE=a.psa", "ANIM IMPORT"),
            ("FONT UPDATE FONT=A", "FONT UPDATE"),
            ("PREFAB IMPORT FILE=a.t3d", "PREFAB IMPORT"),
            ("MACRO a.mac", "MACRO"),
            ("EXEC a.mac", "MACRO"),
        ] {
            assert_eq!(command(line, "P"), Command::Other(words.into()), "{line}");
        }
        for line in [
            "STATICMESH SETPROJECTION MESH=A AREAID=1",
            "MESH WHATEVER",
            "MESHMAP NEW MESHMAP=A MESH=A",
            "ANIM SCALE",
            "TEXTURE EXPORT",
            "FONT",
            "PREFAB EXPORT",
            "TEXTUREIMPORT FILE=a.pcx",
            "",
        ] {
            assert!(matches!(command(line, "P"), Command::Nothing(_)), "{line}");
        }
    }

    #[test]
    fn parse_finds_keys_at_word_starts() {
        // `FILE=` isn't found in `ANIVFILE=`.
        assert_eq!(parse("ANIVFILE=a DATAFILE=b", "FILE=", 256), None);
        assert_eq!(
            parse("ANIVFILE=a FILE=b", "FILE=", 256).as_deref(),
            Some("b")
        );
        // But it is after a character that isn't a letter or digit.
        assert_eq!(parse("X_FILE=c", "FILE=", 256).as_deref(), Some("c"));
        assert_eq!(parse("a,b=c", "B=", 256).as_deref(), Some("c"));
        // Unquoted values end at a space, tab, line end or comma.
        for s in ["K=v w", "K=v\tw", "K=v,w", "K=v\rw", "K=v\nw"] {
            assert_eq!(parse(s, "k=", 256).as_deref(), Some("v"), "{s:?}");
        }
        // Quoted ones run to the quote, with `\\` and `\"` escaped.
        assert_eq!(
            parse(r#"K="a \"b\" \\ \c"x"#, "K=", 256).as_deref(),
            Some(r#"a "b" \ \c"#)
        );
        assert_eq!(
            parse(r#"K="unclosed"#, "K=", 256).as_deref(),
            Some("unclosed")
        );
        assert_eq!(parse(r#"K="a\"#, "K=", 256).as_deref(), Some(r"a\"));
        // At most `max - 1` characters.
        assert_eq!(parse("K=abcdef", "K=", 4).as_deref(), Some("abc"));
        assert_eq!(parse("K=\"abcdef\"", "K=", 4).as_deref(), Some("abc"));
        assert_eq!(parse("K=", "K=", 4).as_deref(), Some(""));
    }

    #[test]
    fn tokens_and_commands() {
        let mut s = "  \"a b\"rest";
        assert_eq!(parse_token(&mut s, 1024), "a b");
        assert_eq!(s, "rest");
        let mut s = "\"open";
        assert_eq!(parse_token(&mut s, 1024), "open");
        assert_eq!(s, "");
        let mut s = "word\tnext";
        assert_eq!(parse_token(&mut s, 3), "wo");
        assert_eq!(s, "\tnext");
        // A command is a whole word.
        let mut s = " NEWS";
        assert!(!parse_command(&mut s, "NEW"));
        let mut s = "new.x";
        assert!(parse_command(&mut s, "NEW"));
        assert_eq!(s, ".x");
    }

    #[test]
    fn extensions() {
        assert_eq!(file_extension(r"..\DH\Sounds\Klaxon.wav"), "wav");
        assert_eq!(file_extension("C:a.WAV"), "WAV");
        assert_eq!(file_extension("dir.x/file"), "file");
        assert_eq!(file_extension(r"..\Sounds\noext"), r"\Sounds\noext");
    }

    #[test]
    fn files_are_found_in_any_case() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("Pkg");
        std::fs::create_dir_all(package.join("Sounds").join("Cow")).unwrap();
        std::fs::write(package.join("Sounds").join("Cow").join("WALK.wav"), "x").unwrap();
        let found = package.join("Sounds").join("Cow").join("WALK.wav");
        for file in [
            r"Sounds\Cow\WALK.wav",
            r"sounds\cow\walk.WAV",
            "./Sounds//Cow/walk.wav",
            r"..\Pkg\Sounds\Cow\walk.wav",
        ] {
            let got = resolve(&package, file).unwrap();
            assert_eq!(
                got.canonicalize().unwrap(),
                found.canonicalize().unwrap(),
                "{file}"
            );
        }
        assert_eq!(resolve(&package, r"Sounds\Cow\Run.wav"), None);
        assert_eq!(resolve(&package, r"Nowhere\walk.wav"), None);
        // A folder isn't a file.
        assert_eq!(resolve(&package, "Sounds"), None);
    }
}

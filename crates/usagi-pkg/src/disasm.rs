//! Bytecode as text: a [`Script`]'s expressions as the engine runs them,
//! one token to a [`Node`], with object references as paths, names as
//! text and jump targets as labels.
//!
//! [`Script`] holds the expressions as `SerializeExpr` reads them, which
//! isn't always how they run: `EX_BoolVariable` is followed by the variable
//! it reads, and `EX_DelegateFunction` by its call's arguments, but
//! `SerializeExpr` reads neither as an operand (`Core/Src/UnClass.cpp`), so
//! they come after the expression they're in. The disassembler puts the
//! tokens back in a row, in the order they're stored, and reads them
//! again as `execBoolVariable` and `execDelegateFunction` do
//! (`Core/Src/UnCorSc.cpp`): the variable as `EX_BoolVariable`'s operand,
//! and the arguments as the delegate call's.
//!
//! Jump targets (`EX_Jump`, `EX_JumpIfNot`, `EX_Case`, `EX_Iterator`) are
//! offsets in the code in memory, which change for every later target when
//! a statement before them does. They're written as labels instead: a
//! state's labels by their names (`Begin`), and the others `L1`, `L2`, ...
//! in order. A target that isn't where a statement starts is written as its
//! offset (`@001A`).
//!
//! Where the source is (`EX_DebugInfo`'s line and position, `EX_Assert`'s
//! line) is left out unless [`Options::positions`] asks for it: it changes
//! whenever a line above it does.

use std::collections::{BTreeSet, HashMap};

use crate::archive::NameRef;
use crate::script::{DEBUG_INFO_VERSION, Expr, Script};
use crate::{ObjectRef, Package, Result};

/// A native function, found by its number: its path (`Core.Object.Less_IntInt`),
/// and an operator's symbol (`<`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NativeFunction {
    pub path: String,
    /// The name it's called by, if it isn't the function's own: an
    /// operator's symbol.
    pub symbol: Option<String>,
}

/// The functions with a native number (`native(150)`). A call to a native
/// function stores its number alone, which the engine looks up in its
/// table of natives (`GNatives`): what that number is depends on the
/// packages the game loads, not on the package the call is in.
pub trait Natives {
    /// The functions declared with number `index`: none if it isn't known,
    /// more than one if packages declare it twice.
    fn natives(&self, index: u16) -> Vec<NativeFunction>;
}

impl Natives for HashMap<u16, Vec<NativeFunction>> {
    fn natives(&self, index: u16) -> Vec<NativeFunction> {
        self.get(&index).cloned().unwrap_or_default()
    }
}

/// How to write the code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Where the source is: `EX_DebugInfo`'s line and position, and
    /// `EX_Assert`'s line.
    pub positions: bool,
}

/// What a token refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An object, by its path (`Engine.Pawn.Health`).
    Object(String),
    /// A place in the code, by its offset in memory.
    Code(usize),
}

/// A token and its operands, as the engine runs them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// Where it starts in the code in memory.
    pub offset: usize,
    /// The label of a statement that something jumps to.
    pub label: Option<String>,
    /// What it is to the token it's an operand of (`variable`, `arg 1`);
    /// `None` for a statement.
    pub role: Option<String>,
    /// The token's name and what's stored with it: `JumpIfNot L1`,
    /// `LocalVariable Damage`, `IntConst 5`.
    pub op: String,
    /// What's known about it that isn't stored: the function a native
    /// call's number is (`Core.Object.Less_IntInt [<]`). Not compared.
    pub note: Option<String>,
    /// What it refers to, if anything: the object, or the place it jumps
    /// to.
    pub target: Option<Target>,
    /// What kind of token it is.
    pub kind: Kind,
    /// Its operands.
    pub children: Vec<Node>,
}

/// What kind of token a [`Node`] is, for colouring it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Where the code goes next: `Jump`, `JumpIfNot`, `Switch`, `Case`,
    /// `Return`, `Stop`, `Assert`, iterators, `GotoLabel`, `Skip`.
    Control,
    /// A call: `Native`, `VirtualFunction`, `FinalFunction`,
    /// `GlobalFunction`, `DelegateFunction`, `New`.
    Call,
    /// A variable, a member of one, or an assignment to one.
    Variable,
    /// A constant value.
    Constant,
    /// What's there for the engine's sake, and does nothing:
    /// `Nothing`, `EndOfScript`, `EndFunctionParms`, `LabelTable`,
    /// `DebugInfo`.
    Filler,
    /// Anything else: casts, comparisons of structs, ...
    Other,
}

/// What a piece of a node's text is, for colouring it (see
/// [`Node::parts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    /// A token's name, or a constant's name and value.
    Token(Kind),
    /// What's stored with a token that isn't a constant: a variable's or
    /// function's name, a number.
    Plain,
    /// Where a jump goes: a label or an offset.
    Label,
    /// A note's function.
    Function,
    /// A note's operator symbol, in brackets.
    Symbol,
    /// Spaces, brackets and commas.
    Punctuation,
}

impl Node {
    /// The token and its operands on one line: `Let (LocalVariable X,
    /// IntConst 5)`.
    pub fn text(&self) -> String {
        self.render(true)
    }

    /// [`text`](Node::text) without notes: what's stored alone, for
    /// comparing.
    pub fn key(&self) -> String {
        self.render(false)
    }

    /// [`text`](Node::text) in pieces, each with what it is: joined, they
    /// are the text.
    pub fn parts(&self) -> Vec<(Part, String)> {
        let mut parts = Vec::new();
        self.push_parts(&mut parts);
        parts
    }

    fn push_parts(&self, parts: &mut Vec<(Part, String)>) {
        let token = Part::Token(self.kind);
        match self.op.split_once(' ') {
            Some((name, rest)) if self.kind != Kind::Constant => {
                parts.push((token, name.to_string()));
                parts.push((Part::Punctuation, " ".to_string()));
                let rest_part = match self.target {
                    Some(Target::Code(_)) => Part::Label,
                    _ if self.kind == Kind::Filler => token,
                    _ => Part::Plain,
                };
                parts.push((rest_part, rest.to_string()));
            }
            _ => parts.push((token, self.op.clone())),
        }
        if let Some(note) = &self.note {
            parts.push((Part::Punctuation, " ".to_string()));
            for (i, function) in note.split(" | ").enumerate() {
                if i > 0 {
                    parts.push((Part::Punctuation, " | ".to_string()));
                }
                match function.split_once(" [") {
                    Some((path, symbol)) => {
                        parts.push((Part::Function, path.to_string()));
                        parts.push((Part::Punctuation, " ".to_string()));
                        parts.push((Part::Symbol, format!("[{}", symbol)));
                    }
                    None => parts.push((Part::Function, function.to_string())),
                }
            }
        }
        if !self.children.is_empty() {
            parts.push((Part::Punctuation, " (".to_string()));
            for (i, child) in self.children.iter().enumerate() {
                if i > 0 {
                    parts.push((Part::Punctuation, ", ".to_string()));
                }
                child.push_parts(parts);
            }
            parts.push((Part::Punctuation, ")".to_string()));
        }
    }

    fn render(&self, notes: bool) -> String {
        let mut text = self.op.clone();
        if let Some(note) = self.note.as_ref().filter(|_| notes) {
            text.push(' ');
            text.push_str(note);
        }
        if !self.children.is_empty() {
            let children: Vec<String> = self.children.iter().map(|c| c.render(notes)).collect();
            text.push_str(&format!(" ({})", children.join(", ")));
        }
        text
    }
}

/// A script's statements.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub statements: Vec<Node>,
}

impl Listing {
    /// One line for each statement, with its label: `L1: Return (Nothing)`.
    /// Without offsets, which change whenever an earlier statement does.
    pub fn lines(&self) -> Vec<String> {
        self.lines_with(Node::text)
    }

    /// [`lines`](Listing::lines) without notes, for comparing: only what's
    /// stored.
    pub fn keys(&self) -> Vec<String> {
        self.lines_with(Node::key)
    }

    fn lines_with(&self, text: fn(&Node) -> String) -> Vec<String> {
        self.statements
            .iter()
            .map(|node| match &node.label {
                Some(label) => format!("{}: {}", label, text(node)),
                None => text(node),
            })
            .collect()
    }

    /// A place in the code, as the listing writes it: the label of the
    /// statement there, or its offset (`@001A`).
    pub fn place(&self, offset: usize) -> String {
        self.statements
            .iter()
            .find(|node| node.offset == offset)
            .and_then(|node| node.label.clone())
            .unwrap_or_else(|| at(offset))
    }
}

/// An offset as the listing writes one that has no label.
fn at(offset: usize) -> String {
    format!("@{:04X}", offset)
}

/// `script`, the code of export `owner` in `package` (a function, state or
/// class), as statements. References to the owner's own fields (a
/// function's parameters and locals) are written by their name alone, any
/// other by its path.
///
/// # Errors
///
/// [`Error::InvalidData`](crate::Error::InvalidData) if the code can't be
/// laid out in memory (see [`Script::offsets`]); never for code that was
/// read.
pub fn disassemble(
    package: &Package,
    owner: Option<usize>,
    script: &Script,
    natives: &dyn Natives,
    options: Options,
) -> Result<Listing> {
    let offsets = script.offsets()?;
    let mut tokens = Vec::new();
    for expr in &script.exprs {
        flatten(expr, &mut tokens);
    }
    let tokens: Vec<Token> = offsets
        .into_iter()
        .zip(tokens)
        .map(|(offset, expr)| Token { offset, expr })
        .collect();
    let mut reader = Reader {
        tokens: &tokens,
        at: 0,
    };
    let mut raw = Vec::new();
    while reader.at < tokens.len() {
        raw.push(reader.node(None));
    }
    let labels = labels(&tokens, &raw, package);
    let writer = Writer {
        package,
        owner,
        natives,
        options,
        labels: &labels,
    };
    Ok(Listing {
        statements: raw.iter().map(|node| writer.node(node, true)).collect(),
    })
}

/// A token: an expression without its operands, and where it starts.
#[derive(Clone, Copy)]
struct Token<'a> {
    offset: usize,
    expr: &'a Expr,
}

/// The end of a call's arguments, which [`Call::args`](crate::script::Call)
/// doesn't hold.
static END_FUNCTION_PARMS: Expr = Expr::EndFunctionParms;

/// `expr` and its operands, in the order they're stored.
fn flatten<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    out.push(expr);
    for operand in operands(expr) {
        flatten(operand, out);
    }
}

/// An expression's operands as `SerializeExpr` reads them, in order.
fn operands(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::Return(e)
        | Expr::Switch { expr: e, .. }
        | Expr::JumpIfNot { condition: e, .. }
        | Expr::Assert { condition: e, .. }
        | Expr::Case { value: Some(e), .. }
        | Expr::GotoLabel(e)
        | Expr::EatString(e)
        | Expr::MetaCast { expr: e, .. }
        | Expr::Skip { expr: e, .. }
        | Expr::DynamicCast { expr: e, .. }
        | Expr::Iterator { expr: e, .. }
        | Expr::StructMember { expr: e, .. }
        | Expr::DynArrayLength(e)
        | Expr::PrimitiveCast { expr: e, .. } => vec![e],
        Expr::Let { variable, value }
        | Expr::LetBool { variable, value }
        | Expr::LetDelegate { variable, value } => vec![variable, value],
        Expr::DynArrayElement { index, array } | Expr::ArrayElement { index, array } => {
            vec![index, array]
        }
        Expr::New {
            outer,
            name,
            flags,
            class,
        } => vec![outer, name, flags, class],
        Expr::ClassContext(context) | Expr::Context(context) => {
            vec![&context.object, &context.expr]
        }
        Expr::StructCmpEq { left, right, .. } | Expr::StructCmpNe { left, right, .. } => {
            vec![left, right]
        }
        Expr::DynArrayInsert {
            array,
            index,
            count,
        }
        | Expr::DynArrayRemove {
            array,
            index,
            count,
        } => vec![array, index, count],
        Expr::VirtualFunction { call, .. }
        | Expr::FinalFunction { call, .. }
        | Expr::GlobalFunction { call, .. }
        | Expr::Native { call, .. } => {
            let mut operands: Vec<&Expr> = call.args.iter().collect();
            operands.push(&END_FUNCTION_PARMS);
            operands.extend(call.debug_info.as_deref());
            operands
        }
        _ => Vec::new(),
    }
}

/// What each operand of an expression is, as the engine runs it; calls
/// and `EX_BoolVariable` are read by [`Reader::node`] instead.
fn roles(expr: &Expr) -> &'static [&'static str] {
    match expr {
        Expr::Return(_)
        | Expr::Switch { .. }
        | Expr::Case { value: Some(_), .. }
        | Expr::EatString(_)
        | Expr::MetaCast { .. }
        | Expr::Skip { .. }
        | Expr::DynamicCast { .. }
        | Expr::PrimitiveCast { .. } => &["value"],
        Expr::JumpIfNot { .. } | Expr::Assert { .. } => &["condition"],
        Expr::GotoLabel(_) => &["label"],
        Expr::Iterator { .. } => &["iterator"],
        Expr::StructMember { .. } => &["struct"],
        Expr::DynArrayLength(_) => &["array"],
        Expr::Let { .. } | Expr::LetBool { .. } | Expr::LetDelegate { .. } => {
            &["variable", "value"]
        }
        Expr::DynArrayElement { .. } | Expr::ArrayElement { .. } => &["index", "array"],
        Expr::New { .. } => &["outer", "name", "flags", "class"],
        Expr::ClassContext(_) | Expr::Context(_) => &["object", "member"],
        Expr::StructCmpEq { .. } | Expr::StructCmpNe { .. } => &["left", "right"],
        Expr::DynArrayInsert { .. } | Expr::DynArrayRemove { .. } => &["array", "index", "count"],
        _ => &[],
    }
}

/// A node before it's written: its token, and its operands.
struct Raw<'a> {
    token: Token<'a>,
    role: Option<String>,
    children: Vec<Raw<'a>>,
}

/// Reads tokens as the engine runs them.
struct Reader<'a, 'b> {
    tokens: &'b [Token<'a>],
    at: usize,
}

impl<'a> Reader<'a, '_> {
    /// The token at `at` and its operands. There must be one.
    fn node(&mut self, role: Option<String>) -> Raw<'a> {
        let token = self.tokens[self.at];
        self.at += 1;
        let mut children = Vec::new();
        match token.expr {
            Expr::BoolVariable => children.extend(self.operand("variable")),
            Expr::VirtualFunction { .. }
            | Expr::FinalFunction { .. }
            | Expr::GlobalFunction { .. }
            | Expr::Native { .. }
            | Expr::DelegateFunction { .. } => {
                // The arguments, to `EX_EndFunctionParms`, which is left out.
                while let Some(next) = self.tokens.get(self.at) {
                    if *next.expr == Expr::EndFunctionParms {
                        self.at += 1;
                        break;
                    }
                    let role = format!("arg {}", children.len() + 1);
                    children.push(self.node(Some(role)));
                }
                // `HANDLE_OPTIONAL_DEBUG_INFO`.
                if self.tokens.get(self.at).is_some_and(|next| {
                    matches!(next.expr, Expr::DebugInfo { version, .. } if *version == DEBUG_INFO_VERSION)
                }) {
                    children.push(self.node(Some("debug info".to_string())));
                }
            }
            expr => {
                for role in roles(expr) {
                    children.extend(self.operand(role));
                }
            }
        }
        Raw {
            token,
            role,
            children,
        }
    }

    /// The next token and its operands, if the code doesn't end first.
    fn operand(&mut self, role: &str) -> Option<Raw<'a>> {
        (self.at < self.tokens.len()).then(|| self.node(Some(role.to_string())))
    }
}

/// The labels of the statements something jumps to, by their offset: a
/// state's labels by their names, the others numbered in order.
fn labels(tokens: &[Token], statements: &[Raw], package: &Package) -> HashMap<usize, String> {
    let starts: BTreeSet<usize> = statements.iter().map(|s| s.token.offset).collect();
    let mut labels = HashMap::new();
    let mut targets = BTreeSet::new();
    for token in tokens {
        match token.expr {
            Expr::Jump(offset) | Expr::JumpIfNot { offset, .. } | Expr::Iterator { offset, .. } => {
                targets.insert(usize::from(*offset));
            }
            Expr::Case { offset, .. } if *offset != 0xFFFF => {
                targets.insert(usize::from(*offset));
            }
            Expr::LabelTable(entries) => {
                for entry in entries {
                    let offset = entry.offset as usize;
                    if starts.contains(&offset) && !is_none(package, entry.name) {
                        labels
                            .entry(offset)
                            .or_insert_with(|| package.name(entry.name.0 as usize).to_string());
                    }
                }
            }
            _ => {}
        }
    }
    let numbered = targets
        .into_iter()
        .filter(|offset| starts.contains(offset) && !labels.contains_key(offset));
    for (i, offset) in numbered.enumerate().collect::<Vec<_>>() {
        labels.insert(offset, format!("L{}", i + 1));
    }
    labels
}

/// Whether a name is `None`, which ends a label table.
fn is_none(package: &Package, name: NameRef) -> bool {
    package.name(name.0 as usize).eq_ignore_ascii_case("None")
}

/// Writes nodes' tokens as text.
struct Writer<'a> {
    package: &'a Package,
    owner: Option<usize>,
    natives: &'a dyn Natives,
    options: Options,
    labels: &'a HashMap<usize, String>,
}

impl Writer<'_> {
    fn node(&self, raw: &Raw, statement: bool) -> Node {
        let (op, target) = self.op(raw.token.expr);
        let note = match raw.token.expr {
            Expr::Native { index, .. } => self.native_note(*index),
            _ => None,
        };
        Node {
            note,
            offset: raw.token.offset,
            label: statement
                .then(|| self.labels.get(&raw.token.offset).cloned())
                .flatten(),
            role: raw.role.clone(),
            op,
            target,
            kind: kind(raw.token.expr),
            children: raw.children.iter().map(|c| self.node(c, false)).collect(),
        }
    }

    /// The functions a native number is, if any are known: `A.B.F [<]`,
    /// or `A.B.F | C.D.F` for more than one.
    fn native_note(&self, index: u16) -> Option<String> {
        let names: Vec<String> = self
            .natives
            .natives(index)
            .iter()
            .map(|f| match &f.symbol {
                Some(symbol) => format!("{} [{}]", f.path, symbol),
                None => f.path.clone(),
            })
            .collect();
        (!names.is_empty()).then(|| names.join(" | "))
    }

    /// A jump target: its label, or its offset.
    fn place(&self, offset: u16) -> (String, Option<Target>) {
        let offset = usize::from(offset);
        let text = self
            .labels
            .get(&offset)
            .cloned()
            .unwrap_or_else(|| at(offset));
        (text, Some(Target::Code(offset)))
    }

    /// An object reference: its path, or for the owner's own fields, its
    /// name.
    fn object(&self, object: ObjectRef) -> (String, Option<Target>) {
        let Some(path) = self.package.full_path(object) else {
            return ("None".to_string(), None);
        };
        let own = match (object, self.owner) {
            (ObjectRef::Export(i), Some(owner)) => {
                self.package.exports()[i].outer == ObjectRef::Export(owner)
            }
            _ => false,
        };
        let text = if own {
            self.package
                .object_name(object)
                .expect("an export")
                .to_string()
        } else {
            path.clone()
        };
        (text, Some(Target::Object(path)))
    }

    fn name(&self, name: NameRef) -> &str {
        self.package.name(name.0 as usize)
    }

    /// A token's name and what's stored with it, and what it refers to.
    fn op(&self, expr: &Expr) -> (String, Option<Target>) {
        let with = |token: &str, (text, target): (String, Option<Target>)| {
            (format!("{} {}", token, text), target)
        };
        let plain = |text: String| (text, None);
        match expr {
            Expr::LocalVariable(o) => with("LocalVariable", self.object(*o)),
            Expr::InstanceVariable(o) => with("InstanceVariable", self.object(*o)),
            Expr::DefaultVariable(o) => with("DefaultVariable", self.object(*o)),
            Expr::NativeParm(o) => with("NativeParm", self.object(*o)),
            Expr::ObjectConst(o) => with("ObjectConst", self.object(*o)),
            Expr::MetaCast { class, .. } => with("MetaCast", self.object(*class)),
            Expr::DynamicCast { class, .. } => with("DynamicCast", self.object(*class)),
            Expr::StructCmpEq { structure, .. } => with("StructCmpEq", self.object(*structure)),
            Expr::StructCmpNe { structure, .. } => with("StructCmpNe", self.object(*structure)),
            Expr::StructMember { property, .. } => with("StructMember", self.object(*property)),
            Expr::FinalFunction { function, .. } => with("FinalFunction", self.object(*function)),
            Expr::DelegateFunction { property, name } => {
                let (text, target) = self.object(*property);
                (
                    format!("DelegateFunction {} {}", text, self.name(*name)),
                    target,
                )
            }
            Expr::Jump(offset) => with("Jump", self.place(*offset)),
            Expr::JumpIfNot { offset, .. } => with("JumpIfNot", self.place(*offset)),
            Expr::Iterator { offset, .. } => with("Iterator", self.place(*offset)),
            Expr::Case { offset: 0xFFFF, .. } => plain("Case default".to_string()),
            Expr::Case { offset, .. } => with("Case", self.place(*offset)),
            Expr::Switch { size, .. } => plain(format!("Switch {}", size)),
            Expr::Skip { size, .. } => plain(format!("Skip {}", size)),
            Expr::ClassContext(c) | Expr::Context(c) => {
                let token = match expr {
                    Expr::Context(_) => "Context",
                    _ => "ClassContext",
                };
                plain(format!("{} skip {} size {}", token, c.skip, c.size))
            }
            Expr::Assert { line, .. } if self.options.positions => {
                plain(format!("Assert line {}", line))
            }
            Expr::LabelTable(entries) => {
                let names: Vec<String> = entries
                    .iter()
                    .filter(|entry| !is_none(self.package, entry.name))
                    .map(|entry| {
                        let name = self.name(entry.name);
                        let offset = entry.offset as usize;
                        match self.labels.get(&offset) {
                            Some(label) if label == name => name.to_string(),
                            _ => format!("{}{}", name, at(offset)),
                        }
                    })
                    .collect();
                plain(
                    format!("LabelTable {}", names.join(", "))
                        .trim_end()
                        .to_string(),
                )
            }
            Expr::VirtualFunction { name, .. } => {
                plain(format!("VirtualFunction {}", self.name(*name)))
            }
            Expr::GlobalFunction { name, .. } => {
                plain(format!("GlobalFunction {}", self.name(*name)))
            }
            Expr::DelegateProperty(name) => plain(format!("DelegateProperty {}", self.name(*name))),
            Expr::NameConst(name) => plain(format!("NameConst '{}'", self.name(*name))),
            Expr::IntConst(v) => plain(format!("IntConst {}", v)),
            Expr::FloatConst(v) => plain(format!("FloatConst {}", float(*v))),
            Expr::ByteConst(v) => plain(format!("ByteConst {}", v)),
            Expr::IntConstByte(v) => plain(format!("IntConstByte {}", v)),
            Expr::StringConst(text) => plain(format!(
                "StringConst {}",
                quoted(text.iter().map(|&c| u32::from(c)).collect())
            )),
            Expr::UnicodeStringConst(text) => plain(format!(
                "UnicodeStringConst {}",
                quoted(text.iter().map(|&c| u32::from(c)).collect())
            )),
            Expr::RotationConst { pitch, yaw, roll } => {
                plain(format!("RotationConst {}, {}, {}", pitch, yaw, roll))
            }
            Expr::VectorConst { x, y, z } => plain(format!(
                "VectorConst {}, {}, {}",
                float(*x),
                float(*y),
                float(*z)
            )),
            Expr::PrimitiveCast { cast, .. } => {
                plain(format!("PrimitiveCast {}", cast_name(*cast)))
            }
            Expr::DebugInfo {
                version,
                line,
                pos,
                opcode,
            } => {
                let mut text = format!("DebugInfo version {} opcode {}", version, opcode);
                if self.options.positions {
                    text.push_str(&format!(" line {} pos {}", line, pos));
                }
                plain(text)
            }
            Expr::Native { index, .. } => {
                let target = match self.natives.natives(*index).as_slice() {
                    [one] => Some(Target::Object(one.path.clone())),
                    _ => None,
                };
                (format!("Native {}", index), target)
            }
            other => plain(mnemonic(other).to_string()),
        }
    }
}

/// What kind of token an expression is.
fn kind(expr: &Expr) -> Kind {
    match expr {
        Expr::Jump(_)
        | Expr::JumpIfNot { .. }
        | Expr::Switch { .. }
        | Expr::Case { .. }
        | Expr::Return(_)
        | Expr::Stop
        | Expr::Assert { .. }
        | Expr::Iterator { .. }
        | Expr::IteratorPop
        | Expr::IteratorNext
        | Expr::GotoLabel(_)
        | Expr::Skip { .. } => Kind::Control,
        Expr::Native { .. }
        | Expr::VirtualFunction { .. }
        | Expr::FinalFunction { .. }
        | Expr::GlobalFunction { .. }
        | Expr::DelegateFunction { .. }
        | Expr::New { .. } => Kind::Call,
        Expr::LocalVariable(_)
        | Expr::InstanceVariable(_)
        | Expr::DefaultVariable(_)
        | Expr::NativeParm(_)
        | Expr::BoolVariable
        | Expr::Context(_)
        | Expr::ClassContext(_)
        | Expr::Let { .. }
        | Expr::LetBool { .. }
        | Expr::LetDelegate { .. }
        | Expr::StructMember { .. }
        | Expr::ArrayElement { .. }
        | Expr::DynArrayElement { .. }
        | Expr::DynArrayLength(_)
        | Expr::DelegateProperty(_) => Kind::Variable,
        Expr::IntConst(_)
        | Expr::FloatConst(_)
        | Expr::ByteConst(_)
        | Expr::IntConstByte(_)
        | Expr::StringConst(_)
        | Expr::UnicodeStringConst(_)
        | Expr::NameConst(_)
        | Expr::ObjectConst(_)
        | Expr::RotationConst { .. }
        | Expr::VectorConst { .. }
        | Expr::IntZero
        | Expr::IntOne
        | Expr::True
        | Expr::False
        | Expr::NoObject
        | Expr::SelfObject => Kind::Constant,
        Expr::Nothing
        | Expr::EndOfScript
        | Expr::EndFunctionParms
        | Expr::LabelTable(_)
        | Expr::DebugInfo { .. } => Kind::Filler,
        _ => Kind::Other,
    }
}

/// The name of a token with nothing stored with it.
fn mnemonic(expr: &Expr) -> &'static str {
    match expr {
        Expr::Return(_) => "Return",
        Expr::Stop => "Stop",
        Expr::Nothing => "Nothing",
        Expr::GotoLabel(_) => "GotoLabel",
        Expr::EatString(_) => "EatString",
        Expr::Let { .. } => "Let",
        Expr::LetBool { .. } => "LetBool",
        Expr::LetDelegate { .. } => "LetDelegate",
        Expr::DynArrayElement { .. } => "DynArrayElement",
        Expr::New { .. } => "New",
        Expr::EndFunctionParms => "EndFunctionParms",
        Expr::SelfObject => "Self",
        Expr::ArrayElement { .. } => "ArrayElement",
        Expr::IntZero => "IntZero",
        Expr::IntOne => "IntOne",
        Expr::True => "True",
        Expr::False => "False",
        Expr::NoObject => "NoObject",
        Expr::BoolVariable => "BoolVariable",
        Expr::IteratorPop => "IteratorPop",
        Expr::IteratorNext => "IteratorNext",
        Expr::DynArrayLength(_) => "DynArrayLength",
        Expr::DynArrayInsert { .. } => "DynArrayInsert",
        Expr::DynArrayRemove { .. } => "DynArrayRemove",
        Expr::Assert { .. } => "Assert",
        _ => "EndOfScript",
    }
}

/// A float exactly: the shortest text that reads back as the same bits,
/// or a NaN's bits.
fn float(value: f32) -> String {
    if value.is_nan() {
        format!("NaN({:#010X})", value.to_bits())
    } else {
        format!("{:?}", value)
    }
}

/// A string constant in double quotes, with `"`, `\` and characters
/// outside printable ASCII escaped.
fn quoted(chars: Vec<u32>) -> String {
    let mut out = String::from("\"");
    for c in chars {
        match char::from_u32(c) {
            Some('"') => out.push_str("\\\""),
            Some('\\') => out.push_str("\\\\"),
            Some(ch) if (' '..='~').contains(&ch) => out.push(ch),
            _ if c <= 0xFF => out.push_str(&format!("\\x{:02X}", c)),
            _ => out.push_str(&format!("\\u{{{:04X}}}", c)),
        }
    }
    out.push('"');
    out
}

/// The name of a conversion (`ECastToken`, `Core/Inc/UnStack.h`), or its
/// number if the engine has none by it.
fn cast_name(cast: u8) -> String {
    const CASTS: [&str; 33] = [
        "RotatorToVector",
        "ByteToInt",
        "ByteToBool",
        "ByteToFloat",
        "IntToByte",
        "IntToBool",
        "IntToFloat",
        "BoolToByte",
        "BoolToInt",
        "BoolToFloat",
        "FloatToByte",
        "FloatToInt",
        "FloatToBool",
        "",
        "ObjectToBool",
        "NameToBool",
        "StringToByte",
        "StringToInt",
        "StringToBool",
        "StringToFloat",
        "StringToVector",
        "StringToRotator",
        "VectorToBool",
        "VectorToRotator",
        "RotatorToBool",
        "ByteToString",
        "IntToString",
        "BoolToString",
        "FloatToString",
        "ObjectToString",
        "NameToString",
        "VectorToString",
        "RotatorToString",
    ];
    // `CST_RotatorToVector` is 0x39; 0x46 has no name.
    match cast
        .checked_sub(0x39)
        .and_then(|i| CASTS.get(usize::from(i)))
    {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => format!("{:#04X}", cast),
    }
}

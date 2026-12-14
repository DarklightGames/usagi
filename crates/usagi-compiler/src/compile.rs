//! Function bodies: a port of `CompileExpr`, `CompileFieldExpr` and the
//! statements of `CompileCommand` (`Editor/Src/UnScrCom.cpp`).
//!
//! UCC writes bytes as it parses and goes back to wrap what it wrote (an
//! operator around its left operand, a cast around a value, a context around
//! a member). Here each expression is a [`Frag`], the tokens it would have
//! written, and wrapping makes a new one.

use std::sync::Arc;

use usagi_core::ast::{
    AstNode, CodeStatement, CodeStatementOrBlock, DyadicVerb, Expression, ExpressionList,
    FunctionBody, FunctionBodyStatement, FunctionDeclaration, Identifier, Literal, MonadicVerb,
    NumericLiteral, ReplicationBlock, ReplicationReliability, StateDeclaration,
};
use usagi_pkg::script::{Call, Context, Expr, Label};
use usagi_pkg::{FunctionDecl, ObjectRef, Scope, StructRef};

use crate::env::{Env, Field, Target};
use crate::link::Linker;
use crate::types::{
    CPF_CONST, CPF_OPTIONAL_PARM, CPF_OUT_PARM, CPF_PARM, CPF_RETURN_PARM, CPF_SKIP_PARM, Cls,
    Kind, NO_CONVERSION, Ty,
};
use crate::{Result, bail};

/// `FUNC_Final`, `FUNC_Native`, `FUNC_PreOperator`, `FUNC_Operator`
/// (`Core/Inc/UnStack.h`).
const FUNC_FINAL: u32 = 0x0000_0001;
const FUNC_ITERATOR: u32 = 0x0000_0004;
const FUNC_DELEGATE: u32 = 0x0010_0000;
const FUNC_PRE_OPERATOR: u32 = 0x0000_0010;
const FUNC_NATIVE: u32 = 0x0000_0400;
const FUNC_STATIC: u32 = 0x0000_2000;
/// `CPF_PropagateFromStruct`: `CPF_Const | CPF_Native | CPF_Transient`.
const PROPAGATE_FROM_STRUCT: u32 = 0x0000_0002 | 0x0000_1000 | 0x0000_2000;
const FUNC_OPERATOR: u32 = 0x0000_1000;

/// The skip a context through `Outer` that UCC adds by itself
/// (`EmitOuterContext`) always has.
const OUTER_SKIP: u16 = 5;
/// The skip such a context is given while a 3374 `foreach`'s iterator is
/// compiled, to be told apart from one through `Outer` written out, and
/// then set back to `OUTER_SKIP`: no expression in code smaller than
/// 64 KiB is skipped by this much.
const MARKED_OUTER_SKIP: u16 = u16::MAX;

/// The tokens an expression is written as, in order. Almost always one
/// expression, but a bool variable is `EX_BoolVariable` and then the
/// variable as the next token, as `SerializeExpr` reads them.
type Frag = Vec<Expr>;

/// What UCC knows of a token it has compiled (`FToken`): its type, and its
/// value if it's a constant.
struct Typed {
    frag: Frag,
    ty: Ty,
    konst: Option<Const>,
}

/// A constant (`TOKEN_Const`).
#[derive(Clone)]
enum Const {
    Byte(u8),
    Int(i32),
    Bool(bool),
    Float(f32),
    Str(String),
    Name(String),
    /// `None`.
    NoObject,
    /// `Class'Name'`: the class's path.
    Class(String),
    /// `Texture'Package.Name'`: the class's name and the object's path.
    Object(String, String),
    /// `vect(x, y, z)`.
    Vector([f32; 3]),
    /// `rot(pitch, yaw, roll)`.
    Rotator([i32; 3]),
}

/// Compiles a function's body: the code UCC writes for it, ending with
/// `EX_EndOfScript`.
///
/// `class` is the class the function is in, `function` its declaration in
/// a compiled package (its parameters and locals), `declaration` its syntax
/// tree, and `source` the text of its file (for the line numbers `assert`
/// records).
pub fn compile_function(
    env: &Env,
    linker: &mut dyn Linker,
    class: &Scope,
    function: &FunctionDecl,
    declaration: &FunctionDeclaration,
    source: &str,
) -> Result<Vec<Expr>> {
    compile(env, linker, class, None, function, declaration, source)
}

/// Compiles the body of a function a state declares: as
/// [`compile_function`], but the state's functions are found before the
/// class's.
pub fn compile_state_function(
    env: &Env,
    linker: &mut dyn Linker,
    class: &Scope,
    state: &str,
    function: &FunctionDecl,
    declaration: &FunctionDeclaration,
    source: &str,
) -> Result<Vec<Expr>> {
    compile(
        env,
        linker,
        class,
        Some(state),
        function,
        declaration,
        source,
    )
}

fn compile(
    env: &Env,
    linker: &mut dyn Linker,
    class: &Scope,
    state: Option<&str>,
    function: &FunctionDecl,
    declaration: &FunctionDeclaration,
    source: &str,
) -> Result<Vec<Expr>> {
    let Some(body) = &declaration.body else {
        bail!("'{}' has no body", declaration.name.string);
    };
    let mut compiler = Compiler {
        env,
        linker,
        class: class.clone(),
        function,
        out: Vec::new(),
        pos: 0,
        got_affector: false,
        local_constants: Vec::new(),
        version: (env_version(env, class), licensee_version(env, class)),
        nests: Vec::new(),
        last_call_iterates: false,
        marking_outer: false,
        global: false,
        state: state.map(str::to_string),
        state_code: false,
        labels: vec![Labels::default()],
        source,
    };
    compiler.body(body)?;
    if function.flags & FUNC_NATIVE == 0 {
        compiler.push(vec![Expr::Return(Box::new(Expr::Nothing))]);
    }
    compiler.resolve_labels()?;
    compiler.push(vec![Expr::EndOfScript]);
    Ok(compiler.out)
}

/// A state's code: what follows its labels.
#[derive(Debug, Clone, PartialEq)]
pub struct StateCode {
    /// The code, with the label table.
    pub exprs: Vec<Expr>,
    /// Where the table's entries are, in memory (`LabelTableOffset`), or
    /// `0xFFFF` if there are none.
    pub label_table_offset: u16,
}

/// Compiles a state's code (the statements after its labels), as UCC
/// writes it: the labels' statements one after another, `stop`, and the
/// label table.
///
/// `state` is the state's name in the class, and `declaration` its syntax
/// tree.
pub fn compile_state(
    env: &Env,
    linker: &mut dyn Linker,
    class: &Scope,
    state: &StateDeclaration,
    source: &str,
) -> Result<StateCode> {
    let state_scope = env
        .packages
        .find_state(class, &state.name.string)
        .ok_or_else(|| crate::CompileError(format!("state '{}' not found", state.name.string)))?;
    let function = FunctionDecl {
        name: state.name.string.clone(),
        friendly_name: state.name.string.clone(),
        flags: 0,
        native: 0,
        operator_precedence: 0,
        parameters: Vec::new(),
        locals: Vec::new(),
        scope: state_scope,
    };
    let mut compiler = Compiler {
        env,
        linker,
        class: class.clone(),
        function: &function,
        out: Vec::new(),
        pos: 0,
        got_affector: false,
        local_constants: Vec::new(),
        version: (env_version(env, class), licensee_version(env, class)),
        nests: Vec::new(),
        last_call_iterates: false,
        marking_outer: false,
        global: false,
        state: Some(state.name.string.clone()),
        state_code: true,
        labels: vec![Labels::default()],
        source,
    };
    for label in &state.labels {
        compiler.add_label(&label.label.string)?;
        for statement in &label.statements {
            compiler.statement(statement)?;
        }
    }
    compiler.push(vec![Expr::Stop]);
    compiler.resolve_labels()?;
    let labels = compiler.labels.pop().expect("the state's labels").labels;
    let mut label_table_offset = 0xFFFF;
    if !labels.is_empty() {
        // The entries are aligned: the table's token is the byte before.
        while compiler.pos & 3 != 3 {
            compiler.push(vec![Expr::Nothing]);
        }
        label_table_offset = u16::try_from(compiler.pos + 1).expect("code smaller than 64 KiB");
        // The newest label comes first.
        let mut entries: Vec<Label> = labels
            .iter()
            .rev()
            .map(|(name, offset)| Label {
                name: compiler.linker.name(name),
                offset: *offset as i32,
            })
            .collect();
        entries.push(Label {
            name: compiler.linker.name("None"),
            offset: 0xFFFF,
        });
        compiler.push(vec![Expr::LabelTable(entries)]);
    }
    compiler.push(vec![Expr::EndOfScript]);
    Ok(StateCode {
        exprs: compiler.out,
        label_table_offset,
    })
}

/// What a class's `replication` block does to one of its members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replicated {
    /// The member's name, as the block wrote it.
    pub name: String,
    /// Whether it's a function (else a variable).
    pub function: bool,
    /// `reliable` (`FUNC_NetReliable`, for a function).
    pub reliable: bool,
    /// Where its condition starts in the class's script (`RepOffset`).
    pub offset: u16,
}

/// A class's replication definitions, compiled (`CompileSecondPass` for the
/// class node).
#[derive(Debug, Clone, PartialEq)]
pub struct Replication {
    /// The class's script: each condition, then `EX_EndOfScript`.
    pub script: Vec<Expr>,
    /// The variables and functions it names, in order.
    pub members: Vec<Replicated>,
}

/// Compiles a class's `replication` block: each condition as a `bool`
/// expression, one after the other in the class's script, and the members
/// each one governs. Errors are UCC's.
pub fn compile_replication(
    env: &Env,
    linker: &mut dyn Linker,
    class: &Scope,
    block: &ReplicationBlock,
    source: &str,
) -> Result<Replication> {
    let function = FunctionDecl {
        name: String::new(),
        friendly_name: String::new(),
        flags: 0,
        native: 0,
        operator_precedence: 0,
        parameters: Vec::new(),
        locals: Vec::new(),
        scope: class.clone(),
    };
    let mut compiler = Compiler {
        env,
        linker,
        class: class.clone(),
        function: &function,
        out: Vec::new(),
        pos: 0,
        got_affector: false,
        local_constants: Vec::new(),
        version: (env_version(env, class), licensee_version(env, class)),
        nests: Vec::new(),
        last_call_iterates: false,
        marking_outer: false,
        global: false,
        state: None,
        state_code: false,
        labels: vec![Labels::default()],
        source,
    };
    let properties = env.packages.own_properties(class).unwrap_or_default();
    let functions = env.packages.own_functions(class).unwrap_or_default();
    let bool_ty = Ty::of(Kind::Bool);
    let mut members: Vec<Replicated> = Vec::new();
    for statement in &block.statements {
        let offset = u16::try_from(compiler.pos).expect("code smaller than 64 KiB");
        let condition = compiler.expr(
            &statement.condition,
            &bool_ty,
            Some("Replication condition"),
            None,
        )?;
        compiler.push(condition.frag);
        let reliable = statement.reliability == ReplicationReliability::Reliable;
        for variable in &statement.variables {
            let name = variable.string.as_str();
            let taken = members.iter().any(|m| m.name.eq_ignore_ascii_case(name));
            let function =
                if properties.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
                    if taken {
                        bail!("Variable '{name}' already has a replication definition");
                    }
                    false
                } else if let Some(own) = functions
                    .iter()
                    .find(|f| f.friendly_name.eq_ignore_ascii_case(name))
                {
                    let inherited = env
                        .packages
                        .find_functions(class, name)
                        .unwrap_or_default()
                        .into_iter()
                        .find(|f| f.scope != own.scope);
                    if let Some(base) = inherited {
                        bail!(
                            "Function '{name}' is defined in base class '{}'",
                            env.path(&base.scope).rsplit_once('.').map_or(
                                String::new(),
                                |(c, _)| c.rsplit('.').next().unwrap_or(c).to_string()
                            )
                        );
                    }
                    if taken {
                        bail!("Function '{name}' already has a replication definition");
                    }
                    if own.flags & FUNC_NATIVE != 0 && own.flags & FUNC_FINAL != 0 {
                        bail!("Native final functions may not be replicated");
                    }
                    true
                } else {
                    bail!("Bad variable or function '{name}' in replication definition");
                };
            members.push(Replicated {
                name: name.to_string(),
                function,
                reliable,
                offset,
            });
        }
    }
    compiler.push(vec![Expr::EndOfScript]);
    Ok(Replication {
        script: compiler.out,
        members,
    })
}

fn env_version(_env: &Env, class: &Scope) -> u16 {
    class.package.summary.version()
}

fn licensee_version(_env: &Env, class: &Scope) -> u16 {
    class.package.summary.licensee_version()
}

struct Compiler<'a> {
    env: &'a Env,
    linker: &'a mut dyn Linker,
    class: Scope,
    function: &'a FunctionDecl,
    /// The function's code so far.
    out: Vec<Expr>,
    /// Its size in memory (`TopNode->Script.Num()`).
    pos: usize,
    /// Whether the statement has an effect (`GotAffector`).
    got_affector: bool,
    /// The constants the function declares.
    local_constants: Vec<(String, Const)>,
    /// The package's version and licensee version.
    version: (u16, u16),
    /// The loops and switches the code is in, innermost last.
    nests: Vec<Nest>,
    /// Whether the last function called is an iterator.
    last_call_iterates: bool,
    /// Whether the `Outer` contexts made now are marked, with
    /// `MARKED_OUTER_SKIP`, for `foreach` to tell them apart (3374 only).
    marking_outer: bool,
    /// Whether the call being compiled is `global.F()`.
    global: bool,
    /// The state the function is in.
    state: Option<String>,
    /// Whether the code is a state's, where `goto` takes a name.
    state_code: bool,
    /// The places labels are kept, innermost last: the code's own, then
    /// each `foreach`'s.
    labels: Vec<Labels>,
    /// The source text, for the line numbers `assert` records.
    source: &'a str,
}

/// The labels of a block of code, and the jumps to them.
#[derive(Default)]
struct Labels {
    /// Each label, in the order declared, with its offset.
    labels: Vec<(String, usize)>,
    /// The jumps to labels (their index in the code), by label.
    gotos: Vec<(String, usize)>,
}

/// What a statement can be inside of: where `break` and `continue` go.
struct Nest {
    kind: NestKind,
    /// The jumps of `break`s, to go to the end.
    breaks: Vec<usize>,
    /// The jumps of `continue`s.
    continues: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum NestKind {
    Loop,
    For,
    ForEach,
    Switch,
}

impl Compiler<'_> {
    fn size_of(&self, frag: &mut Frag) -> usize {
        frag.iter_mut()
            .map(|e| match e {
                // The token, and 8 bytes for each entry; its alignment
                // depends on where it is, which sizing alone can't say.
                Expr::LabelTable(labels) => 1 + 8 * labels.len(),
                e => e.memory_size(self.version.0, self.version.1),
            })
            .sum()
    }

    /// Adds code to the function's.
    fn push(&mut self, mut frag: Frag) {
        self.pos += self.size_of(&mut frag);
        self.out.extend(frag);
    }

    /// Sets the offset of the jump at `index` to the end of the code so
    /// far.
    fn patch(&mut self, index: usize) {
        self.patch_to(index, self.pos);
    }

    /// Sets the offset of the jump (or case, or iterator) at `index`.
    fn patch_to(&mut self, index: usize, to: usize) {
        let to = u16::try_from(to).expect("code smaller than 64 KiB");
        match &mut self.out[index] {
            Expr::Jump(offset)
            | Expr::JumpIfNot { offset, .. }
            | Expr::Case { offset, .. }
            | Expr::Iterator { offset, .. } => *offset = to,
            other => unreachable!("{other:?} isn't a jump"),
        }
    }

    /// Notes a label at the current offset (`FLabelRecord`).
    fn add_label(&mut self, name: &str) -> Result<()> {
        let pos = self.pos;
        let labels = self.labels.last_mut().expect("a place for labels");
        if labels
            .labels
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            bail!("Duplicate label '{name}'");
        }
        labels.labels.push((name.to_string(), pos));
        Ok(())
    }

    /// Gives the jumps to labels their offsets, at the end of the block
    /// the labels are in; it leaves them in `labels` for a state's table.
    fn resolve_labels(&mut self) -> Result<()> {
        let labels = self.labels.last_mut().expect("a place for labels");
        let gotos = std::mem::take(&mut labels.gotos);
        let labels = std::mem::take(&mut labels.labels);
        for (name, at) in gotos {
            let Some((_, to)) = labels.iter().find(|(n, _)| n.eq_ignore_ascii_case(&name)) else {
                bail!("Label '{name}' not found in this block of code");
            };
            self.patch_to(at, *to);
        }
        self.labels.last_mut().expect("a place for labels").labels = labels;
        Ok(())
    }

    /// `goto Label;` in a function, or `goto 'Name';` in state code.
    fn goto_statement(&mut self, label: &str, quoted: bool) -> Result<()> {
        if self.state_code {
            let name = if quoted {
                vec![Expr::NameConst(self.linker.name(label))]
            } else {
                let name = Ty::of(Kind::Name);
                self.identifier(label, &name, None)?.frag
            };
            self.push(node(1, vec![name], |mut s| {
                Expr::GotoLabel(Box::new(s.remove(0)))
            }));
            return Ok(());
        }
        let at = self.jump();
        self.labels
            .last_mut()
            .expect("a place for labels")
            .gotos
            .push((label.to_string(), at));
        Ok(())
    }

    /// Adds a jump to be given its offset later; its index.
    fn jump(&mut self) -> usize {
        let at = self.out.len();
        self.push(vec![Expr::Jump(0)]);
        at
    }

    /// The number of the line at `offset` in the source (`InputLine`).
    fn line(&self, offset: usize) -> u16 {
        let before = &self.source.as_bytes()[..offset.min(self.source.len())];
        let newlines = before.iter().filter(|&&b| b == b'\n').count();
        u16::try_from(newlines + 1).unwrap_or(u16::MAX)
    }

    // Statements.

    fn body(&mut self, body: &AstNode<FunctionBody>) -> Result<()> {
        for statement in &body.statements {
            match statement {
                FunctionBodyStatement::LocalDeclaration(_) => {}
                FunctionBodyStatement::ConstDeclaration(c) => self.declare_constant(c)?,
                FunctionBodyStatement::CodeStatement(statement) => self.statement(statement)?,
            }
        }
        Ok(())
    }

    /// `const Name = value;` in a function.
    fn declare_constant(&mut self, c: &usagi_core::ast::ConstDeclaration) -> Result<()> {
        let value = self.literal(&c.value.data)?;
        self.local_constants.push((c.name.string.clone(), value));
        Ok(())
    }

    fn block(&mut self, block: &AstNode<CodeStatementOrBlock>) -> Result<()> {
        match &block.data {
            CodeStatementOrBlock::CodeBlock(block) => {
                for statement in &block.statements {
                    self.statement(statement)?;
                }
                Ok(())
            }
            CodeStatementOrBlock::CodeStatement(statement) => self.statement(statement),
        }
    }

    fn statement(&mut self, statement: &AstNode<CodeStatement>) -> Result<()> {
        self.statement_inner(statement).map_err(|e| {
            // The line of the innermost statement that failed.
            if e.0.contains(" [line ") {
                e
            } else {
                let line = self.line(statement.span.start);
                crate::CompileError(format!("{} [line {line}]", e.0))
            }
        })
    }

    fn statement_inner(&mut self, statement: &AstNode<CodeStatement>) -> Result<()> {
        match &statement.data {
            CodeStatement::Empty => Ok(()),
            CodeStatement::Expression(e) => {
                if let Expression::Identifier(name) = &e.data {
                    if name.string.eq_ignore_ascii_case("stop") {
                        if !self.state_code {
                            bail!("'Stop': not allowed here");
                        }
                        self.push(vec![Expr::Stop]);
                        return Ok(());
                    }
                }
                // `GoTo('Label')`: `goto` and a parenthesized name.
                if let (true, Expression::Call { operand, arguments }) = (self.state_code, &e.data)
                {
                    if let (Expression::Identifier(name), [Some(label)]) =
                        (&operand.data, arguments.expressions.as_slice())
                    {
                        if name.string.eq_ignore_ascii_case("goto") {
                            let label =
                                self.expr(label, &Ty::of(Kind::Name), Some("'Goto'"), None)?;
                            self.push(node(1, vec![label.frag], |mut s| {
                                Expr::GotoLabel(Box::new(s.remove(0)))
                            }));
                            return Ok(());
                        }
                    }
                }
                self.affector(e)
            }
            CodeStatement::Return(value) => self.return_statement(value.as_deref()),
            CodeStatement::Conditional(c) => self.conditional(c),
            CodeStatement::While(w) => self.while_loop(w),
            CodeStatement::DoUntil(d) => self.do_until(d),
            CodeStatement::For(f) => self.for_loop(f),
            CodeStatement::ForEach(f) => self.for_each(f),
            CodeStatement::Switch(sw) => self.switch(sw),
            CodeStatement::ConstDeclaration(c) => self.declare_constant(c),
            CodeStatement::Break => self.break_statement(),
            CodeStatement::Continue => self.continue_statement(),
            CodeStatement::Goto { label, quoted } => self.goto_statement(&label.string, *quoted),
            CodeStatement::JumpLabel(label) => self.add_label(&label.string),
            other => bail!("not yet compiled: {}", statement_name(other)),
        }
    }

    /// `return` (`NAME_Return` in `CompileCommand`).
    fn return_statement(&mut self, value: Option<&AstNode<Expression>>) -> Result<()> {
        let ret = self.function.return_value().cloned();
        let frag = match (&ret, value) {
            (Some(decl), _) => {
                let required = self.env.ty_of(decl)?.without_out();
                let Some(value) = value else {
                    bail!("'Return': Bad or missing expression");
                };
                let value = self.expr(value, &required, Some("'Return'"), None)?;
                node(1, vec![value.frag], |mut s| {
                    Expr::Return(Box::new(s.remove(0)))
                })
            }
            (None, None) => vec![Expr::Return(Box::new(Expr::Nothing))],
            (None, Some(_)) => bail!("'Return': this function has no return value"),
        };
        // Leaving a `foreach` ends its iterator.
        let iterators = self
            .nests
            .iter()
            .filter(|n| n.kind == NestKind::ForEach)
            .count();
        for _ in 0..iterators {
            self.push(vec![Expr::IteratorPop]);
        }
        self.push(frag);
        Ok(())
    }

    /// An expression statement (`CompileAffector`): a call, or an
    /// assignment.
    fn affector(&mut self, e: &AstNode<Expression>) -> Result<()> {
        self.got_affector = false;
        if let Expression::Call { operand, arguments } = &e.data {
            if matches!(&operand.data, Expression::Identifier(name) if name.string.eq_ignore_ascii_case("assert"))
            {
                return self.assert(e.span.start, arguments);
            }
        }
        let frag = if let Expression::DyadicExpression {
            lhs,
            verb: DyadicVerb::Assign,
            rhs,
        } = &e.data
        {
            let target = self.core(lhs, &Ty::of(Kind::None), None)?;
            if target.ty.flags & CPF_OUT_PARM == 0 {
                bail!("'=': Left value is not a variable");
            }
            let required = target.ty.without_out();
            let value = self.expr(rhs, &required, Some("'='"), None)?;
            if target.ty.flags & CPF_CONST != 0 {
                bail!("Can't assign Const variables");
            }
            if target.ty.array_dim > 1 {
                bail!("Can only assign individual elements, not arrays");
            }
            let make: fn(Box<Expr>, Box<Expr>) -> Expr = match target.ty.kind {
                Kind::Bool => |variable, value| Expr::LetBool { variable, value },
                Kind::Delegate => |variable, value| Expr::LetDelegate { variable, value },
                _ => |variable, value| Expr::Let { variable, value },
            };
            node(2, vec![target.frag, value.frag], |mut s| {
                let value = s.pop().expect("two slots");
                let variable = s.pop().expect("two slots");
                make(Box::new(variable), Box::new(value))
            })
        } else {
            let t = self.expr(e, &Ty::of(Kind::None), None, None)?;
            if self.got_affector {
                if t.ty.kind == Kind::Str {
                    node(1, vec![t.frag], |mut s| {
                        Expr::EatString(Box::new(s.remove(0)))
                    })
                } else {
                    t.frag
                }
            } else {
                bail!("Expression has no effect");
            }
        };
        self.push(frag);
        Ok(())
    }

    /// `if`, `else if` and `else`.
    fn conditional(&mut self, c: &usagi_core::ast::ConditionalStatement) -> Result<()> {
        let bool_ty = Ty::of(Kind::Bool);
        // The `JumpIfNot` waiting for the code after the branch it guards,
        // and the `Jump`s that go to the end.
        let mut chain: Option<usize> = None;
        let mut ends = Vec::new();
        let branches: Vec<(&AstNode<Expression>, Option<&AstNode<CodeStatementOrBlock>>)> =
            std::iter::once((&*c.if_statement.predicate, c.if_statement.body.as_ref()))
                .chain(
                    c.elif_statements
                        .iter()
                        .map(|e| (&*e.predicate, Some(&e.body))),
                )
                .collect();
        for (i, (predicate, body)) in branches.iter().enumerate() {
            if let Some(previous) = chain.take() {
                self.patch(previous);
            }
            let tag = if i == 0 { "'If'" } else { "'Else If'" };
            let condition = self.expr(predicate, &bool_ty, Some(tag), None)?;
            let at = self.out.len();
            self.push(node(1, vec![condition.frag], |mut s| Expr::JumpIfNot {
                offset: 0,
                condition: Box::new(s.remove(0)),
            }));
            chain = Some(at);
            if let Some(body) = body {
                self.block(body)?;
            }
            if i + 1 < branches.len() || c.else_statement.is_some() {
                ends.push(self.out.len());
                self.push(vec![Expr::Jump(0)]);
            }
        }
        if let Some(else_statement) = &c.else_statement {
            if let Some(previous) = chain.take() {
                self.patch(previous);
            }
            self.block(&else_statement.body)?;
        }
        if let Some(previous) = chain {
            self.patch(previous);
        }
        for end in ends {
            self.patch(end);
        }
        Ok(())
    }

    /// `assert(condition)`.
    fn assert(&mut self, at: usize, arguments: &AstNode<ExpressionList>) -> Result<()> {
        let [Some(condition)] = arguments.expressions.as_slice() else {
            bail!("'Assert': Bad or missing expression");
        };
        let line = self.line(at);
        let condition = self.expr(condition, &Ty::of(Kind::Bool), Some("'Assert'"), None)?;
        self.push(node(1, vec![condition.frag], |mut s| Expr::Assert {
            line,
            condition: Box::new(s.remove(0)),
        }));
        Ok(())
    }

    fn enter(&mut self, kind: NestKind) {
        // A `foreach` has labels of its own.
        if kind == NestKind::ForEach {
            self.labels.push(Labels::default());
        }
        self.nests.push(Nest {
            kind,
            breaks: Vec::new(),
            continues: Vec::new(),
        });
    }

    /// Leaves a loop or switch, sending its `break`s to `end` and its
    /// `continue`s to `next`.
    fn leave(&mut self, end: usize, next: usize) -> Result<()> {
        let nest = self.nests.pop().expect("a nest to leave");
        if nest.kind == NestKind::ForEach {
            // Its labels must be in it.
            self.resolve_labels()?;
            self.labels.pop();
        }
        for jump in nest.breaks {
            self.patch_to(jump, end);
        }
        for jump in nest.continues {
            self.patch_to(jump, next);
        }
        Ok(())
    }

    /// `break`: out of the nearest loop or switch.
    fn break_statement(&mut self) -> Result<()> {
        if self.nests.is_empty() {
            bail!("'Break': not in a loop or switch");
        }
        let at = self.jump();
        self.nests.last_mut().expect("a nest").breaks.push(at);
        Ok(())
    }

    /// `continue`: to the next iteration of the nearest loop.
    fn continue_statement(&mut self) -> Result<()> {
        let Some(index) = self.nests.iter().rposition(|n| n.kind != NestKind::Switch) else {
            bail!("'Continue': not in a loop");
        };
        if self.nests[index].kind == NestKind::ForEach {
            self.push(vec![Expr::IteratorNext]);
        }
        let at = self.jump();
        self.nests[index].continues.push(at);
        Ok(())
    }

    /// `while (condition) body`.
    fn while_loop(&mut self, w: &usagi_core::ast::WhileStatement) -> Result<()> {
        let start = self.pos;
        let condition = self.expr(&w.predicate, &Ty::of(Kind::Bool), Some("'While'"), None)?;
        let test = self.out.len();
        self.push(node(1, vec![condition.frag], |mut s| Expr::JumpIfNot {
            offset: 0,
            condition: Box::new(s.remove(0)),
        }));
        self.enter(NestKind::Loop);
        self.block(&w.body)?;
        let next = self.pos;
        self.push(vec![Expr::Jump(
            u16::try_from(start).expect("code smaller than 64 KiB"),
        )]);
        let end = self.pos;
        self.patch_to(test, end);
        self.leave(end, next)?;
        Ok(())
    }

    /// `do body until (condition)`.
    fn do_until(&mut self, d: &usagi_core::ast::DoUntil) -> Result<()> {
        let start = self.pos;
        self.enter(NestKind::Loop);
        self.block(&d.body)?;
        let next = self.pos;
        let start = u16::try_from(start).expect("code smaller than 64 KiB");
        match &d.predicate {
            Some(predicate) => {
                let condition = self.expr(predicate, &Ty::of(Kind::Bool), Some("'Until'"), None)?;
                self.push(node(1, vec![condition.frag], |mut s| Expr::JumpIfNot {
                    offset: start,
                    condition: Box::new(s.remove(0)),
                }));
            }
            None => self.push(vec![Expr::Jump(start)]),
        }
        let end = self.pos;
        self.leave(end, next)?;
        Ok(())
    }

    /// `for (init; condition; step) body`.
    fn for_loop(&mut self, f: &usagi_core::ast::ForStatement) -> Result<()> {
        let Some(init) = &f.init else {
            bail!("'For': Bad command or expression");
        };
        self.affector(init)?;
        let start = self.pos;
        let Some(predicate) = &f.predicate else {
            bail!("Bad or missing expression in 'For'");
        };
        let condition = self.expr(predicate, &Ty::of(Kind::Bool), Some("'For'"), None)?;
        let test = self.out.len();
        self.push(node(1, vec![condition.frag], |mut s| Expr::JumpIfNot {
            offset: 0,
            condition: Box::new(s.remove(0)),
        }));
        let Some(post) = &f.post else {
            bail!("'For': Bad command or expression");
        };
        // UCC compiles the increment before the body and drops the code
        // (`PerformRetry( ForRetry, 1, 0 )`), then again after it.
        let (out, pos) = (self.out.len(), self.pos);
        self.affector(post)?;
        self.out.truncate(out);
        self.pos = pos;
        self.enter(NestKind::For);
        self.block(&f.body)?;
        let next = self.pos;
        self.affector(post)?;
        self.push(vec![Expr::Jump(
            u16::try_from(start).expect("code smaller than 64 KiB"),
        )]);
        let end = self.pos;
        self.patch_to(test, end);
        self.leave(end, next)?;
        Ok(())
    }

    /// `foreach iterator body`.
    fn for_each(&mut self, f: &usagi_core::ast::ForEach) -> Result<()> {
        self.got_affector = false;
        self.last_call_iterates = false;
        let skips_loop = self.env.target == Target::Ucc3374;
        self.marking_outer = skips_loop;
        let call = self.expr(&f.predicate, &Ty::of(Kind::None), Some("'ForEach'"), None);
        self.marking_outer = false;
        let call = call?;
        if !self.last_call_iterates {
            bail!("'ForEach': An iterator expression is required");
        }
        let at = self.out.len();
        let start = self.pos;
        self.push(node(1, vec![call.frag], |mut s| Expr::Iterator {
            expr: Box::new(s.remove(0)),
            offset: 0,
        }));
        self.enter(NestKind::ForEach);
        self.block(&f.body)?;
        self.push(vec![Expr::IteratorNext]);
        let end = self.pos;
        self.push(vec![Expr::IteratorPop]);
        self.patch_to(at, end);
        if skips_loop {
            let Expr::Iterator { expr, .. } = &mut self.out[at] else {
                unreachable!("a foreach starts with its iterator");
            };
            // The iterator's expression starts after its token.
            skip_loop(expr, self.pos - (start + 1), self.version);
        }
        self.leave(end, end)?;
        Ok(())
    }

    /// `switch (expression) { case ...: ... default: ... }`.
    fn switch(&mut self, sw: &usagi_core::ast::SwitchStatement) -> Result<()> {
        use usagi_core::ast::SwitchCaseType;
        let selector = self.expr(&sw.predicate, &Ty::of(Kind::None), Some("'Switch'"), None)?;
        if selector.ty.array_dim != 1 {
            bail!("Can't switch on arrays");
        }
        let size = u8::try_from(selector.ty.size(self.env)?)
            .map_err(|_| crate::CompileError("'Switch': Variable is too large".to_string()))?;
        let required = selector.ty.without_out();
        self.push(node(1, vec![selector.frag], |mut s| Expr::Switch {
            size,
            expr: Box::new(s.remove(0)),
        }));
        self.enter(NestKind::Switch);
        // The `case` waiting for the next one's address.
        let mut chain: Option<usize> = None;
        let mut has_default = false;
        for case in &sw.cases {
            if let Some(previous) = chain.take() {
                self.patch(previous);
            }
            match &case.type_ {
                SwitchCaseType::Expression(value) => {
                    let value = self.expr(value, &required, Some("'Case'"), None)?;
                    let at = self.out.len();
                    self.push(node(1, vec![value.frag], |mut s| Expr::Case {
                        offset: 0,
                        value: Some(Box::new(s.remove(0))),
                    }));
                    chain = Some(at);
                }
                SwitchCaseType::Default => {
                    self.push(vec![Expr::Case {
                        offset: 0xFFFF,
                        value: None,
                    }]);
                    has_default = true;
                }
            }
            for statement in &case.statements {
                self.statement(statement)?;
            }
        }
        // With no `default`, one ends the cases.
        if !has_default {
            if let Some(previous) = chain.take() {
                self.patch(previous);
            }
            self.push(vec![Expr::Case {
                offset: 0xFFFF,
                value: None,
            }]);
        }
        let end = self.pos;
        self.leave(end, end)?;
        Ok(())
    }

    // Expressions.

    /// `CompileExpr`: an expression, and the check that it's of the
    /// required type, converting it if it can be.
    fn expr(
        &mut self,
        e: &AstNode<Expression>,
        required: &Ty,
        tag: Option<&str>,
        hint: Option<&Ty>,
    ) -> Result<Typed> {
        let token = self.core(e, required, hint)?;
        self.require(token, required, tag)
    }

    /// `require` with no tag: what converts is converted, and what doesn't
    /// is left.
    fn require_quietly(&mut self, token: Typed, required: &Ty) -> Result<Typed> {
        if (token.ty.kind == Kind::None && required.kind != Kind::None)
            || required.matches(&token.ty, false, self.env)
            || required.flags & CPF_OUT_PARM != 0
            || required.array_dim != 1
            || token.ty.array_dim != 1
            || !required.converts_automatically(&token.ty, self.env)
            || (required.kind == Kind::Byte && required.enumeration.is_some())
        {
            return Ok(token);
        }
        let cast = required.cast_token(&token.ty, self.env);
        let frag = node(1, vec![token.frag], |mut s| Expr::PrimitiveCast {
            cast,
            expr: Box::new(s.remove(0)),
        });
        Ok(Typed {
            frag,
            ty: Ty::of(required.kind),
            konst: None,
        })
    }

    /// The end of `CompileExpr`: the token must be of the required type.
    ///
    /// With no tag to report an error under, a mismatch isn't an error:
    /// the token is handed back as it is (`CompileExpr` returns -1), as
    /// inside parentheses.
    fn require(&mut self, mut token: Typed, required: &Ty, tag: Option<&str>) -> Result<Typed> {
        let Some(tag) = tag else {
            return self.require_quietly(token, required);
        };
        if token.ty.kind == Kind::None && required.kind != Kind::None {
            bail!("Bad or missing expression in {tag}");
        }
        if required.matches(&token.ty, false, self.env) {
            return Ok(token);
        }
        if required.flags & CPF_OUT_PARM != 0 {
            if token.konst.is_some() {
                bail!("Expecting a variable, not a constant");
            } else if token.ty.flags & CPF_CONST != 0 {
                bail!("Const mismatch in Out variable {tag}");
            }
            bail!("Type mismatch in Out variable {tag}");
        }
        if required.array_dim != 1 || token.ty.array_dim != 1 {
            bail!("Array mismatch in {tag}");
        }
        if required.converts_automatically(&token.ty, self.env)
            && (required.kind != Kind::Byte || required.enumeration.is_none())
        {
            let cast = required.cast_token(&token.ty, self.env);
            let frag = node(1, vec![token.frag], |mut s| Expr::PrimitiveCast {
                cast,
                expr: Box::new(s.remove(0)),
            });
            token = Typed {
                frag,
                ty: Ty::of(required.kind),
                konst: None,
            };
            return Ok(token);
        }
        bail!("Type mismatch in {tag}")
    }

    /// `CompileExpr` before its final check: a primary expression and the
    /// operators that follow it. The syntax tree has already grouped them by
    /// precedence.
    fn core(&mut self, e: &AstNode<Expression>, required: &Ty, hint: Option<&Ty>) -> Result<Typed> {
        match &e.data {
            Expression::DyadicExpression { lhs, verb, rhs } => {
                let left = self.core(lhs, required, hint)?;
                let hint = left.ty.clone();
                let right = self.expr(rhs, &Ty::of(Kind::None), None, Some(&hint))?;
                self.operator(&verb.to_string(), Some(left), Some(right))
            }
            Expression::MonadicPreExpression { operand, verb } => {
                let hint = hint.cloned();
                let operand = self.expr(operand, &Ty::of(Kind::None), None, hint.as_ref())?;
                self.operator(&verb.to_string(), None, Some(operand))
            }
            Expression::MonadicPostExpression { operand, verb } => {
                let operand = self.core(operand, required, hint)?;
                self.operator(&verb.to_string(), Some(operand), None)
            }
            _ => self.primary(e, required, hint),
        }
    }

    /// A primary expression: a constant, a variable, a call, a member.
    fn primary(
        &mut self,
        e: &AstNode<Expression>,
        required: &Ty,
        hint: Option<&Ty>,
    ) -> Result<Typed> {
        match &e.data {
            Expression::Literal(literal) => {
                let konst = self.literal(literal)?;
                self.constant(konst, required)
            }
            Expression::ParentheticalExpression(inner) => {
                let t = self.expr(inner, required, None, None)?;
                if t.ty.kind == Kind::None {
                    bail!("Bad or missing expression in parenthesis");
                }
                Ok(t)
            }
            Expression::Identifier(name) => self.identifier(&name.string, required, hint),
            Expression::Call { operand, arguments } => self.call(operand, arguments, required),
            Expression::MemberAccess { operand, target } => {
                self.member(operand, &target.string, required)
            }
            Expression::ArrayAccess { operand, argument } => self.array_element(operand, argument),
            Expression::DefaultAccess { operand, target } => {
                self.default_access(operand.as_deref(), &target.string)
            }
            Expression::Cast { type_, operand } => self.primitive_cast(type_, operand),
            Expression::New { arguments, type_ } => self.new_object(arguments.as_ref(), type_),
            Expression::GlobalCall { name, arguments } => self.global_call(&name.string, arguments),
            Expression::StaticAccess {
                operand: Some(operand),
                target,
            } if required.kind == Kind::Delegate => self.static_delegate(operand, &target.string),
            other => bail!("not yet compiled: {}", expression_name(other)),
        }
    }

    /// `int(x)`, `float(x)`...: an explicit conversion between basic types.
    fn primitive_cast(
        &mut self,
        to: &usagi_core::ast::Type,
        operand: &AstNode<Expression>,
    ) -> Result<Typed> {
        use usagi_core::ast::{PodType, Type as AstType};
        let kind = match to {
            AstType::Pod(PodType::Byte) => Kind::Byte,
            AstType::Pod(PodType::Int) => Kind::Int,
            AstType::Pod(PodType::Bool) => Kind::Bool,
            AstType::Pod(PodType::Float) => Kind::Float,
            AstType::Pod(PodType::Name) => Kind::Name,
            AstType::Pod(PodType::String) => Kind::Str,
            AstType::Identifier(name) => {
                let to = self.struct_ty(&name.string)?;
                return self.convert_to(to, operand);
            }
            AstType::Class(name) => return self.meta_cast(&name.string, operand),
            AstType::Array(_) => bail!("not yet compiled: a cast to an array"),
            AstType::Struct(_) | AstType::Enum(_) => {
                bail!("not yet compiled: a cast to a declared type")
            }
        };
        self.convert_to(Ty::of(kind), operand)
    }

    /// `global.F()`: the function as the class has it, not its state.
    fn global_call(&mut self, name: &str, arguments: &AstNode<ExpressionList>) -> Result<Typed> {
        let class = self.class.clone();
        let function = self.function_in(&class, name)?;
        self.global = true;
        let result = self.call_function(&function, arguments, false, name);
        self.global = false;
        let (frag, ty) = result?;
        Ok(Typed {
            frag,
            ty,
            konst: None,
        })
    }

    /// `Class'X'.static.F` where a delegate is wanted: the function's name,
    /// in the class's context.
    fn static_delegate(&mut self, operand: &AstNode<Expression>, name: &str) -> Result<Typed> {
        let object = self.expr(operand, &Ty::of(Kind::None), None, None)?;
        self.depend(&object.ty);
        let (class, class_context) = match (&object.ty.class, &object.ty.meta) {
            (Some(Cls::Class), Some(meta)) => (meta.clone(), true),
            _ => (self.context_class(&object.ty)?, false),
        };
        let function = self.function_in(&class, name)?;
        let delegate = Typed {
            frag: vec![Expr::DelegateProperty(
                self.linker.name(&function.friendly_name),
            )],
            ty: Ty::of(Kind::Delegate),
            konst: None,
        };
        self.context(object, delegate, class_context)
    }

    /// `new(outer, name, flags) Class`.
    fn new_object(
        &mut self,
        arguments: Option<&AstNode<ExpressionList>>,
        class: &AstNode<Expression>,
    ) -> Result<Typed> {
        let mut args: Vec<&Option<Box<AstNode<Expression>>>> = arguments
            .map(|a| a.expressions.iter().collect())
            .unwrap_or_default();
        // `new()` has one empty argument.
        if args.len() == 1 && args[0].is_none() {
            args.clear();
        }
        if args.len() > 3 {
            bail!("'new': Bad expression or missing ')'");
        }
        let own = self.class.clone();
        let object = self.env.find_class_by_name(&own, "Object")?;
        let object_ty = self.env.object_of(object.clone());
        let mut slots: Vec<Frag> = Vec::new();
        for (index, (required, tag)) in [
            (object_ty, "'new' parent object"),
            (Ty::of(Kind::Str), "'new' name"),
            (Ty::of(Kind::Int), "'new' flags"),
        ]
        .into_iter()
        .enumerate()
        {
            match args.get(index) {
                Some(Some(argument)) => {
                    let token = self.expr(argument, &required, Some(tag), None)?;
                    slots.push(token.frag);
                }
                _ => slots.push(vec![Expr::Nothing]),
            }
        }
        let required = Ty {
            class: Some(Cls::Class),
            meta: Some(object),
            ..Ty::of(Kind::Object)
        };
        let token = self.expr(class, &required, Some("'new'"), None)?;
        let Some(meta) = token.ty.meta.clone() else {
            bail!("'new': Invalid class");
        };
        slots.push(token.frag);
        let frag = node(4, slots, |mut s| {
            let class = Box::new(s.pop().expect("four slots"));
            let flags = Box::new(s.pop().expect("four slots"));
            let name = Box::new(s.pop().expect("four slots"));
            let outer = Box::new(s.pop().expect("four slots"));
            Expr::New {
                outer,
                name,
                flags,
                class,
            }
        });
        Ok(Typed {
            frag,
            ty: self.env.object_of(meta),
            konst: None,
        })
    }

    /// `class<Name>(x)`: a cast of a class to a class of `Name`s
    /// (`CompileDynamicCast`).
    fn meta_cast(&mut self, name: &str, operand: &AstNode<Expression>) -> Result<Typed> {
        let own = self.class.clone();
        let meta = self.env.find_class_by_name(&own, name)?;
        let object = self.env.cls("Core.Object")?;
        let required = Ty {
            class: Some(object),
            ..Ty::of(Kind::Object)
        };
        let token = self.expr(operand, &required, None, None)?;
        let is_class = token.ty.class == Some(Cls::Class);
        let from = token.ty.class.clone();
        let redundant = from.as_ref().is_none_or(|from| {
            self.env.cls_is_child_of(from, &Cls::Class)
                && (!is_class
                    || token
                        .ty
                        .meta
                        .as_ref()
                        .is_some_and(|m| self.env.is_child_of(m, &meta)))
        });
        if redundant {
            bail!(
                "Cast from '{}' to 'Class' is unnecessary",
                from.map_or("None".to_string(), |c| self.env.cls_path(&c))
            );
        }
        let possible = from
            .as_ref()
            .is_some_and(|from| self.env.cls_is_child_of(&Cls::Class, from))
            && (!is_class
                || token
                    .ty
                    .meta
                    .as_ref()
                    .is_none_or(|m| self.env.is_child_of(&meta, m)));
        if !possible {
            bail!("Cast from a class to 'Class' will always fail");
        }
        let class = {
            let path = self.env.path(&meta);
            self.object(&path)
        };
        let frag = node(1, vec![token.frag], |mut s| Expr::MetaCast {
            class,
            expr: Box::new(s.remove(0)),
        });
        Ok(Typed {
            frag,
            ty: Ty {
                class: Some(Cls::Class),
                meta: Some(meta),
                ..Ty::of(Kind::Object)
            },
            konst: None,
        })
    }

    /// An explicit conversion of `operand` to `to`.
    fn convert_to(&mut self, to: Ty, operand: &AstNode<Expression>) -> Result<Typed> {
        let from = self.expr(operand, &Ty::of(Kind::None), Some("'conversion'"), None)?;
        if from.ty.kind == Kind::None {
            bail!("conversion: Bad or missing expression");
        }
        if to.conversion(&from.ty, self.env) == 0xFF {
            if to.kind == from.ty.kind {
                bail!("No need to cast '{:?}' to itself", to.kind);
            }
            bail!("Can't convert '{:?}' to '{:?}'", from.ty.kind, to.kind);
        }
        let cast = to.cast_token(&from.ty, self.env);
        let frag = node(1, vec![from.frag], |mut s| Expr::PrimitiveCast {
            cast,
            expr: Box::new(s.remove(0)),
        });
        Ok(Typed {
            frag,
            ty: to,
            konst: None,
        })
    }

    /// `array[index]`.
    fn array_element(
        &mut self,
        operand: &AstNode<Expression>,
        index: &AstNode<Expression>,
    ) -> Result<Typed> {
        let array = self.core(operand, &Ty::of(Kind::None), None)?;
        if array.ty.array_dim == 1 {
            bail!("'[' on something that isn't an array");
        }
        let dynamic = array.ty.array_dim == 0;
        let index = self.expr(index, &Ty::of(Kind::Int), Some("array index"), None)?;
        let frag = node(2, vec![index.frag, array.frag], |mut s| {
            let array = Box::new(s.pop().expect("two slots"));
            let index = Box::new(s.pop().expect("two slots"));
            if dynamic {
                Expr::DynArrayElement { index, array }
            } else {
                Expr::ArrayElement { index, array }
            }
        });
        let mut ty = array.ty;
        ty.array_dim = 1;
        Ok(Typed {
            frag,
            ty,
            konst: None,
        })
    }

    /// `default.Name`, `object.default.Name` and `Class'X'.default.Name`.
    fn default_access(
        &mut self,
        operand: Option<&AstNode<Expression>>,
        name: &str,
    ) -> Result<Typed> {
        let Some(operand) = operand else {
            let class = self.class.clone();
            return self.default_variable(&class, name);
        };
        let object = self.expr(operand, &Ty::of(Kind::None), None, None)?;
        self.depend(&object.ty);
        match (&object.ty.class, &object.ty.meta) {
            (Some(Cls::Class), Some(meta)) => {
                let meta = meta.clone();
                let member = self.default_variable(&meta, name)?;
                self.context(object, member, true)
            }
            _ => {
                let class = self.context_class(&object.ty)?;
                let member = self.default_variable(&class, name)?;
                self.context(object, member, false)
            }
        }
    }

    /// The default value of a variable (`EX_DefaultVariable`).
    /// A property's type, where `Object.Class` is the class of `scope`.
    fn specialize(&self, declared_in: &Scope, decl: &usagi_pkg::Decl, scope: &Scope) -> Result<Ty> {
        let mut ty = self.env.ty_of(decl)?;
        if decl.name.eq_ignore_ascii_case("class")
            && self
                .env
                .path(declared_in)
                .eq_ignore_ascii_case("core.object")
        {
            ty.meta = Some(scope.clone());
        }
        // `Object.Outer` is an object of the class `scope` is within.
        if decl.name.eq_ignore_ascii_case("outer")
            && self
                .env
                .path(declared_in)
                .eq_ignore_ascii_case("core.object")
        {
            if let Some(outer) = self.env.within(scope) {
                ty.class = Some(Cls::Script(outer));
            }
        }
        Ok(ty)
    }

    fn default_variable(&mut self, class: &Scope, name: &str) -> Result<Typed> {
        match self.env.find_field(class, name)? {
            Some(Field::Property(declared_in, decl)) => {
                let ty = self.specialize(&declared_in, &decl, class)?;
                let path = format!("{}.{}", self.env.path(&declared_in), decl.name);
                let variable = Expr::DefaultVariable(self.object(&path));
                Ok(variable_token(variable, ty))
            }
            Some(_) => bail!("'{name}' isn't a variable"),
            None => bail!("Unknown variable '{name}'"),
        }
    }

    fn literal(&mut self, literal: &Literal) -> Result<Const> {
        Ok(match literal {
            Literal::None => Const::NoObject,
            Literal::Boolean(b) => Const::Bool(*b),
            Literal::Numeric(n) => match n.data {
                NumericLiteral::Integer(i) => Const::Int(i),
                NumericLiteral::Float(f) => Const::Float(f),
            },
            Literal::String(s) => Const::Str(string_contents(s)),
            Literal::Name(n) => Const::Name(n.trim_matches('\'').to_string()),
            Literal::Object { type_, reference } => {
                let reference = reference.trim_matches('\'').to_string();
                if type_.string.eq_ignore_ascii_case("class") {
                    Const::Class(reference)
                } else {
                    Const::Object(type_.string.clone(), reference)
                }
            }
            Literal::Vector(parts) => {
                let mut v = [0.0; 3];
                for (v, part) in v.iter_mut().zip(parts) {
                    *v = match part.data {
                        NumericLiteral::Integer(i) => i as f32,
                        NumericLiteral::Float(f) => f,
                    };
                }
                Const::Vector(v)
            }
            Literal::Rotator(parts) => {
                let mut r = [0; 3];
                for (r, part) in r.iter_mut().zip(parts) {
                    *r = match part.data {
                        NumericLiteral::Integer(i) => i,
                        NumericLiteral::Float(f) if f == f.trunc() => f as i32,
                        NumericLiteral::Float(_) => {
                            bail!("Missing component of rotation")
                        }
                    };
                }
                Const::Rotator(r)
            }
        })
    }

    /// A constant token, converted to the required type if it can be
    /// (`AttemptToConvertConstant`), and written (`EmitConstant`).
    fn constant(&mut self, konst: Const, required: &Ty) -> Result<Typed> {
        // `None` where a delegate is wanted is the delegate named `None`.
        if matches!(konst, Const::NoObject) && required.kind == Kind::Delegate {
            let none = self.linker.name("None");
            return Ok(Typed {
                frag: vec![Expr::DelegateProperty(none)],
                ty: Ty::of(Kind::Delegate),
                konst: None,
            });
        }
        let (konst, ty) = self.convert_constant(konst, required)?;
        let expr = match &konst {
            Const::Int(0) => Expr::IntZero,
            Const::Int(1) => Expr::IntOne,
            Const::Int(i) if (0..=255).contains(i) => Expr::IntConstByte(*i as u8),
            Const::Int(i) => Expr::IntConst(*i),
            Const::Byte(b) => Expr::ByteConst(*b),
            Const::Bool(true) => Expr::True,
            Const::Bool(false) => Expr::False,
            Const::Float(f) => Expr::FloatConst(*f),
            // An enum is found by its name, wherever it's declared.
            Const::Object(class, name) if class.eq_ignore_ascii_case("enum") => {
                let path = match self.env.find_enum_by_name(&self.class, name) {
                    Some(scope) => self.env.path(&scope),
                    None => name.clone(),
                };
                Expr::ObjectConst(self.object(&path))
            }
            Const::Object(_, path) => Expr::ObjectConst(self.object(path)),
            Const::Vector([x, y, z]) => Expr::VectorConst {
                x: *x,
                y: *y,
                z: *z,
            },
            Const::Rotator([pitch, yaw, roll]) => Expr::RotationConst {
                pitch: *pitch,
                yaw: *yaw,
                roll: *roll,
            },
            Const::Str(s) => {
                if s.chars().all(|c| (c as u32) < 256) {
                    Expr::StringConst(s.chars().map(|c| c as u8).collect())
                } else {
                    Expr::UnicodeStringConst(s.encode_utf16().collect())
                }
            }
            Const::Name(n) => {
                // An empty name is `None`.
                let name = if n.is_empty() { "None" } else { n.as_str() };
                Expr::NameConst(self.linker.name(name))
            }
            Const::NoObject => Expr::NoObject,
            // `Core.Class` is exported by no package.
            Const::Class(path) if path.eq_ignore_ascii_case("class") => {
                Expr::ObjectConst(self.object("Core.Class"))
            }
            Const::Class(path) => {
                let class = self.env.find_cls_by_name(&self.class, path)?;
                Expr::ObjectConst(self.object(&self.env.cls_path(&class)))
            }
        };
        Ok(Typed {
            frag: vec![expr],
            ty,
            konst: Some(konst),
        })
    }

    /// What a constant is, and its type, once converted to `required`.
    fn convert_constant(&mut self, konst: Const, required: &Ty) -> Result<(Const, Ty)> {
        // `AttemptToConvertConstant`.
        let konst = match (required.kind, &konst) {
            (Kind::Int, Const::Byte(b)) => Const::Int(i32::from(*b)),
            (Kind::Int, Const::Float(f)) if *f == f.trunc() => Const::Int(*f as i32),
            (Kind::Float, Const::Int(i)) => Const::Float(*i as f32),
            (Kind::Float, Const::Byte(b)) => Const::Float(f32::from(*b)),
            (Kind::Byte, Const::Int(i))
                if required.enumeration.is_none() && (0..255).contains(i) =>
            {
                Const::Byte(*i as u8)
            }
            (Kind::Byte, Const::Float(f))
                if required.enumeration.is_none()
                    && (0.0..255.0).contains(f)
                    && *f == f.trunc() =>
            {
                Const::Byte(*f as u8)
            }
            _ => konst,
        };
        let ty = match &konst {
            Const::Byte(_) => Ty::of(Kind::Byte),
            Const::Int(_) => Ty::of(Kind::Int),
            Const::Bool(_) => Ty::of(Kind::Bool),
            Const::Float(_) => Ty::of(Kind::Float),
            Const::Str(_) => Ty::of(Kind::Str),
            Const::Name(_) => Ty::of(Kind::Name),
            Const::NoObject => Ty::of(Kind::Object),
            Const::Object(class, _) => {
                let class = self.env.find_cls_by_name(&self.class, class)?;
                self.env.object_of_cls(class)
            }
            Const::Vector(_) => self.struct_ty("Vector")?,
            Const::Rotator(_) => self.struct_ty("Rotator")?,
            Const::Class(path) if path.eq_ignore_ascii_case("class") => Ty {
                class: Some(Cls::Class),
                ..Ty::of(Kind::Object)
            },
            Const::Class(path) => {
                // A class the engine declares in C++ alone has no scope
                // to be the meta class: it matches any.
                let meta = match self.env.find_cls_by_name(&self.class, path)? {
                    Cls::Script(scope) => Some(scope),
                    _ => None,
                };
                Ty {
                    class: Some(Cls::Class),
                    meta,
                    ..Ty::of(Kind::Object)
                }
            }
        };
        Ok((konst, ty))
    }

    /// The type of the struct named `name`, found from the class.
    fn struct_ty(&self, name: &str) -> Result<Ty> {
        match self.env.find_field(&self.class, name)? {
            Some(Field::Struct(scope)) => Ok(Ty {
                structure: Some(StructRef::Script(scope)),
                ..Ty::of(Kind::Struct)
            }),
            _ => bail!("Can't find struct '{name}'"),
        }
    }

    /// An identifier on its own: an enum tag, `self`, or a variable.
    fn identifier(&mut self, name: &str, required: &Ty, hint: Option<&Ty>) -> Result<Typed> {
        // An enum tag, if the type it's compared with or assigned to has
        // that enum.
        let hint = hint.unwrap_or(required);
        if let (Kind::Byte, Some(enumeration)) = (hint.kind, &hint.enumeration) {
            let names = self.env.enum_names(enumeration)?;
            if let Some(index) = names.iter().position(|n| n.eq_ignore_ascii_case(name)) {
                let ty = Ty {
                    enumeration: Some(enumeration.clone()),
                    ..Ty::of(Kind::Byte)
                };
                return Ok(Typed {
                    frag: vec![Expr::ByteConst(index as u8)],
                    ty,
                    konst: Some(Const::Byte(index as u8)),
                });
            }
        }
        if name.eq_ignore_ascii_case("self") {
            return Ok(Typed {
                frag: vec![Expr::SelfObject],
                ty: self.env.object_of(self.class.clone()),
                konst: None,
            });
        }
        if let Some((_, value)) = self
            .local_constants
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            let value = value.clone();
            return self.constant(value, required);
        }
        // A local or a parameter, then a member of the class.
        if let Some(local) = self
            .function
            .parameters
            .iter()
            .chain(self.function.locals.iter())
            .find(|d| d.name.eq_ignore_ascii_case(name))
            .cloned()
        {
            let ty = self.env.ty_of(&local)?;
            let path = format!("{}.{}", self.env.path(&self.function.scope), local.name);
            let variable = Expr::LocalVariable(self.object(&path));
            return Ok(variable_token(variable, ty));
        }
        let class = self.class.clone();
        // A name the class doesn't have may be its outer's.
        if let Some(outer) = self.outer_with(&class, name)? {
            let member = self.field(&outer, name, true, required)?;
            return self.outer_context(&outer, member);
        }
        self.field(&class, name, true, required)
    }

    /// The property that holds a delegate (`__Name__Delegate`).
    fn delegate_property(
        &self,
        class: &Scope,
        function: &FunctionDecl,
    ) -> Result<(Scope, Arc<usagi_pkg::Decl>)> {
        let name = format!("__{}__Delegate", function.friendly_name);
        // In the class that declares the function, which may be another's.
        let path = self.env.path(&function.scope);
        let owner = path
            .rsplit_once('.')
            .and_then(|(owner, _)| self.env.class(owner).ok());
        let class = owner.as_ref().unwrap_or(class);
        match self.env.packages.find_declaration(class, &name) {
            Some(found) => Ok(found),
            None => bail!("Can't find the delegate property '{name}'"),
        }
    }

    /// A variable or constant of `class` or its superclasses
    /// (`CompileFieldExpr`).
    fn field(&mut self, class: &Scope, name: &str, concrete: bool, required: &Ty) -> Result<Typed> {
        let _ = concrete;
        match self.env.find_field(class, name)? {
            Some(Field::Property(declared_in, decl)) => {
                let ty = self.specialize(&declared_in, &decl, class)?;
                let path = format!("{}.{}", self.env.path(&declared_in), decl.name);
                let variable = Expr::InstanceVariable(self.object(&path));
                Ok(variable_token(variable, ty))
            }
            Some(Field::Const(text)) => {
                let konst = parse_const(&text)?;
                self.constant(konst, required)
            }
            // A delegate's function without a call is its property.
            Some(Field::Function(function)) if function.flags & FUNC_DELEGATE != 0 => {
                let (declared_in, decl) = self.delegate_property(class, &function)?;
                let ty = self.env.ty_of(&decl)?;
                let path = format!("{}.{}", self.env.path(&declared_in), decl.name);
                let variable = Expr::InstanceVariable(self.object(&path));
                Ok(variable_token(variable, ty))
            }
            // A function where a delegate is wanted: its name.
            Some(Field::Function(function)) if required.kind == Kind::Delegate => {
                let name = self.linker.name(&function.friendly_name);
                Ok(Typed {
                    frag: vec![Expr::DelegateProperty(name)],
                    ty: Ty::of(Kind::Delegate),
                    konst: None,
                })
            }
            Some(Field::Function(_)) => bail!("'{name}' is a function, not a value"),
            Some(Field::Enum(_)) | Some(Field::Struct(_)) => {
                bail!("'{name}' is a type, not a value")
            }
            None => bail!("Unknown identifier '{name}'"),
        }
    }

    fn object(&mut self, path: &str) -> ObjectRef {
        self.linker.object(path)
    }

    /// A dependency of the class on the class of the object whose member
    /// `.` reaches (`AddDependency( PropertyClass, 0 )`), and for a class
    /// object on the class it limits to as well.
    fn depend(&mut self, ty: &Ty) {
        match (&ty.class, &ty.meta) {
            (Some(Cls::Class), meta) => {
                self.linker.depend("Core.Class");
                if let Some(meta) = meta {
                    let path = self.env.path(meta);
                    self.linker.depend(&path);
                }
            }
            (Some(class), _) => {
                let path = self.env.cls_path(class);
                self.linker.depend(&path);
            }
            _ => {}
        }
    }

    /// `operand.name`: a tag of an enum, a dynamic array's length, a
    /// member of a struct, or a member of an object.
    fn member(
        &mut self,
        operand: &AstNode<Expression>,
        name: &str,
        required: &Ty,
    ) -> Result<Typed> {
        // `Enum.Tag`.
        if let Expression::Identifier(owner) = &operand.data {
            if self.is_enum_name(&owner.string)? {
                return self.enum_tag(&owner.string, name);
            }
        }
        let object = self.expr(operand, &Ty::of(Kind::None), None, None)?;
        if object.ty.array_dim == 0 {
            if name.eq_ignore_ascii_case("length") {
                let frag = node(1, vec![object.frag], |mut s| {
                    Expr::DynArrayLength(Box::new(s.remove(0)))
                });
                let mut ty = Ty::of(Kind::Int);
                ty.flags |= CPF_OUT_PARM;
                return Ok(Typed {
                    frag,
                    ty,
                    konst: None,
                });
            }
            bail!("Invalid property or function call on a dynamic array");
        }
        if object.ty.kind == Kind::Struct && object.ty.array_dim == 1 {
            return self.struct_member(object, name);
        }
        self.depend(&object.ty);
        let class = self.context_class(&object.ty)?;
        let member = self.field(&class, name, true, required)?;
        self.context(object, member, false)
    }

    /// A member of a struct (`EX_StructMember`).
    fn struct_member(&mut self, object: Typed, name: &str) -> Result<Typed> {
        let Some(structure) = object.ty.structure.clone() else {
            bail!("a struct of an unknown kind");
        };
        let Some(members) = self.env.struct_members(&structure) else {
            bail!("can't read the members of a struct");
        };
        let Some(member) = members
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(name))
            .cloned()
        else {
            bail!(
                "Unknown member '{name}' in struct '{}'",
                self.env.struct_name(&structure)
            );
        };
        let StructRef::Script(owner) = &structure else {
            bail!("not yet compiled: a member of a native struct");
        };
        // The member's own struct, if it's one of a parent's.
        let declared_in = self.struct_declaring(owner, &member.name)?;
        let mut ty = self.env.ty_of(&member)?;
        let original = object.ty.flags;
        ty.flags = original | (ty.flags & PROPAGATE_FROM_STRUCT);
        let path = format!("{}.{}", self.env.path(&declared_in), member.name);
        let property = self.object(&path);
        let mut frag = Vec::new();
        if ty.kind == Kind::Bool {
            frag.push(Expr::BoolVariable);
        }
        frag.extend(node(1, vec![object.frag], |mut s| Expr::StructMember {
            property,
            expr: Box::new(s.remove(0)),
        }));
        Ok(Typed {
            frag,
            ty,
            konst: None,
        })
    }

    /// The struct, `structure` or one it extends, that declares `name`.
    fn struct_declaring(&mut self, structure: &Scope, name: &str) -> Result<Scope> {
        let mut current = Some(structure.clone());
        while let Some(scope) = current {
            if let Some(own) = self.env.packages.own_properties(&scope) {
                if own.iter().any(|d| d.name.eq_ignore_ascii_case(name)) {
                    return Ok(scope);
                }
            }
            current = self.env.superclass(&scope);
        }
        bail!("Unknown member '{name}'")
    }

    /// Whether `name` is an enum, and not something nearer that hides it.
    fn is_enum_name(&mut self, name: &str) -> Result<bool> {
        if self
            .function
            .parameters
            .iter()
            .chain(self.function.locals.iter())
            .any(|d| d.name.eq_ignore_ascii_case(name))
        {
            return Ok(false);
        }
        Ok(matches!(
            self.env.find_field(&self.class, name)?,
            Some(Field::Enum(_))
        ))
    }

    /// `Enum.Tag`.
    fn enum_tag(&mut self, enumeration: &str, tag: &str) -> Result<Typed> {
        let Some(Field::Enum(scope)) = self.env.find_field(&self.class, enumeration)? else {
            bail!("Unknown enum '{enumeration}'");
        };
        let names = self.env.enum_names(&scope)?;
        let index = if tag.eq_ignore_ascii_case("enumcount") {
            names.len()
        } else {
            match names.iter().position(|n| n.eq_ignore_ascii_case(tag)) {
                Some(index) => index,
                None => bail!("Missing enum tag after '{enumeration}'"),
            }
        };
        let ty = Ty {
            enumeration: Some(scope),
            ..Ty::of(Kind::Byte)
        };
        Ok(Typed {
            frag: vec![Expr::ByteConst(index as u8)],
            ty,
            konst: Some(Const::Byte(index as u8)),
        })
    }

    /// The class whose members `.` reaches in an object of type `ty`.
    fn context_class(&self, ty: &Ty) -> Result<Scope> {
        match (&ty.kind, &ty.class) {
            (Kind::Object, Some(Cls::Script(class))) => Ok(class.clone()),
            // A class's members are `Object`'s.
            (Kind::Object, Some(Cls::Class)) => self.env.class("Core.Object"),
            // A class the engine declares in C++ alone: the members of its
            // nearest superclass that a package exports. Its own properties
            // aren't reachable yet.
            (Kind::Object, Some(Cls::Native(native))) => {
                let mut next = native.superclass;
                while let Some(path) = next {
                    match self.env.cls(path)? {
                        Cls::Script(class) => return Ok(class),
                        Cls::Native(native) => next = native.superclass,
                        Cls::Class => return self.env.class("Core.Object"),
                    }
                }
                bail!("Can't use '.' on a value that isn't an object")
            }
            _ => bail!("Can't use '.' on a value that isn't an object"),
        }
    }

    /// The class `class` is within, if it has no `name` but that class has
    /// (`bUseOuter`).
    fn outer_with(&self, class: &Scope, name: &str) -> Result<Option<Scope>> {
        if self.env.find_field(class, name)?.is_some() {
            return Ok(None);
        }
        let Some(outer) = self.env.within(class) else {
            return Ok(None);
        };
        Ok(self.env.find_field(&outer, name)?.map(|_| outer))
    }

    /// A member of the outer object, as `obj.member` through `Outer`
    /// (`EmitOuterContext`). Its skip is always 5, whatever the member.
    fn outer_context(&mut self, outer: &Scope, member: Typed) -> Result<Typed> {
        let property = self.object("Core.Object.Outer");
        let object = variable_token(
            Expr::InstanceVariable(property),
            self.env.object_of(outer.clone()),
        );
        let skip = if self.marking_outer {
            MARKED_OUTER_SKIP
        } else {
            OUTER_SKIP
        };
        self.context_skipping(object, member, false, Some(skip))
    }

    /// An object context (`EX_Context`, or `EX_ClassContext` for the
    /// default values and static functions of a class) around a member.
    fn context(&mut self, object: Typed, member: Typed, class_context: bool) -> Result<Typed> {
        self.context_skipping(object, member, class_context, None)
    }

    fn context_skipping(
        &mut self,
        object: Typed,
        member: Typed,
        class_context: bool,
        skip: Option<u16>,
    ) -> Result<Typed> {
        let size = member.ty.size(self.env)?;
        let size = u8::try_from(size).map_err(|_| {
            crate::CompileError("Context expression: Variable is too large".to_string())
        })?;
        let mut inner = member.frag.clone();
        let skip = match skip {
            Some(skip) => skip,
            None => {
                let skip = self.size_of(&mut inner);
                u16::try_from(skip).expect("an expression smaller than 64 KiB")
            }
        };
        let frag = node(2, vec![object.frag, member.frag], |mut s| {
            let expr = s.pop().expect("two slots");
            let object = s.pop().expect("two slots");
            let context = Context {
                object: Box::new(object),
                skip,
                size,
                expr: Box::new(expr),
            };
            if class_context {
                Expr::ClassContext(context)
            } else {
                Expr::Context(context)
            }
        });
        Ok(Typed {
            frag,
            ty: member.ty,
            konst: None,
        })
    }

    /// A call: `F(...)`, `object.F(...)`, `super.F(...)`, a cast to a
    /// class or an enum, or a method of a dynamic array.
    fn call(
        &mut self,
        operand: &AstNode<Expression>,
        arguments: &AstNode<ExpressionList>,
        required: &Ty,
    ) -> Result<Typed> {
        match &operand.data {
            Expression::Identifier(name) => {
                if let Some(cast) = self.cast(&name.string, arguments, required)? {
                    return Ok(cast);
                }
                let class = self.class.clone();
                if let Some(outer) = self.outer_with(&class, &name.string)? {
                    let function = self.function_in(&outer, &name.string)?;
                    let (frag, ty) =
                        self.call_function(&function, arguments, false, &name.string)?;
                    let member = Typed {
                        frag,
                        ty,
                        konst: None,
                    };
                    return self.outer_context(&outer, member);
                }
                let function = self.function_in(&class, &name.string)?;
                let (frag, ty) = self.call_function(&function, arguments, false, &name.string)?;
                Ok(Typed {
                    frag,
                    ty,
                    konst: None,
                })
            }
            Expression::MemberAccess {
                operand: owner,
                target,
            } => {
                if let Expression::Identifier(owner_name) = &owner.data {
                    if owner_name.string.eq_ignore_ascii_case("super") {
                        let Some(superclass) = self.env.superclass(&self.class) else {
                            bail!("Can't use 'super': no superclass");
                        };
                        let function = self.function_in(&superclass, &target.string)?;
                        let (frag, ty) =
                            self.call_function(&function, arguments, true, &target.string)?;
                        return Ok(Typed {
                            frag,
                            ty,
                            konst: None,
                        });
                    }
                }
                // `super(Class).F()`: a function as `Class` has it.
                if let Expression::Call {
                    operand: keyword,
                    arguments: named,
                } = &owner.data
                {
                    if let (Expression::Identifier(keyword), [Some(named)]) =
                        (&keyword.data, named.expressions.as_slice())
                    {
                        if let (true, Expression::Identifier(named)) =
                            (keyword.string.eq_ignore_ascii_case("super"), &named.data)
                        {
                            let own = self.class.clone();
                            // UCC checks that the class expands itself, which
                            // any does.
                            let ancestor = self.env.find_class_by_name(&own, &named.string)?;
                            let function =
                                self.function_named_in(&ancestor, &target.string, true)?;
                            let (frag, ty) =
                                self.call_function(&function, arguments, true, &target.string)?;
                            return Ok(Typed {
                                frag,
                                ty,
                                konst: None,
                            });
                        }
                    }
                }
                let object = self.expr(owner, &Ty::of(Kind::None), None, None)?;
                if object.ty.array_dim == 0 {
                    return self.dynamic_array_method(object, &target.string, arguments);
                }
                self.depend(&object.ty);
                let class = self.context_class(&object.ty)?;
                let function = self.function_in(&class, &target.string)?;
                let (frag, ty) = self.call_function(&function, arguments, false, &target.string)?;
                let member = Typed {
                    frag,
                    ty,
                    konst: None,
                };
                self.context(object, member, false)
            }
            Expression::StaticAccess { operand, target } => {
                let Some(operand) = operand else {
                    let class = self.class.clone();
                    return self.static_call(&class, &target.string, arguments);
                };
                let object = self.expr(operand, &Ty::of(Kind::None), None, None)?;
                self.depend(&object.ty);
                match (&object.ty.class, &object.ty.meta) {
                    (Some(Cls::Class), Some(meta)) => {
                        let meta = meta.clone();
                        let member = self.static_call(&meta, &target.string, arguments)?;
                        self.context(object, member, true)
                    }
                    _ => {
                        let class = self.context_class(&object.ty)?;
                        let member = self.static_call(&class, &target.string, arguments)?;
                        self.context(object, member, false)
                    }
                }
            }
            other => bail!("not yet compiled: a call of {}", expression_name(other)),
        }
    }

    /// A call of a static function.
    fn static_call(
        &mut self,
        class: &Scope,
        name: &str,
        arguments: &AstNode<ExpressionList>,
    ) -> Result<Typed> {
        let function = self.function_in(class, name)?;
        if function.flags & FUNC_STATIC == 0 {
            bail!("Function '{name}' is not static");
        }
        let (frag, ty) = self.call_function(&function, arguments, false, name)?;
        Ok(Typed {
            frag,
            ty,
            konst: None,
        })
    }

    /// `array.Insert(index, count)` and `array.Remove(index, count)`.
    fn dynamic_array_method(
        &mut self,
        array: Typed,
        name: &str,
        arguments: &AstNode<ExpressionList>,
    ) -> Result<Typed> {
        let insert = name.eq_ignore_ascii_case("insert");
        if !insert && !name.eq_ignore_ascii_case("remove") {
            bail!("Invalid property or function call on a dynamic array");
        }
        let tag = if insert {
            "'insert(...)'"
        } else {
            "'remove(...)'"
        };
        let mut operands = arguments.expressions.iter();
        let (Some(Some(index)), Some(Some(count)), None) =
            (operands.next(), operands.next(), operands.next())
        else {
            bail!("{tag}: expecting two arguments");
        };
        let int = Ty::of(Kind::Int);
        let index = self.expr(index, &int, Some(tag), None)?;
        let count = self.expr(count, &int, Some(tag), None)?;
        self.got_affector = true;
        let frag = node(3, vec![array.frag, index.frag, count.frag], |mut s| {
            let count = Box::new(s.pop().expect("three slots"));
            let index = Box::new(s.pop().expect("three slots"));
            let array = Box::new(s.pop().expect("three slots"));
            if insert {
                Expr::DynArrayInsert {
                    array,
                    index,
                    count,
                }
            } else {
                Expr::DynArrayRemove {
                    array,
                    index,
                    count,
                }
            }
        });
        Ok(Typed {
            frag,
            ty: Ty::of(Kind::None),
            konst: None,
        })
    }

    /// `Name(expression)`, if `Name` is a class or an enum: a cast
    /// (`CompileDynamicCast`). `required` is the type wanted of the
    /// expression, which `ArrayCount`'s constant is converted to.
    fn cast(
        &mut self,
        name: &str,
        arguments: &AstNode<ExpressionList>,
        required: &Ty,
    ) -> Result<Option<Typed>> {
        let [Some(argument)] = arguments.expressions.as_slice() else {
            return Ok(None);
        };
        // `ArrayCount(array)`: the number of elements, as a constant, which
        // like any is converted to the type wanted (`AttemptToConvertConstant`:
        // a byte where a byte is wanted).
        if name.eq_ignore_ascii_case("arraycount") {
            self.linker.mute(true);
            let array = self.core(argument, &Ty::of(Kind::None), None);
            self.linker.mute(false);
            let array = array?;
            if array.ty.array_dim <= 1 {
                bail!("ArrayCount argument is not an array");
            }
            return self
                .constant(Const::Int(array.ty.array_dim), required)
                .map(Some);
        }
        // `int(x)`, `string(x)`...
        let kind = match name.to_ascii_lowercase().as_str() {
            "byte" => Some(Kind::Byte),
            "int" => Some(Kind::Int),
            "bool" => Some(Kind::Bool),
            "float" => Some(Kind::Float),
            "name" => Some(Kind::Name),
            "string" | "button" => Some(Kind::Str),
            _ => None,
        };
        if let Some(kind) = kind {
            return self.convert_to(Ty::of(kind), argument).map(Some);
        }
        if name.eq_ignore_ascii_case("vector") || name.eq_ignore_ascii_case("rotator") {
            let to = self.struct_ty(if name.eq_ignore_ascii_case("vector") {
                "Vector"
            } else {
                "Rotator"
            })?;
            return self.convert_to(to, argument).map(Some);
        }
        // `Class(x)` is `class<Object>(x)`.
        if name.eq_ignore_ascii_case("class") {
            return self.meta_cast("Object", argument).map(Some);
        }
        if let Ok(to) = self.env.find_cls_by_name(&self.class, name) {
            let object = self.env.cls("Core.Object")?;
            let required = Ty {
                class: Some(object),
                ..Ty::of(Kind::Object)
            };
            let token = self.expr(argument, &required, None, None)?;
            let from = token.ty.class.clone();
            if from
                .as_ref()
                .is_none_or(|from| self.env.cls_is_child_of(from, &to))
            {
                bail!(
                    "Cast from '{}' to '{}' is unnecessary",
                    from.map_or("None".to_string(), |c| self.env.cls_path(&c)),
                    name
                );
            }
            if let Some(from) = &from {
                if !self.env.cls_is_child_of(&to, from) {
                    bail!(
                        "Cast from '{}' to '{}' will always fail",
                        self.env.cls_path(from),
                        name
                    );
                }
            }
            let class = {
                let path = self.env.cls_path(&to);
                self.object(&path)
            };
            let frag = node(1, vec![token.frag], |mut s| Expr::DynamicCast {
                class,
                expr: Box::new(s.remove(0)),
            });
            return Ok(Some(Typed {
                frag,
                ty: self.env.object_of_cls(to),
                konst: None,
            }));
        }
        if let Some(enumeration) = self.env.find_enum_by_name(&self.class, name) {
            let token = self.expr(argument, &Ty::of(Kind::Byte), None, None)?;
            let ty = Ty {
                enumeration: Some(enumeration),
                ..Ty::of(Kind::Byte)
            };
            return Ok(Some(Typed {
                frag: token.frag,
                ty,
                konst: None,
            }));
        }
        Ok(None)
    }

    fn function_in(&mut self, class: &Scope, name: &str) -> Result<Arc<FunctionDecl>> {
        self.function_named_in(class, name, false)
    }

    /// `function_in`; `named` for `super(Class)`, which in a state looks
    /// first in that class's state of the same name.
    fn function_named_in(
        &mut self,
        class: &Scope,
        name: &str,
        named: bool,
    ) -> Result<Arc<FunctionDecl>> {
        // In a state, its functions come first, then those of the states it
        // extends; `super` starts at the state it extends.
        if let (Some(state), true) = (&self.state, self.env.is_child_of(&self.class, class)) {
            let packages = &self.env.packages;
            if let Some(own) = packages.find_state(&self.class, state) {
                let start = if *class == self.class {
                    Some(own)
                } else if named {
                    packages.find_state(class, state)
                } else {
                    packages.superclass(&own).flatten()
                };
                if let Some(function) = start
                    .as_ref()
                    .and_then(|start| packages.find_in_state_chain(start, name))
                {
                    return Ok(function);
                }
                // `super` in a state that extends another: UCC searches
                // that state, then the class that declares it (not the
                // superclass of this one), so it finds a function this
                // class declares for itself.
                if *class != self.class
                    && !named
                    && let Some(parent) = start
                    && let ObjectRef::Export(outer) = parent.package.exports()[parent.export].outer
                {
                    let owner = Scope {
                        package: Arc::clone(&parent.package),
                        export: outer,
                    };
                    match self.env.find_field(&owner, name)? {
                        Some(Field::Function(function)) => return Ok(function),
                        Some(Field::Property(..)) => {
                            bail!("'{name}' is a variable, not a function")
                        }
                        Some(_) => bail!("'{name}' isn't a function"),
                        None => {}
                    }
                }
            }
        }
        match self.env.find_field(class, name)? {
            Some(Field::Function(function)) => Ok(function),
            Some(Field::Property(..)) => bail!("'{name}' is a variable, not a function"),
            Some(_) => bail!("'{name}' isn't a function"),
            None => bail!("Unknown function '{name}'"),
        }
    }

    /// The token that calls a function (`EmitStackNodeLinkFunction`), before
    /// its arguments.
    ///
    /// The arguments are the tokens up to the first `EX_EndFunctionParms`,
    /// as the engine reads them: one that a delegate's call ends with
    /// ends this call's arguments, and this call's own comes after.
    fn function_call(&mut self, function: &FunctionDecl, force_final: bool, args: Frag) -> Frag {
        // With this call's own end, which the call doesn't list.
        let mut args = args;
        args.push(Expr::EndFunctionParms);
        let end = args
            .iter()
            .position(|e| *e == Expr::EndFunctionParms)
            .expect("the end just pushed");
        let mut spill = args.split_off(end);
        spill.remove(0);
        let expr = self.function_call_expr(function, force_final, args);
        let mut frag = vec![expr];
        frag.extend(spill);
        frag
    }

    fn function_call_expr(
        &mut self,
        function: &FunctionDecl,
        force_final: bool,
        args: Frag,
    ) -> Expr {
        let is_final = function.flags & FUNC_FINAL != 0 || force_final;
        let global = std::mem::take(&mut self.global);
        let call = Call {
            args,
            debug_info: None,
        };
        if is_final && function.native != 0 {
            Expr::Native {
                index: function.native,
                call,
            }
        } else if is_final {
            let path = self.env.path(&function.scope);
            Expr::FinalFunction {
                function: self.object(&path),
                call,
            }
        } else if global {
            Expr::GlobalFunction {
                name: self.linker.name(&function.name),
                call,
            }
        } else {
            Expr::VirtualFunction {
                name: self.linker.name(&function.name),
                call,
            }
        }
    }

    /// The arguments of a call, and the call (`CompileFieldExpr`).
    fn call_function(
        &mut self,
        function: &Arc<FunctionDecl>,
        arguments: &AstNode<ExpressionList>,
        force_final: bool,
        name: &str,
    ) -> Result<(Frag, Ty)> {
        self.got_affector = true;
        // Not for the calls in its arguments.
        let global = std::mem::take(&mut self.global);
        let mut args: Vec<&Option<Box<AstNode<Expression>>>> =
            arguments.expressions.iter().collect();
        // `F()` has one empty argument.
        if args.len() == 1 && args[0].is_none() {
            args.clear();
        }
        let parameters: Vec<&Arc<usagi_pkg::Decl>> = function
            .parameters
            .iter()
            .take_while(|d| d.flags & (CPF_PARM | CPF_RETURN_PARM) == CPF_PARM)
            .collect();
        let mut compiled: Frag = Vec::new();
        let mut first_meta = None;
        // An iterator that takes a class and an object (`AllActors`).
        let is_iterator_cast = function.flags & FUNC_ITERATOR != 0 && {
            let kinds: Vec<Ty> = parameters
                .iter()
                .take(2)
                .filter_map(|p| self.env.ty_of(p).ok())
                .collect();
            kinds.len() == 2
                && kinds[0].kind == Kind::Object
                && kinds[0].class == Some(Cls::Class)
                && kinds[1].kind == Kind::Object
        };
        let mut iterator_class = None;
        for (count, parameter) in parameters.iter().enumerate() {
            let mut required = self.env.ty_of(parameter)?;
            // An iterator's second parameter takes the class of the first.
            if count == 1 && is_iterator_cast && iterator_class.is_some() {
                required.class = iterator_class.clone().map(Cls::Script);
            }
            let optional = parameter.flags & CPF_OPTIONAL_PARM != 0;
            let Some(argument) = args.get(count) else {
                if !optional {
                    bail!("Call to '{name}': missing or bad parameter {}", count + 1);
                }
                break;
            };
            match argument {
                Some(argument) => {
                    let tag = format!("parameter {} of '{name}'", count + 1);
                    let token = self.expr(argument, &required, Some(&tag), None)?;
                    if count == 0 {
                        first_meta = token.ty.meta.clone();
                        if is_iterator_cast && token.konst.is_some() {
                            iterator_class = token.ty.meta.clone();
                        }
                    }
                    compiled.extend(token.frag);
                }
                None => {
                    if !optional {
                        bail!("Call to '{name}': bad or missing parameter {}", count + 1);
                    }
                    if count + 1 == args.len() {
                        break;
                    }
                    compiled.push(Expr::Nothing);
                }
            }
        }
        if args.len() > parameters.len() {
            bail!("Call to '{name}': Bad expression or missing ')'");
        }
        let ty = match function
            .parameters
            .get(parameters.len())
            .filter(|d| d.flags & CPF_RETURN_PARM != 0)
        {
            Some(ret) => {
                let mut ty = self.env.ty_of(ret)?.without_out();
                // `Spawn` returns the class it's given.
                if function.name.eq_ignore_ascii_case("spawn") {
                    ty.class = first_meta.map(Cls::Script);
                }
                ty
            }
            None => Ty::of(Kind::None),
        };
        // After the arguments, which may call others.
        self.last_call_iterates = function.flags & FUNC_ITERATOR != 0;
        if function.flags & FUNC_DELEGATE != 0 && !force_final {
            // Written flat: the call, its arguments, and their end.
            let (declared_in, decl) = self.delegate_property(&self.class.clone(), function)?;
            let path = format!("{}.{}", self.env.path(&declared_in), decl.name);
            let mut frag = vec![Expr::DelegateFunction {
                property: self.object(&path),
                name: self.linker.name(&function.name),
            }];
            frag.extend(compiled);
            frag.push(Expr::EndFunctionParms);
            return Ok((frag, ty));
        }
        self.global = global;
        let frag = self.function_call(function, force_final, compiled);
        Ok((frag, ty))
    }

    /// An operator applied to one or two operands: chooses the overload
    /// that converts them most cheaply (`CompileExpr`'s operator loop).
    fn operator(
        &mut self,
        symbol: &str,
        left: Option<Typed>,
        right: Option<Typed>,
    ) -> Result<Typed> {
        let is_pre = left.is_none();
        let required_flags = if is_pre { FUNC_PRE_OPERATOR } else { 0 } | FUNC_OPERATOR;
        // The overloads, nearest class first.
        let mut links: Vec<Arc<FunctionDecl>> = Vec::new();
        for function in self.env.operators(&self.class, symbol)? {
            if function.flags & (FUNC_PRE_OPERATOR | FUNC_OPERATOR) == required_flags {
                links.push(function);
            }
        }
        if links.is_empty() {
            bail!("Unknown operator '{symbol}'");
        }
        let num_parms = links.iter().map(|f| num_parms(f)).min().unwrap_or(3).min(3);

        let empty = Ty::of(Kind::None);
        let left_ty = left.as_ref().map(|t| &t.ty).unwrap_or(&empty);
        let right_ty = right.as_ref().map(|t| &t.ty).unwrap_or(&empty);
        let mut best: Option<Arc<FunctionDecl>> = None;
        let mut best_match = 0;
        let mut matches = 0;
        let (mut any_left, mut any_right) = (false, false);
        for link in &links {
            let parms: Vec<&Arc<usagi_pkg::Decl>> = link
                .parameters
                .iter()
                .filter(|d| d.flags & CPF_PARM != 0 && d.flags & CPF_RETURN_PARM == 0)
                .collect();
            let mut index = 0;
            let mut this_match = 0;
            if num_parms_of(link) == 3 || !is_pre {
                let cost = self.env.ty_of(parms[index])?.cost(left_ty, self.env);
                index += 1;
                this_match = cost;
                any_left |= cost != NO_CONVERSION;
            }
            if num_parms_of(link) == 3 || is_pre {
                let cost = self.env.ty_of(parms[index])?.cost(right_ty, self.env);
                this_match = this_match.max(cost);
                any_right |= cost != NO_CONVERSION;
            }
            if (best.is_none() || this_match < best_match) && num_parms_of(link) == num_parms {
                best = Some(Arc::clone(link));
                best_match = this_match;
                matches = 1;
            } else if this_match == best_match {
                matches += 1;
            }
        }
        let Some(best) = best.filter(|_| best_match != NO_CONVERSION) else {
            // Two structs of a kind are compared as they are.
            if let (true, Some(left), Some(right)) = (matches!(symbol, "==" | "!="), &left, &right)
            {
                if left.ty.kind == Kind::Struct
                    && right.ty.kind == Kind::Struct
                    && left.ty.structure.is_some()
                    && left.ty.structure == right.ty.structure
                {
                    let StructRef::Script(scope) = left.ty.structure.clone().expect("a struct")
                    else {
                        bail!("not yet compiled: comparing native structs");
                    };
                    let path = self.env.path(&scope);
                    let structure = self.object(&path);
                    let equal = symbol == "==";
                    let (left, right) = (left.frag.clone(), right.frag.clone());
                    let frag = node(2, vec![left, right], |mut s| {
                        let right = Box::new(s.pop().expect("two slots"));
                        let left = Box::new(s.pop().expect("two slots"));
                        if equal {
                            Expr::StructCmpEq {
                                structure,
                                left,
                                right,
                            }
                        } else {
                            Expr::StructCmpNe {
                                structure,
                                left,
                                right,
                            }
                        }
                    });
                    return Ok(Typed {
                        frag,
                        ty: Ty::of(Kind::Bool),
                        konst: None,
                    });
                }
            }
            if any_left && !any_right {
                bail!("Right type is incompatible with '{symbol}'");
            } else if any_right && !any_left {
                bail!("Left type is incompatible with '{symbol}'");
            }
            bail!("Types are incompatible with '{symbol}'");
        };
        if matches > 1 {
            bail!(
                "Operator '{symbol}': Can't resolve overload ({matches} matches of quality {best_match})"
            );
        }
        let parms: Vec<&Arc<usagi_pkg::Decl>> = best
            .parameters
            .iter()
            .filter(|d| d.flags & CPF_PARM != 0 && d.flags & CPF_RETURN_PARM == 0)
            .collect();
        let ret = best
            .return_value()
            .cloned()
            .expect("an operator has a return value");
        let mut args: Frag = Vec::new();
        let mut parm_index = 0;
        if let Some(left) = left {
            let parm = self.env.ty_of(parms[parm_index])?;
            parm_index += 1;
            if parm.flags & CPF_OUT_PARM != 0 {
                self.got_affector = true;
            }
            let frag = if left.ty.kind != parm.kind {
                let cast = parm.cast_token(&left.ty, self.env);
                node(1, vec![left.frag], |mut s| Expr::PrimitiveCast {
                    cast,
                    expr: Box::new(s.remove(0)),
                })
            } else {
                left.frag
            };
            args.extend(frag);
        }
        if let Some(right) = right {
            let parm = self.env.ty_of(parms[parm_index])?;
            if parm.flags & CPF_OUT_PARM != 0 {
                self.got_affector = true;
            }
            let mut frag = if right.ty.kind != parm.kind {
                let cast = parm.cast_token(&right.ty, self.env);
                node(1, vec![right.frag], |mut s| Expr::PrimitiveCast {
                    cast,
                    expr: Box::new(s.remove(0)),
                })
            } else {
                right.frag
            };
            if parm.flags & CPF_SKIP_PARM != 0 {
                let size = self.size_of(&mut frag);
                let size = u16::try_from(size + 1).expect("an expression smaller than 64 KiB");
                frag = node(1, vec![frag], |mut s| Expr::Skip {
                    size,
                    expr: Box::new(s.remove(0)),
                });
            }
            args.extend(frag);
        }
        let frag = self.function_call(&best, true, args);
        let ty = self.env.ty_of(&ret)?.without_out();
        Ok(Typed {
            frag,
            ty,
            konst: None,
        })
    }
}

/// `UFunction::NumParms`: the parameters and the return value.
fn num_parms_of(function: &FunctionDecl) -> usize {
    function
        .parameters
        .iter()
        .filter(|d| d.flags & CPF_PARM != 0)
        .count()
}

fn num_parms(function: &FunctionDecl) -> usize {
    num_parms_of(function)
}

/// A variable's token: an l-value of its type.
fn variable_token(variable: Expr, mut ty: Ty) -> Typed {
    let mut frag = Vec::new();
    if ty.kind == Kind::Bool {
        frag.push(Expr::BoolVariable);
    }
    frag.push(variable);
    ty.flags |= CPF_OUT_PARM;
    Typed {
        frag,
        ty,
        konst: None,
    }
}

/// An expression with `slots` operands, made of the tokens of its operands
/// in order: the first `slots` tokens are the operands, as `SerializeExpr`
/// reads them, and any that follow (the variable after a bool variable's
/// token) come after the expression.
fn node(slots: usize, operands: Vec<Frag>, make: impl FnOnce(Vec<Expr>) -> Expr) -> Frag {
    let mut tokens: Vec<Expr> = operands.into_iter().flatten().collect();
    let rest = tokens.split_off(slots);
    let mut frag = vec![make(tokens)];
    frag.extend(rest);
    frag
}

/// 3374's `foreach` through an object context: the context around the
/// iterator's call, and each one in the object it's called on (not in the
/// call's arguments, nor one through `Outer` that UCC added by itself),
/// skip to `end`, past the loop's `IteratorPop`, so that a `None` on the
/// way skips the whole loop. `expr` is the iterator's expression, `end`
/// counted from its start, and `version` the package's version and
/// licensee version. Contexts through `Outer` marked with
/// `MARKED_OUTER_SKIP` get their skip back.
fn skip_loop(expr: &mut Expr, end: usize, (version, licensee): (u16, u16)) {
    // Where the iterator's call starts: what comes before it is the object
    // it's called on. Nothing does if it isn't called through a context.
    let mut call = 0;
    expr.visit_mut(version, licensee, &mut |offset, e| {
        let (Expr::Context(context) | Expr::ClassContext(context)) = e else {
            return;
        };
        if context.skip == MARKED_OUTER_SKIP {
            context.skip = OUTER_SKIP;
            return;
        }
        let member = offset + 1 + context.object.memory_size(version, licensee) + 3;
        if offset == 0 {
            call = member;
        } else if offset >= call {
            return;
        }
        context.skip = u16::try_from(end - member).expect("code smaller than 64 KiB");
    });
}

fn statement_name(statement: &CodeStatement) -> &'static str {
    match statement {
        CodeStatement::Empty => "an empty statement",
        CodeStatement::Expression(_) => "an expression",
        CodeStatement::Return(_) => "return",
        CodeStatement::Break => "break",
        CodeStatement::Continue => "continue",
        CodeStatement::Goto { .. } => "goto",
        CodeStatement::JumpLabel(_) => "a label",
        CodeStatement::ForEach(_) => "foreach",
        CodeStatement::For(_) => "for",
        CodeStatement::Switch(_) => "switch",
        CodeStatement::Conditional(_) => "if",
        CodeStatement::While(_) => "while",
        CodeStatement::DoUntil(_) => "do",
        CodeStatement::CompilerDirective(_) => "a compiler directive",
        CodeStatement::ConstDeclaration(_) => "const",
    }
}

fn expression_name(e: &Expression) -> &'static str {
    match e {
        Expression::Identifier(_) => "an identifier",
        Expression::Literal(_) => "a literal",
        Expression::New { .. } => "new",
        Expression::MonadicPreExpression { .. } => "a prefix operator",
        Expression::MonadicPostExpression { .. } => "a postfix operator",
        Expression::DyadicExpression { .. } => "a binary operator",
        Expression::Call { .. } => "a call",
        Expression::GlobalCall { .. } => "a global call",
        Expression::ArrayAccess { .. } => "an array element",
        Expression::DefaultAccess { .. } => "default.",
        Expression::StaticAccess { .. } => "static.",
        Expression::MemberAccess { .. } => "a member",
        Expression::Cast { .. } => "a cast",
        Expression::ParentheticalExpression(_) => "parentheses",
    }
}

#[allow(dead_code)]
fn unused(_: &Identifier, _: &MonadicVerb) {}

/// A constant's value from the text of its declaration (`UConst::Value`).
fn parse_const(text: &str) -> Result<Const> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("true") {
        return Ok(Const::Bool(true));
    }
    if text.eq_ignore_ascii_case("false") {
        return Ok(Const::Bool(false));
    }
    if text.eq_ignore_ascii_case("none") {
        return Ok(Const::NoObject);
    }
    if let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        return Ok(Const::Str(inner.to_string()));
    }
    if let Some(inner) = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return Ok(Const::Name(inner.to_string()));
    }
    let lower = text.to_ascii_lowercase();
    for (prefix, vector) in [("vect", true), ("rot", false)] {
        let Some(inner) = lower
            .strip_prefix(prefix)
            .map(str::trim_start)
            .and_then(|t| t.strip_prefix('('))
            .and_then(|t| t.trim_end().strip_suffix(')'))
        else {
            continue;
        };
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        let [a, b, c] = parts.as_slice() else {
            bail!(
                "Missing ',' in {}",
                if vector { "vector" } else { "rotation" }
            );
        };
        return if vector {
            let mut v = [0.0f32; 3];
            for (v, part) in v.iter_mut().zip([a, b, c]) {
                *v = part.parse().map_err(|_| {
                    crate::CompileError(format!("Missing component of vector: '{part}'"))
                })?;
            }
            Ok(Const::Vector(v))
        } else {
            let mut r = [0i32; 3];
            for (r, part) in r.iter_mut().zip([a, b, c]) {
                *r = part.parse().map_err(|_| {
                    crate::CompileError(format!("Missing component of rotation: '{part}'"))
                })?;
            }
            Ok(Const::Rotator(r))
        };
    }
    let digits = text.trim_start_matches(['+', '-']);
    if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        if let Ok(value) = i64::from_str_radix(hex, 16) {
            let value = if text.starts_with('-') { -value } else { value };
            return Ok(Const::Int(value as i32));
        }
    }
    if text.contains('.') {
        if let Ok(value) = text.parse::<f32>() {
            return Ok(Const::Float(value));
        }
    } else if let Ok(value) = text.parse::<i32>() {
        return Ok(Const::Int(value));
    }
    bail!("not yet compiled: the constant {text}")
}

/// The text of a string literal: without its quotes, and with each `\`
/// taken as quoting the character after it (`GetToken` reads a string a
/// character at a time, and keeps what follows a backslash as it is).
fn string_contents(literal: &str) -> String {
    let inner = literal.strip_prefix('"').unwrap_or(literal);
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    let mut text = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                text.push(next);
            }
        } else {
            text.push(c);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_literal_loses_its_quotes_and_backslashes() {
        assert_eq!(string_contents(r#""a\"b\\c""#), r#"a"b\c"#);
        assert_eq!(string_contents(r#""""#), "");
    }

    #[test]
    fn constants_are_read_from_their_text() {
        assert!(matches!(parse_const(" true "), Ok(Const::Bool(true))));
        assert!(matches!(parse_const("none"), Ok(Const::NoObject)));
        assert!(matches!(parse_const("-0x10"), Ok(Const::Int(-16))));
        assert!(matches!(parse_const("12"), Ok(Const::Int(12))));
        assert!(matches!(parse_const("1.5"), Ok(Const::Float(f)) if f == 1.5));
        assert!(matches!(parse_const("'Name'"), Ok(Const::Name(n)) if n == "Name"));
        assert!(matches!(parse_const("\"text\""), Ok(Const::Str(s)) if s == "text"));
        assert!(
            matches!(parse_const("vect( 1, 2.5, -3 )"), Ok(Const::Vector(v)) if v == [1.0, 2.5, -3.0])
        );
        assert!(matches!(parse_const("rot(1, 2, 3)"), Ok(Const::Rotator(r)) if r == [1, 2, 3]));
        assert!(parse_const("vect(1, 2)").is_err());
        assert!(parse_const("rot(1, x, 3)").is_err());
        assert!(parse_const("garbage").is_err());
    }

    /// `object.expr`, with `skip` and `size`.
    fn context(object: Expr, skip: u16, size: u8, expr: Expr) -> Context {
        Context {
            object: Box::new(object),
            skip,
            size,
            expr: Box::new(expr),
        }
    }

    /// A call of `AllActors` (native 304, two bytes), with `args`.
    fn all_actors(args: Vec<Expr>) -> Expr {
        Expr::Native {
            index: 304,
            call: Call {
                args,
                debug_info: None,
            },
        }
    }

    fn var(n: usize) -> Expr {
        Expr::InstanceVariable(ObjectRef::Import(n))
    }

    /// The skips of the contexts in `expr`, in the order they're written.
    fn skips(expr: &mut Expr) -> Vec<u16> {
        let mut skips = Vec::new();
        expr.visit_mut(128, 29, &mut |_, e| {
            if let Expr::Context(c) | Expr::ClassContext(c) = e {
                skips.push(c.skip);
            }
        });
        skips
    }

    /// The skips 3374's UCC wrote for these, each with a body of one
    /// statement, `X.Tag = '';` (20 bytes).
    #[test]
    fn a_3374_foreach_skips_the_loop_from_the_objects_contexts() {
        let args = || {
            vec![
                Expr::ObjectConst(ObjectRef::Import(3)),
                Expr::LocalVariable(ObjectRef::Import(4)),
            ]
        };
        // `Get(A.Owner).AllActors(...)`: the context in `Get`'s argument
        // skips the loop too.
        let get = Expr::VirtualFunction {
            name: usagi_pkg::archive::NameRef(1),
            call: Call {
                args: vec![Expr::Context(context(var(1), 5, 4, var(2)))],
                debug_info: None,
            },
        };
        let mut expr = Expr::Context(context(get, 13, 0, all_actors(args())));
        skip_loop(&mut expr, 0x3D, (128, 29));
        assert_eq!(skips(&mut expr), [37, 46]);
        // `AC.static.SGet().AllActors(...)`: a class context too.
        let sget = Expr::VirtualFunction {
            name: usagi_pkg::archive::NameRef(2),
            call: Call::default(),
        };
        let class = Expr::ClassContext(context(var(1), 6, 4, sget));
        let mut expr = Expr::Context(context(class, 13, 0, all_actors(args())));
        skip_loop(&mut expr, 0x38, (128, 29));
        assert_eq!(skips(&mut expr), [37, 46]);
        // `A.AllActors(..., B.Tag)`: not one in the iterator's arguments.
        let mut with_tag = args();
        with_tag.push(Expr::Context(context(var(5), 5, 4, var(6))));
        let mut expr = Expr::Context(context(var(1), 27, 0, all_actors(with_tag)));
        skip_loop(&mut expr, 0x3C, (128, 29));
        assert_eq!(skips(&mut expr), [51, 5]);
    }

    /// Contexts through `Outer` that UCC adds by itself (marked while the
    /// iterator is compiled) keep their skip, wherever they are, as 3374's
    /// UCC wrote in a class `within` another.
    #[test]
    fn a_3374_foreach_leaves_the_outer_contexts_ucc_adds() {
        let outer = |member| Expr::Context(context(var(9), MARKED_OUTER_SKIP, 4, member));
        let args = || {
            vec![
                Expr::ObjectConst(ObjectRef::Import(3)),
                Expr::LocalVariable(ObjectRef::Import(4)),
            ]
        };
        // `A.AllActors(...)`, `A` being the outer object's.
        let mut expr = Expr::Context(context(outer(var(1)), 13, 0, all_actors(args())));
        skip_loop(&mut expr, 55, (128, 29));
        assert_eq!(skips(&mut expr), [37, 5]);
        // `AllActors(...)` on the outer object: nothing skips the loop.
        let mut expr = Expr::Context(context(var(9), MARKED_OUTER_SKIP, 0, all_actors(args())));
        skip_loop(&mut expr, 46, (128, 29));
        assert_eq!(skips(&mut expr), [5]);
        // Not through a context, with one through `Outer` in an argument.
        let mut with_tag = args();
        with_tag.push(outer(var(6)));
        let mut expr = all_actors(with_tag);
        skip_loop(&mut expr, 60, (128, 29));
        assert_eq!(skips(&mut expr), [5]);
    }

    #[test]
    fn a_node_takes_its_operands_first_and_spills_the_rest() {
        // A bool variable is two tokens: the second comes after the node.
        let frag = node(
            1,
            vec![vec![Expr::BoolVariable, Expr::SelfObject]],
            |mut s| Expr::Return(Box::new(s.remove(0))),
        );
        assert_eq!(
            frag,
            vec![Expr::Return(Box::new(Expr::BoolVariable)), Expr::SelfObject]
        );
    }
}

use crate::ast::*;
use crate::fix::{Edit, Fix, line_aware_deletion};
use crate::lint::{FixAvailability, Lint};
use crate::operators::Precedences;
use crate::parser::ProgramError;

use crate::symbols::{
    Access, Namespace, ReferenceKind, ScopeId, ScopeKind, SymbolId, SymbolKind, SymbolTable,
    TypeRef,
};

use convert_case::{Case, Casing};
use std::collections::HashSet;
use std::ops::Deref;
use std::sync::Arc;

/// Latent functions of the engine, which can only be called from state code.
const LATENT_FUNCTIONS: &[&str] = &[
    "Sleep",
    "FinishAnim",
    "FinishInterpolation",
    "MoveTo",
    "MoveToward",
    "StrafeTo",
    "StrafeFacing",
    "TurnTo",
    "TurnToward",
    "FinishRotation",
    "WaitForLanding",
    "WaitToSeeEnemy",
];

/// Functions the engine calls every frame.
const PER_FRAME_FUNCTIONS: &[&str] = &[
    "Tick",
    "PlayerTick",
    "PostRender",
    "DrawHUD",
    "RenderOverlays",
];

/// Iterators that visit every actor (or object) in the level.
const EXPENSIVE_ITERATORS: &[&str] = &["AllActors", "DynamicActors", "AllObjects"];

/// What the visitor knows about a variable, argument or local.
#[derive(Debug, Clone, Copy)]
struct VariableInfo {
    is_byte: bool,
    size: Option<i64>,
}

/// Where the code being visited is.
#[derive(Default)]
struct CodeContext {
    /// The scope names are looked up in.
    scope: ScopeId,
    /// The function being visited, if any.
    function_name: Option<String>,
    /// Whether the code is state code (under a state label).
    in_state_code: bool,
    loop_depth: usize,
    switch_depth: usize,
    /// Whether `X = X` is allowed, as in `for (i = i; ...)`, which continues
    /// a loop from the current value of `i`.
    allow_self_assignment: bool,
    /// In a function, whether it has a return type. `None` in state code.
    returns_value: Option<bool>,
}

pub struct Visitor<'a> {
    pub errors: Vec<ProgramError>,
    contents: &'a str,
    symbols: &'a SymbolTable,
    /// The byte ranges of the comments, in order.
    comments: &'a [std::ops::Range<usize>],
    /// The precedences the file was parsed with, which decide whether
    /// parentheses around a binary expression change its grouping.
    precedences: &'a Precedences,
    code: CodeContext,
}

impl<'a> Visitor<'a> {
    pub fn new(
        contents: &'a str,
        symbols: &'a SymbolTable,
        comments: &'a [std::ops::Range<usize>],
        precedences: &'a Precedences,
    ) -> Visitor<'a> {
        Visitor {
            contents,
            errors: vec![],
            symbols,
            comments,
            precedences,
            code: CodeContext::default(),
        }
    }

    /// Checks the file's comments: reports each end-of-line comment that's
    /// continued on the lines below it, as one problem spanning the comment
    /// and its continuations. Also reports what the flow pass found while
    /// the symbol table was built.
    pub fn check_comments(&mut self) {
        self.flow_problems();
        let continues = crate::source::comment_continuations(self.contents, self.comments);
        let mut i = 0;
        while i < self.comments.len() {
            let mut last = i;
            while continues.get(last + 1) == Some(&true) {
                last += 1;
            }
            if last > i {
                let span = AstSpan {
                    start: self.comments[i].start,
                    end: self.comments[last].end,
                    line: None,
                };
                self.report(
                    Lint::ContinuedTrailingComment,
                    "an end-of-line comment continued on the lines below it; move it above the code it describes",
                    span,
                );
            }
            i = last + 1;
        }
    }

    /// Reports the problems the flow pass found (see [`crate::flow`]).
    fn flow_problems(&mut self) {
        let symbols = self.symbols;
        for problem in symbols.flow_problems() {
            self.report(problem.lint, problem.message.clone(), problem.span);
        }
    }

    /// Reports a problem found by `lint`.
    pub fn report(&mut self, lint: Lint, message: impl Into<String>, span: AstSpan) {
        // A lint whose problems always have a fix must use report_with_fix.
        debug_assert_ne!(lint.fix_availability(), FixAvailability::Always);
        self.push(lint, message.into(), span, None)
    }

    /// Reports a problem with a suggested fix.
    pub fn report_with_fix(
        &mut self,
        lint: Lint,
        message: impl Into<String>,
        span: AstSpan,
        fix: Fix,
    ) {
        // A lint registered as having no fix mustn't report one.
        debug_assert_ne!(lint.fix_availability(), FixAvailability::Never);
        self.push(lint, message.into(), span, Some(fix))
    }

    /// Reports a problem with a fix if there is one.
    fn report_with_optional_fix(
        &mut self,
        lint: Lint,
        message: impl Into<String>,
        span: AstSpan,
        fix: Option<Fix>,
    ) {
        match fix {
            Some(fix) => self.report_with_fix(lint, message, span, fix),
            None => self.report(lint, message, span),
        }
    }

    /// A fix that deletes `span`, and its line if nothing else is on it.
    /// There's none if a comment is on any line of `span`: the comment would
    /// be left describing code that's gone.
    fn deletion(&self, title: &str, span: AstSpan) -> Option<Fix> {
        if self.has_comment_on_lines(span.start..span.end) {
            return None;
        }
        let range = line_aware_deletion(self.contents, span.start..span.end);
        Some(Fix::safe(title, vec![Edit::delete(range)]))
    }

    /// Whether a comment overlaps `range`.
    fn has_comment_in(&self, range: std::ops::Range<usize>) -> bool {
        let first = self.comments.partition_point(|c| c.end <= range.start);
        self.comments
            .get(first)
            .is_some_and(|c| c.start < range.end)
    }

    /// Whether a comment is on any of the lines that `range` covers.
    fn has_comment_on_lines(&self, range: std::ops::Range<usize>) -> bool {
        let start = self.contents[..range.start]
            .rfind('\n')
            .map_or(0, |i| i + 1);
        let end = self.contents[range.end..]
            .find('\n')
            .map_or(self.contents.len(), |i| range.end + i);
        self.has_comment_in(start..end)
    }

    fn push(&mut self, lint: Lint, message: String, span: AstSpan, fix: Option<Fix>) {
        self.errors.push(ProgramError {
            message,
            span,
            severity: lint.severity(),
            lint: Some(lint),
            fix,
            choices: Vec::new(),
        })
    }

    /// Looks up the variable, argument or local `name` declared in this file
    /// and visible from the current scope.
    fn lookup(&self, name: &Identifier) -> Option<VariableInfo> {
        self.lookup_in(self.code.scope, name)
    }

    fn lookup_in(&self, scope: ScopeId, name: &Identifier) -> Option<VariableInfo> {
        let id = self.symbols.lookup(scope, Namespace::Value, name)?;
        let kind = &self.symbols.symbol(id).kind;
        Some(VariableInfo {
            is_byte: kind.type_()? == &TypeRef::Pod(PodType::Byte),
            size: kind.array_size(),
        })
    }

    /// Reports the locals of the function `scope` that are never used, or
    /// only ever written to.
    fn report_unused_locals(&mut self, scope: ScopeId) {
        let symbols = self.symbols;
        for &id in symbols.scope(scope).symbols() {
            let symbol = symbols.symbol(id);
            if !matches!(symbol.kind, SymbolKind::Local { .. }) {
                continue;
            }
            let mut references = symbols.references_to(id).peekable();
            if references.peek().is_none() {
                self.report(
                    Lint::UnusedLocal,
                    format!("Local variable {:?} is never used", symbol.name.string),
                    symbol.span,
                )
            } else if references.all(|r| r.kind == ReferenceKind::Write) {
                self.report(
                    Lint::LocalSetButNeverUsed,
                    format!(
                        "Local variable {:?} is assigned to, but its value is never used",
                        symbol.name.string
                    ),
                    symbol.span,
                )
            }
        }
    }

    /// Visits code in a fresh [`CodeContext`].
    fn with_code_context(&mut self, context: CodeContext, f: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.code, context);
        f(self);
        self.code = outer;
    }
}

pub trait Visit {
    fn visit(&self, visitor: &mut Visitor);
}

// Expression helpers.

/// Strips any parentheses around `expression`.
fn unparenthesize(mut expression: &AstNode<Expression>) -> &AstNode<Expression> {
    while let Expression::ParentheticalExpression(inner) = &expression.data {
        expression = inner;
    }
    expression
}

/// Whether evaluating `expression` can do more than produce a value: calls
/// (which may have side effects, or return different values), `new`,
/// assignments and increments.
fn has_side_effects(expression: &Expression) -> bool {
    match expression {
        Expression::Identifier(_) | Expression::Literal(_) => false,
        Expression::New { .. } | Expression::Call { .. } | Expression::GlobalCall { .. } => true,
        Expression::MonadicPreExpression { operand, verb }
        | Expression::MonadicPostExpression { operand, verb } => {
            matches!(verb, MonadicVerb::Increment | MonadicVerb::Decrement)
                || has_side_effects(operand)
        }
        Expression::DyadicExpression { lhs, verb, rhs } => {
            verb.is_assignment() || has_side_effects(lhs) || has_side_effects(rhs)
        }
        Expression::ArrayAccess { operand, argument } => {
            has_side_effects(operand) || has_side_effects(argument)
        }
        Expression::DefaultAccess { operand, .. } | Expression::StaticAccess { operand, .. } => {
            operand.as_ref().is_some_and(|o| has_side_effects(o))
        }
        Expression::MemberAccess { operand, .. } => has_side_effects(operand),
        Expression::Cast { operand, .. } => has_side_effects(operand),
        Expression::ParentheticalExpression(inner) => has_side_effects(inner),
    }
}

/// The value of an integer literal, including a negated one.
fn integer_literal(expression: &AstNode<Expression>) -> Option<i64> {
    match &unparenthesize(expression).data {
        Expression::Literal(literal) => match &literal.data {
            Literal::Numeric(n) => match n.data {
                NumericLiteral::Integer(i) => Some(i as i64),
                NumericLiteral::Float(_) => None,
            },
            _ => None,
        },
        Expression::MonadicPreExpression {
            operand,
            verb: MonadicVerb::Negate,
        } => integer_literal(operand).map(|i| -i),
        _ => None,
    }
}

fn is_zero_literal(expression: &AstNode<Expression>) -> bool {
    match &unparenthesize(expression).data {
        Expression::Literal(literal) => match &literal.data {
            Literal::Numeric(n) => match n.data {
                NumericLiteral::Integer(i) => i == 0,
                NumericLiteral::Float(f) => f == 0.0,
            },
            _ => false,
        },
        _ => false,
    }
}

/// If `expression` is an unqualified call such as `Foo(...)`, its name.
fn called_name(expression: &AstNode<Expression>) -> Option<&Identifier> {
    match &unparenthesize(expression).data {
        Expression::Call { operand, .. } => match &operand.data {
            Expression::Identifier(name) => Some(&name.data),
            _ => None,
        },
        _ => None,
    }
}

fn is_comparison(verb: &DyadicVerb) -> bool {
    matches!(
        verb,
        DyadicVerb::CompareEqual
            | DyadicVerb::CompareNotEqual
            | DyadicVerb::CompareApproximatelyEqual
            | DyadicVerb::CompareLessThan
            | DyadicVerb::CompareGreaterThan
            | DyadicVerb::CompareLessThanOrEqual
            | DyadicVerb::CompareGreaterThanOrEqual
    )
}

/// Operators for which identical operands are almost certainly a mistake.
/// `X != X` is left out: it is the idiom for checking whether `X` is NaN.
fn is_identical_operand_verb(verb: &DyadicVerb) -> bool {
    (is_comparison(verb) && *verb != DyadicVerb::CompareNotEqual)
        || matches!(
            verb,
            DyadicVerb::LogicalAnd
                | DyadicVerb::LogicalOr
                | DyadicVerb::LogicalExclusiveOr
                | DyadicVerb::Subtract
                | DyadicVerb::Divide
                | DyadicVerb::Modulo
                | DyadicVerb::BitwiseAnd
                | DyadicVerb::BitwiseOr
                | DyadicVerb::BitwiseExclusiveOr
        )
}

fn is_name(identifier: &Identifier, names: &[&str]) -> bool {
    names.iter().any(|n| identifier.eq_ignore_ascii_case(n))
}

// Statement helpers.

/// Whether `statement` is state code's `Stop;`.
fn is_stop(statement: &CodeStatement) -> bool {
    match statement {
        CodeStatement::Expression(e) => match &unparenthesize(e).data {
            Expression::Identifier(id) => id.eq_ignore_ascii_case("stop"),
            _ => false,
        },
        _ => false,
    }
}

/// Whether control never continues past `statement` to the next one.
fn is_jump(statement: &CodeStatement) -> bool {
    matches!(
        statement,
        CodeStatement::Return(_)
            | CodeStatement::Break
            | CodeStatement::Continue
            | CodeStatement::Goto { .. }
    ) || is_stop(statement)
}

/// Statements that do nothing at runtime, so don't count as code.
fn is_inert(statement: &CodeStatement) -> bool {
    matches!(
        statement,
        CodeStatement::Empty
            | CodeStatement::CompilerDirective(_)
            | CodeStatement::ConstDeclaration(_)
    )
}

/// Whether every path through `statement` ends in a jump.
fn always_jumps(statement: &CodeStatement) -> bool {
    fn body_always_jumps(body: &CodeStatementOrBlock) -> bool {
        match body {
            CodeStatementOrBlock::CodeStatement(s) => always_jumps(s),
            CodeStatementOrBlock::CodeBlock(b) => b
                .statements
                .iter()
                .rev()
                .find(|s| !is_inert(s))
                .is_some_and(|s| always_jumps(s)),
        }
    }
    match statement {
        CodeStatement::Conditional(c) => {
            c.else_statement
                .as_ref()
                .is_some_and(|e| body_always_jumps(&e.body))
                && c.if_statement
                    .body
                    .as_ref()
                    .is_some_and(|b| body_always_jumps(b))
                && c.elif_statements.iter().all(|e| body_always_jumps(&e.body))
        }
        s => is_jump(s),
    }
}

/// Visits a sequence of statements, reporting code that follows a jump.
fn visit_statements(statements: &[&AstNode<CodeStatement>], visitor: &mut Visitor) {
    let mut unreachable = false;
    for statement in statements {
        if let CodeStatement::JumpLabel(_) = statement.data {
            unreachable = false;
        } else if unreachable && matches!(statement.data, CodeStatement::Break) {
            // `return X; break;` is a common, harmless habit in `switch`es.
        } else if unreachable && !is_inert(statement) {
            visitor.report(Lint::UnreachableCode, "Unreachable code", statement.span);
            // Report only the first unreachable statement.
            unreachable = false;
        }
        statement.visit(visitor);
        if is_jump(statement) {
            unreachable = true;
        }
    }
}

/// Visits the body of an `if`, `else` or loop.
///
/// `may_be_empty` is for loops whose header does all the work, such as
/// `for (S = ""; Len(S) < N; S $= " ");`.
fn visit_body(
    body: &AstNode<CodeStatementOrBlock>,
    keyword: &str,
    may_be_empty: bool,
    visitor: &mut Visitor,
) {
    if let CodeStatementOrBlock::CodeStatement(s) = &body.data {
        if let CodeStatement::Empty = s.data {
            if may_be_empty {
                return;
            }
            visitor.report(
                Lint::EmptyBody,
                format!("Empty `{}` body; remove the `;` or add a block", keyword),
                body.span,
            );
            return;
        }
    }
    body.visit(visitor)
}

/// Visits a loop body, which may `break` and `continue`.
fn visit_loop_body(
    body: &AstNode<CodeStatementOrBlock>,
    keyword: &str,
    may_be_empty: bool,
    visitor: &mut Visitor,
) {
    visitor.code.loop_depth += 1;
    visit_body(body, keyword, may_be_empty, visitor);
    visitor.code.loop_depth -= 1;
}

fn check_condition(predicate: &AstNode<Expression>, keyword: &str, visitor: &mut Visitor) {
    let Expression::Literal(literal) = &unparenthesize(predicate).data else {
        return;
    };
    // `while (true)` is the idiom for a loop that ends with `break`.
    if keyword == "while" && literal.data == Literal::Boolean(true) {
        return;
    }
    visitor.report(
        Lint::ConstantCondition,
        format!("`{}` condition is a constant", keyword),
        predicate.span,
    )
}

impl Visit for AstNode<ConstDeclaration> {
    fn visit(&self, visitor: &mut Visitor) {
        self.value.visit(visitor);
        let name = &self.name.string;
        if name.to_case(Case::Constant).ne(name) {
            visitor.report(
                Lint::ConstNameCase,
                format!(
                    "Const variable names should be in SCREAMING_SNAKE_CASE (e.g., {:?}).",
                    name.to_case(Case::Constant)
                ),
                self.span,
            )
        }
    }
}

/// The longest number UCC reads (`NAME_SIZE` - 1, `Core/Inc/UnName.h`).
const LONGEST_NUMBER: usize = 63;

/// S026: a number in code whose exponent UCC doesn't read
/// (`Editor/Src/UnScrCom.cpp`, `GetToken`). A number is what's made of
/// digits, `.`, `X` and `A` to `F`, so a sign after the `E` ends it:
/// `1.5E+3` is `1.5E` (1.5) plus 3. And a number without a `.` is an int,
/// read by `appAtoi`: `1E5` is 1. The fix writes what was meant so that UCC
/// reads it: a positive exponent without its sign, after a `.` (`1.0E5`),
/// and a number with a negative exponent in full, if UCC can read it.
fn misread_exponent(number: &AstNode<NumericLiteral>, visitor: &mut Visitor) {
    let text = &visitor.contents[number.span.start..number.span.end];
    let rest = &visitor.contents[number.span.end..];
    // A hex number's `E` is a digit (`0x1E+5` is 30 plus 5).
    if text.contains(['x', 'X']) {
        return;
    }
    // The number as written: its mantissa, its `E`, the exponent's sign,
    // the exponent and what's after it (`f`), with what UCC reads instead.
    let (end, mantissa, e, sign, exponent, ucc) = if text.ends_with(['e', 'E'])
        && rest.starts_with(['+', '-'])
        && rest[1..].starts_with(|c: char| c.is_ascii_digit())
    {
        // The exponent is the next number, after the sign.
        let length = rest[1..]
            .find(|c: char| !(c.is_ascii_hexdigit() || c == '.' || c == 'x' || c == 'X'))
            .unwrap_or(rest.len() - 1);
        let (mantissa, e) = text.split_at(text.len() - 1);
        let sign = &rest[..1];
        let exponent = &rest[1..1 + length];
        // `38f` is 38.
        let value = exponent.trim_end_matches(['f', 'F']);
        let ucc = format!("`{mantissa} {sign} {value}`");
        (
            number.span.end + 1 + length,
            mantissa,
            e,
            sign,
            exponent,
            ucc,
        )
    } else if let Some(at) = text.find(['e', 'E'])
        && !text.contains('.')
        && text[at + 1..].starts_with(|c: char| c.is_ascii_digit())
    {
        let mantissa = &text[..at];
        let ucc = format!("the int {mantissa}");
        let (e, exponent) = text[at..].split_at(1);
        (number.span.end, mantissa, e, "", exponent, ucc)
    } else {
        return;
    };
    let suffix = exponent.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = &exponent[..exponent.len() - suffix.len()];
    // Anything but an `f` after the exponent (`1.5E+3.5`): not a number.
    if !suffix.chars().all(|c| c == 'f' || c == 'F') {
        return;
    }
    let written = &visitor.contents[number.span.start..end];
    let span = AstSpan {
        start: number.span.start,
        end,
        line: None,
    };
    let meant = format!("{mantissa}e{sign}{digits}")
        .parse::<f64>()
        .expect("a number and its exponent");
    let message = format!("UCC reads `{written}` as {ucc}, not {meant:e}");
    // A positive exponent is read without its sign, after a `.`: the
    // number is written so. A negative one can't be, and the number is
    // written in full.
    let fixed = if sign == "-" {
        let mut full = format!("{meant}");
        if !full.contains('.') {
            full.push_str(".0");
        }
        full
    } else {
        let point = if mantissa.contains('.') { "" } else { ".0" };
        format!("{mantissa}{point}{e}{digits}{suffix}")
    };
    let fix = (meant.is_finite() && fixed.len() <= LONGEST_NUMBER).then(|| Fix {
        title: format!("Write it as `{fixed}`"),
        edits: vec![Edit::replace(span.start..span.end, fixed.clone())],
        // It changes the value UCC compiles.
        applicability: crate::fix::Applicability::Unsafe,
    });
    visitor.report_with_optional_fix(Lint::MisreadExponent, message, span, fix);
}

impl Visit for AstNode<Literal> {
    fn visit(&self, visitor: &mut Visitor) {
        match &self.data {
            Literal::None => {}
            Literal::Numeric(number) => misread_exponent(number, visitor),
            Literal::Boolean(_) => {}
            Literal::String(_) => {}
            Literal::Name(_) => {}
            Literal::Rotator(values) => {
                for (index, value) in values.iter().enumerate() {
                    match &value.data {
                        NumericLiteral::Integer(n) => {
                            if *n < i16::MIN as i32 || *n > i16::MAX as i32 {
                                visitor.report(
                                    Lint::RotatorComponentOutOfRange,
                                    format!(
                                        "Rotator literal component {} ({}) should be within the range [{}..{}]",
                                        index,
                                        n,
                                        i16::MIN,
                                        i16::MAX
                                    ),
                                    value.span,
                                )
                            }
                        }
                        NumericLiteral::Float(f) => visitor.report(
                            Lint::RotatorComponentNotInteger,
                            format!(
                                "Rotator literal component {} ({}) should be an integer literal (e.g., \"{}\")",
                                index,
                                &visitor.contents[value.span.start..value.span.end],
                                *f as i32
                            ),
                            value.span,
                        ),
                    }
                }
            }
            Literal::Vector(_) => {}
            Literal::Object { type_, .. } => match type_.to_lowercase().as_str() {
                // Their case is the formatter's (R47).
                "class" | "enum" => {}
                _ => {
                    // TODO: the correct thing to do here is check that the capitalization matches the capitalization the type was defined with
                    if type_.chars().next().is_some_and(|c| !c.is_uppercase()) {
                        visitor.report(
                            Lint::ObjectLiteralTypeCase,
                            format!(
                                "Non-POD object literal types should begin with a capital letter (e.g., {})",
                                type_.to_case(Case::Pascal)
                            ),
                            type_.span,
                        )
                    }
                }
            },
        }
    }
}

impl Visit for AstNode<DefaultProperties> {
    fn visit(&self, visitor: &mut Visitor) {
        if self.statements.is_empty() {
            let fix = empty_block_deletion(self.span, visitor, "defaultproperties");
            visitor.report_with_optional_fix(
                Lint::EmptyDefaultProperties,
                "DefaultProperties block should not be empty.",
                self.span,
                fix,
            )
        }
        for statement in &self.statements {
            // Only top-level assignments set the class's own default values;
            // assignments inside `Begin Object` blocks belong to subobjects.
            if let t3d::syntax::StatementKind::Assignment(assignment) = &statement.kind {
                visit_default_assignment(assignment, visitor);
            }
            visit_default_values(statement, visitor);
        }
        check_duplicate_default_properties(&self.statements, visitor);
    }
}

/// Reports properties assigned more than once in the same object (the class
/// itself, or one `Begin Object` block).
fn check_duplicate_default_properties(
    statements: &[t3d::syntax::Statement],
    visitor: &mut Visitor,
) {
    use t3d::syntax::StatementKind;

    let mut seen: HashSet<(String, Option<String>)> = HashSet::new();
    for statement in statements {
        match &statement.kind {
            StatementKind::Assignment(a) => {
                let key = (
                    a.name.to_lowercase(),
                    a.index.as_ref().map(|i| i.to_string().to_lowercase()),
                );
                if !seen.insert(key) {
                    let target = match &a.index {
                        Some(index) => format!("{}({})", a.name, index),
                        None => a.name.clone(),
                    };
                    visitor.report(
                        Lint::DuplicateDefaultProperty,
                        format!(
                            "{} is assigned more than once; only the last value is used",
                            target
                        ),
                        ast_span(a.span),
                    )
                }
            }
            StatementKind::Object(o) => check_duplicate_default_properties(&o.statements, visitor),
            StatementKind::InlineStruct(_) | StatementKind::Vector(_) => {}
        }
    }
}

/// Lints every value in a `defaultproperties` statement, including values in
/// structs, arrays and `Begin Object` blocks.
fn visit_default_values(statement: &t3d::syntax::Statement, visitor: &mut Visitor) {
    use t3d::syntax::{Assignment, StatementKind, Value, ValueKind};

    fn assignment(a: &Assignment, visitor: &mut Visitor) {
        if let Some(v) = &a.value {
            value(v, visitor);
        }
    }
    fn value(v: &Value, visitor: &mut Visitor) {
        match &v.kind {
            ValueKind::Name(name) => visitor.report(
                Lint::DefaultPropertiesNameLiteral,
                format!(
                    "Values in the defaultproperties block cannot be initialized with name \
                     literals; use string literal instead (e.g., {:?})",
                    name
                ),
                ast_span(v.span),
            ),
            ValueKind::Struct(members) => members.iter().for_each(|m| assignment(m, visitor)),
            ValueKind::Array(elements) => elements.iter().flatten().for_each(|e| value(e, visitor)),
            _ => {}
        }
    }

    match &statement.kind {
        StatementKind::Assignment(a) => assignment(a, visitor),
        StatementKind::InlineStruct(s) => s.assignments.iter().for_each(|a| assignment(a, visitor)),
        StatementKind::Object(o) => {
            o.attributes.iter().for_each(|a| assignment(a, visitor));
            o.statements
                .iter()
                .for_each(|s| visit_default_values(s, visitor));
        }
        StatementKind::Vector(_) => {}
    }
}

fn ast_span(span: t3d::Span) -> AstSpan {
    AstSpan {
        start: span.start,
        end: span.end,
        line: None,
    }
}

/// Lints a top-level `defaultproperties` assignment against the type of the
/// variable it assigns, when that variable is declared in this class.
fn visit_default_assignment(assignment: &t3d::syntax::Assignment, visitor: &mut Visitor) {
    use t3d::syntax::{Index, ValueKind};

    let name = Identifier {
        string: assignment.name.clone(),
    };
    let symbols = visitor.symbols;
    let Some(variable) = symbols
        .lookup(ScopeId::CLASS, Namespace::Value, &name)
        .map(|id| &symbols.symbol(id).kind)
        .filter(|kind| matches!(kind, SymbolKind::Variable { .. }))
    else {
        return;
    };
    let span = ast_span(assignment.span);

    if let (Some(Index::Int(index)), Some(size)) = (&assignment.index, variable.array_size()) {
        if *index < 0 || *index >= size {
            visitor.report(
                Lint::ArrayIndexOutOfBounds,
                format!(
                    "Index {} is out of bounds for {}, which has {} elements",
                    index, assignment.name, size
                ),
                span,
            )
        }
    }

    let Some(value) = &assignment.value else {
        return;
    };
    let Some(TypeRef::Pod(pod_type)) = variable.type_() else {
        return;
    };
    // The value, if it's the type's zero value. Assigning that to the whole
    // variable is redundant (but not to an array element, which may override
    // an inherited non-zero value).
    let zero: Option<&dyn std::fmt::Display> = match (pod_type, &value.kind) {
        (PodType::Byte | PodType::Int | PodType::Float, ValueKind::Int(i)) => {
            (*i == 0).then_some(&0)
        }
        (PodType::Int | PodType::Float, ValueKind::Float(f)) => (*f == 0.0).then_some(&0.0),
        (PodType::String | PodType::Name, ValueKind::String(s)) => s.is_empty().then_some(&""),
        (PodType::Bool, ValueKind::Bool(b)) => (!b).then_some(&false),
        _ => None,
    };
    if let Some(default) = zero.filter(|_| assignment.index.is_none()) {
        // Delete the assignment with any `;`s after it.
        let rest = &visitor.contents[span.end..];
        let end = span.end + rest.len() - rest.trim_start_matches([';', ' ', '\t']).len();
        let fix = visitor.deletion(
            "Remove the assignment",
            AstSpan {
                start: span.start,
                end,
                line: None,
            },
        );
        visitor.report_with_optional_fix(
            Lint::RedundantDefaultValue,
            format!(
                "Redundant specification of default value ({}) of variable ({}) declared in this class",
                default, assignment.name
            ),
            span,
            fix,
        )
    }

    if *pod_type == PodType::Byte {
        match &value.kind {
            ValueKind::Int(i) if !(0..=255).contains(i) => visitor.report(
                Lint::ByteValueOutOfRange,
                format!(
                    "Value {} is outside the range of [{}..{}]; effective value: {}",
                    i,
                    u8::MIN,
                    u8::MAX,
                    (*i & 0xFF) as u8
                ),
                span,
            ),
            ValueKind::Float(_) => visitor.report(
                Lint::DefaultPropertyTypeMismatch,
                "Incorrect literal type",
                span,
            ),
            _ => {}
        }
    }
}

/// A fix that deletes the empty block at `span`, unless it has a comment.
/// A fix that deletes the empty block at `span`, unless a comment is in it
/// or on its lines.
fn empty_block_deletion(span: AstSpan, visitor: &Visitor, keyword: &str) -> Option<Fix> {
    visitor.deletion(&format!("Remove the empty `{}` block", keyword), span)
}

impl Visit for AstNode<ReplicationBlock> {
    fn visit(&self, visitor: &mut Visitor) {
        if self.statements.is_empty() {
            let fix = empty_block_deletion(self.span, visitor, "replication");
            visitor.report_with_optional_fix(
                Lint::EmptyReplicationBlock,
                "Replication block should not be empty",
                self.span,
                fix,
            )
        }
        for (i, statement) in self.statements.iter().enumerate() {
            for next_statement in &self.statements[i + 1..] {
                if statement.condition == next_statement.condition
                    && statement.reliability == next_statement.reliability
                {
                    visitor.report(
                        Lint::DuplicateReplicationCondition,
                        "Duplicate replication reliability and condition",
                        self.span,
                    )
                }
            }
        }
        let mut seen = HashSet::new();
        for statement in &self.statements {
            statement.condition.visit(visitor);
            for member in &statement.variables {
                let declared = [Namespace::Value, Namespace::Function]
                    .iter()
                    .any(|&ns| visitor.symbols.lookup(ScopeId::CLASS, ns, member).is_some());
                if !declared {
                    visitor.report(
                        Lint::UndeclaredReplicatedMember,
                        format!(
                            "{} isn't declared in this class; a class can only replicate its own members",
                            member.string
                        ),
                        member.span,
                    )
                }
                if !seen.insert(member.data.clone()) {
                    visitor.report(
                        Lint::DuplicateReplicatedMember,
                        format!("{} is replicated more than once", member.string),
                        member.span,
                    )
                }
            }
        }
    }
}

impl Visit for AstNode<CodeBlock> {
    fn visit(&self, visitor: &mut Visitor) {
        let statements: Vec<_> = self.statements.iter().collect();
        visit_statements(&statements, visitor)
    }
}

impl Visit for AstNode<CodeStatementOrBlock> {
    fn visit(&self, visitor: &mut Visitor) {
        match self.deref() {
            CodeStatementOrBlock::CodeBlock(b) => b.visit(visitor),
            CodeStatementOrBlock::CodeStatement(s) => s.visit(visitor),
        }
    }
}

impl Visit for AstNode<Expression> {
    fn visit(&self, visitor: &mut Visitor) {
        match self.deref() {
            Expression::Identifier(_) => {}
            Expression::Literal(l) => l.visit(visitor),
            Expression::New { type_, arguments } => {
                type_.visit(visitor);
                if let Some(arguments) = arguments {
                    arguments.visit(visitor);
                }
            }
            // `-(-A)` can't lose its parentheses: `- -A` doesn't parse.
            Expression::MonadicPreExpression { operand, verb: _ } => {
                visit_postfix_operand(operand, visitor)
            }
            Expression::MonadicPostExpression { operand, verb: _ } => {
                visit_postfix_operand(operand, visitor)
            }
            Expression::DyadicExpression { lhs, verb, rhs } => {
                check_dyadic_expression(self, lhs, verb, rhs, visitor);
                for (operand, is_lhs) in [(lhs, true), (rhs, false)] {
                    check_parenthesized_operand(verb, operand, is_lhs, visitor);
                    match &operand.data {
                        // UCC compiles the first operand of an expression
                        // with the type the expression must have, and
                        // parentheses pass it inside: in `I = (F / G) / 2`
                        // the quotient is made an `int` before `/ 2`, which
                        // is then an `int` division. Without them, it's a
                        // `float` one. So parentheses on the left of any
                        // operator but a logical one aren't reported.
                        Expression::ParentheticalExpression(inner)
                            if is_lhs && !is_logical(verb) =>
                        {
                            inner.visit(visitor)
                        }
                        _ => operand.visit(visitor),
                    }
                }
            }
            Expression::Call { operand, arguments } => {
                if let Some(name) = called_name(self) {
                    if !visitor.code.in_state_code && is_name(name, LATENT_FUNCTIONS) {
                        visitor.report(
                            Lint::LatentCallOutsideStateCode,
                            format!(
                                "{} is a latent function and can only be called from state code",
                                name.string
                            ),
                            self.span,
                        )
                    }
                }
                visit_postfix_operand(operand, visitor);
                arguments.visit(visitor);
            }
            Expression::GlobalCall { name, arguments } => {
                name.visit(visitor);
                arguments.visit(visitor);
            }
            Expression::ArrayAccess { operand, argument } => {
                if let (Expression::Identifier(name), Some(index)) =
                    (&operand.data, integer_literal(argument))
                {
                    if let Some(size) = visitor.lookup(name).and_then(|v| v.size) {
                        if index < 0 || index >= size {
                            visitor.report(
                                Lint::ArrayIndexOutOfBounds,
                                format!(
                                    "Index {} is out of bounds for {}, which has {} elements",
                                    index, name.string, size
                                ),
                                argument.span,
                            )
                        }
                    }
                }
                visit_postfix_operand(operand, visitor);
                argument.visit(visitor);
            }
            Expression::DefaultAccess { operand, target } => {
                if let Some(operand) = operand {
                    visit_postfix_operand(operand, visitor);
                }
                target.visit(visitor)
            }
            Expression::StaticAccess { operand, target } => {
                if let Some(operand) = operand {
                    visit_postfix_operand(operand, visitor)
                }
                target.visit(visitor)
            }
            Expression::MemberAccess { operand, target } => {
                check_redundant_self(operand, target, visitor);
                visit_postfix_operand(operand, visitor);
                target.visit(visitor)
            }
            Expression::Cast { type_, operand } => {
                type_.visit(visitor);
                operand.visit(visitor);
            }
            Expression::ParentheticalExpression(expression) => {
                match &expression.data {
                    Expression::New { .. } => {}
                    Expression::DyadicExpression { .. } => {}
                    _ => {
                        let fix = unwrap_parentheses(self.span, expression, visitor);
                        visitor.report_with_optional_fix(
                            Lint::RedundantParentheses,
                            "Redundant parenthetical expression",
                            expression.span,
                            fix,
                        )
                    }
                }
                expression.visit(visitor)
            }
        }
    }
}

/// Whether `verb` is `&&`, `^^` or `||`, whose operands are `bool`.
fn is_logical(verb: &DyadicVerb) -> bool {
    matches!(
        verb,
        DyadicVerb::LogicalAnd | DyadicVerb::LogicalOr | DyadicVerb::LogicalExclusiveOr
    )
}

/// Reports parentheses around a binary expression that is an operand of
/// `verb`, a logical operator, and would be grouped the same without them:
/// a comparison (`A || (B != None)`), or the same operator (`(A && B) && C`,
/// and `A || (B || C)` for `&&` and `||`, which are associative). Only in
/// a logical operator, where everything is `bool`: elsewhere they can change
/// a type (see the `DyadicExpression` arm of `visit`). `(A && B) || C` is
/// left alone, since it reads better with them. The parentheses around an
/// operand of an assignment are reported by the statement (see
/// `CodeStatement::Expression`).
fn check_parenthesized_operand(
    verb: &DyadicVerb,
    operand: &AstNode<Expression>,
    is_lhs: bool,
    visitor: &mut Visitor,
) {
    let Expression::ParentheticalExpression(inner) = &operand.data else {
        return;
    };
    let Expression::DyadicExpression {
        verb: inner_verb, ..
    } = &inner.data
    else {
        return;
    };
    if !is_logical(verb) {
        return;
    }
    let tighter = visitor.precedences.of(inner_verb) < visitor.precedences.of(verb);
    let redundant = if inner_verb == verb {
        is_lhs || *verb != DyadicVerb::LogicalExclusiveOr
    } else {
        !is_logical(inner_verb) && tighter
    };
    if redundant {
        let fix = unwrap_parentheses(operand.span, inner, visitor);
        visitor.report_with_optional_fix(
            Lint::RedundantParentheses,
            "Redundant parenthetical expression",
            inner.span,
            fix,
        )
    }
}

/// Visits the operand of `.`, `[]`, a call or a unary operator. Parentheses
/// around a unary expression there aren't redundant: `(-A).B` isn't `-A.B`,
/// and `-(-A)` can't be written `- -A`.
fn visit_postfix_operand(operand: &AstNode<Expression>, visitor: &mut Visitor) {
    match &operand.data {
        Expression::ParentheticalExpression(inner)
            if matches!(
                inner.data,
                Expression::MonadicPreExpression { .. } | Expression::MonadicPostExpression { .. }
            ) =>
        {
            inner.visit(visitor)
        }
        _ => operand.visit(visitor),
    }
}

/// A fix that removes the parentheses `outer` around `inner`. There's none
/// if a comment is inside the parentheses, which would be lost. (Where
/// parentheses around a unary expression matter, they aren't reported: see
/// `visit_postfix_operand`.)
fn unwrap_parentheses(
    outer: AstSpan,
    inner: &AstNode<Expression>,
    visitor: &Visitor,
) -> Option<Fix> {
    // Between the parentheses and the expression there is only whitespace,
    // or a comment, which would be lost.
    if visitor.has_comment_in(outer.start..inner.span.start)
        || visitor.has_comment_in(inner.span.end..outer.end)
    {
        return None;
    }
    let contents = visitor.contents;
    // Keep tokens apart that the parentheses separated: `return(A)` and
    // `A-(-1)` become `return A` and `A- -1`.
    let joins = |a: Option<char>, b: Option<char>| {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let operator = |c: char| "+-*/<>=!&|^~@$%".contains(c);
        a.zip(b)
            .is_some_and(|(a, b)| (word(a) && word(b)) || (operator(a) && operator(b)))
    };
    let text = &contents[inner.span.start..inner.span.end];
    let space = |join: bool| if join { " " } else { "" };
    let before = contents[..outer.start].chars().next_back();
    let after = contents[outer.end..].chars().next();
    Some(Fix::safe(
        "Remove the parentheses",
        vec![
            Edit::replace(
                outer.start..inner.span.start,
                space(joins(before, text.chars().next())),
            ),
            Edit::replace(
                inner.span.end..outer.end,
                space(joins(text.chars().next_back(), after)),
            ),
        ],
    ))
}

/// Names that can't be written without a qualifier, because on their own
/// they'd be read as a keyword or type.
const RESERVED_MEMBER_NAMES: &[&str] = &[
    "array", "bool", "byte", "class", "const", "default", "delegate", "enum", "false", "float",
    "global", "int", "name", "new", "none", "rot", "self", "state", "static", "string", "struct",
    "super", "true", "vect",
];

/// Whether control can't run off the end of `statements`: every path
/// returns, or loops forever.
fn always_returns(statements: &[&AstNode<CodeStatement>]) -> bool {
    statements
        .iter()
        .rev()
        .find(|s| !is_inert(s))
        .is_some_and(|s| returns(s))
}

fn body_returns(body: &CodeStatementOrBlock) -> bool {
    match body {
        CodeStatementOrBlock::CodeStatement(s) => returns(s),
        CodeStatementOrBlock::CodeBlock(b) => {
            always_returns(&b.statements.iter().collect::<Vec<_>>())
        }
    }
}

/// Whether every path through `statement` returns, or loops forever.
fn returns(statement: &CodeStatement) -> bool {
    match statement {
        CodeStatement::Return(_) => true,
        CodeStatement::Conditional(c) => {
            c.else_statement
                .as_ref()
                .is_some_and(|e| body_returns(&e.body))
                && c.if_statement
                    .body
                    .as_ref()
                    .is_some_and(|b| body_returns(b))
                && c.elif_statements.iter().all(|e| body_returns(&e.body))
        }
        // With a default case, every case must return, by itself or by
        // falling through into a case that does.
        CodeStatement::Switch(s) => {
            s.cases
                .iter()
                .any(|c| matches!(c.type_, SwitchCaseType::Default))
                && (0..s.cases.len()).all(|i| case_returns(&s.cases[i..]))
        }
        CodeStatement::While(w) => is_true_literal(&w.predicate) && !body_breaks(&w.body),
        CodeStatement::For(f) => {
            f.predicate.as_deref().is_none_or(is_true_literal) && !body_breaks(&f.body)
        }
        _ => false,
    }
}

/// Whether entering the first of `cases` always returns: it doesn't
/// `break`, and its code either returns or falls through into a case that
/// does.
fn case_returns(cases: &[SwitchCase]) -> bool {
    let statements: Vec<_> = cases[0].statements.iter().collect();
    !cases[0].statements.iter().any(|s| breaks(s))
        && (always_returns(&statements)
            || (!always_jumps_out(&statements) && cases.len() > 1 && case_returns(&cases[1..])))
}

/// Whether `statements` end in a jump out of their case, so it can't fall
/// through.
fn always_jumps_out(statements: &[&AstNode<CodeStatement>]) -> bool {
    statements
        .iter()
        .rev()
        .find(|s| !is_inert(s))
        .is_some_and(|s| always_jumps(s))
}

fn is_true_literal(expression: &AstNode<Expression>) -> bool {
    matches!(
        &unparenthesize(expression).data,
        Expression::Literal(l) if l.data == Literal::Boolean(true)
    )
}

/// Whether a `break` in `body` can leave the loop it's the body of. (A
/// `break` in a nested loop or switch leaves that instead.)
fn body_breaks(body: &CodeStatementOrBlock) -> bool {
    match body {
        CodeStatementOrBlock::CodeStatement(s) => breaks(s),
        CodeStatementOrBlock::CodeBlock(b) => b.statements.iter().any(|s| breaks(s)),
    }
}

fn breaks(statement: &CodeStatement) -> bool {
    match statement {
        CodeStatement::Break => true,
        CodeStatement::Conditional(c) => {
            c.if_statement.body.as_ref().is_some_and(|b| body_breaks(b))
                || c.elif_statements.iter().any(|e| body_breaks(&e.body))
                || c.else_statement
                    .as_ref()
                    .is_some_and(|e| body_breaks(&e.body))
        }
        _ => false,
    }
}

/// Reports `Self.X` where `X` alone would mean the same thing: when no scope
/// between the code and its state or class (i.e. the function) declares an
/// `X` to hide the member. This holds even if the member is inherited.
fn check_redundant_self(
    operand: &AstNode<Expression>,
    target: &AstNode<Identifier>,
    visitor: &mut Visitor,
) {
    let Expression::Identifier(self_) = &operand.data else {
        return;
    };
    if !self_.eq_ignore_ascii_case("self") || is_name(target, RESERVED_MEMBER_NAMES) {
        return;
    }
    let symbols = visitor.symbols;
    let object_scope = symbols.object_scope(visitor.code.scope);
    let mut scope = Some(visitor.code.scope);
    while let Some(id) = scope.filter(|&id| id != object_scope) {
        let s = symbols.scope(id);
        if [Namespace::Value, Namespace::Function]
            .iter()
            .any(|&ns| !s.declarations(ns, target).is_empty())
        {
            return;
        }
        scope = s.parent;
    }
    let fix = Fix::safe(
        format!("Remove `{}.`", self_.string),
        vec![Edit::delete(operand.span.start..target.span.start)],
    );
    visitor.report_with_fix(
        Lint::RedundantSelf,
        format!("Redundant `{}.` qualifier", self_.string),
        AstSpan {
            start: operand.span.start,
            end: target.span.start,
            line: None,
        },
        fix,
    )
}

fn check_dyadic_expression(
    expression: &AstNode<Expression>,
    lhs: &AstNode<Expression>,
    verb: &DyadicVerb,
    rhs: &AstNode<Expression>,
    visitor: &mut Visitor,
) {
    if matches!(
        verb,
        DyadicVerb::Divide | DyadicVerb::Modulo | DyadicVerb::DivideAssign
    ) && is_zero_literal(rhs)
    {
        visitor.report(
            Lint::DivisionByZero,
            format!("`{}` by zero", verb),
            expression.span,
        )
    }

    if lhs == rhs && !has_side_effects(lhs) {
        if *verb == DyadicVerb::Assign {
            if visitor.code.allow_self_assignment {
                return;
            }
            visitor.report(
                Lint::SelfAssignment,
                "Variable is assigned to itself",
                expression.span,
            )
        } else if is_identical_operand_verb(verb) {
            visitor.report(
                Lint::IdenticalOperands,
                format!("Both operands of `{}` are the same", verb),
                expression.span,
            )
        }
    }

    if is_comparison(verb) {
        if let Expression::MonadicPreExpression {
            verb: MonadicVerb::Not,
            ..
        } = &lhs.data
        {
            visitor.report(
                Lint::NegatedComparisonOperand,
                format!(
                    "`!` applies only to the left operand of `{}`; add parentheses to make the intent clear",
                    verb
                ),
                expression.span,
            )
        }
    }

    if *verb == DyadicVerb::Assign {
        if let (Expression::Identifier(name), Some(value)) = (&lhs.data, integer_literal(rhs)) {
            if visitor.lookup(name).is_some_and(|v| v.is_byte) && !(0..=255).contains(&value) {
                visitor.report(
                    Lint::ByteValueOutOfRange,
                    format!(
                        "Value {} is outside the range of [0..255]; effective value: {}",
                        value,
                        value & 0xFF
                    ),
                    expression.span,
                )
            }
        }
    }
}

impl Visit for ForEach {
    fn visit(&self, visitor: &mut Visitor) {
        if let Some(iterator) = called_name(&self.predicate) {
            if is_name(iterator, EXPENSIVE_ITERATORS) {
                if let Some(function) = visitor
                    .code
                    .function_name
                    .clone()
                    .filter(|f| is_name(&Identifier::new(f), PER_FRAME_FUNCTIONS))
                {
                    visitor.report(
                        Lint::ActorIteratorInPerFrameFunction,
                        format!(
                            "`foreach {}` visits every actor, and {} runs every frame",
                            iterator.string, function
                        ),
                        self.predicate.span,
                    )
                }
            }
        }
        self.predicate.visit(visitor);
        visit_loop_body(&self.body, "foreach", false, visitor);
    }
}

impl Visit for ConditionalStatement {
    fn visit(&self, visitor: &mut Visitor) {
        let if_statement = &self.if_statement;
        check_condition(&if_statement.predicate, "if", visitor);
        if_statement.predicate.visit(visitor);
        match &if_statement.body {
            Some(body) => visit_body(body, "if", false, visitor),
            None => visitor.report(
                Lint::EmptyBody,
                "`if` has no body",
                if_statement.predicate.span,
            ),
        }
        for elif in &self.elif_statements {
            check_condition(&elif.predicate, "else if", visitor);
            elif.predicate.visit(visitor);
            visit_body(&elif.body, "else if", false, visitor);
        }
        if let Some(else_statement) = &self.else_statement {
            visit_body(&else_statement.body, "else", false, visitor)
        }
    }
}

impl Visit for ForStatement {
    fn visit(&self, visitor: &mut Visitor) {
        if let Some(init) = &self.init {
            visitor.code.allow_self_assignment = true;
            init.visit(visitor);
            visitor.code.allow_self_assignment = false;
        }
        if let Some(predicate) = &self.predicate {
            predicate.visit(visitor)
        }
        if let Some(post) = &self.post {
            post.visit(visitor)
        }
        let may_be_empty = self.post.is_some();
        visit_loop_body(&self.body, "for", may_be_empty, visitor)
    }
}

impl Visit for SwitchStatement {
    fn visit(&self, visitor: &mut Visitor) {
        self.predicate.visit(visitor);

        let labels: Vec<&AstNode<Expression>> = self
            .cases
            .iter()
            .filter_map(|c| match &c.type_ {
                SwitchCaseType::Expression(e) => Some(e.as_ref()),
                SwitchCaseType::Default => None,
            })
            .collect();
        for label in &labels {
            label.visit(visitor);
        }
        for (i, label) in labels.iter().enumerate() {
            if labels[..i].contains(label) {
                visitor.report(
                    Lint::DuplicateSwitchCase,
                    "Duplicate `case` value",
                    label.span,
                )
            }
        }

        visitor.code.switch_depth += 1;
        for case in &self.cases {
            let statements: Vec<_> = case.statements.iter().collect();
            visit_statements(&statements, visitor);
        }
        visitor.code.switch_depth -= 1;

        check_redundant_cases_before_default(&self.cases, visitor);

        // Every case but the last can fall through.
        let preceding = &self.cases[..self.cases.len().saturating_sub(1)];
        for case in preceding {
            let Some(last) = case.statements.iter().rev().find(|s| !is_inert(s)) else {
                // An empty case shares the next case's code.
                continue;
            };
            if !always_jumps(last) {
                let span = match &case.type_ {
                    SwitchCaseType::Expression(e) => e.span,
                    SwitchCaseType::Default => last.span,
                };
                visitor.report(
                    Lint::SwitchCaseFallthrough,
                    "`case` falls through to the next case; end it with `break`",
                    span,
                )
            }
        }
    }
}

impl Visit for WhileStatement {
    fn visit(&self, visitor: &mut Visitor) {
        check_condition(&self.predicate, "while", visitor);
        self.predicate.visit(visitor);
        let may_be_empty = has_side_effects(&self.predicate);
        visit_loop_body(&self.body, "while", may_be_empty, visitor);
    }
}

impl Visit for DoUntil {
    fn visit(&self, visitor: &mut Visitor) {
        if let Some(predicate) = &self.predicate {
            predicate.visit(visitor)
        }
        visitor.code.loop_depth += 1;
        self.body.visit(visitor);
        visitor.code.loop_depth -= 1;
    }
}

/// Whether `expression`, as a statement on its own, does something.
fn has_effect(expression: &AstNode<Expression>) -> bool {
    match &unparenthesize(expression).data {
        Expression::DyadicExpression { verb, .. } => verb.is_assignment(),
        Expression::Call { .. } | Expression::GlobalCall { .. } | Expression::New { .. } => true,
        Expression::MonadicPreExpression { verb, .. }
        | Expression::MonadicPostExpression { verb, .. } => {
            matches!(verb, MonadicVerb::Increment | MonadicVerb::Decrement)
        }
        Expression::Identifier(id) => id.eq_ignore_ascii_case("stop"),
        // e.g. `class<VoicePack>(DynamicLoadObject(...));`, which loads.
        Expression::Cast { operand, .. } => has_effect(operand),
        _ => false,
    }
}

impl Visit for AstNode<CodeStatement> {
    fn visit(&self, visitor: &mut Visitor) {
        match &self.data {
            CodeStatement::Empty => {
                // Only reached for a `;` in a list of statements: an empty
                // `if` or loop body is reported by `visit_body` instead.
                let fix = visitor.deletion("Remove the `;`", self.span);
                visitor.report_with_optional_fix(
                    Lint::EmptyStatement,
                    "Empty statement",
                    self.span,
                    fix,
                )
            }
            CodeStatement::Expression(expression) => {
                if !has_effect(expression) {
                    visitor.report(
                        Lint::UselessExpression,
                        "Expression has no effect",
                        self.span,
                    )
                }
                if let Expression::DyadicExpression { lhs, verb, rhs } = &expression.data {
                    // Parentheses around a whole operand of an assignment are
                    // redundant. (Other redundant parentheses are reported
                    // when visiting the expression.)
                    if verb.is_assignment() {
                        for operand in [lhs, rhs] {
                            if let Expression::ParentheticalExpression(inner) = &operand.data {
                                if matches!(
                                    inner.data,
                                    Expression::DyadicExpression { .. } | Expression::New { .. }
                                ) {
                                    let fix = unwrap_parentheses(operand.span, inner, visitor);
                                    visitor.report_with_optional_fix(
                                        Lint::RedundantParentheses,
                                        "Redundant parenthetical expression",
                                        inner.span,
                                        fix,
                                    )
                                }
                            }
                        }
                    }
                }
                expression.visit(visitor)
            }
            CodeStatement::Return(expression) => {
                let function = visitor.code.function_name.clone().unwrap_or_default();
                match (visitor.code.returns_value, expression) {
                    (Some(false), Some(_)) => visitor.report(
                        Lint::ReturnFormMismatch,
                        format!(
                            "{} has no return type, so it can't return a value",
                            function
                        ),
                        self.span,
                    ),
                    (Some(true), None) => visitor.report(
                        Lint::ReturnFormMismatch,
                        format!("{} has a return type, so `return` needs a value", function),
                        self.span,
                    ),
                    _ => {}
                }
                if let Some(expression) = expression {
                    expression.visit(visitor)
                }
            }
            CodeStatement::Break => {
                if visitor.code.loop_depth == 0 && visitor.code.switch_depth == 0 {
                    visitor.report(
                        Lint::BreakOutsideLoop,
                        "`break` outside of a loop or `switch`",
                        self.span,
                    )
                }
            }
            CodeStatement::Continue => {
                if visitor.code.loop_depth == 0 {
                    visitor.report(
                        Lint::ContinueOutsideLoop,
                        "`continue` outside of a loop",
                        self.span,
                    )
                }
            }
            CodeStatement::Goto { .. } => {}
            CodeStatement::JumpLabel(_) => {}
            CodeStatement::ForEach(f) => f.visit(visitor),
            CodeStatement::For(f) => f.visit(visitor),
            CodeStatement::Switch(s) => s.visit(visitor),
            CodeStatement::Conditional(c) => c.visit(visitor),
            CodeStatement::While(w) => w.visit(visitor),
            CodeStatement::DoUntil(d) => d.visit(visitor),
            CodeStatement::CompilerDirective(_) => {}
            CodeStatement::ConstDeclaration(c) => c.visit(visitor),
        }
    }
}

impl Visit for AstNode<Identifier> {
    fn visit(&self, _visitor: &mut Visitor) {}
}

impl Visit for AstNode<LocalDeclaration> {
    fn visit(&self, visitor: &mut Visitor) {
        self.type_.visit(visitor);
        if let Type::Pod(PodType::Bool) = &self.type_ {
            visit_bool_var_names(&self.names[..], visitor);
        }
    }
}

impl Visit for AstNode<FunctionBody> {
    fn visit(&self, visitor: &mut Visitor) {
        let mut code = Vec::new();
        for statement in &self.statements {
            match statement {
                FunctionBodyStatement::ConstDeclaration(c) => c.visit(visitor),
                FunctionBodyStatement::LocalDeclaration(l) => l.visit(visitor),
                FunctionBodyStatement::CodeStatement(c) => code.push(c),
            }
        }
        visit_statements(&code, visitor)
    }
}

/// Reports modifiers that appear more than once. `modifiers` are each
/// modifier's name and span. The fix deletes every repeat, with the
/// whitespace before it.
fn check_duplicate_modifiers(
    modifiers: impl IntoIterator<Item = (String, AstSpan)>,
    kind: &str,
    span: AstSpan,
    visitor: &mut Visitor,
) {
    let mut seen = HashSet::new();
    // name -> the spans of its repeats, in order of first repeat
    let mut duplicates: Vec<(String, Vec<AstSpan>)> = Vec::new();
    for (name, modifier_span) in modifiers {
        if seen.insert(name.clone()) {
            continue;
        }
        match duplicates.iter_mut().find(|(n, _)| *n == name) {
            Some((_, spans)) => spans.push(modifier_span),
            None => duplicates.push((name, vec![modifier_span])),
        }
    }
    for (name, spans) in duplicates {
        let edits = spans
            .iter()
            .map(|s| {
                let before = visitor.contents[..s.start].trim_end_matches([' ', '\t']);
                Edit::delete(before.len()..s.end)
            })
            .collect();
        visitor.report_with_fix(
            Lint::DuplicateModifier,
            format!("{} has redundant {} modifier", kind, name),
            span,
            Fix::safe(format!("Remove the repeated `{}`", name), edits),
        )
    }
}

/// Reports more than one access modifier among `names`.
fn check_access_modifiers(names: &[String], span: AstSpan, visitor: &mut Visitor) {
    let mut access: Vec<&str> = names
        .iter()
        .map(|n| n.as_str())
        .filter(|n| matches!(*n, "private" | "protected" | "public"))
        .collect();
    access.sort();
    access.dedup();
    if access.len() > 1 {
        visitor.report(
            Lint::ConflictingAccessModifiers,
            format!("Conflicting access modifiers: {}", access.join(", ")),
            span,
        )
    }
}

impl Visit for AstNode<FunctionDeclaration> {
    fn visit<'a>(&'a self, visitor: &'a mut Visitor) {
        // ensure that only one function type is declared
        if self.types.len() > 1 {
            visitor.report(
                Lint::MultipleFunctionTypes,
                "Multiple function types declared",
                self.span,
            )
        }

        // ensure that the name starts with a capital letter (operators are
        // named with symbols)
        let is_operator = self.types.iter().any(|t| {
            matches!(
                t.type_,
                FunctionTypeType::Operator
                    | FunctionTypeType::PreOperator
                    | FunctionTypeType::PostOperator
            )
        });
        if !is_operator
            && self
                .name
                .string
                .chars()
                .next()
                .is_some_and(|c| !c.is_alphabetic() || !c.is_uppercase())
        {
            visitor.report(
                Lint::FunctionNameCase,
                "Function names should begin with a capital letter",
                self.name.span,
            )
        }

        check_duplicate_modifiers(
            self.modifiers
                .iter()
                .map(|m| (format!("{:?}", m.type_), m.span)),
            "Function",
            self.span,
            visitor,
        );
        let modifier_names: Vec<String> =
            self.modifiers.iter().map(|m| m.type_.to_string()).collect();
        check_access_modifiers(&modifier_names, self.span, visitor);

        // ensure that functions with exec modifier does not consecutive float arguments
        if self
            .modifiers
            .iter()
            .any(|m| m.type_ == FunctionModifierType::Exec)
        {
            let mut last_type: Option<&Type> = None;
            for argument in self.arguments.iter() {
                if let (Type::Pod(PodType::Float), Some(Type::Pod(PodType::Float))) =
                    (&argument.type_, last_type)
                {
                    visitor.report(
                        Lint::ExecConsecutiveFloatArguments,
                        "functions with the exec modifier cannot correctly parse consecutive float arguments when invoked from the console",
                        argument.span,
                    );
                    break;
                }
                last_type = Some(&argument.type_);
            }
        }

        let scope = visitor
            .symbols
            .scope_of(self.name.span.start)
            .expect("the symbol table has a scope for every function");
        let context = CodeContext {
            scope,
            function_name: Some(self.name.string.clone()),
            returns_value: Some(self.return_type.is_some()),
            ..CodeContext::default()
        };
        visitor.with_code_context(context, |visitor| {
            for argument in &self.arguments {
                argument.type_.visit(visitor);
            }
            if let Some(body) = &self.body {
                body.visit(visitor)
            }
            visitor.report_unused_locals(scope);
        });
        if let (None, Some(body)) = (&self.return_type, &self.body) {
            check_redundant_return(body, visitor);
        }
        check_redundant_default_return(self, visitor);
        check_empty_function_body(self, visitor);
        if let (Some(_), Some(body)) = (&self.return_type, &self.body) {
            let statements: Vec<_> = body
                .statements
                .iter()
                .filter_map(|s| match s {
                    FunctionBodyStatement::CodeStatement(c) => Some(c),
                    _ => None,
                })
                .collect();
            if !always_returns(&statements) {
                visitor.report(
                    Lint::MissingReturn,
                    format!(
                        "{} returns a value, but not every path through it ends in `return`",
                        self.name.string
                    ),
                    self.name.span,
                )
            }
        }
    }
}

/// Reports empty `case` labels directly before `default:`, which run the same
/// code as `default` would. UE2 tests cases in order, so only labels before
/// `default` (with nothing but other empty labels between) are redundant, and
/// only when testing their value has no side effects.
fn check_redundant_cases_before_default(cases: &[SwitchCase], visitor: &mut Visitor) {
    let Some(default) = cases
        .iter()
        .position(|c| matches!(c.type_, SwitchCaseType::Default))
    else {
        return;
    };
    let labels = cases[..default].iter().rev().map_while(|c| match &c.type_ {
        SwitchCaseType::Expression(e) if c.statements.is_empty() && !has_side_effects(e) => {
            Some(c.label_span)
        }
        _ => None,
    });
    for label_span in labels.collect::<Vec<_>>() {
        let fix = visitor.deletion("Remove the `case` label", label_span);
        visitor.report_with_optional_fix(
            Lint::RedundantCaseBeforeDefault,
            "`case` falls through to `default`, which runs the same code",
            label_span,
            fix,
        )
    }
}

/// Reports a function whose body is nothing but `return` of its return
/// type's default value (`0`, `False`, `""`, `''`, `None`, `vect(0,0,0)`,
/// `rot(0,0,0)`), which is what a function without a body returns.
fn check_redundant_default_return(function: &AstNode<FunctionDeclaration>, visitor: &mut Visitor) {
    let Some(body) = &function.body else {
        return;
    };
    let [FunctionBodyStatement::CodeStatement(statement)] = body.statements.as_slice() else {
        return;
    };
    // `return;` in a function without a return type, or `return` of the
    // return type's default value.
    let message = match (&function.return_type, &statement.data) {
        (None, CodeStatement::Return(None)) => "only returns, as it would without a body",
        (Some(return_type), CodeStatement::Return(Some(value)))
            if matches!(&value.data, Expression::Literal(literal)
                if is_default_value(return_type, &literal.data)) =>
        {
            "only returns the default value, which it would return without a body"
        }
        _ => return,
    };
    let fix = body_removal(body, visitor);
    visitor.report_with_optional_fix(
        Lint::RedundantDefaultReturn,
        format!("{} {message}", function.name.string),
        statement.span,
        fix,
    )
}

/// Reports a function whose body is empty (or only stray `;`), which is the
/// same as having no body: both override the parent's version and return the
/// default value.
fn check_empty_function_body(function: &AstNode<FunctionDeclaration>, visitor: &mut Visitor) {
    let Some(body) = &function.body else {
        return;
    };
    if !body.is_empty() {
        return;
    }
    let (_, braces) = body_braces(body, visitor.contents);
    let fix = body_removal(body, visitor);
    visitor.report_with_optional_fix(
        Lint::EmptyFunctionBody,
        format!(
            "{} has an empty body, which is the same as no body",
            function.name.string
        ),
        AstSpan {
            start: braces.start,
            end: braces.end,
            line: None,
        },
        fix,
    )
}

/// The start of the whitespace before a function body's `{`, and the span
/// of its braces.
fn body_braces(body: &AstNode<FunctionBody>, contents: &str) -> (usize, std::ops::Range<usize>) {
    let open = contents[..body.span.start]
        .rfind('{')
        .expect("a function body follows `{`");
    let close = body.span.end
        + contents[body.span.end..]
            .find('}')
            .expect("a function body ends with `}`");
    (contents[..open].trim_end().len(), open..close + 1)
}

/// A fix replacing a function's body with `;`, unless there's a comment in
/// it, which the fix mustn't lose.
fn body_removal(body: &AstNode<FunctionBody>, visitor: &Visitor) -> Option<Fix> {
    let (start, braces) = body_braces(body, visitor.contents);
    (!visitor.has_comment_in(start..braces.end)).then(|| {
        Fix::safe(
            "Remove the function's body",
            vec![Edit::replace(start..braces.end, ";")],
        )
    })
}

fn is_zero(n: &NumericLiteral) -> bool {
    match n {
        NumericLiteral::Integer(i) => *i == 0,
        NumericLiteral::Float(f) => *f == 0.0 && f.is_sign_positive(),
    }
}

/// Whether `literal` is the value a function returning `type_` returns
/// without a body.
fn is_default_value(type_: &Type, literal: &Literal) -> bool {
    match (type_, literal) {
        (Type::Pod(PodType::Byte | PodType::Int | PodType::Float), Literal::Numeric(n)) => {
            is_zero(&n.data)
        }
        (Type::Pod(PodType::Bool), Literal::Boolean(b)) => !b,
        // String literals keep their quotes.
        (Type::Pod(PodType::String), Literal::String(s)) => s == "\"\"",
        (Type::Pod(PodType::Name), Literal::Name(n)) => {
            n.is_empty() || n.eq_ignore_ascii_case("None")
        }
        (Type::Class(_), Literal::None) => true,
        // A named type is a class, struct or enum. Only an object can be
        // `None`, and an enum's default is its first value, 0.
        (Type::Identifier(_), Literal::None) => true,
        (Type::Identifier(_), Literal::Numeric(n)) => is_zero(&n.data),
        (Type::Identifier(i), Literal::Vector(v)) => {
            i.string.eq_ignore_ascii_case("Vector") && v.iter().all(|n| is_zero(&n.data))
        }
        (Type::Identifier(i), Literal::Rotator(r)) => {
            i.string.eq_ignore_ascii_case("Rotator") && r.iter().all(|n| is_zero(&n.data))
        }
        _ => false,
    }
}

/// Reports a bare `return;` that ends a function with no return type. A body
/// that is nothing but `return;` is left to R017, which replaces it with
/// `;`, a stub that overrides the parent's behaviour the same way.
fn check_redundant_return(body: &AstNode<FunctionBody>, visitor: &mut Visitor) {
    let code: Vec<_> = body
        .statements
        .iter()
        .filter_map(|s| match s {
            FunctionBodyStatement::CodeStatement(c) => Some(c),
            _ => None,
        })
        .collect();
    if let [_, .., last] = code.as_slice() {
        if matches!(last.data, CodeStatement::Return(None)) {
            let fix = visitor.deletion("Remove `return;`", last.span);
            visitor.report_with_optional_fix(
                Lint::RedundantReturn,
                "`return;` at the end of a function has no effect",
                last.span,
                fix,
            )
        }
    }
}

impl Visit for Type {
    fn visit(&self, visitor: &mut Visitor) {
        match self {
            Type::Pod(_) => {}
            Type::Array(t) => t.visit(visitor),
            Type::Class(_) | Type::Identifier(_) => {}
            Type::Struct(e) => e.visit(visitor),
            Type::Enum(e) => e.visit(visitor),
        }
    }
}

impl Visit for Arc<AstNode<VarDeclaration>> {
    fn visit(&self, visitor: &mut Visitor) {
        self.type_.visit(visitor);
        if let Type::Pod(PodType::Bool) = &self.type_ {
            visit_bool_var_names(&self.names, visitor)
        }
        let modifiers: Vec<VarModifier> = self.modifiers.iter().map(|m| m.data).collect();
        check_duplicate_modifiers(
            self.modifiers
                .iter()
                .map(|m| (format!("{:?}", m.data), m.span)),
            "Variable",
            self.span,
            visitor,
        );
        let modifier_names: Vec<String> = modifiers.iter().map(|m| m.to_string()).collect();
        check_access_modifiers(&modifier_names, self.span, visitor);

        // `var()` puts the variable in a category named after the class.
        if let Some(category) = &self.category
            && let Some(class) = visitor.symbols.class()
            && category.data.eq_ignore_ascii_case(&class.name.string)
        {
            let fix = Fix::safe(
                "Replace with `var()`",
                vec![Edit::replace(category.span.start..category.span.end, "()")],
            );
            visitor.report_with_fix(
                Lint::RedundantVarCategory,
                format!(
                    "The category {:?} is the class's name, which `var()` uses already",
                    category.data
                ),
                category.span,
                fix,
            )
        }
    }
}

impl Visit for AstNode<StructVarDeclaration> {
    fn visit(&self, visitor: &mut Visitor) {
        self.type_.visit(visitor);
        if let Type::Pod(PodType::Bool) = self.type_ {
            visit_bool_var_names(&self.names, visitor)
        }
    }
}

impl Visit for AstNode<StructDeclaration> {
    fn visit(&self, visitor: &mut Visitor) {
        self.members.iter().for_each(|f| f.visit(visitor))
    }
}

impl Visit for AstNode<ExpressionList> {
    fn visit(&self, visitor: &mut Visitor) {
        let trailing_empty_arguments_count = self
            .expressions
            .iter()
            .rev()
            .take_while(|argument| argument.is_none())
            .count();
        if trailing_empty_arguments_count > 0 {
            // Delete from the end of the last argument (or the start of the
            // list) to the end of the list. That's commas and whitespace,
            // and maybe a comment, in which case there's no fix.
            let start = self
                .expressions
                .iter()
                .flatten()
                .last()
                .map_or(self.span.start, |e| e.span.end);
            let message = "Superfluous trailing empty arguments in function call";
            if !visitor.has_comment_in(start..self.span.end) {
                let fix = Fix::safe(
                    "Remove the trailing empty arguments",
                    vec![Edit::delete(start..self.span.end)],
                );
                visitor.report_with_fix(Lint::TrailingEmptyArguments, message, self.span, fix);
            } else {
                visitor.report(Lint::TrailingEmptyArguments, message, self.span);
            }
        }
        for expression in self.expressions.iter().flatten() {
            expression.visit(visitor)
        }
    }
}

impl Visit for StateStatement {
    fn visit(&self, visitor: &mut Visitor) {
        match self {
            StateStatement::ConstDeclaration(c) => c.visit(visitor),
            StateStatement::FunctionDeclaration(f) => f.visit(visitor),
        }
    }
}

impl Visit for StateDeclaration {
    fn visit(&self, visitor: &mut Visitor) {
        for statement in self.statements.iter() {
            statement.visit(visitor)
        }
        let context = CodeContext {
            scope: visitor
                .symbols
                .scope_of(self.name.span.start)
                .unwrap_or(ScopeId::CLASS),
            in_state_code: true,
            ..CodeContext::default()
        };
        visitor.with_code_context(context, |visitor| {
            for label in self.labels.iter() {
                let statements: Vec<_> = label.statements.iter().collect();
                visit_statements(&statements, visitor)
            }
        });
    }
}

impl Visit for AstNode<EnumDeclaration> {
    fn visit(&self, visitor: &mut Visitor) {
        if !self.name.string.starts_with('E') {
            visitor.report(
                Lint::EnumNamePrefix,
                "Enumeration types names should be prefixed with the letter \"E\"",
                self.span,
            )
        }
    }
}

impl Visit for AstNode<ClassDeclaration> {
    fn visit(&self, visitor: &mut Visitor) {
        check_duplicate_modifiers(
            self.modifiers
                .iter()
                .filter(|modifier| modifier.type_.is_unique())
                .map(|modifier| (format!("{:?}", modifier.type_.data), modifier.span)),
            "Class",
            self.span,
            visitor,
        );
        if self.name.string.ends_with(|c: char| c.is_ascii_digit()) {
            // UCC warns about it too, but `usagi build` hides that warning.
            visitor.report(
                Lint::ClassNameEndsInDigit,
                "Class names shouldn't end in a digit",
                self.name.span,
            );
        }
        for modifier in &self.modifiers {
            if let Some(arguments) = &modifier.arguments {
                arguments.visit(visitor);
            }
        }
    }
}

impl Visit for Program {
    fn visit(&self, visitor: &mut Visitor) {
        for statement in self.statements.iter() {
            match &statement.data {
                ProgramStatement::Empty => {
                    let fix = visitor.deletion("Remove the `;`", statement.span);
                    visitor.report_with_optional_fix(
                        Lint::EmptyStatement,
                        "Empty statement",
                        statement.span,
                        fix,
                    )
                }
                ProgramStatement::ClassDeclaration(c) => c.visit(visitor),
                ProgramStatement::CompilerDirective(_) => {}
                ProgramStatement::ConstDeclaration(c) => c.visit(visitor),
                ProgramStatement::VarDeclaration(v) => v.visit(visitor),
                ProgramStatement::EnumDeclaration(e) => e.visit(visitor),
                ProgramStatement::StructDeclaration(s) => s.visit(visitor),
                ProgramStatement::FunctionDeclaration(f) => f.visit(visitor),
                ProgramStatement::ReplicationBlock(r) => r.visit(visitor),
                ProgramStatement::StateDeclaration(s) => s.visit(visitor),
                ProgramStatement::DefaultProperties(d) => d.visit(visitor),
                ProgramStatement::CppText(_) => {}
            }
        }
        check_symbols(visitor);
    }
}

/// Lints that look at the symbol table as a whole.
fn check_symbols(visitor: &mut Visitor) {
    let symbols = visitor.symbols;
    let line = |id: SymbolId| symbols.symbol(id).span.line.unwrap_or(0);

    // Duplicate declarations.
    for (_, scope) in symbols.scopes() {
        for ids in scope.duplicates() {
            for (i, &id) in ids.iter().enumerate().skip(1) {
                let Some(&first) = ids[..i]
                    .iter()
                    .find(|&&other| conflicts(symbols, other, id))
                else {
                    continue;
                };
                let symbol = symbols.symbol(id);
                visitor.report(
                    Lint::DuplicateDeclaration,
                    format!(
                        "{:?} is already declared on line {}",
                        symbol.name.string,
                        line(first)
                    ),
                    symbol.span,
                )
            }
        }
    }

    for (id, symbol) in symbols.iter() {
        // Locals and arguments that hide a class variable or const.
        let what = match symbol.kind {
            SymbolKind::Local { .. } => "Local variable",
            SymbolKind::Argument { .. } => "Argument",
            _ => "",
        };
        // A function without a body, such as a delegate or native function,
        // has no code for its arguments to hide anything from.
        let has_body = match symbols.scope(symbol.scope).kind {
            ScopeKind::Function(f) => !matches!(
                symbols.symbol(f).kind,
                SymbolKind::Function {
                    has_body: false,
                    ..
                }
            ),
            _ => true,
        };
        if !what.is_empty() && has_body {
            let scope = symbols.scope(symbol.scope);
            // A static function can't see instance variables, only consts.
            let in_static_function = symbols.is_static_function_scope(symbol.scope);
            let shadowed = scope
                .parent
                .and_then(|outer| symbols.lookup(outer, Namespace::Value, &symbol.name))
                .filter(|&s| match symbols.symbol(s).kind {
                    SymbolKind::Variable { .. } => !in_static_function,
                    SymbolKind::Const { .. } => true,
                    _ => false,
                });
            if let Some(shadowed) = shadowed {
                visitor.report(
                    Lint::ShadowedVariable,
                    format!(
                        "{} {:?} hides the {} declared on line {}",
                        what,
                        symbol.name.string,
                        match symbols.symbol(shadowed).kind {
                            SymbolKind::Const { .. } => "const",
                            _ => "variable",
                        },
                        line(shadowed)
                    ),
                    symbol.span,
                )
            }
        }

        if is_unused_private_member(symbols, id) {
            let what = match symbol.kind {
                SymbolKind::Function { .. } => "function",
                _ => "variable",
            };
            visitor.report(
                Lint::UnusedPrivateMember,
                format!("Private {} {:?} is never used", what, symbol.name.string),
                symbol.span,
            )
        }
    }

    // Assignments to things that can't be assigned.
    for reference in symbols.references() {
        if reference.kind != ReferenceKind::Write {
            continue;
        }
        let symbol = symbols.symbol(reference.symbol);
        let what = match &symbol.kind {
            SymbolKind::Const { .. } => Some("a const"),
            SymbolKind::EnumValue { .. } => Some("an enum value"),
            // Assigning to a delegate sets its function.
            SymbolKind::Function { types, .. } => {
                (!types.contains(&FunctionTypeType::Delegate)).then_some("a function")
            }
            _ => None,
        };
        if let Some(what) = what {
            visitor.report(
                Lint::AssignmentToConstant,
                format!("{} is {} and can't be assigned to", reference.text, what),
                reference.span,
            )
        }
    }

    // References written in a different case than the declaration.
    for reference in symbols.references() {
        let declared = &symbols.symbol(reference.symbol).name.string;
        if reference.text != *declared {
            // Names are case-insensitive, so writing the declared case never
            // changes what the code does. Only fix a span that is exactly the
            // name as written.
            let span = reference.span;
            let fix = (visitor.contents.get(span.start..span.end) == Some(reference.text.as_str()))
                .then(|| {
                    Fix::safe(
                        format!("Replace with `{}`", declared),
                        vec![Edit::replace(span.start..span.end, declared.clone())],
                    )
                });
            visitor.report_with_optional_fix(
                Lint::IdentifierCaseMismatch,
                format!("{:?} is declared as {:?}", reference.text, declared),
                span,
                fix,
            )
        }
    }
}

/// Whether two declarations of the same name in the same scope conflict.
fn conflicts(symbols: &SymbolTable, a: SymbolId, b: SymbolId) -> bool {
    let is_operator = |id: SymbolId| match &symbols.symbol(id).kind {
        SymbolKind::Function { types, .. } => types.iter().any(|t| {
            matches!(
                t,
                FunctionTypeType::Operator
                    | FunctionTypeType::PreOperator
                    | FunctionTypeType::PostOperator
            )
        }),
        _ => false,
    };
    match (&symbols.symbol(a).kind, &symbols.symbol(b).kind) {
        // Operators are overloaded by their operand types.
        _ if is_operator(a) && is_operator(b) => false,
        // UCC accepts the same value in different enums of a class.
        (SymbolKind::EnumValue { enum_: x, .. }, SymbolKind::EnumValue { enum_: y, .. }) => x == y,
        _ => true,
    }
}

/// Whether `id` is a `private` variable or function of the class that
/// nothing in the file uses.
fn is_unused_private_member(symbols: &SymbolTable, id: SymbolId) -> bool {
    let symbol = symbols.symbol(id);
    // Whether native code, the engine or the console may use it.
    let (is_function, used_externally) = match &symbol.kind {
        SymbolKind::Variable { modifiers, .. } => (false, modifiers.contains(&VarModifier::Native)),
        SymbolKind::Function {
            types, modifiers, ..
        } => (
            true,
            modifiers.iter().any(|m| {
                matches!(
                    m,
                    FunctionModifierType::Native
                        | FunctionModifierType::Intrinsic
                        | FunctionModifierType::Exec
                )
            }) || types
                .iter()
                .any(|t| matches!(t, FunctionTypeType::Event | FunctionTypeType::Delegate)),
        ),
        // Only variables and functions can be private.
        _ => return false,
    };
    if used_externally
        || symbol.access != Access::Private
        || symbol.scope != ScopeId::CLASS
        || symbols.class().is_some_and(|c| c.is_native)
        || symbols.references_to(id).next().is_some()
    {
        return false;
    }
    // A call from a state that overrides the function resolves to the
    // state's version, which is still a use of the name.
    let overridden_and_used = is_function
        && symbols.scopes().any(|(_, scope)| {
            matches!(scope.kind, ScopeKind::State(_))
                && scope
                    .declarations(Namespace::Function, &symbol.name)
                    .iter()
                    .any(|&o| symbols.references_to(o).next().is_some())
        });
    !overridden_and_used
}

fn visit_bool_var_names(names: &[AstNode<VarName>], visitor: &mut Visitor) {
    for name in names {
        let variable_name = &name.identifier.string;
        if !variable_name.starts_with('b') {
            visitor.report(
                Lint::BoolNamePrefix,
                format!(
                    "Boolean variable name {:?} should begin with a \"b\"",
                    variable_name
                ),
                name.span,
            );
        }
    }
}

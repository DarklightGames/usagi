//! The operators a class can use, read from the functions that its package
//! and its superclasses' declare (`operator(24) bool == (...)`), rather than
//! from a table: which symbols there are, how many parameters each takes,
//! its precedence, and the overloads of each.
//!
//! UCC looks an operator up by its name among the functions of the class
//! it's compiling and, after those, of its superclasses
//! (`FScriptCompiler::CompileExpr`, `Editor/Src/UnScrCom.cpp`), and takes the
//! precedence of the **last** one it finds, whatever the types of the
//! operands are. [`OperatorTable::precedence`] does the same.

use std::sync::Arc;

use usagi_pkg::{FunctionDecl, Scope};

use crate::CompiledClasses;

/// `FUNC_PreOperator`: a unary operator that's written before its operand.
const FUNC_PRE_OPERATOR: u32 = 0x0000_0010;

/// `FUNC_Operator`: the function is an operator.
const FUNC_OPERATOR: u32 = 0x0000_1000;

/// How many superclasses are followed before giving up, in case a package
/// refers to itself in a loop.
const MAX_CHAIN: usize = 64;

/// Where an operator goes: `A + B`, `-A` or `A++`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorKind {
    /// Between two operands (`operator`, two parameters).
    Binary,
    /// Before its operand (`preoperator`, `FUNC_PreOperator`).
    Prefix,
    /// After its operand (`postoperator`, one parameter).
    Postfix,
}

/// One overload of an operator.
#[derive(Debug, Clone, PartialEq)]
pub struct Operator {
    /// What it's written as: a symbol (`==`) or a name (`Dot`).
    pub symbol: String,
    pub kind: OperatorKind,
    /// How loosely it binds: a lower number binds more tightly.
    pub precedence: u8,
    /// The function, which has its parameters, return value, flags and
    /// native number, and whose own name is its signature
    /// (`EqualEqual_IntInt`).
    pub function: Arc<FunctionDecl>,
}

/// The operators a class can use, in the order UCC looks at them: the
/// class's own, then its superclass's, and so on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OperatorTable {
    operators: Vec<Operator>,
}

impl OperatorTable {
    /// The operators among `functions`, in order. Anything that isn't an
    /// operator is left out.
    pub fn from_functions(functions: impl IntoIterator<Item = Arc<FunctionDecl>>) -> OperatorTable {
        let operators = functions
            .into_iter()
            .filter(|function| function.flags & FUNC_OPERATOR != 0)
            .map(|function| Operator {
                symbol: function.friendly_name.clone(),
                kind: if function.flags & FUNC_PRE_OPERATOR != 0 {
                    OperatorKind::Prefix
                } else if function.arguments().count() == 1 {
                    OperatorKind::Postfix
                } else {
                    OperatorKind::Binary
                },
                precedence: function.operator_precedence,
                function,
            })
            .collect();
        OperatorTable { operators }
    }

    /// Every operator, nearest class first.
    pub fn operators(&self) -> &[Operator] {
        &self.operators
    }

    /// The overloads of `symbol` (in any case) of this kind, nearest first.
    pub fn overloads<'a>(
        &'a self,
        symbol: &'a str,
        kind: OperatorKind,
    ) -> impl Iterator<Item = &'a Operator> {
        self.operators
            .iter()
            .filter(move |op| op.kind == kind && op.symbol.eq_ignore_ascii_case(symbol))
    }

    /// The precedence UCC compiles `symbol` with: that of the last overload
    /// it finds, which is the one in the farthest superclass. `None` if
    /// there's no such operator.
    pub fn precedence(&self, symbol: &str, kind: OperatorKind) -> Option<u8> {
        self.overloads(symbol, kind).last().map(|op| op.precedence)
    }

    /// The precedence of each operator of `kind`, by its symbol in
    /// lowercase, sorted: each is [`precedence`](OperatorTable::precedence),
    /// that of the last overload.
    pub fn precedences(&self, kind: OperatorKind) -> Vec<(String, u8)> {
        let last: std::collections::BTreeMap<String, u8> = self
            .operators
            .iter()
            .filter(|op| op.kind == kind)
            .map(|op| (op.symbol.to_ascii_lowercase(), op.precedence))
            .collect();
        last.into_iter().collect()
    }
}

impl CompiledClasses {
    /// The operators `class` can use: those it declares, then those of its
    /// superclasses. `None` if a class on the way can't be read.
    pub fn operators(&self, class: &Scope) -> Option<OperatorTable> {
        let packages = self.packages();
        let mut functions = Vec::new();
        let mut scope = class.clone();
        for _ in 0..MAX_CHAIN {
            functions.extend(packages.own_functions(&scope)?);
            match packages.superclass(&scope)? {
                Some(parent) => scope = parent,
                None => return Some(OperatorTable::from_functions(functions)),
            }
        }
        None
    }
}

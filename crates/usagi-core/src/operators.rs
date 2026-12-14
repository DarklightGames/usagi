//! How loosely each binary operator binds, which decides how an expression
//! such as `A - B $ C` is grouped.
//!
//! UCC reads each operator's precedence from the declarations
//! (`operator(24) bool == (...)`), and of an operator with overloads it
//! takes the last it finds (see [`usagi_runtime::OperatorTable`]). A parser
//! has to group an expression before it knows its types, so
//! [`Precedences`] has one precedence for each symbol. It is
//! [`Precedences::stock`] (what `Object` declares in UT2004 and the games
//! built on it) unless it's made from the operators a class can use
//! ([`Precedences::from_table`]), which is how a game that declares others
//! differs.

use std::collections::HashMap;
use std::str::FromStr;

use usagi_runtime::{OperatorKind, OperatorTable};

use crate::ast::DyadicVerb;

/// The precedence of each binary operator, by lowercase symbol. A lower
/// value binds more tightly: an expression is split at its operator with
/// the highest value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Precedences {
    /// What differs from [`stock_precedence`].
    overrides: HashMap<String, u8>,
}

impl Precedences {
    /// The precedences `Object` declares, with no others.
    pub fn stock() -> Precedences {
        Precedences::default()
    }

    /// The precedences of these binary operators, by symbol in any case,
    /// and the stock ones for the rest.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, u8)>) -> Precedences {
        // What is the stock precedence isn't kept, so that the stock
        // table and one made from a game that declares the same are equal.
        let overrides = pairs
            .into_iter()
            .map(|(symbol, precedence)| (symbol.to_ascii_lowercase(), precedence))
            .filter(|(symbol, precedence)| {
                DyadicVerb::from_str(symbol)
                    .map_or(true, |verb| stock_precedence(&verb) != *precedence)
            })
            .collect();
        Precedences { overrides }
    }

    /// The precedences of the binary operators in `table`. An operator that
    /// isn't there is as [`stock`](Precedences::stock) has it.
    pub fn from_table(table: &OperatorTable) -> Precedences {
        Precedences::from_pairs(table.precedences(OperatorKind::Binary))
    }

    /// The precedence of `verb`.
    pub fn of(&self, verb: &DyadicVerb) -> u8 {
        self.overrides
            .get(verb.to_string().as_str())
            .copied()
            .unwrap_or_else(|| stock_precedence(verb))
    }
}

/// The precedence of a binary operator as `Object` declares it
/// (`Core/Classes/Object.uc`): of an operator with overloads, the one UCC
/// takes, which is the last it finds in the compiled class (`-=` is 45 for
/// strings and 34 for the rest, and the 34 is last). Assignment isn't an
/// operator in UnrealScript: it ends an expression, so it binds loosest.
pub(crate) fn stock_precedence(verb: &DyadicVerb) -> u8 {
    match verb {
        DyadicVerb::Exponentiate => 12,
        DyadicVerb::Multiply | DyadicVerb::Divide | DyadicVerb::Dot | DyadicVerb::Cross => 16,
        DyadicVerb::Modulo => 18,
        DyadicVerb::Add | DyadicVerb::Subtract => 20,
        DyadicVerb::ShiftLeft | DyadicVerb::ShiftRight | DyadicVerb::DoubleShiftRight => 22,
        DyadicVerb::CompareLessThan
        | DyadicVerb::CompareGreaterThan
        | DyadicVerb::CompareLessThanOrEqual
        | DyadicVerb::CompareGreaterThanOrEqual
        | DyadicVerb::CompareEqual
        | DyadicVerb::CompareApproximatelyEqual
        | DyadicVerb::ClockwiseFrom => 24,
        DyadicVerb::CompareNotEqual => 26,
        DyadicVerb::BitwiseAnd | DyadicVerb::BitwiseExclusiveOr | DyadicVerb::BitwiseOr => 28,
        DyadicVerb::LogicalAnd | DyadicVerb::LogicalExclusiveOr => 30,
        DyadicVerb::LogicalOr => 32,
        DyadicVerb::MultiplyAssign
        | DyadicVerb::DivideAssign
        | DyadicVerb::AddAssign
        | DyadicVerb::SubtractAssign => 34,
        DyadicVerb::Concatenate | DyadicVerb::ConcatenateSpace => 40,
        DyadicVerb::ConcatenateAssign | DyadicVerb::ConcatenateSpaceAssign => 44,
        DyadicVerb::Assign => 46,
    }
}

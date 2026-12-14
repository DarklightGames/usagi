//! The operators a class can use, and the precedence UCC gives them.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::{Class, Packages, PropertyKind, SearchPath, State};
use usagi_runtime::{CompiledClasses, OperatorKind, OperatorTable};

const CPF_PARM: u32 = 0x80;
const CPF_RETURN_PARM: u32 = 0x400;
const FUNC_OPERATOR: u32 = 0x1000;
const FUNC_PRE_OPERATOR: u32 = 0x10;

/// An operator of `base`, with `parameters` ints, a name that's its
/// signature, `symbol` and `precedence`; followed by `next`.
fn operator(
    b: &mut Builder,
    outer: i32,
    signature: &str,
    symbol: &str,
    precedence: u8,
    parameters: usize,
    flags: u32,
    next: i32,
) -> i32 {
    let ret = b.property(
        outer,
        "ReturnValue",
        PropertyKind::Int,
        1,
        CPF_PARM | CPF_RETURN_PARM,
        0,
    );
    let mut first = ret;
    for i in (0..parameters).rev() {
        first = b.property(
            outer,
            &format!("P{}", i),
            PropertyKind::Int,
            1,
            CPF_PARM,
            first,
        );
    }
    b.function(
        outer,
        signature,
        symbol,
        first,
        next,
        FUNC_OPERATOR | flags,
        0,
        precedence,
    )
}

fn set_class(b: &mut Builder, class: i32, super_class: i32, children: i32) {
    let name = b.names[b.exports[class as usize - 1].object_name as usize].clone();
    let structure = b.structure(&name, super_class, children);
    let mut data = b.saved(Class {
        state: State {
            structure,
            ..State::default()
        },
        ..Class::default()
    });
    data.push(0);
    b.set_data(class, data);
}

/// `Ops.u`: `Base` declares, in the order its children are linked (the
/// compiler links the last one declared first), `-=` at 45, `-=` at 34, `*`
/// at 16, `Dot` at 16, a prefix `-` and a postfix `++`, and a function that
/// isn't an operator. `Derived` declares `*` at 40.
fn game(dir: &std::path::Path) {
    let mut b = Builder::new();
    let base = b.export(0, 0, "Base");
    let derived = b.export(0, 0, "Derived");
    let plain = b.function(base, "Plain", "Plain", 0, 0, 0, 0, 0);
    let post = operator(&mut b, base, "Add_PostInt", "++", 0, 1, 0, plain);
    let pre = operator(
        &mut b,
        base,
        "Subtract_PreInt",
        "-",
        0,
        1,
        FUNC_PRE_OPERATOR,
        post,
    );
    let dot = operator(&mut b, base, "Dot_IntInt", "Dot", 16, 2, 0, pre);
    let times = operator(&mut b, base, "Multiply_IntInt", "*", 16, 2, 0, dot);
    let tight = operator(&mut b, base, "SubtractEqual_IntInt", "-=", 34, 2, 0, times);
    let loose = operator(&mut b, base, "SubtractEqual_StrStr", "-=", 45, 2, 0, tight);
    set_class(&mut b, base, 0, loose);
    let derived_times = operator(&mut b, derived, "Multiply_StrStr", "*", 40, 2, 0, 0);
    set_class(&mut b, derived, base, derived_times);
    let lost = b.export(0, 0, "Short");
    b.set_data(lost, vec![0]);
    // A class that is its own superclass.
    let looped = b.export(0, 0, "Looped");
    set_class(&mut b, looped, looped, 0);
    b.write(dir, "Ops.u");
}

fn setup() -> (TempDir, CompiledClasses) {
    let dir = TempDir::new().unwrap();
    game(dir.path());
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    (dir, CompiledClasses::new(Arc::new(packages)))
}

#[test]
fn a_class_has_its_own_operators_then_its_superclasses() {
    let (_dir, classes) = setup();
    let derived = classes
        .operators(&classes.find_class("Ops.Derived").unwrap())
        .unwrap();
    let signatures: Vec<&str> = derived
        .operators()
        .iter()
        .map(|op| op.function.name.as_str())
        .collect();
    // Derived's first; the function that isn't an operator is left out.
    assert_eq!(
        signatures,
        [
            "Multiply_StrStr",
            "SubtractEqual_StrStr",
            "SubtractEqual_IntInt",
            "Multiply_IntInt",
            "Dot_IntInt",
            "Subtract_PreInt",
            "Add_PostInt"
        ]
    );
    let base = classes
        .operators(&classes.find_class("Ops.Base").unwrap())
        .unwrap();
    assert_eq!(base.operators().len(), 6);
}

#[test]
fn an_operators_kind_comes_from_its_parameters_and_flags() {
    let (_dir, classes) = setup();
    let table = classes
        .operators(&classes.find_class("Ops.Base").unwrap())
        .unwrap();
    let kind = |symbol: &str| {
        table
            .operators()
            .iter()
            .find(|op| op.symbol == symbol)
            .unwrap()
            .kind
    };
    assert_eq!(kind("-"), OperatorKind::Prefix);
    assert_eq!(kind("++"), OperatorKind::Postfix);
    assert_eq!(kind("Dot"), OperatorKind::Binary);
    // The prefix `-` isn't an overload of a binary `-`.
    assert_eq!(table.precedence("-", OperatorKind::Binary), None);
    assert_eq!(table.precedence("-", OperatorKind::Prefix), Some(0));
}

#[test]
fn the_precedence_is_the_last_overloads() {
    let (_dir, classes) = setup();
    let base = classes
        .operators(&classes.find_class("Ops.Base").unwrap())
        .unwrap();
    // `-=` is found at 45 first, then at 34: UCC takes the last one it
    // finds, whatever the operands.
    assert_eq!(base.precedence("-=", OperatorKind::Binary), Some(34));
    assert_eq!(base.overloads("-=", OperatorKind::Binary).count(), 2);
    assert_eq!(base.precedence("DOT", OperatorKind::Binary), Some(16));
    assert_eq!(base.precedence("%", OperatorKind::Binary), None);
    // Derived's `*` is found first, and Base's after it, so Base's is used.
    let derived = classes
        .operators(&classes.find_class("Ops.Derived").unwrap())
        .unwrap();
    assert_eq!(derived.precedence("*", OperatorKind::Binary), Some(16));
    assert_eq!(derived.overloads("*", OperatorKind::Binary).count(), 2);
}

#[test]
fn precedences_are_listed_once_for_each_symbol_in_lowercase() {
    let (_dir, classes) = setup();
    let table = classes
        .operators(&classes.find_class("Ops.Derived").unwrap())
        .unwrap();
    // The last overload's, as `precedence` gives.
    assert_eq!(
        table.precedences(OperatorKind::Binary),
        [
            ("*".to_string(), 16),
            ("-=".to_string(), 34),
            ("dot".to_string(), 16)
        ]
    );
    assert_eq!(
        table.precedences(OperatorKind::Prefix),
        [("-".to_string(), 0)]
    );
    assert!(
        OperatorTable::default()
            .precedences(OperatorKind::Binary)
            .is_empty()
    );
}

#[test]
fn a_class_that_cant_be_read_has_no_table() {
    let (_dir, classes) = setup();
    assert_eq!(
        classes.operators(&classes.find_class("Ops.Short").unwrap()),
        None
    );
    assert_eq!(
        classes.operators(&classes.find_class("Ops.Looped").unwrap()),
        None
    );
}

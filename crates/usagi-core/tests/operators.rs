//! How operators group, by the precedences of the operators a class can use.

use std::sync::Arc;

use usagi_core::ast::{DyadicVerb, Expression};
use usagi_core::{ParseOptions, Precedences, parse_expression, parse_program_with_precedences};
use usagi_pkg::{Decl, FunctionDecl, PACKAGE_FILE_TAG, PackageEditor, Scope, Type};
use usagi_runtime::OperatorTable;

/// A binary operator `symbol` at `precedence`, as a package declares it.
fn operator(symbol: &str, precedence: u8) -> Arc<FunctionDecl> {
    let package = PackageEditor::create("Ops", PACKAGE_FILE_TAG, 128, 29)
        .unwrap()
        .package()
        .clone();
    let parameter = |name: &str| {
        Arc::new(Decl {
            name: name.to_string(),
            array_dim: 1,
            flags: 0x80,
            category: String::new(),
            comment: None,
            ty: Type::Int,
        })
    };
    Arc::new(FunctionDecl {
        name: format!("Op_{}", precedence),
        friendly_name: symbol.to_string(),
        flags: 0x1000,
        native: 0,
        operator_precedence: precedence,
        parameters: vec![parameter("A"), parameter("B")],
        locals: vec![],
        scope: Scope { package, export: 0 },
    })
}

/// The verbs of `expression`, outermost first, down its left side.
fn verbs(expression: &Expression) -> Vec<&DyadicVerb> {
    match expression {
        Expression::DyadicExpression { lhs, verb, .. } => {
            let mut verbs = vec![verb];
            verbs.extend(self::verbs(&lhs.data));
            verbs
        }
        _ => vec![],
    }
}

#[test]
fn the_stock_precedences_are_what_object_declares() {
    // `-=` has 45 for strings and 34 for the rest; UCC takes the last it
    // finds, 34, so it binds more tightly than `$` (40): `(A -= B) $ C`.
    let expression = parse_expression("A -= B $ C").unwrap();
    assert_eq!(
        verbs(&expression.data),
        [&DyadicVerb::Concatenate, &DyadicVerb::SubtractAssign]
    );
    // Of operators that bind equally, the left one is first.
    let expression = parse_expression("A - B - C").unwrap();
    assert_eq!(verbs(&expression.data).len(), 2);
}

#[test]
fn precedences_come_from_the_operators_a_class_declares() {
    // A game whose `$` binds more tightly than `-=`: `A -= (B $ C)`.
    let table = OperatorTable::from_functions([operator("$", 30), operator("-=", 34)]);
    let precedences = Precedences::from_table(&table);
    assert_eq!(precedences.of(&DyadicVerb::Concatenate), 30);
    assert_eq!(precedences.of(&DyadicVerb::SubtractAssign), 34);
    // A table of what `Object` declares is the stock one.
    let stock = OperatorTable::from_functions([operator("$", 40), operator("-=", 34)]);
    assert_eq!(Precedences::from_table(&stock), Precedences::stock());
    // What the table doesn't have is as `Object` declares it.
    assert_eq!(precedences.of(&DyadicVerb::Add), 20);
    assert_eq!(Precedences::stock().of(&DyadicVerb::Concatenate), 40);

    // `-=` has the `$` inside it as its right side, or it's the `$`'s left.
    let source = "class T extends Object;\nfunction F() { A -= B $ C; }";
    let inside = |precedences: &Precedences| {
        let result =
            parse_program_with_precedences(source, &ParseOptions::default(), precedences).unwrap();
        format!("{:?}", result.program)
            .contains("verb: SubtractAssign, rhs: AstNode { data: DyadicExpression")
    };
    assert!(!inside(&Precedences::stock()));
    assert!(inside(&precedences));
}

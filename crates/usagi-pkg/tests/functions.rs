//! Functions' declarations: their parameters, return values and operators,
//! found through superclasses and states.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::builder::*;
use tempfile::TempDir;
use usagi_pkg::{Field, FunctionDecl, Package, Packages, PropertyKind, Scope, SearchPath, Type};

const CPF_PARM: u32 = 0x80;
const CPF_OPTIONAL_PARM: u32 = 0x10;
const CPF_RETURN_PARM: u32 = 0x400;
const FUNC_OPERATOR: u32 = 0x1000;
const FUNC_NATIVE: u32 = 0x400;

/// `Fn.u`: `Base`, with a variable `V`; `Foo (int A, optional float B,
/// local int L) : bool`; the operator `==` (`EqualEqual_IntInt`); and the
/// state `Idle`, whose function is `Tick (float Delta)`. `Derived` extends
/// it with `foo` and its own `Idle` with a `Tick`. Then classes that can't
/// be read: one cut short, one with a parameter cut short, one whose
/// superclass isn't anywhere, and one that's its own superclass.
fn package(dir: &Path) {
    let mut b = Builder::new();
    let base = b.export(0, 0, "Base");
    let derived = b.export(0, 0, "Derived");

    // Foo: A, B, L (a local, so not a parameter) and its return value.
    let foo_ret = b.property(
        base,
        "ReturnValue",
        PropertyKind::Bool,
        1,
        CPF_PARM | CPF_RETURN_PARM,
        0,
    );
    let local = b.property(base, "L", PropertyKind::Int, 1, 0, foo_ret);
    let param_b = b.property(
        base,
        "B",
        PropertyKind::Float,
        1,
        CPF_PARM | CPF_OPTIONAL_PARM,
        local,
    );
    let param_a = b.property(base, "A", PropertyKind::Int, 1, CPF_PARM, param_b);

    // ==: A, B, and a bool.
    let eq_ret = b.property(
        base,
        "ReturnValue",
        PropertyKind::Bool,
        1,
        CPF_PARM | CPF_RETURN_PARM,
        0,
    );
    let eq_b = b.property(base, "B", PropertyKind::Int, 1, CPF_PARM, eq_ret);
    let eq_a = b.property(base, "A", PropertyKind::Int, 1, CPF_PARM, eq_b);

    // The state's Tick(float Delta).
    let delta = b.property(base, "Delta", PropertyKind::Float, 1, CPF_PARM, 0);
    let tick = b.function(base, "Tick", "Tick", delta, 0, 0, 0, 0);
    let idle = b.state(base, "Idle", tick, 0);

    let operator = b.function(
        base,
        "EqualEqual_IntInt",
        "==",
        eq_a,
        idle,
        FUNC_OPERATOR | FUNC_NATIVE,
        154,
        24,
    );
    let foo = b.function(base, "Foo", "Foo", param_a, operator, 0, 0, 0);
    let var = b.property(base, "V", PropertyKind::Int, 1, 0, foo);
    b.set_class(base, 0, var, vec![]);

    // Derived: foo, and an Idle with a Tick.
    let delta2 = b.property(derived, "Delta", PropertyKind::Float, 1, CPF_PARM, 0);
    let tick2 = b.function(derived, "Tick", "Tick", delta2, 0, 0, 0, 0);
    let idle2 = b.state(derived, "Idle", tick2, 0);
    // A state that extends Idle, with no functions of its own.
    let busy = b.state_extending(derived, "Busy", idle, 0, idle2);
    let foo2 = b.function(derived, "foo", "foo", 0, busy, 0, 0, 0);
    b.set_class(derived, base, foo2, vec![]);

    // A class cut short, and a class that isn't one.
    let short = b.export(0, 0, "Short");
    b.set_data(short, vec![0]);
    let enum_class = b.core_class("Enum");
    b.export(enum_class, base, "Colors");
    // Its parameter is cut short.
    let cut = b.export(0, 0, "Cut");
    let class = b.core_class("IntProperty");
    let broken = b.export(class, cut, "Broken");
    b.set_data(broken, vec![0]);
    let bad = b.function(cut, "Bad", "Bad", broken, 0, 0, 0, 0);
    b.set_class(cut, 0, bad, vec![]);
    // A state that's cut short.
    let holey = b.export(0, 0, "Holey");
    let state_class = b.core_class("State");
    let hole = b.export(state_class, holey, "Hole");
    let field = [vec![0], b.saved(Field::default())].concat();
    b.set_data(hole, field);
    b.set_class(holey, 0, hole, vec![]);
    // Classes whose only child is cut short: a function with nothing, a
    // function with only its tagged properties, a state, a variable.
    for (class_name, child_class, data) in [
        ("NoTags", "Function", vec![1]),
        ("NoFunction", "Function", vec![0]),
        ("NoState", "State", vec![]),
        ("NoVariable", "IntProperty", vec![]),
    ] {
        let class = b.export(0, 0, class_name);
        let child_class = b.core_class(child_class);
        let child = b.export(child_class, class, "Child");
        b.set_data(child, data);
        b.set_class(class, 0, child, vec![]);
    }
    // A class whose superclass isn't anywhere.
    let object = b.package("Nowhere");
    let lost = b.import("Core", "Class", object, "Lost");
    let orphan = b.export(0, 0, "Orphan");
    b.set_class(orphan, lost, 0, vec![]);
    // A class that is its own superclass.
    let looped = b.export(0, 0, "Looped");
    b.set_class(looped, looped, 0, vec![]);

    b.write(dir, "Fn.u");
}

fn scope(package: &Arc<Package>, name: &str) -> Scope {
    let export = (0..package.exports().len())
        .find(|&i| package.name(package.exports()[i].object_name) == name)
        .unwrap();
    Scope {
        package: Arc::clone(package),
        export,
    }
}

fn setup() -> (TempDir, Packages, Arc<Package>) {
    let dir = TempDir::new().unwrap();
    package(dir.path());
    let packages = Packages::new(vec![SearchPath::from_pattern(dir.path(), "*.u")]);
    let package = packages.get("Fn").unwrap();
    (dir, packages, package)
}

fn names(functions: &[Arc<FunctionDecl>]) -> Vec<String> {
    functions.iter().map(|f| f.name.clone()).collect()
}

#[test]
fn a_class_has_its_own_functions_with_their_parameters() {
    let (_dir, packages, package) = setup();
    let own = packages.own_functions(&scope(&package, "Base")).unwrap();
    // The variable is no function; the state's function isn't the class's.
    assert_eq!(names(&own), ["Foo", "EqualEqual_IntInt"]);
    let foo = &own[0];
    assert_eq!(foo.friendly_name, "Foo");
    let arguments: Vec<&str> = foo.arguments().map(|d| d.name.as_str()).collect();
    // The local isn't a parameter.
    assert_eq!(arguments, ["A", "B"]);
    let locals: Vec<&str> = foo.locals.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(locals, ["L"]);
    assert_eq!(foo.parameters.len(), 3);
    assert_eq!(
        foo.arguments().nth(1).unwrap().flags & CPF_OPTIONAL_PARM,
        CPF_OPTIONAL_PARM
    );
    assert_eq!(foo.return_value().unwrap().ty, Type::Bool);
    assert_eq!(foo.native, 0);
    // A function with no return value.
    let derived = packages.own_functions(&scope(&package, "Derived")).unwrap();
    assert_eq!(derived[0].return_value(), None);
    assert_eq!(derived[0].arguments().count(), 0);
}

#[test]
fn an_operator_is_found_by_its_symbol() {
    let (_dir, packages, package) = setup();
    let found = packages
        .find_functions(&scope(&package, "Derived"), "==")
        .unwrap();
    assert_eq!(names(&found), ["EqualEqual_IntInt"]);
    let operator = &found[0];
    assert_eq!(operator.friendly_name, "==");
    assert_eq!(operator.native, 154);
    assert_eq!(operator.operator_precedence, 24);
    assert_eq!(operator.flags, FUNC_OPERATOR | FUNC_NATIVE);
    assert_eq!(operator.arguments().count(), 2);
    // Not by its signature.
    assert_eq!(
        packages
            .find_functions(&scope(&package, "Derived"), "EqualEqual_IntInt")
            .unwrap(),
        []
    );
}

#[test]
fn functions_are_found_through_superclasses_nearest_first() {
    let (_dir, packages, package) = setup();
    let derived = scope(&package, "Derived");
    // Names are case-insensitive: Derived's `foo` and Base's `Foo`.
    let found = packages.find_functions(&derived, "FOO").unwrap();
    assert_eq!(names(&found), ["foo", "Foo"]);
    assert_eq!(found[0].scope.export, scope(&package, "foo").export);
    assert!(
        packages
            .find_functions(&derived, "Nope")
            .unwrap()
            .is_empty()
    );
    // Again, from the cache.
    assert_eq!(packages.find_functions(&derived, "FOO").unwrap(), found);
}

#[test]
fn a_states_functions_are_found_through_superclasses() {
    let (_dir, packages, package) = setup();
    let derived = scope(&package, "Derived");
    let found = packages
        .find_state_functions(&derived, "idle", "TICK")
        .unwrap();
    // Derived's Idle, then Base's.
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].parameters[0].name, "Delta");
    assert_ne!(found[0].scope.export, found[1].scope.export);
    // Not another state's, and not the class's own.
    assert!(
        packages
            .find_state_functions(&derived, "Other", "Tick")
            .unwrap()
            .is_empty()
    );
    assert!(
        packages
            .find_state_functions(&derived, "Idle", "Foo")
            .unwrap()
            .is_empty()
    );
    assert!(
        packages
            .find_functions(&derived, "Tick")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn what_cant_be_read_has_no_functions() {
    let (_dir, packages, package) = setup();
    // Cut short, not a struct, a parameter cut short.
    for name in ["Short", "Colors", "Cut"] {
        assert_eq!(
            packages.own_functions(&scope(&package, name)),
            None,
            "{}",
            name
        );
        assert_eq!(
            packages.find_functions(&scope(&package, name), "Bad"),
            None,
            "{}",
            name
        );
    }
    for name in ["NoTags", "NoFunction", "NoState", "NoVariable"] {
        assert_eq!(
            packages.own_functions(&scope(&package, name)),
            None,
            "{}",
            name
        );
    }
    assert_eq!(
        packages.find_state_functions(&scope(&package, "Short"), "Idle", "Tick"),
        None
    );
    // A state cut short, found through its class.
    let holey = scope(&package, "Holey");
    assert!(packages.own_functions(&holey).unwrap().is_empty());
    assert_eq!(packages.find_state_functions(&holey, "Hole", "Tick"), None);
    // A superclass that isn't anywhere, and one that's a loop.
    for name in ["Orphan", "Looped"] {
        let class = scope(&package, name);
        assert_eq!(packages.find_functions(&class, "Foo"), None, "{}", name);
        assert_eq!(
            packages.find_state_functions(&class, "Idle", "Tick"),
            None,
            "{}",
            name
        );
    }
}

#[test]
fn a_property_is_found_with_the_class_that_declares_it() {
    let (_dir, packages, package) = setup();
    let base = scope(&package, "Base");
    // Through the superclass, in any case.
    let (declared_in, decl) = packages
        .find_declaration(&scope(&package, "Derived"), "v")
        .unwrap();
    assert_eq!(declared_in, base);
    assert_eq!(decl.name, "V");
    assert_eq!(packages.find_declaration(&base, "Nope"), None);
    // Unreadable: cut short, a superclass that isn't anywhere, a loop.
    for name in ["Short", "Orphan", "Looped"] {
        assert_eq!(
            packages.find_declaration(&scope(&package, name), "V"),
            None,
            "{}",
            name
        );
    }
}

#[test]
fn a_function_is_found_through_the_states_a_state_extends() {
    let (_dir, packages, package) = setup();
    let derived = scope(&package, "Derived");
    // The state of the nearest class that has it.
    let busy = packages.find_state(&derived, "busy").unwrap();
    assert_eq!(busy.export, scope(&package, "Busy").export);
    let idle = packages.find_state(&derived, "Idle").unwrap();
    assert_ne!(idle.export, scope(&package, "Base").export);
    assert!(packages.find_state(&derived, "Nope").is_none());
    // Busy has no Tick: Idle's, the one it extends.
    let tick = packages.find_in_state_chain(&busy, "tick").unwrap();
    assert_eq!(tick.parameters[0].name, "Delta");
    assert!(packages.find_in_state_chain(&busy, "Nope").is_none());
    // A class that can't be read has no states.
    assert!(
        packages
            .find_state(&scope(&package, "Short"), "Idle")
            .is_none()
    );
    assert!(
        packages
            .find_state(&scope(&package, "Orphan"), "Idle")
            .is_none()
    );
}

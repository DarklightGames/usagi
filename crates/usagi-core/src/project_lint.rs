//! The lints that look at other classes: they run on a class once the
//! [`Project`] is indexed, from what its [`SymbolTable`](crate::SymbolTable)
//! kept, without parsing the file again. Each is opt-in (see
//! [`Lint::needs_project`]).
//!
//! A lint reports a name only when the project knows the whole chain of the
//! class's parents, so a class whose parent isn't in the project is never
//! reported for what it might inherit.

use crate::ast::{
    FunctionArgumentModifier, FunctionModifierType, FunctionTypeType, Identifier, PodType,
};
use crate::defaults::{ClassRef, Library, SourceClasses};
use crate::fix::{Edit, Fix, line_aware_deletion};
use crate::lint::Lint;
use crate::parser::ProgramError;
use crate::project::Declaration;
use crate::project::{ClassId, Lookup, Parent, Project};
use crate::suppression::Suppressions;
use crate::symbols::{Namespace, Operand, ReferenceKind, ScopeKind, SymbolId, SymbolKind, TypeRef};
use crate::typing;
use crate::{LineIndex, source};
use std::collections::HashSet;
use std::sync::Arc;
use usagi_object::import::Applied;
use usagi_object::text::{Flags, export_value};
use usagi_object::{CPF_CONFIG, Defaults, NoLibrary, Type, Value, Values, identical};

/// What the project lints share between classes: the project, and what's
/// worked out from it once, such as classes' defaults.
pub struct Context<'p> {
    project: &'p Project,
    defaults: Defaults<SourceClasses<'p>>,
}

impl<'p> Context<'p> {
    /// A context for `project`, whose classes extend `library`'s where they
    /// extend a class it doesn't have.
    pub fn new(project: &'p Project, library: &'p Library<'p>) -> Context<'p> {
        Context {
            project,
            defaults: Defaults::new(SourceClasses::new(project, library)),
        }
    }

    pub fn project(&self) -> &'p Project {
        self.project
    }

    /// Classes' defaults, worked out from their source.
    pub fn defaults(&self) -> &Defaults<SourceClasses<'p>> {
        &self.defaults
    }
}

/// The problems the project lints find in `class`, with the lines of their
/// spans set and the ones that a suppression comment in `source` (the text of
/// the class's file) suppresses removed. Not filtered by the selection of
/// lints: that's up to the caller, with [`Lint::UndeclaredDefaultProperty`]
/// and the others.
pub fn lint(project: &Project, class: ClassId, source: &str) -> Vec<ProgramError> {
    lint_in(&Context::new(project, &NoLibrary), class, source)
}

/// [`lint`], sharing what's worked out between classes in `context`.
pub fn lint_in(context: &Context, class: ClassId, source: &str) -> Vec<ProgramError> {
    let mut errors = checks(context, class, Some(source));
    if errors.is_empty() {
        return errors;
    }
    let comments = source::comment_ranges(source);
    let lines = LineIndex::new(source);
    for error in &mut errors {
        error.span.line = Some(lines.line(error.span.start));
    }
    Suppressions::parse(source, &comments).retain(source, &mut errors);
    errors
}

/// The problems the project lints find in `class`, without lines or
/// suppressions.
pub fn check(project: &Project, class: ClassId) -> Vec<ProgramError> {
    check_in(&Context::new(project, &NoLibrary), class)
}

/// [`check`], sharing what's worked out between classes in `context`.
pub fn check_in(context: &Context, class: ClassId) -> Vec<ProgramError> {
    checks(context, class, None)
}

/// The project lints' problems in `class`, with fixes where they need the
/// text of the class's file, `source`, and it's given.
fn checks(context: &Context, class: ClassId, source: Option<&str>) -> Vec<ProgramError> {
    let project = context.project;
    let mut errors = Vec::new();
    undeclared_default_properties(project, class, &mut errors);
    non_exhaustive_switches(project, class, &mut errors);
    could_be_static(project, class, &mut errors);
    actor_references_in_objects(project, class, &mut errors);
    unassigned_object_locals(project, class, &mut errors);
    unused_out_arguments(project, class, &mut errors);
    redundant_default_properties(context, class, source, &mut errors);
    errors
}

/// What deleting the text at `span` takes: its whole line, if nothing else
/// and no comment is on it; `None` otherwise.
fn line_deletion(source: &str, span: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let range = line_aware_deletion(source, span.clone());
    let comments = source::comment_ranges(&source[range.clone()]);
    (range != span && comments.is_empty()).then_some(range)
}

/// R019: `defaultproperties` lines that don't change the class's defaults.
/// Each property's lines are imported again without the line, on top of what
/// the class inherits; the line is redundant if the property comes out the
/// same. Properties are independent: a line only sets its own.
///
/// Each line is redundant given all the others, but two lines can each be
/// redundant only because of the other (`A=(1)` and `A(0)=1`), so fixes are
/// chosen one at a time: a line is deleted only if the property still comes
/// out the same without it and every line chosen before it, and only lines
/// that can be deleted whole are chosen.
fn redundant_default_properties(
    context: &Context,
    class: ClassId,
    source: Option<&str>,
    errors: &mut Vec<ProgramError>,
) {
    let lint = Lint::RedundantDefaultProperty;
    let defaults = context.defaults();
    let classes = defaults.source();
    let Some((values, parent)) = defaults.with_parent(&ClassRef::Source(class)) else {
        return;
    };
    let Some((block, _)) = context.project.table(class).default_properties() else {
        return;
    };
    let parsed = classes.default_properties(class);
    let layout = Arc::clone(values.layout());
    let inherited = || match &parent {
        Some(parent) => Values::inherit(Arc::clone(&layout), parent),
        None => Values::zero(Arc::clone(&layout)),
    };
    let applied = classes.import(class, &mut inherited(), None);
    // The property comes out as it does with every line when only `lines`
    // of its lines are imported.
    let unchanged = |property: usize, lines: &[usize]| -> bool {
        let mut without = inherited();
        classes.import(class, &mut without, Some(lines));
        let declared = &layout.properties()[property];
        (0..declared.array_dim).all(|index| {
            let (a, b) = (values.get(property, index), without.get(property, index));
            identical(&declared.ty, a.expect("in bounds"), b.expect("in bounds")) == Some(true)
        })
    };
    // The lines whose deletion is offered.
    let mut deleted: Vec<usize> = Vec::new();
    for (k, assignment) in parsed.assignments.iter().enumerate() {
        let Applied::Property(property) = applied[k] else {
            continue;
        };
        let declared = &layout.properties()[property];
        // A config property's inherited default is the value in UCC's
        // `.ini`, which the source doesn't say.
        if declared.flags & CPF_CONFIG != 0 {
            continue;
        }
        let lines_but = |skipped: &[usize]| -> Vec<usize> {
            (0..parsed.assignments.len())
                .filter(|i| !skipped.contains(i) && applied[*i] == Applied::Property(property))
                .collect()
        };
        if !unchanged(property, &lines_but(&[k])) {
            continue;
        }
        let span = block + assignment.span.start..block + assignment.span.end;
        let deletion = source
            .and_then(|source| line_deletion(source, span.clone()))
            .filter(|_| {
                let mut skipped = deleted.clone();
                skipped.push(k);
                unchanged(property, &lines_but(&skipped))
            });
        if deletion.is_some() {
            deleted.push(k);
        }
        let index = assignment.index.unwrap_or(0).max(0) as usize;
        // The element the line sets: of a dynamic array, `None` if the
        // array is shorter.
        let element = |values: &Values| -> Option<Value> {
            match (&declared.ty, assignment.index, values.get(property, 0)) {
                (Type::Array(_), Some(_), Some(Value::Array(elements))) => {
                    elements.get(index).cloned()
                }
                _ => values.get(property, index).cloned(),
            }
        };
        let element_type = match (&declared.ty, assignment.index) {
            (Type::Array(inner), Some(_)) => (**inner).clone(),
            (ty, _) => ty.clone(),
        };
        let value = element(&values).unwrap_or(Value::Unknown);
        let shown = match export_value(&element_type, &value, None, Flags::DELIMITED) {
            text if !text.is_empty() => text,
            _ => match element_type {
                Type::Str => "\"\"".to_string(),
                Type::Name => "None".to_string(),
                _ => "()".to_string(),
            },
        };
        let why = match element(&inherited()) {
            Some(base) if identical(&element_type, &value, &base) == Some(true) => {
                match context.project.parent(class) {
                    Parent::Class(parent) => {
                        format!("inherited from `{}`", context.project.name(*parent))
                    }
                    Parent::Missing(parent) => format!("inherited from `{}`", parent.as_str()),
                    _ => "its default".to_string(),
                }
            }
            None => "added by the line for a later element".to_string(),
            Some(_) => "set by another line".to_string(),
        };
        let name = match assignment.index {
            Some(i) => format!("{}({})", assignment.name, i),
            None => assignment.name.clone(),
        };
        errors.push(ProgramError {
            message: format!(
                "`{}` is already `{}` without this line, {}",
                name, shown, why
            ),
            span: crate::ast::AstSpan {
                start: span.start,
                end: span.end,
                line: None,
            },
            severity: lint.severity(),
            lint: Some(lint),
            fix: deletion.map(|range| Fix::safe("Remove the line", vec![Edit::delete(range)])),
        });
    }
}

fn undeclared_default_properties(
    project: &Project,
    class: ClassId,
    errors: &mut Vec<ProgramError>,
) {
    let lint = Lint::UndeclaredDefaultProperty;
    for unresolved in project.table(class).unresolved_default_properties() {
        // A delegate is assigned there too, and is declared as a function.
        let declared = |namespace| project.lookup(class, namespace, &unresolved.name);
        if declared(Namespace::Value) == Lookup::NotFound
            && declared(Namespace::Function) == Lookup::NotFound
        {
            errors.push(ProgramError {
                message: format!(
                    "`{}` isn't declared in `{}` or any class it extends",
                    unresolved.name.as_str(),
                    project.name(class)
                ),
                span: unresolved.span,
                severity: lint.severity(),
                lint: Some(lint),
                fix: None,
            });
        }
    }
}

/// How many missing values a message lists.
const MISSING_SHOWN: usize = 5;

fn non_exhaustive_switches(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::NonExhaustiveSwitch;
    let table = project.table(class);
    for switch in table.switches().iter().filter(|s| !s.has_default) {
        let Some(subject) = typing::type_of(project, class, switch.scope, &switch.subject) else {
            continue;
        };
        let Some(enum_) = typing::enum_of(project, &subject) else {
            continue;
        };
        // A label that isn't a value of this enum, or isn't known to be, says
        // nothing about which values are handled.
        let handled: Option<HashSet<SymbolId>> = switch
            .labels
            .iter()
            .map(|label| enum_value(project, class, enum_, label))
            .collect();
        let Some(handled) = handled else { continue };
        let missing: Vec<&str> = project
            .enum_values(enum_)
            .into_iter()
            .filter(|value| !handled.contains(value))
            .map(|value| project.table(enum_.class).symbol(value).name.as_str())
            .collect();
        if missing.is_empty() {
            continue;
        }
        let listed = missing
            .iter()
            .take(MISSING_SHOWN)
            .map(|name| format!("`{}`", name))
            .collect::<Vec<_>>()
            .join(", ");
        let more = match missing.len().saturating_sub(MISSING_SHOWN) {
            0 => String::new(),
            n => format!(" and {} more", n),
        };
        let enum_name = &project.symbol(enum_).name;
        errors.push(ProgramError {
            message: format!(
                "`switch` on `{}` has no `default` and doesn't handle {}{}",
                enum_name.as_str(),
                listed,
                more
            ),
            span: switch.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
        });
    }
}

/// The value of `enum_` that a `case` label is, if it is one: `Value` or
/// `Enum.Value`. A bare `Value` is looked for among the enum's own values, not
/// through the class's parents: the enum may be declared in a class that this
/// one only depends on (`dependson`), whose enum values UCC finds all the same.
fn enum_value(
    project: &Project,
    class: ClassId,
    enum_: Declaration,
    label: &Operand,
) -> Option<SymbolId> {
    let table = project.table(enum_.class);
    let named = |name: &Identifier| {
        project
            .enum_values(enum_)
            .into_iter()
            .find(|&value| table.symbol(value).name == *name)
    };
    match label {
        Operand::Name(name) => named(name),
        Operand::Member(owner, name) => {
            let Operand::Name(owner) = owner.as_ref() else {
                return None;
            };
            let written = project.resolve_type(class, owner).found()?;
            (written == enum_).then(|| named(name)).flatten()
        }
        _ => None,
    }
}

/// Functions that aren't plain, free-standing code: they are called by the
/// engine or by console commands on an object, or have no body.
const NEVER_STATIC: &[FunctionModifierType] = &[
    FunctionModifierType::Exec,
    FunctionModifierType::Iterator,
    FunctionModifierType::Latent,
    FunctionModifierType::Native,
    FunctionModifierType::Intrinsic,
    FunctionModifierType::Singular,
];

/// Whether a use of `name` needs an object, or `None` if the project can't
/// tell: a name that isn't declared anywhere in a complete chain of classes
/// (a class name in a cast, for one) needs nothing.
fn needs_object(
    project: &Project,
    class: ClassId,
    namespaces: &[Namespace],
    name: &str,
) -> Option<bool> {
    if ["self", "super", "global"]
        .iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        return Some(true);
    }
    for &namespace in namespaces {
        match project.lookup(class, namespace, name) {
            Lookup::Found(declaration) => {
                return Some(match &project.symbol(declaration).kind {
                    SymbolKind::Variable { .. } => true,
                    SymbolKind::Function { modifiers, .. } => {
                        !modifiers.contains(&FunctionModifierType::Static)
                    }
                    _ => false,
                });
            }
            Lookup::Unknown => return None,
            Lookup::NotFound => {}
        }
    }
    Some(false)
}

fn could_be_static(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::CouldBeStatic;
    let table = project.table(class);
    for (id, symbol) in table.iter() {
        let SymbolKind::Function {
            types,
            modifiers,
            has_body: true,
            ..
        } = &symbol.kind
        else {
            continue;
        };
        // Only a class's own plain functions: not a state's, not an event,
        // delegate or operator.
        if symbol.scope != crate::symbols::ScopeId::CLASS
            || types != &[FunctionTypeType::Function]
            || modifiers.contains(&FunctionModifierType::Static)
            || NEVER_STATIC.iter().any(|m| modifiers.contains(m))
        {
            continue;
        }
        let scope = table
            .scope_of(symbol.span.start)
            .expect("a function with a body has a scope");
        // Replicated, or used as a value (assigned to a delegate): it needs
        // an object.
        if table
            .references_to(id)
            .any(|r| !matches!(r.kind, ReferenceKind::Call | ReferenceKind::Name))
        {
            continue;
        }
        let declaration = Declaration { class, symbol: id };
        if project.overridden(declaration).is_some() || !project.overriders(declaration).is_empty()
        {
            continue;
        }
        if table.instance_use(scope).is_some() {
            continue;
        }
        let uses_object = table
            .unresolved_uses()
            .iter()
            .filter(|u| u.scope == scope && u.instance)
            .map(|u| needs_object(project, class, &u.namespaces, u.name.as_str()))
            .try_fold(false, |any, needs| needs.map(|needs| any || needs));
        if uses_object != Some(false) {
            continue;
        }
        errors.push(ProgramError {
            message: format!(
                "`{}` doesn't use the object it's called on, and could be `static`",
                symbol.name.as_str()
            ),
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
        });
    }
}

/// The `Actor` class: `Engine.Actor`, or failing that (when packages aren't
/// known) any class named `Actor`.
fn actor_class(project: &Project) -> Option<ClassId> {
    project
        .class("Engine.Actor")
        .or_else(|| project.class("Actor"))
}

/// How a type written in `class` holds a reference to an actor, if it does:
/// the actor class it names, after the members of structs it goes through
/// (`Inner.Pawn`, say). Arrays of either are looked through. `seen` holds the
/// structs already looked into, so a struct is looked into once.
fn actor_in_type(
    project: &Project,
    actor: ClassId,
    class: ClassId,
    type_: &TypeRef,
    seen: &mut HashSet<Declaration>,
) -> Option<(Vec<String>, ClassId)> {
    let name = match type_ {
        TypeRef::Array(inner) => return actor_in_type(project, actor, class, inner, seen),
        TypeRef::Named(name) => name,
        // `class<Actor>` is a reference to a class, which is never destroyed.
        TypeRef::Pod(_) | TypeRef::Class(_) => return None,
    };
    if let Some(named) = project.class_from(class, name) {
        return project
            .is_subclass(named, actor)
            .then(|| (Vec::new(), named));
    }
    let struct_ = project.resolve_type(class, name).found()?;
    if !matches!(project.symbol(struct_).kind, SymbolKind::Struct) || !seen.insert(struct_) {
        return None;
    }
    let table = project.table(struct_.class);
    let scope = table
        .scopes()
        .find(|(_, scope)| scope.kind == ScopeKind::Struct(struct_.symbol))
        .expect("a struct has a scope")
        .1;
    scope.symbols().iter().find_map(|&member| {
        let symbol = table.symbol(member);
        let type_ = symbol
            .kind
            .type_()
            .expect("a struct scope declares only members");
        let (mut path, found) = actor_in_type(project, actor, struct_.class, type_, seen)?;
        path.insert(0, symbol.name.as_str().to_string());
        Some((path, found))
    })
}

fn actor_references_in_objects(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::ActorReferenceInObject;
    let Some(actor) = actor_class(project) else {
        return;
    };
    // A class whose parents aren't all known may be an actor.
    if !project.is_complete(class) || project.is_subclass(class, actor) {
        return;
    }
    let table = project.table(class);
    for (_, symbol) in table.iter() {
        let SymbolKind::Variable { type_, .. } = &symbol.kind else {
            continue;
        };
        let Some((path, found)) = actor_in_type(project, actor, class, type_, &mut HashSet::new())
        else {
            continue;
        };
        let through = if path.is_empty() {
            String::new()
        } else {
            format!(" (through `{}`)", path.join("."))
        };
        errors.push(ProgramError {
            message: format!(
                "`{}` in `{}`, which isn't an actor, holds a reference to an actor (`{}`){}: \
                 the garbage collector can crash the game on it",
                symbol.name.as_str(),
                project.name(class),
                project.name(found),
                through,
            ),
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
        });
    }
}

/// Whether a type names a class, so that a value of it may be `None`: a
/// `class<...>`, or a name that is a class and not a struct or enum. `None`
/// if the project can't tell.
fn is_object_type(project: &Project, class: ClassId, type_: &TypeRef) -> Option<bool> {
    // Only C019's object locals get here: a named type or `class<...>`.
    let TypeRef::Named(name) = type_ else {
        return Some(true);
    };
    match project.resolve_type(class, name) {
        Lookup::Found(_) => Some(false),
        Lookup::Unknown => None,
        Lookup::NotFound => project.class_from(class, name).map(|_| true),
    }
}

/// The function a call's callee names, in `scope` of `class`: `F` (the
/// class's, or one it inherits) or `Obj.F` (of the class of `Obj`'s type).
fn called_function(
    project: &Project,
    class: ClassId,
    scope: crate::symbols::ScopeId,
    callee: &Operand,
) -> Option<Declaration> {
    match callee {
        Operand::Name(name) => match project
            .table(class)
            .lookup(scope, Namespace::Function, name)
        {
            Some(symbol) => Some(Declaration { class, symbol }),
            None => project.lookup(class, Namespace::Function, name).found(),
        },
        Operand::Member(base, name) => {
            let base = typing::type_of(project, class, scope, base)?;
            let TypeRef::Named(type_name) = &base.type_ else {
                return None;
            };
            if base.static_array {
                return None;
            }
            let owner = project.class_from(base.class, type_name)?;
            project.lookup(owner, Namespace::Function, name).found()
        }
        _ => None,
    }
}

/// Whether the call can't assign its argument at `argument`: the function is
/// known, and that argument isn't `out`. An argument past the last one isn't.
fn cannot_assign(
    project: &Project,
    class: ClassId,
    scope: crate::symbols::ScopeId,
    (callee, argument): &(Operand, usize),
) -> bool {
    let Some(function) = called_function(project, class, scope, callee) else {
        // `Pawn(X)`, `EColor(X)`: a cast to a type, when no function has that
        // name.
        return matches!(callee, Operand::Name(name)
            if project.lookup(class, Namespace::Function, name) == Lookup::NotFound
                && (project.class_from(class, name).is_some()
                    || project.resolve_type(class, name).found().is_some()));
    };
    let table = project.table(function.class);
    let function_scope = table
        .scope_of(project.symbol(function).span.start)
        .expect("a function has a scope");
    let out = table
        .scope(function_scope)
        .symbols()
        .iter()
        .filter_map(|&s| match &table.symbol(s).kind {
            SymbolKind::Argument { modifiers, .. } => {
                Some(modifiers.contains(&FunctionArgumentModifier::Out))
            }
            _ => None,
        })
        .nth(*argument);
    out != Some(true)
}

/// C019 for object locals and C020 for `bool` locals tested in conditions.
fn unassigned_object_locals(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let table = project.table(class);
    for read in table.unassigned_reads() {
        let local = table.symbol(read.local);
        let type_ = local.kind.type_().expect("a local has a type");
        let (lint, value) = if *type_ == TypeRef::Pod(PodType::Bool) {
            (Lint::UnassignedBoolCondition, "False")
        } else {
            (Lint::UnassignedObjectLocal, "None")
        };
        if (lint == Lint::UnassignedObjectLocal
            && is_object_type(project, class, type_) != Some(true))
            || (lint == Lint::UnassignedBoolCondition && !read.condition)
            || !read
                .calls
                .iter()
                .all(|call| cannot_assign(project, class, read.scope, call))
        {
            continue;
        }
        errors.push(ProgramError {
            message: format!(
                "`{}` is always `{}` here: nothing can have assigned it",
                local.name.as_str(),
                value
            ),
            span: read.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
        });
    }
}

/// Whether `name` is assigned to a delegate in the `defaultproperties` of
/// `class` or a class that extends it.
fn assigned_in_defaults(project: &Project, class: ClassId, name: &Identifier) -> bool {
    project
        .table(class)
        .default_value_names()
        .iter()
        .any(|n| n == name)
        || project
            .children(class)
            .iter()
            .any(|&child| assigned_in_defaults(project, child, name))
}

/// S020: an `out` argument the function never uses, in a function whose
/// signature is its own. One that overrides another or is overridden, an
/// event or a delegate, or a function assigned to a delegate (in code or in
/// `defaultproperties`) must keep the signature it has.
fn unused_out_arguments(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::UnassignedOutArgument;
    if !project.is_complete(class) {
        return;
    }
    let table = project.table(class);
    for (id, symbol) in table.iter() {
        let SymbolKind::Function {
            types,
            has_body: true,
            ..
        } = &symbol.kind
        else {
            continue;
        };
        let declaration = Declaration { class, symbol: id };
        if symbol.scope != crate::symbols::ScopeId::CLASS
            || table.function_is_stub(id)
            || assigned_in_defaults(project, class, &symbol.name)
            || types != &[FunctionTypeType::Function]
            || table
                .references_to(id)
                .any(|r| r.kind != ReferenceKind::Call)
            || project.overridden(declaration).is_some()
            || !project.overriders(declaration).is_empty()
        {
            continue;
        }
        let scope = table
            .scope_of(symbol.span.start)
            .expect("a function with a body has a scope");
        for &argument in table.scope(scope).symbols() {
            let SymbolKind::Argument { modifiers, .. } = &table.symbol(argument).kind else {
                continue;
            };
            if !modifiers.contains(&FunctionArgumentModifier::Out)
                || table.references_to(argument).next().is_some()
            {
                continue;
            }
            errors.push(ProgramError {
                message: format!(
                    "`{}` is an `out` argument, but `{}` never uses it",
                    table.symbol(argument).name.as_str(),
                    symbol.name.as_str()
                ),
                span: table.symbol(argument).span,
                severity: lint.severity(),
                lint: Some(lint),
                fix: None,
            });
        }
    }
}

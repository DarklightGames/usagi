//! The type of an expression, as far as a lint needs it: names, `Self`,
//! members, array elements and the results of calls, looked up through the
//! [`Project`]. It is not a type checker. What it can't work out (operators,
//! literals, anything it doesn't know) has no type, and a lint says nothing
//! about it.

use crate::ast::Identifier;
use crate::project::{ClassId, Declaration, Lookup, Project};
use crate::project_lint::in_within;
use crate::symbols::{Namespace, Operand, ScopeId, ScopeKind, SymbolKind, TypeRef};

/// The type of an expression.
#[derive(Debug, Clone, PartialEq)]
pub struct Typed {
    pub type_: TypeRef,
    /// A static array (`var int X[4]`): the type is its elements'.
    pub static_array: bool,
    /// The class the names in `type_` are written in, which may be a parent
    /// of the one the expression is in.
    pub class: ClassId,
}

/// The type of `operand`, in `scope` of `class`.
pub fn type_of(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    operand: &Operand,
) -> Option<Typed> {
    match operand {
        Operand::Name(name) => {
            let table = project.table(class);
            match table.lookup(scope, Namespace::Value, name) {
                Some(symbol) => typed(&table.symbol(symbol).kind, class),
                None => {
                    declared(project, project.lookup(class, Namespace::Value, name)).or_else(|| {
                        // A class's members are visible in a class that's
                        // `within` it.
                        let within = in_within(project, class, &[Namespace::Value], name);
                        declared(project, within)
                    })
                }
            }
        }
        Operand::This => Some(Typed {
            type_: TypeRef::Named(Identifier::new(project.name(class))),
            static_array: false,
            class,
        }),
        Operand::Super(from) => {
            let owner = match from {
                Some(from) => project.class_from(class, from)?,
                None => match project.parent(class) {
                    crate::project::Parent::Class(parent) => *parent,
                    _ => return None,
                },
            };
            Some(Typed {
                type_: TypeRef::Named(Identifier::new(project.name(owner))),
                static_array: false,
                class: owner,
            })
        }
        Operand::Member(base, name) => {
            let base = type_of(project, class, scope, base)?;
            member(project, &base, Namespace::Value, name)
        }
        Operand::Index(base) => element(type_of(project, class, scope, base)?),
        Operand::Call(callee, _) => match callee.as_ref() {
            Operand::Name(name) => {
                let function = project.lookup(class, Namespace::Function, name);
                match function {
                    Lookup::Found(_) => declared(project, function),
                    // `EColor(X)`, `Pawn(X)`: a cast to the type.
                    _ => named_type(project, class, name),
                }
            }
            Operand::Member(base, name) => {
                let base = type_of(project, class, scope, base)?;
                member(project, &base, Namespace::Function, name)
            }
            _ => None,
        },
        Operand::Cast(type_) => Some(Typed {
            type_: type_.clone(),
            static_array: false,
            class,
        }),
        Operand::Literal(_)
        | Operand::Unary { .. }
        | Operand::Binary(..)
        | Operand::Default(..)
        | Operand::Unknown => None,
    }
}

/// The type of an element of `base`, a static or dynamic array: `None` if
/// it isn't one.
pub fn element(base: Typed) -> Option<Typed> {
    match base.type_ {
        _ if base.static_array => Some(Typed {
            static_array: false,
            ..base
        }),
        TypeRef::Array(element) => Some(Typed {
            type_: *element,
            static_array: false,
            class: base.class,
        }),
        _ => None,
    }
}

/// The type of what a declaration declares, if it has one: a variable's, or
/// what a function returns.
fn declared(project: &Project, lookup: Lookup) -> Option<Typed> {
    let declaration = lookup.found()?;
    typed(&project.symbol(declaration).kind, declaration.class)
}

pub(crate) fn typed(kind: &SymbolKind, class: ClassId) -> Option<Typed> {
    let (type_, static_array) = match kind {
        SymbolKind::Function { return_type, .. } => (return_type.clone()?, false),
        // `array<int> X[2]` is a static array of `int`: UCC sets the size
        // after the `array`, which it forgets (`GetVarType`).
        _ => match (kind.type_()?, kind.array_size()) {
            (TypeRef::Array(element), Some(_)) => (element.as_ref().clone(), true),
            (type_, size) => (type_.clone(), size.is_some()),
        },
    };
    Some(Typed {
        type_,
        static_array,
        class,
    })
}

/// A type that is named, as the type of a cast to it.
fn named_type(project: &Project, class: ClassId, name: &Identifier) -> Option<Typed> {
    let known = project.class_from(class, name).is_some()
        || project.resolve_type(class, name).found().is_some();
    known.then(|| Typed {
        type_: TypeRef::Named(name.clone()),
        static_array: false,
        class,
    })
}

/// The type of `name`, a member (or a function) of the type of `base`: a
/// class's, or a struct's.
pub fn member(
    project: &Project,
    base: &Typed,
    namespace: Namespace,
    name: &Identifier,
) -> Option<Typed> {
    let declaration = member_declaration(project, base, namespace, name)?;
    typed(&project.symbol(declaration).kind, declaration.class)
}

/// The declaration of `name`, a member of the type of `base`, in
/// `namespace`: a class's, or a struct's member.
pub fn member_declaration(
    project: &Project,
    base: &Typed,
    namespace: Namespace,
    name: &Identifier,
) -> Option<Declaration> {
    if base.static_array {
        return None;
    }
    // A function of the class a `class<Foo>` is of (`Cls.static.F()`).
    if let TypeRef::Class(class_name) = &base.type_ {
        let class = project.class_from(base.class, class_name)?;
        return (namespace == Namespace::Function)
            .then(|| project.lookup(class, namespace, name).found())
            .flatten();
    }
    let TypeRef::Named(type_name) = &base.type_ else {
        return None;
    };
    if let Some(class) = project.class_from(base.class, type_name) {
        return project.lookup(class, namespace, name).found();
    }
    if namespace != Namespace::Value {
        return None;
    }
    let struct_ = project.resolve_type(base.class, type_name).found()?;
    if !matches!(project.symbol(struct_).kind, SymbolKind::Struct) {
        return None;
    }
    let table = project.table(struct_.class);
    let scope = table
        .scopes()
        .find(|(_, scope)| scope.kind == ScopeKind::Struct(struct_.symbol))
        .expect("a struct has a scope")
        .0;
    let symbol = *table
        .scope(scope)
        .declarations(Namespace::Value, name)
        .first()?;
    Some(Declaration {
        class: struct_.class,
        symbol,
    })
}

/// The enum a type is, if it is one.
pub fn enum_of(project: &Project, type_: &Typed) -> Option<Declaration> {
    if type_.static_array {
        return None;
    }
    let TypeRef::Named(name) = &type_.type_ else {
        return None;
    };
    let declaration = project.resolve_type(type_.class, name).found()?;
    matches!(project.symbol(declaration).kind, SymbolKind::Enum).then_some(declaration)
}

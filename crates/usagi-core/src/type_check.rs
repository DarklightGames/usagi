//! The types of values, and whether one fits where another is wanted, as
//! UCC decides it (`FPropertyBase::MatchesType`, `Editor/Src/UnScrCom.h`;
//! `GetConversion`, `ConversionCost` and `CompileExpr`,
//! `Editor/Src/UnScrCom.cpp`), for the type-checking lints.
//!
//! It works out a type only when it knows it for sure: a name it can't look
//! up, a class outside the project, an operator whose overloads it can't
//! find or tell apart, an array, a delegate. Anything else is `None`, and
//! the lints say nothing about it.

use std::fmt;

use usagi_runtime::{BaseType, conversion};

use crate::ast::{FunctionArgumentModifier, FunctionTypeType, Identifier, PodType};
use crate::project::{ClassId, Declaration, Project};
use crate::symbols::{
    ConstValue, LiteralValue, Namespace, Operand, ScopeId, SymbolKind, TypeRef, Wanted,
};
use crate::typing::{self, Typed};

/// A value's type, or a place's.
#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    /// `byte`, `int`, `bool`, `float`, `string` or `name`.
    Pod(PodType),
    Enum(Declaration),
    /// A struct; `Vector`, `Rotator` and `Range` too.
    Struct(Declaration),
    /// An object of a class.
    Object(ClassId),
    /// `class<C>`: a class that is `C` or extends it.
    Class(ClassId),
    /// The literal `None`, which fits any object.
    None,
    /// A dynamic array of elements of a type.
    Array(Box<Ty>),
    /// A static array (`var int X[4]`) of elements of a type. Its size isn't
    /// tracked: two static arrays are taken to be the same size.
    Fixed(Box<Ty>),
}

/// A value: its type and, if it's a constant number, its value.
#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    pub ty: Ty,
    pub constant: Option<f64>,
}

impl From<Ty> for Value {
    fn from(ty: Ty) -> Value {
        Value { ty, constant: None }
    }
}

impl Ty {
    fn base(&self, project: &Project) -> BaseType {
        match self {
            Ty::Pod(PodType::Byte) | Ty::Enum(_) => BaseType::Byte,
            Ty::Pod(PodType::Int) => BaseType::Int,
            Ty::Pod(PodType::Bool) => BaseType::Bool,
            Ty::Pod(PodType::Float) => BaseType::Float,
            Ty::Pod(PodType::String) => BaseType::String,
            Ty::Pod(PodType::Name) => BaseType::Name,
            Ty::Struct(declaration) => BaseType::of_struct(&project.symbol(*declaration).name),
            Ty::Object(_) | Ty::Class(_) | Ty::None => BaseType::Object,
            // Arrays take no conversion: callers see that first.
            Ty::Array(_) | Ty::Fixed(_) => BaseType::Object,
        }
    }

    /// An array's elements' type, or the type itself.
    fn innermost(&self) -> &Ty {
        match self {
            Ty::Array(element) | Ty::Fixed(element) => element.innermost(),
            other => other,
        }
    }

    fn is_array(&self) -> bool {
        matches!(self, Ty::Array(_) | Ty::Fixed(_))
    }

    /// The type as source writes it.
    pub fn display<'a>(&'a self, project: &'a Project) -> impl fmt::Display + 'a {
        Display { ty: self, project }
    }
}

struct Display<'a> {
    ty: &'a Ty,
    project: &'a Project,
}

impl fmt::Display for Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.ty {
            Ty::Pod(pod) => f.write_str(match pod {
                PodType::Byte => "byte",
                PodType::Int => "int",
                PodType::Bool => "bool",
                PodType::Float => "float",
                PodType::String => "string",
                PodType::Name => "name",
            }),
            Ty::Enum(declaration) | Ty::Struct(declaration) => {
                f.write_str(self.project.symbol(*declaration).name.as_str())
            }
            Ty::Object(class) => write!(f, "{}", self.project.name(*class)),
            Ty::Class(class) => write!(f, "class<{}>", self.project.name(*class)),
            Ty::None => write!(f, "None"),
            Ty::Array(element) => write!(f, "array<{}>", element.display(self.project)),
            Ty::Fixed(element) => write!(f, "{}[]", element.display(self.project)),
        }
    }
}

/// What a place wants of a value put in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wants {
    /// A `coerce` parameter: any conversion will do, not only automatic ones.
    pub coerce: bool,
    /// An `out` parameter: a variable of exactly the type.
    pub out: bool,
}

/// How a value fits a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// As it is, or as a value of a subclass (or a struct that extends the
    /// one wanted).
    Matches,
    /// Converted without a cast; `truncates` when it loses part of the value.
    Converted { truncates: bool },
    /// Not at all: UCC fails with "Type mismatch".
    Mismatch,
}

/// The type a declaration's `TypeRef` names, in `class`.
pub fn resolve(project: &Project, typed: &Typed) -> Option<Ty> {
    let ty = resolve_ref(project, typed.class, &typed.type_)?;
    Some(if typed.static_array {
        Ty::Fixed(Box::new(ty))
    } else {
        ty
    })
}

fn resolve_ref(project: &Project, class: ClassId, type_: &TypeRef) -> Option<Ty> {
    match type_ {
        TypeRef::Pod(pod) => Some(Ty::Pod(*pod)),
        TypeRef::Array(element) => {
            resolve_ref(project, class, element).map(|e| Ty::Array(Box::new(e)))
        }
        TypeRef::Class(name) => project.class_from(class, name).map(Ty::Class),
        // A class of that name hides a struct or enum (`FindObject` before
        // `FindField` in `GetVarType`, `Editor/Src/UnScrCom.cpp`).
        TypeRef::Named(name) => match project.class_from(class, name) {
            Some(named) => Some(Ty::Object(named)),
            // `class` alone is `class<Object>`: `Class` is declared in C++
            // alone, so no source has it.
            None if name.eq_ignore_ascii_case("class") => project
                .chain(class)
                .last()
                .filter(|&root| is_root(project, root))
                .map(Ty::Class),
            None => (project.resolve_type(class, name).found()).map(|d| user_type(project, d)),
        },
    }
}

/// The type of `declaration`, an enum or a struct (what a type's name can
/// be).
fn user_type(project: &Project, declaration: Declaration) -> Ty {
    match project.symbol(declaration).kind {
        SymbolKind::Enum => Ty::Enum(declaration),
        _ => Ty::Struct(declaration),
    }
}

/// The value `operand` is, in `scope` of `class`.
pub fn value_of(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    operand: &Operand,
) -> Option<Value> {
    match operand {
        Operand::Literal(literal) => literal_value(project, class, literal),
        Operand::Unary { .. } | Operand::Binary(..) => {
            let (kind, operator, operands) = operator_operands(project, class, scope, operand)?;
            if is_struct_comparison(operator, &operands) {
                return Some(Ty::Pod(PodType::Bool).into());
            }
            let constant = match (operand, operands[0].constant) {
                (Operand::Unary { operator, .. }, Some(c)) if operator == "-" => Some(-c),
                _ => None,
            };
            let ty = apply_operator(project, class, kind, operator, &operands)?;
            Some(Value { ty, constant })
        }
        Operand::Default(base, name) => {
            let owner = match base {
                None => class,
                Some(base) => match value_of(project, class, scope, base)?.ty {
                    Ty::Object(owner) | Ty::Class(owner) => owner,
                    _ => return None,
                },
            };
            let declaration = project.lookup(owner, Namespace::Value, name).found()?;
            let typed = typing::typed(&project.symbol(declaration).kind, declaration.class)?;
            specialize(project, Some(owner), name, resolve(project, &typed)?).map(Value::from)
        }
        Operand::Name(name) => {
            if let Some(constant) = constant(project, class, scope, name) {
                return constant;
            }
            variable(project, class, scope, operand, name, Some(class))
        }
        // The length of a dynamic array.
        Operand::Member(base, name)
            if name.eq_ignore_ascii_case("length")
                && is_dynamic_array(project, class, scope, base) =>
        {
            Some(Ty::Pod(PodType::Int).into())
        }
        Operand::Member(base, name) => {
            let subject = match value_of(project, class, scope, base).map(|v| v.ty) {
                Some(Ty::Object(subject)) => Some(subject),
                _ => None,
            };
            variable(project, class, scope, operand, name, subject)
        }
        Operand::Call(callee, arguments) => {
            let called = match callee.as_ref() {
                Operand::Name(name) | Operand::Member(_, name) => Some(name.as_str()),
                _ => None,
            };
            // `ArrayCount(X)`, an `int` unless something else has the name.
            if let Operand::Name(name) = callee.as_ref()
                && name.eq_ignore_ascii_case("arraycount")
                && project
                    .lookup(class, Namespace::Function, name)
                    .found()
                    .is_none()
            {
                return Some(Ty::Pod(PodType::Int).into());
            }
            // `Spawn` returns an object of the class it's given, and
            // `CreateDataObject` and `LoadDataObject` of their second
            // argument's (`CompileFunctionExpr`, `Editor/Src/UnScrCom.cpp`).
            let class_argument = match called {
                Some(name) if name.eq_ignore_ascii_case("spawn") => Some(0),
                Some(name)
                    if name.eq_ignore_ascii_case("createdataobject")
                        || name.eq_ignore_ascii_case("loaddataobject") =>
                {
                    Some(1)
                }
                _ => None,
            };
            if let Some(index) = class_argument {
                return match value_of(project, class, scope, arguments.get(index)?)?.ty {
                    Ty::Class(spawned) => Some(Ty::Object(spawned).into()),
                    _ => None,
                };
            }
            resolve(project, &typing::type_of(project, class, scope, operand)?).map(Value::from)
        }
        _ => resolve(project, &typing::type_of(project, class, scope, operand)?).map(Value::from),
    }
}

/// The type a place that wants `wanted` takes, in `class`: `None` if there's
/// no root class for `Object` and `class<Object>` (`Object` isn't in the
/// project).
pub fn wanted(project: &Project, class: ClassId, wanted: Wanted) -> Option<Ty> {
    let root = || {
        project
            .chain(class)
            .last()
            .filter(|&root| is_root(project, root))
    };
    match wanted {
        Wanted::Bool => Some(Ty::Pod(PodType::Bool)),
        Wanted::Int => Some(Ty::Pod(PodType::Int)),
        Wanted::String => Some(Ty::Pod(PodType::String)),
        Wanted::Name => Some(Ty::Pod(PodType::Name)),
        Wanted::Object => root().map(Ty::Object),
        Wanted::Class => root().map(Ty::Class),
    }
}

/// Whether `operand` is a dynamic array, which `Insert` and `Remove` work on.
pub fn is_dynamic_array(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    operand: &Operand,
) -> bool {
    matches!(
        typing::type_of(project, class, scope, operand),
        Some(Typed {
            type_: TypeRef::Array(_),
            static_array: false,
            ..
        })
    )
}

/// The operator `operand` applies, if it applies one, and the values of its
/// operands: `None` if it isn't an operator, or an operand's type isn't known.
fn operator_operands<'a>(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    operand: &'a Operand,
) -> Option<(FunctionTypeType, &'a str, Vec<Value>)> {
    match operand {
        Operand::Unary {
            operator,
            operand,
            post,
        } => {
            let kind = if *post {
                FunctionTypeType::PostOperator
            } else {
                FunctionTypeType::PreOperator
            };
            let inner = value_of(project, class, scope, operand)?;
            Some((kind, operator, vec![inner]))
        }
        Operand::Binary(lhs, operator, rhs) => {
            let lhs = value_of(project, class, scope, lhs)?;
            let rhs = value_of(project, class, scope, rhs)?;
            Some((FunctionTypeType::Operator, operator, vec![lhs, rhs]))
        }
        _ => None,
    }
}

/// `==` and `!=` compare structs of the same type, with no operator
/// declared for them.
fn is_struct_comparison(operator: &str, operands: &[Value]) -> bool {
    matches!(operator, "==" | "!=")
        && matches!(operands, [lhs, rhs] if matches!(lhs.ty, Ty::Struct(_)) && lhs.ty == rhs.ty)
}

/// What's wrong with the operator `operand` applies, if no overload takes
/// its operands (as far as their types are known): UCC fails with "Type
/// mismatch" (or "Left type is incompatible" for an `out` first operand).
/// Only that operator: an operand's own is looked at on its own.
pub fn operator_mismatch(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    operand: &Operand,
) -> Option<String> {
    let (kind, operator, operands) = operator_operands(project, class, scope, operand)?;
    if is_struct_comparison(operator, &operands) {
        return None;
    }
    match pick_operator(project, class, kind, operator, &operands) {
        Overload::NoneFits => {
            let types: Vec<String> = operands
                .iter()
                .map(|v| format!("`{}`", v.ty.display(project)))
                .collect();
            Some(format!("no `{operator}` takes a {}", types.join(" and a ")))
        }
        Overload::Picked(_) | Overload::Unknown => None,
    }
}

/// The value of a variable, `name` or `X.name`, read through an object of
/// `subject`: the class compiled for a name, `X`'s class for `X.name`.
fn variable(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    operand: &Operand,
    name: &Identifier,
    subject: Option<ClassId>,
) -> Option<Value> {
    let ty = resolve(project, &typing::type_of(project, class, scope, operand)?)?;
    specialize(project, subject, name, ty).map(Value::from)
}

/// `Object.Class` is a `class<>` of the class of the object it's read
/// through, and `Object.Outer` of the class that class is `within`
/// (`CompileVariableExpr`, `Editor/Src/UnScrCom.cpp`, which compiles a
/// member in its object's class). `None` if that class isn't known.
fn specialize(
    project: &Project,
    subject: Option<ClassId>,
    name: &Identifier,
    ty: Ty,
) -> Option<Ty> {
    match ty {
        Ty::Class(object) if name.eq_ignore_ascii_case("class") && is_root(project, object) => {
            subject.map(Ty::Class)
        }
        Ty::Object(object) if name.eq_ignore_ascii_case("outer") && is_root(project, object) => {
            let subject = subject?;
            let within = project.chain(subject).find_map(|c| {
                let within = project.table(c).class()?.within.as_ref()?;
                Some((c, within))
            });
            match within {
                Some((from, within)) => project.class_from(from, within).map(Ty::Object),
                None => Some(ty),
            }
        }
        _ => Some(ty),
    }
}

/// A `const` `name` names, if it's one: its value, if its type is known.
fn constant(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    name: &Identifier,
) -> Option<Option<Value>> {
    let table = project.table(class);
    let kind = match table.lookup(scope, Namespace::Value, name) {
        Some(symbol) => &table.symbol(symbol).kind,
        None => {
            &project
                .symbol(project.lookup(class, Namespace::Value, name).found()?)
                .kind
        }
    };
    let SymbolKind::Const { value } = kind else {
        return None;
    };
    Some(match *value {
        ConstValue::Integer(i) => Some(Value {
            ty: Ty::Pod(PodType::Int),
            constant: Some(i as f64),
        }),
        ConstValue::Float(f) => Some(Value {
            ty: Ty::Pod(PodType::Float),
            constant: Some(f64::from(f)),
        }),
        ConstValue::Other => None,
    })
}

fn literal_value(project: &Project, class: ClassId, literal: &LiteralValue) -> Option<Value> {
    let pod = |pod| Some(Value::from(Ty::Pod(pod)));
    match literal {
        LiteralValue::Int(i) => Some(Value {
            ty: Ty::Pod(PodType::Int),
            constant: Some(f64::from(*i)),
        }),
        LiteralValue::Float(f) => Some(Value {
            ty: Ty::Pod(PodType::Float),
            constant: Some(f64::from(*f)),
        }),
        LiteralValue::Bool => pod(PodType::Bool),
        LiteralValue::String => pod(PodType::String),
        LiteralValue::Name => pod(PodType::Name),
        LiteralValue::None => Some(Ty::None.into()),
        LiteralValue::Vector => builtin_struct(project, class, "Vector"),
        LiteralValue::Rotator => builtin_struct(project, class, "Rotator"),
        // An object's type is the class of the object UCC loads, which
        // may be a subclass of the one named (`SetConstObject`,
        // `Editor/Src/UnScrCom.h`): `Material'X'` may be a `Texture`.
        LiteralValue::Object(_) => None,
    }
}

/// `Vector` or `Rotator`, which `Object` declares, if it's found.
fn builtin_struct(project: &Project, class: ClassId, name: &str) -> Option<Value> {
    let declaration = project.resolve_type(class, name).found()?;
    Some(Ty::Struct(declaration).into())
}

/// A parameter of a function: its type and what it wants.
pub struct Parameter<'p> {
    pub name: &'p str,
    pub ty: Option<Ty>,
    pub wants: Wants,
}

/// `function`'s parameters, in order.
pub fn parameters(project: &Project, function: Declaration) -> Vec<Parameter<'_>> {
    let table = project.table(function.class);
    let scope =
        (table.scope_of(project.symbol(function).span.start)).expect("a function has a scope");
    (table.scope(scope).symbols().iter())
        .filter_map(|&s| {
            let symbol = table.symbol(s);
            let SymbolKind::Argument {
                type_,
                array_size,
                modifiers,
            } = &symbol.kind
            else {
                return None;
            };
            Some(Parameter {
                name: symbol.name.as_str(),
                ty: match (type_, array_size) {
                    // `array<int> X[2]` is a static array of `int`.
                    (TypeRef::Array(element), Some(_)) => {
                        resolve_ref(project, function.class, element)
                            .map(|ty| Ty::Fixed(Box::new(ty)))
                    }
                    (type_, Some(_)) => resolve_ref(project, function.class, type_)
                        .map(|ty| Ty::Fixed(Box::new(ty))),
                    (type_, None) => resolve_ref(project, function.class, type_),
                },
                wants: Wants {
                    coerce: modifiers.contains(&FunctionArgumentModifier::Coerce),
                    // A dynamic array's elements keep only some of the
                    // parameter's flags (`CPF_PropagateToArrayInner`), not
                    // `out`: what's matched is no l-value, and the elements
                    // generalize as in any other place.
                    out: modifiers.contains(&FunctionArgumentModifier::Out)
                        && !(matches!(type_, TypeRef::Array(_)) && array_size.is_none()),
                },
            })
        })
        .collect()
}

/// What a function returns, if it returns something of a known type.
pub fn return_type(project: &Project, function: Declaration) -> Option<Ty> {
    match &project.symbol(function).kind {
        SymbolKind::Function {
            return_type: Some(type_),
            ..
        } => resolve_ref(project, function.class, type_),
        _ => None,
    }
}

/// Whether `value` fits a place of type `place` (`CompileExpr`'s check of
/// its `RequiredType`).
pub fn fit(project: &Project, place: &Ty, value: &Ty, wants: Wants) -> Fit {
    if wants.out {
        // An l-value of exactly the type; a struct may extend it.
        let identity = !matches!(place.innermost(), Ty::Struct(_));
        return if matches(project, place, value, identity) {
            Fit::Matches
        } else {
            Fit::Mismatch
        };
    }
    if matches(project, place, value, false) {
        return Fit::Matches;
    }
    // Arrays can't be converted (`Array mismatch`).
    if place.is_array() || value.is_array() {
        return Fit::Mismatch;
    }
    if matches!(place, Ty::Enum(_) | Ty::Object(_) | Ty::Class(_)) {
        return Fit::Mismatch;
    }
    match conversion(place.base(project), value.base(project)) {
        Some(c) if c.automatic || wants.coerce => Fit::Converted {
            truncates: c.truncates,
        },
        _ => Fit::Mismatch,
    }
}

/// `MatchesType`: whether `value` is `place`'s type, or (unless `identity`)
/// one that generalizes to it.
fn matches(project: &Project, place: &Ty, value: &Ty, identity: bool) -> bool {
    match (place, value) {
        (Ty::Pod(a), Ty::Pod(b)) => a == b,
        (Ty::Pod(PodType::Byte), Ty::Enum(_)) => !identity,
        (Ty::Enum(a), Ty::Enum(b)) => a == b,
        (Ty::Struct(a), Ty::Struct(b)) if identity => a == b,
        (Ty::Struct(a), Ty::Struct(b)) => extends_struct(project, *b, *a),
        (Ty::Object(_) | Ty::Class(_), Ty::None) => !identity,
        (Ty::Object(a), Ty::Object(b)) if identity => a == b,
        (Ty::Object(a), Ty::Object(b)) => project.is_subclass(*b, *a),
        (Ty::Class(a), Ty::Class(b)) if identity => a == b,
        (Ty::Class(a), Ty::Class(b)) => project.is_subclass(*b, *a),
        // A class is an object of the class `Class`, which extends `Object`.
        (Ty::Object(a), Ty::Class(_)) => !identity && is_root(project, *a),
        // The same kind of array, of elements that match.
        (Ty::Array(a), Ty::Array(b)) | (Ty::Fixed(a), Ty::Fixed(b)) => {
            matches(project, a, b, identity)
        }
        _ => false,
    }
}

/// Whether `class` is the root class, `Object`.
fn is_root(project: &Project, class: ClassId) -> bool {
    matches!(project.parent(class), crate::project::Parent::Root)
        && project.name(class).eq_ignore_ascii_case("object")
}

/// Whether the struct `value` is `place` or extends it.
fn extends_struct(project: &Project, value: Declaration, place: Declaration) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut current = Some(value);
    while let Some(struct_) = current.filter(|s| seen.insert(*s)) {
        if struct_ == place {
            return true;
        }
        current = (project.table(struct_.class))
            .struct_parent(struct_.symbol)
            .and_then(|parent| project.resolve_type(struct_.class, parent).found());
    }
    false
}

/// The cost of putting `value` in `place` (`ConversionCost`): lower is
/// better, `None` if it can't be.
fn cost(project: &Project, place: &Ty, value: &Ty, wants: Wants) -> Option<u32> {
    if matches(project, place, value, true) {
        return Some(0);
    }
    if wants.out {
        return None;
    }
    if matches(project, place, value, false) {
        // The fewer classes between them, the better.
        let depth = match (place, value) {
            (Ty::Object(a) | Ty::Class(a), Ty::Object(b) | Ty::Class(b)) => {
                project.chain(*b).take_while(|c| c != a).count() as u32
            }
            _ => 0,
        };
        return Some(1 + depth);
    }
    if place.is_array() || value.is_array() {
        return None;
    }
    if matches!(place, Ty::Enum(_) | Ty::Object(_) | Ty::Class(_)) {
        return None;
    }
    let c = conversion(place.base(project), value.base(project))?;
    if !(c.automatic || wants.coerce) {
        return None;
    }
    Some(if c.truncates {
        104
    } else if matches!(value.base(project), BaseType::Int | BaseType::Byte)
        && place.base(project) == BaseType::Float
    {
        103
    } else {
        101
    })
}

/// The type of the operator `symbol` of `kind` applied to `operands`: what
/// the overload UCC picks returns. `None` if there's none, if two are as
/// good, or if one's types aren't known.
fn apply_operator(
    project: &Project,
    class: ClassId,
    kind: FunctionTypeType,
    symbol: &str,
    operands: &[Value],
) -> Option<Ty> {
    match pick_operator(project, class, kind, symbol, operands) {
        Overload::Picked(function) => return_type(project, function),
        Overload::NoneFits | Overload::Unknown => None,
    }
}

/// The overload of an operator UCC picks for some operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overload {
    /// The one whose worst conversion costs least.
    Picked(Declaration),
    /// None takes the operands: UCC fails ("Type mismatch", or "Left type
    /// is incompatible").
    NoneFits,
    /// It can't tell: a class in the chain, or a parameter's type, isn't
    /// known, or two are as good.
    Unknown,
}

/// The overload of the operator `symbol` of `kind` UCC picks for
/// `operands`, looking in `class` and the classes it extends.
pub fn pick_operator(
    project: &Project,
    class: ClassId,
    kind: FunctionTypeType,
    symbol: &str,
    operands: &[Value],
) -> Overload {
    let name = Identifier::new(symbol);
    let mut best: Option<(u32, Declaration)> = None;
    let mut tied = false;
    let mut complete = true;
    // Whether the project declares the operator at all, whatever it takes:
    // one that doesn't (a stub `Object`, say) has no table to check against.
    let mut declared = false;
    for c in project.chain(class) {
        let table = project.table(c);
        for &id in table
            .scope(ScopeId::CLASS)
            .declarations(Namespace::Function, &name)
        {
            let function = Declaration {
                class: c,
                symbol: id,
            };
            let parameters = parameters(project, function);
            let of_kind = matches!(
                &table.symbol(id).kind,
                SymbolKind::Function { types, .. } if types.contains(&kind)
            );
            declared |= of_kind;
            if !of_kind || parameters.len() != operands.len() {
                continue;
            }
            let mut worst = 0;
            for (parameter, operand) in parameters.iter().zip(operands) {
                let Some(ty) = &parameter.ty else {
                    // A parameter of a type it can't find: this overload
                    // might be the best.
                    complete = false;
                    worst = u32::MAX;
                    break;
                };
                worst =
                    worst.max(cost(project, ty, &operand.ty, parameter.wants).unwrap_or(u32::MAX));
            }
            if worst == u32::MAX {
                continue;
            }
            match best {
                Some((cost, _)) if worst > cost => {}
                Some((cost, _)) if worst == cost => tied = true,
                _ => {
                    best = Some((worst, function));
                    tied = false;
                }
            }
        }
    }
    match best {
        _ if !project.is_complete(class) || !complete || tied || !declared => Overload::Unknown,
        Some((_, function)) => Overload::Picked(function),
        None => Overload::NoneFits,
    }
}

/// Whether a constant fits the type a truncating conversion makes of it
/// (a byte, or an int) without losing anything: a whole number in its range.
pub fn constant_fits(project: &Project, place: &Ty, constant: f64) -> bool {
    let range = if place.base(project) == BaseType::Byte {
        0.0..=255.0
    } else {
        f64::from(i32::MIN)..=f64::from(i32::MAX)
    };
    constant.fract() == 0.0 && range.contains(&constant)
}

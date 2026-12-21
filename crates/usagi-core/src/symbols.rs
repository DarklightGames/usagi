//! The symbol table of one UnrealScript file: what it declares, in which
//! scopes, and where each declaration is referenced.
//!
//! The table covers a single class. A name it can't resolve, such as a
//! variable inherited from the parent class or a global enum value, is
//! unknown, not an error: no [`Reference`] is recorded for it. The class's
//! parent is recorded in [`ClassInfo`] so that a project-wide table can later
//! chain the tables of a class hierarchy.
//!
//! All spans are byte offsets into the file.

use crate::ast::*;
use crate::flow::{FlowProblem, UnassignedRead};
use std::collections::HashMap;

/// Identifies a [`Symbol`] in its [`SymbolTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolId(usize);

impl SymbolId {
    pub fn index(self) -> usize {
        self.0
    }
}

/// Identifies a [`Scope`] in its [`SymbolTable`]. The default is the class
/// scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct ScopeId(usize);

impl ScopeId {
    /// The scope of the class's own members.
    pub const CLASS: ScopeId = ScopeId(0);

    pub fn index(self) -> usize {
        self.0
    }
}

/// The kinds of names, which are looked up separately: a variable and a
/// function can have the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Namespace {
    /// Consts, variables, arguments, locals and enum values.
    Value,
    /// Functions, events, delegates and operators.
    Function,
    /// Structs and enums.
    Type,
    State,
    /// State code labels.
    Label,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Public,
    Protected,
    Private,
}

/// An owned summary of a declared [`Type`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRef {
    Pod(PodType),
    Array(Box<TypeRef>),
    /// `class<Name>`.
    Class(Identifier),
    /// A struct, enum or class.
    Named(Identifier),
}

impl From<&Type> for TypeRef {
    fn from(type_: &Type) -> Self {
        match type_ {
            Type::Pod(pod) => TypeRef::Pod(*pod),
            Type::Array(inner) => TypeRef::Array(Box::new(inner.as_ref().into())),
            Type::Class(name) => TypeRef::Class(name.data.clone()),
            Type::Struct(s) => TypeRef::Named(s.name.data.clone()),
            Type::Enum(e) => TypeRef::Named(e.name.data.clone()),
            Type::Identifier(name) => TypeRef::Named(name.data.clone()),
        }
    }
}

/// The value of a `const`.
#[derive(Debug, Clone, PartialEq)]
pub enum ConstValue {
    Integer(i64),
    Float(f32),
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SymbolKind {
    Const {
        value: ConstValue,
    },
    Variable {
        type_: TypeRef,
        /// The size of a static array, if known.
        array_size: Option<i64>,
        /// The const a static array's size names, if the file doesn't
        /// declare it (a parent may).
        size_const: Option<Identifier>,
        modifiers: Vec<VarModifier>,
        /// Its category as declared: `var(Category)`, or empty for `var()`;
        /// `None` if it has none.
        category: Option<String>,
    },
    Argument {
        type_: TypeRef,
        array_size: Option<i64>,
        modifiers: Vec<FunctionArgumentModifier>,
    },
    Local {
        type_: TypeRef,
        array_size: Option<i64>,
    },
    Enum,
    EnumValue {
        /// The enum the value belongs to.
        enum_: SymbolId,
        index: usize,
    },
    Struct,
    StructMember {
        type_: TypeRef,
        array_size: Option<i64>,
    },
    Function {
        types: Vec<FunctionTypeType>,
        modifiers: Vec<FunctionModifierType>,
        has_body: bool,
        /// What it returns, if anything.
        return_type: Option<TypeRef>,
    },
    State {
        /// The state it `extends`, if any.
        extends: Option<Identifier>,
    },
    Label,
}

impl SymbolKind {
    pub fn namespace(&self) -> Namespace {
        match self {
            SymbolKind::Const { .. }
            | SymbolKind::Variable { .. }
            | SymbolKind::Argument { .. }
            | SymbolKind::Local { .. }
            | SymbolKind::EnumValue { .. }
            | SymbolKind::StructMember { .. } => Namespace::Value,
            SymbolKind::Function { .. } => Namespace::Function,
            SymbolKind::Enum | SymbolKind::Struct => Namespace::Type,
            SymbolKind::State { .. } => Namespace::State,
            SymbolKind::Label => Namespace::Label,
        }
    }

    /// The declared type of a variable, argument, local or struct member.
    pub fn type_(&self) -> Option<&TypeRef> {
        match self {
            SymbolKind::Variable { type_, .. }
            | SymbolKind::Argument { type_, .. }
            | SymbolKind::Local { type_, .. }
            | SymbolKind::StructMember { type_, .. } => Some(type_),
            _ => None,
        }
    }

    /// The size of a static array variable, argument, local or struct member.
    pub fn array_size(&self) -> Option<i64> {
        match self {
            SymbolKind::Variable { array_size, .. }
            | SymbolKind::Argument { array_size, .. }
            | SymbolKind::Local { array_size, .. }
            | SymbolKind::StructMember { array_size, .. } => *array_size,
            _ => None,
        }
    }

    /// The state a state `extends`, if it extends one.
    pub fn extends(&self) -> Option<&Identifier> {
        match self {
            SymbolKind::State { extends } => extends.as_ref(),
            _ => None,
        }
    }
}

/// A declaration.
#[derive(Debug, Clone)]
pub struct Symbol {
    /// The name, as written in the declaration.
    pub name: Identifier,
    /// The span of the name in the declaration.
    pub span: AstSpan,
    pub kind: SymbolKind,
    /// The scope the symbol is declared in.
    pub scope: ScopeId,
    pub access: Access,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// The class's members.
    Class,
    /// A state's functions, consts and labels.
    State(SymbolId),
    /// A function's arguments, locals and consts.
    Function(SymbolId),
    /// A struct's members.
    Struct(SymbolId),
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub kind: ScopeKind,
    /// The enclosing scope, whose names are visible in this one.
    pub parent: Option<ScopeId>,
    names: HashMap<(Namespace, Identifier), Vec<SymbolId>>,
    /// The symbols declared in this scope, in order.
    symbols: Vec<SymbolId>,
}

impl Scope {
    /// The symbols declared in this scope, in declaration order.
    pub fn symbols(&self) -> &[SymbolId] {
        &self.symbols
    }

    /// Every declaration of `name` in this scope (more than one is a
    /// duplicate declaration).
    pub fn declarations(&self, namespace: Namespace, name: &Identifier) -> &[SymbolId] {
        self.names
            .get(&(namespace, name.clone()))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Names declared more than once in this scope.
    pub fn duplicates(&self) -> impl Iterator<Item = &[SymbolId]> {
        self.names
            .values()
            .filter(|ids| ids.len() > 1)
            .map(|ids| ids.as_slice())
    }
}

/// How a [`Reference`] uses its symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceKind {
    /// Its value is used, or may be: this includes passing it as an argument
    /// (which may be an `out` argument), `X.Y = ...` and `X[0] = ...`.
    Read,
    /// It's assigned (`X = ...`, `X += ...`) or stepped (`X++;`) without its
    /// value being used.
    Write,
    /// It's called.
    Call,
    /// It's assigned a default value in `defaultproperties`, or (a function)
    /// is that value, assigned to a delegate.
    DefaultProperty,
    /// It's listed in the replication block.
    Replication,
    /// It's named without being used as a value: a `goto` label, a state's
    /// `extends` or `ignores`.
    Name,
}

/// A use of a declared name.
#[derive(Debug, Clone)]
pub struct Reference {
    pub symbol: SymbolId,
    pub span: AstSpan,
    /// The name as written here (which may differ in case from the
    /// declaration).
    pub text: String,
    pub kind: ReferenceKind,
    /// The scope it's in: a function's or a state's for a name in code, the
    /// class's elsewhere (`defaultproperties`, the replication block).
    pub scope: ScopeId,
    /// Whether it's used on an object: false for `Default.X` (and
    /// `Self.Default.X`) and `Static.F()`, which use the class's default
    /// value or function.
    pub instance: bool,
}

/// A name in code whose value may be changed through a part of it, or by a
/// call, though its use is recorded as a read
/// ([`ReferenceKind::Read`]): the `X` of `X.Y = ...`, `X[0] = ...` and
/// `X++` inside an expression, or of `X`, `X.Y` and `X[0]` given to a call.
/// Every name along the way counts: `A.B` in `A.B.C = 1`, as a struct's
/// member is part of it (an object's isn't, but which it is isn't known
/// here).
#[derive(Debug, Clone)]
pub struct Change {
    /// The span of the name, as its use records it.
    pub span: AstSpan,
    /// The call it's given to, if that's how it may change: only if the
    /// argument is `out`.
    pub call: Option<ChangeByCall>,
}

/// A call a [`Change`]'s name is given to, as an argument.
#[derive(Debug, Clone)]
pub struct ChangeByCall {
    /// The scope the call is in, to look the callee's name up in.
    pub scope: ScopeId,
    /// The function called (a name or a member, `Obj.F`).
    pub callee: Operand,
    /// Which argument, from 0.
    pub index: usize,
}

/// What an expression is, as far as the file can tell, for finding its type
/// once the names in it can be looked up in other classes (see
/// [`crate::typing`]). It keeps names, not what they refer to: a variable the
/// file doesn't declare may be a parent's.
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// A name: a local, an argument, a variable (of the class or a parent), or
    /// an enum value.
    Name(Identifier),
    /// `Self`.
    This,
    /// `Super` (`None`, the parent class) or `Super(Class)`: the class whose
    /// version of a function a call runs.
    Super(Option<Identifier>),
    /// `operand.name`.
    Member(Box<Operand>, Identifier),
    /// `operand[...]`.
    Index(Box<Operand>),
    /// A call of the function `operand` names, or a cast to the type it
    /// names, with its arguments ([`Operand::Unknown`] for one left out).
    Call(Box<Operand>, Vec<Operand>),
    /// A value whose type the expression says: a cast to a type that isn't
    /// a name, such as `byte(X)`, or a class literal, `class'Foo'`, which is
    /// a `class<Foo>`.
    Cast(TypeRef),
    /// A literal (but `class'...'`, which is a [`Operand::Cast`]).
    Literal(LiteralValue),
    /// An operator applied to one operand: `-X`, `!B`, `X++`.
    Unary {
        operator: String,
        operand: Box<Operand>,
        /// It comes after the operand (`X++`).
        post: bool,
    },
    /// An operator between two operands: `A + B`.
    Binary(Box<Operand>, String, Box<Operand>),
    /// `default.X`, or `Obj.default.X` (`None` for the class's own).
    Default(Option<Box<Operand>>, Identifier),
    /// Anything else, which has no type here.
    Unknown,
}

/// A literal's value, as far as its type needs it.
#[derive(Debug, Clone, PartialEq)]
pub enum LiteralValue {
    Int(i32),
    Float(f32),
    Bool,
    String,
    Name,
    None,
    Vector,
    Rotator,
    /// `Texture'Pkg.Name'`: an object of the class named.
    Object(Identifier),
}

impl Operand {
    fn arguments(arguments: &AstNode<ExpressionList>) -> Vec<Operand> {
        (arguments.expressions.iter())
            .map(|argument| {
                argument
                    .as_ref()
                    .map_or(Operand::Unknown, |a| Operand::of(&a.data))
            })
            .collect()
    }

    pub(crate) fn of(expression: &Expression) -> Operand {
        match expression {
            Expression::Identifier(name) if name.eq_ignore_ascii_case("self") => Operand::This,
            Expression::Identifier(name) if name.eq_ignore_ascii_case("super") => {
                Operand::Super(None)
            }
            Expression::Call { operand, arguments }
                if matches!(&operand.data, Expression::Identifier(n) if n.eq_ignore_ascii_case("super"))
                    && let [Some(argument)] = arguments.expressions.as_slice()
                    && let Expression::Identifier(class) = &argument.data =>
            {
                Operand::Super(Some(class.data.clone()))
            }
            Expression::Identifier(name) => Operand::Name(name.data.clone()),
            Expression::ParentheticalExpression(inner) => Operand::of(&inner.data),
            Expression::MemberAccess { operand, target } => {
                Operand::Member(Box::new(Operand::of(&operand.data)), target.data.clone())
            }
            Expression::ArrayAccess { operand, .. } => {
                Operand::Index(Box::new(Operand::of(&operand.data)))
            }
            Expression::Call { operand, arguments } => Operand::Call(
                Box::new(Operand::of(&operand.data)),
                Operand::arguments(arguments),
            ),
            Expression::GlobalCall { name, arguments } => Operand::Call(
                Box::new(Operand::Name(name.data.clone())),
                Operand::arguments(arguments),
            ),
            Expression::Cast { type_, .. } => Operand::Cast(type_.into()),
            Expression::Literal(literal) => match &literal.data {
                Literal::Object { type_, reference } if type_.eq_ignore_ascii_case("class") => {
                    let name = reference.trim_matches(['\'', '"']);
                    Operand::Cast(TypeRef::Class(Identifier::new(name)))
                }
                Literal::Object { type_, .. } => {
                    Operand::Literal(LiteralValue::Object(type_.data.clone()))
                }
                Literal::None => Operand::Literal(LiteralValue::None),
                Literal::Numeric(n) => Operand::Literal(match n.data {
                    NumericLiteral::Integer(i) => LiteralValue::Int(i),
                    NumericLiteral::Float(f) => LiteralValue::Float(f),
                }),
                Literal::Boolean(_) => Operand::Literal(LiteralValue::Bool),
                Literal::String(_) => Operand::Literal(LiteralValue::String),
                Literal::Name(_) => Operand::Literal(LiteralValue::Name),
                Literal::Vector(_) => Operand::Literal(LiteralValue::Vector),
                Literal::Rotator(_) => Operand::Literal(LiteralValue::Rotator),
            },
            Expression::MonadicPreExpression { operand, verb }
            | Expression::MonadicPostExpression { operand, verb } => Operand::Unary {
                operator: verb.to_string(),
                operand: Box::new(Operand::of(&operand.data)),
                post: matches!(expression, Expression::MonadicPostExpression { .. }),
            },
            Expression::DyadicExpression { lhs, verb, rhs } if *verb != DyadicVerb::Assign => {
                Operand::Binary(
                    Box::new(Operand::of(&lhs.data)),
                    verb.to_string(),
                    Box::new(Operand::of(&rhs.data)),
                )
            }
            // `Class'Foo'.static.F`, `Obj.static.F`: a function of the class
            // the operand is of, looked up as a member.
            Expression::StaticAccess { operand, target } => match operand {
                Some(operand) => {
                    Operand::Member(Box::new(Operand::of(&operand.data)), target.data.clone())
                }
                None => Operand::Name(target.data.clone()),
            },
            Expression::DefaultAccess { operand, target } => Operand::Default(
                (operand.as_ref())
                    .filter(|o| !is_self(o))
                    .map(|o| Box::new(Operand::of(&o.data))),
                target.data.clone(),
            ),
            _ => Operand::Unknown,
        }
    }
}

/// A `switch` statement, with what's needed to tell whether it handles every
/// value of an enum.
#[derive(Debug, Clone)]
pub struct SwitchRecord {
    /// From the start of `switch` to the end of its subject.
    pub span: AstSpan,
    /// The scope the subject is in, to look names up in.
    pub scope: ScopeId,
    pub subject: Operand,
    /// The expression of each `case`.
    pub labels: Vec<Operand>,
    pub has_default: bool,
}

/// A call of a function by name or as a member (`F(...)`, `Obj.F(...)`),
/// with its arguments.
#[derive(Debug, Clone)]
pub struct Call {
    /// The whole call, from the callee to the closing parenthesis.
    pub span: AstSpan,
    /// The scope the call is in, to look the callee's name up in.
    pub scope: ScopeId,
    /// The function called (a name or a member, `Obj.F`).
    pub callee: Operand,
    /// Each argument's span and, if it's a bare name, the name; `None` for
    /// one left out (`F(A,,C)`).
    pub arguments: Vec<Option<(AstSpan, Option<Identifier>)>>,
    /// Each argument's value, for its type ([`Operand::Unknown`] for one
    /// left out).
    pub values: Vec<Operand>,
}

/// Where a value is put that has a type it must fit: an assignment's
/// right-hand side, what a function returns, a condition or an index.
#[derive(Debug, Clone)]
pub struct TypedValue {
    /// The value's span.
    pub span: AstSpan,
    /// The scope it's in, to look names up in.
    pub scope: ScopeId,
    pub value: Operand,
    pub target: Target,
}

/// What a [`TypedValue`] is put in.
#[derive(Debug, Clone)]
pub enum Target {
    /// `Target = value`.
    Assignment(Operand),
    /// `return value;` in this function.
    Return(SymbolId),
    /// `Target op= value`: `+=`, `-=`, `*=`, `/=`, `$=` or `@=`, an operator
    /// whose first operand is `out`.
    Compound { target: Operand, operator: String },
    /// A place that wants a type of its own: a condition, an index, an
    /// argument of `new`. `what` says which, as "the condition of `if`".
    Wants { what: String, wanted: Wanted },
    /// A `case` label, which is of the `switch` subject's type.
    Case { subject: Operand },
    /// An argument of `Insert` or `Remove`, an `int`, if `receiver` is a
    /// dynamic array.
    ArrayMethod { receiver: Operand, what: String },
    /// The argument of `ArrayCount`, which must be a static array.
    StaticArray,
}

/// The type a [`Target::Wants`] wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Bool,
    Int,
    String,
    Name,
    /// An object of any class (`Object`).
    Object,
    /// A class of any class (`class<Object>`).
    Class,
}

/// An operator applied to its operands, `A + B` or `-A` (not an assignment,
/// which is a [`TypedValue`]): some overload has to take their types.
#[derive(Debug, Clone)]
pub struct OperatorUse {
    /// The whole expression.
    pub span: AstSpan,
    /// The scope it's in, to look names up in.
    pub scope: ScopeId,
    /// An [`Operand::Unary`] or [`Operand::Binary`].
    pub operand: Operand,
}

/// A `default.X` (or `Obj.default.X`, or an element or member of it) given as an
/// argument of a call.
#[derive(Debug, Clone)]
pub struct DefaultArgument {
    /// The argument's span.
    pub span: AstSpan,
    /// The scope the call is in, to look the callee's name up in.
    pub scope: ScopeId,
    /// The function called (a name or a member, `Obj.F`).
    pub callee: Operand,
    /// The argument's position, from 0.
    pub index: usize,
}

/// About the class a file declares.
#[derive(Debug, Clone)]
pub struct ClassInfo {
    pub name: Identifier,
    /// The span of the class's name.
    pub span: AstSpan,
    pub parent: Option<Identifier>,
    /// The class it's `within`, if it says.
    pub within: Option<Identifier>,
    /// Whether the class is `native` or `intrinsic`, so that native code may
    /// use its members.
    pub is_native: bool,
}

/// The declarations and references of one file. See the module docs.
#[derive(Debug, Clone)]
pub struct SymbolTable {
    class: Option<ClassInfo>,
    symbols: Vec<Symbol>,
    scopes: Vec<Scope>,
    /// Sorted by start.
    references: Vec<Reference>,
    /// Indices into `references`, per symbol.
    references_by_symbol: Vec<Vec<usize>>,
    /// The scope of each function and state, by the start of its name.
    scopes_by_declaration: HashMap<usize, ScopeId>,
    /// The properties `defaultproperties` assigns that the class doesn't
    /// declare, which a parent class may.
    unresolved_defaults: Vec<UnresolvedName>,
    /// The names used in function bodies and states that the file doesn't
    /// declare, which a parent class may.
    unresolved_uses: Vec<UnresolvedUse>,
    /// The members used in code of anything but `Self`.
    member_uses: Vec<MemberUse>,
    /// The names in code whose value may change through a part of them, or
    /// by a call.
    changes: Vec<Change>,
    /// The span of each function's and const's whole declaration (see
    /// [`SymbolTable::declaration_span`]).
    declaration_spans: HashMap<SymbolId, AstSpan>,
    /// The names in states' `ignores` lists, which the class may inherit.
    ignored_functions: Vec<Identifier>,
    /// Where each function first uses a variable or non-static function that
    /// the file declares.
    instance_uses: HashMap<ScopeId, AstSpan>,
    switches: Vec<SwitchRecord>,
    default_arguments: Vec<DefaultArgument>,
    calls: Vec<Call>,
    typed_values: Vec<TypedValue>,
    operator_uses: Vec<OperatorUse>,
    unassigned_reads: Vec<UnassignedRead>,
    flow_problems: Vec<FlowProblem>,
    default_value_names: Vec<Identifier>,
    /// The names assigned in the `Begin Object` blocks of `defaultproperties`,
    /// at any depth: properties of the objects' classes, not of this one.
    object_defaults: Vec<Identifier>,
    /// The names assigned inside other values in `defaultproperties`.
    default_members: Vec<DefaultMember>,
    /// The names of types, classes and the like written in declarations
    /// and literals.
    written: Vec<WrittenName>,
    /// The objects written by their paths, in code and in
    /// `defaultproperties`.
    object_references: Vec<ObjectReference>,
    /// The functions `defaultproperties` assigns (to delegates) that the
    /// class doesn't declare, which a parent class may.
    unresolved_default_functions: Vec<UnresolvedName>,
    /// The functions whose body does nothing, or only returns a literal.
    stubs: std::collections::HashSet<SymbolId>,
    /// The structs that extend another, and the one each extends.
    struct_parents: HashMap<SymbolId, Identifier>,
    /// The text of the `defaultproperties` block, between its braces, and
    /// where it starts in the file.
    default_properties: Option<(usize, String)>,
    /// Whether [`SymbolTable::trim`] dropped what only the class's own
    /// checks and a rename read.
    trimmed: bool,
}

/// A name that a file uses but doesn't declare.
#[derive(Debug, Clone)]
pub struct UnresolvedName {
    pub name: Identifier,
    pub span: AstSpan,
}

/// A name used in code that the file doesn't declare (and so may be inherited
/// or declared in another class).
#[derive(Debug, Clone)]
pub struct UnresolvedUse {
    pub name: Identifier,
    pub span: AstSpan,
    /// The scope it's used in: a function's or a state's.
    pub scope: ScopeId,
    /// The namespaces it could be found in, in order.
    pub namespaces: Vec<Namespace>,
    /// How it's used: `Read`, `Write` or `Call`.
    pub kind: ReferenceKind,
    /// Whether it needs an object: false for `Default.X` and `Static.F()`,
    /// which a `static` function may use.
    pub instance: bool,
}

/// A step from a property of `defaultproperties` to a value inside it.
#[derive(Debug, Clone, PartialEq)]
pub enum DefaultStep {
    /// A member of a struct.
    Member(Identifier),
    /// An element of an array.
    Index,
}

/// A name `defaultproperties` assigns inside another value: a member of a
/// struct (`Hurt=(Depth=3)`), or a property of the class of a `Begin Object`
/// block's object.
#[derive(Debug, Clone)]
pub struct DefaultMember {
    /// The class the object is of, for a name in a `Begin Object` block; the
    /// file's class otherwise.
    pub class: Option<Identifier>,
    /// The way down from a property of the class to the struct the name is a
    /// member of; empty for a property of an object's class.
    pub path: Vec<DefaultStep>,
    pub name: Identifier,
    pub span: AstSpan,
}

impl DefaultMember {
    /// The first `steps` steps of the path, as an operand: what the value
    /// the name is assigned in is.
    pub fn operand(&self, steps: usize) -> Option<Operand> {
        let mut steps = self.path[..steps].iter();
        let Some(DefaultStep::Member(first)) = steps.next() else {
            return None;
        };
        Some(
            steps.fold(Operand::Name(first.clone()), |operand, step| match step {
                DefaultStep::Member(name) => Operand::Member(Box::new(operand), name.clone()),
                DefaultStep::Index => Operand::Index(Box::new(operand)),
            }),
        )
    }
}

/// What a name written in a declaration, or in a literal, is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameRole {
    /// A type: a class, or a struct or enum (`Name`, `Class.Name`).
    Type,
    /// The class in `class<Name>`.
    ClassLimit,
    /// The class a class `extends`.
    Parent,
    /// The class a class is `within`.
    Within,
    /// A class named in `dependson(...)`.
    DependsOn,
    /// The struct a struct `extends`.
    StructParent,
    /// The state a state `extends`.
    StateParent,
    /// A function in a state's `ignores` list.
    Ignores,
    /// The class in an object literal's `Class'...'`, or a `Begin Object`
    /// block's `Class=`.
    ObjectClass,
    /// The class a class literal, `class'Name'` or `class'Package.Name'`,
    /// names by its path.
    ClassPath,
}

/// An object written by its path, `Class'Package.Group.Name'`, in code or
/// in `defaultproperties`.
#[derive(Debug, Clone)]
pub struct ObjectReference {
    /// The class, as written: `SoundGroup`.
    pub class: String,
    /// The path, as written: `Package.Group.Name`.
    pub path: String,
    /// The span of the path, between the quotes.
    pub span: AstSpan,
}

/// A name written in a declaration or a literal, with where.
#[derive(Debug, Clone)]
pub struct WrittenName {
    /// As written: a name, `Class.Name` or `Package.Class`.
    pub name: Identifier,
    /// The span of the whole name.
    pub span: AstSpan,
    pub role: NameRole,
}

impl WrittenName {
    /// The parts of the name, split at its dots, each with its span.
    pub fn parts(&self) -> Vec<(&str, AstSpan)> {
        let mut start = self.span.start;
        (self.name.as_str().split('.'))
            .map(|part| {
                let span = AstSpan {
                    start,
                    end: start + part.len(),
                    line: self.span.line,
                };
                start += part.len() + 1;
                (part, span)
            })
            .collect()
    }
}

/// What a [`MemberUse`] is a member of.
#[derive(Debug, Clone, PartialEq)]
pub enum MemberOf {
    /// `Operand.Name`: of the object (or struct) the operand is.
    Object(Operand),
    /// `Operand.static.Name`: a function of the class of the object, or of
    /// the class, the operand is.
    Static(Operand),
    /// `Operand.default.Name`: a default value of the class of the object, or
    /// of the class, the operand is.
    Default(Operand),
    /// `Super.Name` (`None`) or `Super(Class).Name`: the version of the
    /// class's parent, or of `Class`.
    Super(Option<Identifier>),
}

/// A member of something other than `Self` used in code, such as a call of
/// another object's function (`Other.F()`, `Class'Foo'.static.F()`,
/// `Super.F()`). The file can't tell which declaration it is: that needs the
/// type of what it's a member of (see [`crate::typing`]).
#[derive(Debug, Clone)]
pub struct MemberUse {
    pub name: Identifier,
    /// The span of the member's name.
    pub span: AstSpan,
    /// The scope it's used in: a function's or a state's.
    pub scope: ScopeId,
    pub of: MemberOf,
    /// How it's used: `Read`, `Write` or `Call`.
    pub kind: ReferenceKind,
}

impl SymbolTable {
    /// Builds the symbol table of `program`.
    pub fn build(program: &Program) -> SymbolTable {
        let mut table = SymbolTable {
            class: None,
            symbols: Vec::new(),
            scopes: Vec::new(),
            references: Vec::new(),
            references_by_symbol: Vec::new(),
            scopes_by_declaration: HashMap::new(),
            unresolved_defaults: Vec::new(),
            unresolved_uses: Vec::new(),
            member_uses: Vec::new(),
            changes: Vec::new(),
            declaration_spans: HashMap::new(),
            ignored_functions: Vec::new(),
            instance_uses: HashMap::new(),
            switches: Vec::new(),
            default_arguments: Vec::new(),
            calls: Vec::new(),
            typed_values: Vec::new(),
            operator_uses: Vec::new(),
            unassigned_reads: Vec::new(),
            flow_problems: Vec::new(),
            default_value_names: Vec::new(),
            object_defaults: Vec::new(),
            default_members: Vec::new(),
            written: Vec::new(),
            object_references: Vec::new(),
            unresolved_default_functions: Vec::new(),
            stubs: std::collections::HashSet::new(),
            struct_parents: HashMap::new(),
            default_properties: None,
            trimmed: false,
        };
        table.add_scope(ScopeKind::Class, None);
        table.declare_program(program);
        Resolver {
            table: &mut table,
            scope: ScopeId::CLASS,
        }
        .program(program);
        table.finish();
        table
    }

    pub fn class(&self) -> Option<&ClassInfo> {
        self.class.as_ref()
    }

    pub fn symbols(&self) -> &[Symbol] {
        &self.symbols
    }

    pub fn symbol(&self, id: SymbolId) -> &Symbol {
        &self.symbols[id.0]
    }

    /// Every symbol with its id, in declaration order.
    pub fn iter(&self) -> impl Iterator<Item = (SymbolId, &Symbol)> {
        self.symbols
            .iter()
            .enumerate()
            .map(|(i, s)| (SymbolId(i), s))
    }

    pub fn scopes(&self) -> impl Iterator<Item = (ScopeId, &Scope)> {
        self.scopes.iter().enumerate().map(|(i, s)| (ScopeId(i), s))
    }

    pub fn scope(&self, id: ScopeId) -> &Scope {
        &self.scopes[id.0]
    }

    /// Whether `id` is the scope of a `static` function.
    pub fn is_static_function_scope(&self, id: ScopeId) -> bool {
        match self.scope(id).kind {
            ScopeKind::Function(f) => matches!(
                &self.symbol(f).kind,
                SymbolKind::Function { modifiers, .. }
                    if modifiers.contains(&FunctionModifierType::Static)
            ),
            _ => false,
        }
    }

    /// The scope of the function or state whose name starts at `offset`.
    pub fn scope_of(&self, offset: usize) -> Option<ScopeId> {
        self.scopes_by_declaration.get(&offset).copied()
    }

    /// The nearest scope, starting at `scope`, that is a state's or the
    /// class's: where `Self.X` is looked up.
    /// The function whose scope `scope` is, or is in, if any.
    pub fn function_of(&self, mut scope: ScopeId) -> Option<SymbolId> {
        loop {
            let s = self.scope(scope);
            match s.kind {
                ScopeKind::Function(function) => return Some(function),
                _ => scope = s.parent?,
            }
        }
    }

    pub fn object_scope(&self, mut scope: ScopeId) -> ScopeId {
        loop {
            let s = self.scope(scope);
            match (s.kind, s.parent) {
                (ScopeKind::Class | ScopeKind::State(_), _) | (_, None) => return scope,
                (_, Some(parent)) => scope = parent,
            }
        }
    }

    /// Looks `name` up in `scope` and the scopes that enclose it.
    pub fn lookup(
        &self,
        scope: ScopeId,
        namespace: Namespace,
        name: &Identifier,
    ) -> Option<SymbolId> {
        let mut scope = Some(scope);
        while let Some(id) = scope {
            let s = self.scope(id);
            if let Some(&first) = s.declarations(namespace, name).first() {
                return Some(first);
            }
            scope = s.parent;
        }
        None
    }

    /// The properties assigned in `defaultproperties` that the class doesn't
    /// declare, in order. A parent class may declare them.
    pub fn unresolved_default_properties(&self) -> &[UnresolvedName] {
        &self.unresolved_defaults
    }

    /// The names used in code that the file doesn't declare, in order. A
    /// parent class may declare them.
    pub fn unresolved_uses(&self) -> &[UnresolvedUse] {
        &self.unresolved_uses
    }

    /// The members of anything but `Self` used in code, in order: the
    /// functions of other objects or classes called (`Other.F()`), and their
    /// variables used.
    pub fn member_uses(&self) -> &[MemberUse] {
        &self.member_uses
    }

    /// The names in code whose value may change through a part of them, or
    /// by a call they're given to, though their uses are recorded as reads;
    /// in order.
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// The span of `symbol`'s whole declaration: a function's, from its
    /// first modifier to its body's closing brace or its `;`; a const's,
    /// from `const` to its `;`; a variable's or struct member's, its whole
    /// `var` line (shared by the names it declares); an enum's, struct's or
    /// state's, through its closing brace. `None` for arguments, locals,
    /// enum values and labels.
    pub fn declaration_span(&self, symbol: SymbolId) -> Option<AstSpan> {
        self.declaration_spans.get(&symbol).copied()
    }

    /// The names in states' `ignores` lists, in order, whether or not the
    /// file declares them.
    pub fn ignored_functions(&self) -> &[Identifier] {
        &self.ignored_functions
    }

    /// Where the function with scope `scope` first uses an instance variable
    /// or calls a non-static function that the file declares, if it does.
    /// Names the file doesn't declare are in [`Self::unresolved_uses`].
    pub fn instance_use(&self, scope: ScopeId) -> Option<AstSpan> {
        self.instance_uses.get(&scope).copied()
    }

    /// Drops what only checks of the class itself, and a rename, read:
    /// switches, calls, typed values, operators, `default` arguments,
    /// unassigned reads, written names, and `defaultproperties`' members
    /// and functions; about half its memory. What other classes are checked
    /// with stays: declarations and scopes, and the uses of names (for
    /// what's unused) and `defaultproperties`. A project of every class in
    /// a game holds the others' trimmed. Reading what was dropped is a
    /// mistake, caught in debug builds.
    pub fn trim(&mut self) {
        self.switches = Vec::new();
        self.calls = Vec::new();
        self.typed_values = Vec::new();
        self.operator_uses = Vec::new();
        self.default_arguments = Vec::new();
        self.unassigned_reads = Vec::new();
        self.written = Vec::new();
        self.object_references = Vec::new();
        self.unresolved_default_functions = Vec::new();
        self.default_members = Vec::new();
        self.trimmed = true;
    }

    /// Whether [`SymbolTable::trim`] was called.
    pub fn is_trimmed(&self) -> bool {
        self.trimmed
    }

    /// Checks, in debug builds, that `what` wasn't trimmed.
    fn untrimmed(&self, what: &str) {
        debug_assert!(!self.trimmed, "{what} of a trimmed table");
    }

    /// The `switch` statements, in order.
    pub fn switches(&self) -> &[SwitchRecord] {
        self.untrimmed("switches");
        &self.switches
    }

    /// The `default` accesses given as arguments of calls, in order.
    /// The calls of functions by name or as members, in the order they're
    /// in the file.
    pub fn calls(&self) -> &[Call] {
        self.untrimmed("calls");
        &self.calls
    }

    /// The assignments (`=`), the `return`s of a value, the conditions and the
    /// array indexes in function bodies, in the order they're in the file.
    pub fn typed_values(&self) -> &[TypedValue] {
        self.untrimmed("typed values");
        &self.typed_values
    }

    /// Every operator applied in function bodies, in the order they're in
    /// the file.
    pub fn operator_uses(&self) -> &[OperatorUse] {
        self.untrimmed("operator uses");
        &self.operator_uses
    }

    pub fn default_arguments(&self) -> &[DefaultArgument] {
        self.untrimmed("default arguments");
        &self.default_arguments
    }

    /// The reads of a local that may hold an object (of a named type or
    /// `class<...>`, and not an array) that no assignment reaches, unless one
    /// of the calls each lists assigns it (an `out` argument). In order.
    pub fn unassigned_reads(&self) -> &[UnassignedRead] {
        self.untrimmed("unassigned reads");
        &self.unassigned_reads
    }

    /// Whether `function` has the body of a hook for others to override: it
    /// does nothing, or only returns a literal (`{ return false; }`).
    pub fn function_is_stub(&self, function: SymbolId) -> bool {
        self.stubs.contains(&function)
    }

    /// The names assigned in `defaultproperties`' `Begin Object` blocks, at
    /// any depth, in order: properties of the objects' classes.
    pub fn object_defaults(&self) -> &[Identifier] {
        &self.object_defaults
    }

    /// The names of types, classes and the like written in declarations and
    /// literals, in order.
    pub fn written_names(&self) -> &[WrittenName] {
        self.untrimmed("written names");
        &self.written
    }

    /// The objects written by their paths (`Texture'Pkg.Name'`, but not
    /// `class'...'`), in code and in `defaultproperties`, in order.
    pub fn object_references(&self) -> &[ObjectReference] {
        self.untrimmed("object references");
        &self.object_references
    }

    /// The functions `defaultproperties` assigns to delegates that the class
    /// doesn't declare, in order.
    pub fn unresolved_default_functions(&self) -> &[UnresolvedName] {
        self.untrimmed("unresolved default functions");
        &self.unresolved_default_functions
    }

    /// The names `defaultproperties` assigns inside other values, in order:
    /// members of structs, and properties of the classes of `Begin Object`
    /// blocks' objects.
    pub fn default_members(&self) -> &[DefaultMember] {
        self.untrimmed("default members");
        &self.default_members
    }

    /// The bare names given as values in `defaultproperties`, at any depth:
    /// functions assigned to delegates, among others (`ROLE_None`).
    pub fn default_value_names(&self) -> &[Identifier] {
        &self.default_value_names
    }

    /// The struct that struct `id` extends, if it extends one.
    pub fn struct_parent(&self, id: SymbolId) -> Option<&Identifier> {
        self.struct_parents.get(&id)
    }

    /// The text of the class's `defaultproperties` block, between its
    /// braces, and where it starts in the file; `None` if it has none.
    pub fn default_properties(&self) -> Option<(usize, &str)> {
        self.default_properties
            .as_ref()
            .map(|(start, text)| (*start, text.as_str()))
    }

    /// The problems the flow pass found in the file's functions by itself,
    /// which the visitor reports (see [`crate::flow`]).
    pub fn flow_problems(&self) -> &[FlowProblem] {
        &self.flow_problems
    }

    /// Every resolved reference, sorted by position.
    pub fn references(&self) -> &[Reference] {
        &self.references
    }

    /// The references to `symbol`, in order.
    pub fn references_to(&self, symbol: SymbolId) -> impl Iterator<Item = &Reference> {
        self.references_by_symbol[symbol.0]
            .iter()
            .map(|&i| &self.references[i])
    }

    /// The symbol whose declared name contains `offset`.
    pub fn symbol_at(&self, offset: usize) -> Option<SymbolId> {
        self.symbols
            .iter()
            .position(|s| s.span.start <= offset && offset < s.span.end)
            .map(SymbolId)
    }

    /// The reference that contains `offset`.
    pub fn reference_at(&self, offset: usize) -> Option<&Reference> {
        let i = self.references.partition_point(|r| r.span.end <= offset);
        self.references
            .get(i)
            .filter(|r| r.span.start <= offset && offset < r.span.end)
    }

    /// Sets the line of every span, given the line of a byte offset.
    pub fn set_lines(&mut self, line_of: impl Fn(usize) -> usize) {
        for symbol in &mut self.symbols {
            symbol.span.line = Some(line_of(symbol.span.start));
        }
        for reference in &mut self.references {
            reference.span.line = Some(line_of(reference.span.start));
        }
        for switch in &mut self.switches {
            switch.span.line = Some(line_of(switch.span.start));
        }
        for argument in &mut self.default_arguments {
            argument.span.line = Some(line_of(argument.span.start));
        }
        for span in self.declaration_spans.values_mut() {
            span.line = Some(line_of(span.start));
        }
        for member in &mut self.member_uses {
            member.span.line = Some(line_of(member.span.start));
        }
        for read in &mut self.unassigned_reads {
            read.span.line = Some(line_of(read.span.start));
        }
        for problem in &mut self.flow_problems {
            problem.span.line = Some(line_of(problem.span.start));
        }
        if let Some(class) = &mut self.class {
            class.span.line = Some(line_of(class.span.start));
        }
    }

    // Building.

    fn add_scope(&mut self, kind: ScopeKind, parent: Option<ScopeId>) -> ScopeId {
        self.scopes.push(Scope {
            kind,
            parent,
            names: HashMap::new(),
            symbols: Vec::new(),
        });
        ScopeId(self.scopes.len() - 1)
    }

    fn add(
        &mut self,
        scope: ScopeId,
        name: &AstNode<Identifier>,
        kind: SymbolKind,
        access: Access,
    ) -> SymbolId {
        let id = SymbolId(self.symbols.len());
        let s = &mut self.scopes[scope.0];
        s.names
            .entry((kind.namespace(), name.data.clone()))
            .or_default()
            .push(id);
        s.symbols.push(id);
        self.symbols.push(Symbol {
            name: name.data.clone(),
            span: name.span,
            kind,
            scope,
            access,
        });
        id
    }

    fn resolve_size(&self, scope: ScopeId, size: &Option<AstNode<VarSize>>) -> Option<i64> {
        match &size.as_ref()?.data {
            VarSize::IntegerLiteral(n) => match n.data {
                NumericLiteral::Integer(i) => Some(i as i64),
                NumericLiteral::Float(_) => None,
            },
            VarSize::Identifier(name) => {
                let id = self.lookup(scope, Namespace::Value, name)?;
                match self.symbol(id).kind {
                    SymbolKind::Const {
                        value: ConstValue::Integer(i),
                    } => Some(i),
                    _ => None,
                }
            }
            VarSize::ArrayCount(name) => {
                let id = self.lookup(scope, Namespace::Value, name)?;
                match self.symbol(id).kind {
                    SymbolKind::Variable { array_size, .. } => array_size,
                    _ => None,
                }
            }
        }
    }

    fn declare_const(&mut self, scope: ScopeId, c: &AstNode<ConstDeclaration>) {
        let value = match &c.value.data {
            Literal::Numeric(n) => match n.data {
                NumericLiteral::Integer(i) => ConstValue::Integer(i as i64),
                NumericLiteral::Float(f) => ConstValue::Float(f),
            },
            _ => ConstValue::Other,
        };
        let id = self.add(scope, &c.name, SymbolKind::Const { value }, Access::Public);
        self.declaration_spans.insert(id, c.span);
    }

    /// Records a name written in a declaration.
    fn write_name(&mut self, name: &AstNode<Identifier>, role: NameRole) {
        self.written.push(WrittenName {
            name: name.data.clone(),
            span: name.span,
            role,
        });
    }

    /// Records the names a declared type writes.
    fn write_type(&mut self, type_: &Type) {
        match type_ {
            Type::Identifier(name) => self.write_name(name, NameRole::Type),
            Type::Class(name) => self.write_name(name, NameRole::ClassLimit),
            Type::Array(inner) => self.write_type(inner),
            Type::Pod(_) | Type::Struct(_) | Type::Enum(_) => {}
        }
    }

    /// Declares the structs and enums declared inline in `type_`.
    fn declare_inline_types(&mut self, type_: &Type) {
        match type_ {
            Type::Struct(s) => self.declare_struct(s),
            Type::Enum(e) => self.declare_enum(e),
            Type::Array(inner) => self.declare_inline_types(inner),
            Type::Pod(_) | Type::Class(_) | Type::Identifier(_) => {}
        }
    }

    fn declare_enum(&mut self, e: &AstNode<EnumDeclaration>) {
        let enum_ = self.add(ScopeId::CLASS, &e.name, SymbolKind::Enum, Access::Public);
        self.declaration_spans.insert(enum_, e.span);
        for (index, value) in e.values.iter().enumerate() {
            self.add(
                ScopeId::CLASS,
                value,
                SymbolKind::EnumValue { enum_, index },
                Access::Public,
            );
        }
    }

    fn declare_struct(&mut self, s: &AstNode<StructDeclaration>) {
        let id = self.add(ScopeId::CLASS, &s.name, SymbolKind::Struct, Access::Public);
        self.declaration_spans.insert(id, s.span);
        if let Some(parent) = &s.parent {
            self.struct_parents.insert(id, parent.data.clone());
            self.write_name(parent, NameRole::StructParent);
        }
        let scope = self.add_scope(ScopeKind::Struct(id), Some(ScopeId::CLASS));
        for member in &s.members {
            self.declare_inline_types(&member.type_);
            self.write_type(&member.type_);
            let access = struct_member_access(&member.modifiers);
            for name in &member.names {
                let kind = SymbolKind::StructMember {
                    type_: (&member.type_).into(),
                    array_size: self.resolve_size(scope, &name.size),
                };
                let member_id = self.add(scope, &name.identifier, kind, access);
                self.declaration_spans.insert(member_id, member.span);
            }
        }
    }

    fn declare_function(&mut self, scope: ScopeId, f: &AstNode<FunctionDeclaration>) {
        let modifiers: Vec<FunctionModifierType> =
            f.modifiers.iter().map(|m| m.type_.clone()).collect();
        let access = access_of(modifiers.iter().map(|m| match m {
            FunctionModifierType::Private => Some(Access::Private),
            FunctionModifierType::Protected => Some(Access::Protected),
            _ => None,
        }));
        let kind = SymbolKind::Function {
            types: f.types.iter().map(|t| t.type_).collect(),
            modifiers,
            has_body: f.body.is_some(),
            return_type: f.return_type.as_ref().map(TypeRef::from),
        };
        if let Some(return_type) = &f.return_type {
            self.write_type(return_type);
        }
        let id = self.add(scope, &f.name, kind, access);
        self.declaration_spans.insert(id, f.span);
        let function_scope = self.add_scope(ScopeKind::Function(id), Some(scope));
        self.scopes_by_declaration
            .insert(f.name.span.start, function_scope);

        for argument in &f.arguments {
            self.write_type(&argument.type_);
            let kind = SymbolKind::Argument {
                type_: (&argument.type_).into(),
                array_size: self.resolve_size(function_scope, &argument.name.size),
                modifiers: argument.modifiers.iter().copied().collect(),
            };
            self.add(
                function_scope,
                &argument.name.identifier,
                kind,
                Access::Public,
            );
        }
        let Some(body) = &f.body else {
            return;
        };
        if is_stub(body) {
            self.stubs.insert(id);
        }
        for statement in &body.statements {
            match statement {
                FunctionBodyStatement::ConstDeclaration(c) => self.declare_const(function_scope, c),
                FunctionBodyStatement::LocalDeclaration(l) => {
                    self.write_type(&l.type_);
                    for name in &l.names {
                        let kind = SymbolKind::Local {
                            type_: (&l.type_).into(),
                            array_size: self.resolve_size(function_scope, &name.size),
                        };
                        self.add(function_scope, &name.identifier, kind, Access::Public);
                    }
                }
                // Consts among the code are declared when resolving.
                FunctionBodyStatement::CodeStatement(_) => {}
            }
        }
    }

    fn declare_state(&mut self, state: &StateDeclaration, declaration: AstSpan) {
        let id = self.add(
            ScopeId::CLASS,
            &state.name,
            SymbolKind::State {
                extends: state.parent.as_ref().map(|p| p.data.clone()),
            },
            Access::Public,
        );
        self.declaration_spans.insert(id, declaration);
        if let Some(parent) = &state.parent {
            self.write_name(parent, NameRole::StateParent);
        }
        for ignored in &state.ignores {
            self.write_name(ignored, NameRole::Ignores);
        }
        let scope = self.add_scope(ScopeKind::State(id), Some(ScopeId::CLASS));
        self.scopes_by_declaration
            .insert(state.name.span.start, scope);
        for statement in &state.statements {
            match statement {
                StateStatement::ConstDeclaration(c) => self.declare_const(scope, c),
                StateStatement::FunctionDeclaration(f) => self.declare_function(scope, f),
            }
        }
        for label in &state.labels {
            self.add(scope, &label.label, SymbolKind::Label, Access::Public);
            // Labels can also appear anywhere in the code, even in blocks.
            self.declare_labels(scope, &label.statements);
        }
    }

    fn declare_labels(&mut self, scope: ScopeId, statements: &[AstNode<CodeStatement>]) {
        for statement in statements {
            match &statement.data {
                CodeStatement::JumpLabel(name) => {
                    self.add(scope, name, SymbolKind::Label, Access::Public);
                }
                CodeStatement::Conditional(c) => {
                    let bodies = c
                        .if_statement
                        .body
                        .iter()
                        .chain(c.elif_statements.iter().map(|e| &e.body))
                        .chain(c.else_statement.iter().map(|e| &e.body));
                    for body in bodies {
                        self.declare_labels_in(scope, body);
                    }
                }
                CodeStatement::ForEach(f) => self.declare_labels_in(scope, &f.body),
                CodeStatement::For(f) => self.declare_labels_in(scope, &f.body),
                CodeStatement::While(w) => self.declare_labels_in(scope, &w.body),
                CodeStatement::DoUntil(d) => self.declare_labels_in(scope, &d.body),
                CodeStatement::Switch(s) => {
                    for case in &s.cases {
                        self.declare_labels(scope, &case.statements);
                    }
                }
                _ => {}
            }
        }
    }

    fn declare_labels_in(&mut self, scope: ScopeId, body: &AstNode<CodeStatementOrBlock>) {
        match &body.data {
            CodeStatementOrBlock::CodeStatement(s) => {
                self.declare_labels(scope, std::slice::from_ref(s))
            }
            CodeStatementOrBlock::CodeBlock(b) => self.declare_labels(scope, &b.statements),
        }
    }

    fn declare_program(&mut self, program: &Program) {
        // Consts and types first, as variables' array sizes and types use them.
        for statement in &program.statements {
            match &statement.data {
                ProgramStatement::ClassDeclaration(c) => {
                    let is_native = c.modifiers.iter().any(|m| {
                        matches!(
                            m.type_.data,
                            ClassModifierType::Native | ClassModifierType::Intrinsic
                        )
                    });
                    if let Some(parent) = &c.parent_class {
                        self.write_name(parent, NameRole::Parent);
                    }
                    if let Some(within) = &c.within {
                        self.write_name(within, NameRole::Within);
                    }
                    for modifier in &c.modifiers {
                        let depends = modifier.type_.data == ClassModifierType::DependsOn;
                        let arguments = modifier.arguments.as_ref().filter(|_| depends);
                        for argument in arguments.iter().flat_map(|a| a.expressions.iter()) {
                            if let Some(Expression::Identifier(name)) =
                                argument.as_deref().map(|a| &a.data)
                            {
                                self.write_name(name, NameRole::DependsOn);
                            }
                        }
                    }
                    self.class = Some(ClassInfo {
                        name: c.name.data.clone(),
                        span: c.name.span,
                        parent: c.parent_class.as_ref().map(|p| p.data.clone()),
                        within: c.within.as_ref().map(|w| w.data.clone()),
                        is_native,
                    });
                }
                ProgramStatement::ConstDeclaration(c) => self.declare_const(ScopeId::CLASS, c),
                ProgramStatement::EnumDeclaration(e) => self.declare_enum(e),
                ProgramStatement::StructDeclaration(s) => self.declare_struct(s),
                _ => {}
            }
        }
        for statement in &program.statements {
            match &statement.data {
                ProgramStatement::VarDeclaration(v) => {
                    self.declare_inline_types(&v.type_);
                    self.write_type(&v.type_);
                    let modifiers: Vec<VarModifier> = v.modifiers.iter().map(|m| m.data).collect();
                    let access = access_of(modifiers.iter().map(|m| match m {
                        VarModifier::Private => Some(Access::Private),
                        VarModifier::Protected => Some(Access::Protected),
                        _ => None,
                    }));
                    for name in &v.names {
                        let array_size = self.resolve_size(ScopeId::CLASS, &name.size);
                        let size_const = match name.size.as_ref().map(|s| &s.data) {
                            Some(VarSize::Identifier(id)) if array_size.is_none() => {
                                Some(id.data.clone())
                            }
                            _ => None,
                        };
                        let kind = SymbolKind::Variable {
                            type_: (&v.type_).into(),
                            array_size,
                            size_const,
                            modifiers: modifiers.clone(),
                            category: v.category.as_ref().map(|category| category.data.clone()),
                        };
                        let id = self.add(ScopeId::CLASS, &name.identifier, kind, access);
                        self.declaration_spans.insert(id, v.span);
                    }
                }
                ProgramStatement::FunctionDeclaration(f) => {
                    self.declare_function(ScopeId::CLASS, f)
                }
                ProgramStatement::StateDeclaration(s) => self.declare_state(s, statement.span),
                _ => {}
            }
        }
    }

    fn finish(&mut self) {
        self.references.sort_by_key(|r| r.span.start);
        self.references_by_symbol = vec![Vec::new(); self.symbols.len()];
        for (i, reference) in self.references.iter().enumerate() {
            self.references_by_symbol[reference.symbol.0].push(i);
        }
    }
}

/// The most restrictive access among `modifiers`, or public.
fn access_of(modifiers: impl Iterator<Item = Option<Access>>) -> Access {
    let mut access = Access::Public;
    for m in modifiers.flatten() {
        if m == Access::Private || access == Access::Public {
            access = m;
        }
    }
    access
}

fn struct_member_access(modifiers: &[StructVarModifier]) -> Access {
    access_of(modifiers.iter().map(|m| match m {
        StructVarModifier::Private => Some(Access::Private),
        StructVarModifier::Protected => Some(Access::Protected),
        _ => None,
    }))
}

/// Whether a function body does nothing, or only returns a literal.
fn is_stub(body: &FunctionBody) -> bool {
    let mut code = body.statements.iter().filter_map(|s| match s {
        FunctionBodyStatement::CodeStatement(c) if !matches!(c.data, CodeStatement::Empty) => {
            Some(&c.data)
        }
        _ => None,
    });
    match (code.next(), code.next()) {
        (None, _) => true,
        (Some(CodeStatement::Return(value)), None) => value
            .as_ref()
            .is_none_or(|v| matches!(unparenthesize(v).data, Expression::Literal(_))),
        _ => false,
    }
}

fn unparenthesize(mut expression: &AstNode<Expression>) -> &AstNode<Expression> {
    while let Expression::ParentheticalExpression(inner) = &expression.data {
        expression = inner;
    }
    expression
}

/// The name in a name literal such as `'Begin'`, spanning the text between
/// the quotes. `''` (no name) is `None`.
pub fn name_literal(expression: &AstNode<Expression>) -> Option<AstNode<Identifier>> {
    let Expression::Literal(literal) = &expression.data else {
        return None;
    };
    let Literal::Name(name) = &literal.data else {
        return None;
    };
    if name.is_empty() {
        return None;
    }
    Some(AstNode {
        data: Identifier::new(name),
        span: AstSpan {
            start: literal.span.start + 1,
            end: literal.span.end - 1,
            line: None,
        },
    })
}

fn is_self(expression: &AstNode<Expression>) -> bool {
    matches!(&expression.data, Expression::Identifier(id) if id.eq_ignore_ascii_case("self"))
}

/// How a member is reached: `X.Name`, `X.static.Name` or `X.default.Name`.
#[derive(Clone, Copy)]
enum Via {
    Object,
    Static,
    Default,
}

/// The class whose version `Super.F` or `Super(Class).F` calls, if
/// `expression` is `Super` (`None`, the parent's) or `Super(Class)`.
fn super_class(expression: &AstNode<Expression>) -> Option<Option<Identifier>> {
    let is_super = |e: &AstNode<Expression>| matches!(&e.data, Expression::Identifier(id) if id.eq_ignore_ascii_case("super"));
    if is_super(expression) {
        return Some(None);
    }
    if let Expression::Call { operand, arguments } = &expression.data
        && is_super(operand)
        && let [Some(argument)] = arguments.expressions.as_slice()
        && let Expression::Identifier(class) = &argument.data
    {
        return Some(Some(class.data.clone()));
    }
    None
}

/// Records the references in the code of a program.
struct Resolver<'t> {
    table: &'t mut SymbolTable,
    /// The scope names are looked up in.
    scope: ScopeId,
}

impl Resolver<'_> {
    /// Looks `name` up in each of `namespaces` in turn, starting at `scope`,
    /// and records a reference if it's found.
    fn refer(
        &mut self,
        scope: ScopeId,
        namespaces: &[Namespace],
        name: &AstNode<Identifier>,
        span: AstSpan,
        kind: ReferenceKind,
    ) {
        self.refer_as(scope, namespaces, name, span, kind, true)
    }

    /// [`Self::refer`], saying whether the name needs an object (`instance`)
    /// when it isn't found.
    fn refer_as(
        &mut self,
        scope: ScopeId,
        namespaces: &[Namespace],
        name: &AstNode<Identifier>,
        span: AstSpan,
        kind: ReferenceKind,
        instance: bool,
    ) {
        let found = namespaces
            .iter()
            .find_map(|&ns| self.table.lookup(scope, ns, name));
        if let Some(symbol) = found {
            if instance
                && matches!(
                    kind,
                    ReferenceKind::Read | ReferenceKind::Write | ReferenceKind::Call
                )
                && matches!(self.table.scope(self.scope).kind, ScopeKind::Function(_))
                && match &self.table.symbol(symbol).kind {
                    SymbolKind::Variable { .. } => true,
                    SymbolKind::Function { modifiers, .. } => {
                        !modifiers.contains(&FunctionModifierType::Static)
                    }
                    _ => false,
                }
            {
                self.table.instance_uses.entry(self.scope).or_insert(span);
            }
            self.table.references.push(Reference {
                symbol,
                span,
                text: name.string.clone(),
                kind,
                scope: self.scope,
                instance,
            });
        } else if matches!(
            kind,
            ReferenceKind::Read | ReferenceKind::Write | ReferenceKind::Call
        ) {
            self.table.unresolved_uses.push(UnresolvedUse {
                name: name.data.clone(),
                span,
                scope: self.scope,
                namespaces: namespaces.to_vec(),
                kind,
                instance,
            });
        }
    }

    fn refer_here(
        &mut self,
        namespaces: &[Namespace],
        name: &AstNode<Identifier>,
        kind: ReferenceKind,
    ) {
        self.refer(self.scope, namespaces, name, name.span, kind)
    }

    fn with_scope(&mut self, scope: ScopeId, f: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.scope, scope);
        f(self);
        self.scope = outer;
    }

    fn program(&mut self, program: &Program) {
        for statement in &program.statements {
            match &statement.data {
                ProgramStatement::VarDeclaration(v) => self.var_names(&v.names),
                ProgramStatement::StructDeclaration(s) => self.struct_(s),
                ProgramStatement::FunctionDeclaration(f) => self.function(f),
                ProgramStatement::ReplicationBlock(r) => self.replication(r),
                ProgramStatement::StateDeclaration(s) => self.state(s),
                ProgramStatement::DefaultProperties(d) => self.default_properties(d),
                ProgramStatement::Empty
                | ProgramStatement::ClassDeclaration(_)
                | ProgramStatement::CompilerDirective(_)
                | ProgramStatement::ConstDeclaration(_)
                | ProgramStatement::EnumDeclaration(_)
                | ProgramStatement::CppText(_) => {}
            }
        }
    }

    /// References in static array sizes.
    fn var_names(&mut self, names: &[AstNode<VarName>]) {
        for name in names {
            if let Some(size) = &name.size {
                if let VarSize::Identifier(id) | VarSize::ArrayCount(id) = &size.data {
                    self.refer_here(&[Namespace::Value], id, ReferenceKind::Read);
                }
            }
        }
    }

    fn struct_(&mut self, s: &AstNode<StructDeclaration>) {
        for member in &s.members {
            self.var_names(&member.names);
        }
    }

    fn function(&mut self, f: &AstNode<FunctionDeclaration>) {
        let Some(scope) = self.table.scope_of(f.name.span.start) else {
            return;
        };
        self.with_scope(scope, |r| {
            for argument in &f.arguments {
                r.var_names(std::slice::from_ref(&argument.name));
            }
            let Some(body) = &f.body else {
                return;
            };
            for statement in &body.statements {
                match statement {
                    FunctionBodyStatement::ConstDeclaration(_) => {}
                    FunctionBodyStatement::LocalDeclaration(l) => r.var_names(&l.names),
                    FunctionBodyStatement::CodeStatement(s) => r.statement(s),
                }
            }
            let findings = crate::flow::analyze(r.table, scope, body);
            r.table.unassigned_reads.extend(findings.reads);
            r.table.flow_problems.extend(findings.problems);
        });
    }

    fn replication(&mut self, block: &AstNode<ReplicationBlock>) {
        for statement in &block.statements {
            self.condition("replication", &statement.condition);
            for member in &statement.variables {
                self.refer_here(
                    &[Namespace::Value, Namespace::Function],
                    member,
                    ReferenceKind::Replication,
                );
            }
        }
    }

    fn state(&mut self, state: &StateDeclaration) {
        if let Some(parent) = &state.parent {
            self.refer_here(&[Namespace::State], parent, ReferenceKind::Name);
        }
        for ignored in &state.ignores {
            self.table.ignored_functions.push(ignored.data.clone());
            self.refer_here(&[Namespace::Function], ignored, ReferenceKind::Name);
        }
        for statement in &state.statements {
            if let StateStatement::FunctionDeclaration(f) = statement {
                self.function(f);
            }
        }
        let Some(scope) = self.table.scope_of(state.name.span.start) else {
            return;
        };
        self.with_scope(scope, |r| {
            for label in &state.labels {
                for statement in &label.statements {
                    r.statement(statement);
                }
            }
        });
    }

    /// The functions named as values in `defaultproperties`, at any depth
    /// (`OnClick=InternalOnClick`, in a `Begin Object` block too): assigned
    /// to delegates. One the class declares is referred to, by its name or
    /// qualified by the class's (`OnClick=MyPage.InternalOnClick`); every
    /// name is kept as written, as a subclass's may name an inherited
    /// function.
    fn delegate_values(&mut self, statements: &[t3d::syntax::Statement]) {
        use t3d::syntax::{StatementKind, ValueKind};
        for statement in statements {
            match &statement.kind {
                StatementKind::Assignment(a) => {
                    let Some(value) = &a.value else { continue };
                    let ValueKind::Identifier(function) = &value.kind else {
                        continue;
                    };
                    let span = AstSpan {
                        start: value.span.start,
                        end: value.span.end,
                        line: None,
                    };
                    self.table
                        .default_value_names
                        .push(Identifier::new(function));
                    // `Class.Function`, of this class.
                    let (function, span) = match function.rsplit_once('.') {
                        Some((qualifier, unqualified))
                            if self.table.class.as_ref().is_some_and(|class| {
                                class.name.eq_ignore_ascii_case(qualifier)
                            }) =>
                        {
                            let start = span.end - unqualified.len();
                            (unqualified, AstSpan { start, ..span })
                        }
                        _ => (function.as_str(), span),
                    };
                    let name = AstNode {
                        data: Identifier::new(function),
                        span,
                    };
                    self.refer(
                        ScopeId::CLASS,
                        &[Namespace::Function],
                        &name,
                        span,
                        ReferenceKind::DefaultProperty,
                    );
                    if (self.table)
                        .lookup(ScopeId::CLASS, Namespace::Function, &name.data)
                        .is_none()
                    {
                        self.table
                            .unresolved_default_functions
                            .push(UnresolvedName {
                                name: name.data,
                                span,
                            });
                    }
                }
                StatementKind::Object(object) => self.delegate_values(&object.statements),
                StatementKind::Vector(_) | StatementKind::InlineStruct(_) => {}
            }
        }
    }

    /// Records the names assigned inside `Begin Object` blocks of
    /// `statements` (`in_object` once inside one).
    fn object_assignments(&mut self, statements: &[t3d::syntax::Statement], in_object: bool) {
        use t3d::syntax::StatementKind;
        for statement in statements {
            match &statement.kind {
                StatementKind::Assignment(a) if in_object => {
                    self.table.object_defaults.push(Identifier::new(&a.name));
                }
                StatementKind::Object(object) => self.object_assignments(&object.statements, true),
                _ => {}
            }
        }
    }

    /// Records the names assigned in the struct or array `value`, that is
    /// at the end of `path` from a property of `class` (the file's, if
    /// `None`).
    fn value_members(
        &mut self,
        class: Option<&Identifier>,
        path: &mut Vec<DefaultStep>,
        value: &t3d::syntax::Value,
    ) {
        use t3d::syntax::ValueKind;
        match &value.kind {
            ValueKind::Struct(assignments) => {
                for a in assignments {
                    self.default_member(class, path, a);
                }
            }
            ValueKind::Array(items) => {
                for item in items.iter().flatten() {
                    path.push(DefaultStep::Index);
                    self.value_members(class, path, item);
                    path.pop();
                }
            }
            _ => {}
        }
    }

    /// Records the name `a` assigns at the end of `path`, and the names it
    /// assigns inside its value.
    fn default_member(
        &mut self,
        class: Option<&Identifier>,
        path: &mut Vec<DefaultStep>,
        a: &t3d::syntax::Assignment,
    ) {
        let name = Identifier::new(&a.name);
        self.table.default_members.push(DefaultMember {
            class: class.cloned(),
            path: path.clone(),
            name: name.clone(),
            span: AstSpan {
                start: a.span.start,
                end: a.span.start + a.name.len(),
                line: None,
            },
        });
        self.inside(class, path, a);
    }

    /// Records the names assigned inside the value of `a`.
    fn inside(
        &mut self,
        class: Option<&Identifier>,
        path: &mut Vec<DefaultStep>,
        a: &t3d::syntax::Assignment,
    ) {
        let depth = path.len();
        path.push(DefaultStep::Member(Identifier::new(&a.name)));
        if a.index.is_some() {
            path.push(DefaultStep::Index);
        }
        if let Some(value) = &a.value {
            self.value_members(class, path, value);
        }
        path.truncate(depth);
    }

    /// Records the names assigned in the `Begin Object` blocks of
    /// `statements`, as properties of the blocks' classes.
    fn object_members(&mut self, statements: &[t3d::syntax::Statement]) {
        use t3d::syntax::{StatementKind, ValueKind};
        for statement in statements {
            let StatementKind::Object(object) = &statement.kind else {
                continue;
            };
            let class = object
                .attribute("Class")
                .and_then(|value| match &value.kind {
                    ValueKind::Identifier(name) => name.rsplit('.').next(),
                    _ => None,
                });
            if let Some(class) = class.map(Identifier::new) {
                for statement in &object.statements {
                    if let StatementKind::Assignment(a) = &statement.kind {
                        self.default_member(Some(&class), &mut Vec::new(), a);
                    }
                }
            }
            self.object_members(&object.statements);
        }
    }

    /// Records the class names `defaultproperties` writes in object
    /// references (`Class'Pkg.Name'`) and in `Begin Object` blocks' `Class=`,
    /// at any depth.
    fn default_references(&mut self, statements: &[t3d::syntax::Statement]) {
        use t3d::syntax::StatementKind;
        for statement in statements {
            match &statement.kind {
                StatementKind::Assignment(a) => {
                    if let Some(value) = &a.value {
                        self.value_references(value);
                    }
                }
                StatementKind::Object(object) => {
                    if let Some(class) = object.attribute("Class") {
                        if let t3d::syntax::ValueKind::Identifier(name) = &class.kind {
                            self.table.written.push(WrittenName {
                                name: Identifier::new(name),
                                span: AstSpan {
                                    start: class.span.start,
                                    end: class.span.end,
                                    line: None,
                                },
                                role: NameRole::ObjectClass,
                            });
                        }
                        self.value_references(class);
                    }
                    self.default_references(&object.statements);
                }
                StatementKind::Vector(_) | StatementKind::InlineStruct(_) => {}
            }
        }
    }

    fn value_references(&mut self, value: &t3d::syntax::Value) {
        use t3d::syntax::ValueKind;
        match &value.kind {
            ValueKind::Reference(reference) => {
                let type_span = AstSpan {
                    start: value.span.start,
                    end: value.span.start + reference.type_.len(),
                    line: None,
                };
                self.table.written.push(WrittenName {
                    name: Identifier::new(&reference.type_),
                    span: type_span,
                    role: NameRole::ObjectClass,
                });
                // After the quote.
                let start = type_span.end + 1;
                let span = AstSpan {
                    start,
                    end: start + reference.path.len(),
                    line: None,
                };
                if reference.type_.eq_ignore_ascii_case("class") {
                    self.table.written.push(WrittenName {
                        name: Identifier::new(&reference.path),
                        span,
                        role: NameRole::ClassPath,
                    });
                } else {
                    self.table.object_references.push(ObjectReference {
                        class: reference.type_.clone(),
                        path: reference.path.clone(),
                        span,
                    });
                }
            }
            ValueKind::Struct(assignments) => {
                for a in assignments {
                    if let Some(value) = &a.value {
                        self.value_references(value);
                    }
                }
            }
            ValueKind::Array(items) => {
                for item in items.iter().flatten() {
                    self.value_references(item);
                }
            }
            _ => {}
        }
    }

    fn default_properties(&mut self, d: &AstNode<DefaultProperties>) {
        use t3d::syntax::StatementKind;
        self.object_members(&d.statements);
        self.default_references(&d.statements);
        self.table.default_properties = Some((d.body.span.start, d.body.data.clone()));
        self.delegate_values(&d.statements);
        self.object_assignments(&d.statements, false);
        // Only top-level assignments set the class's own properties.
        for statement in &d.statements {
            if let StatementKind::Assignment(a) = &statement.kind {
                let span = AstSpan {
                    start: a.span.start,
                    end: a.span.start + a.name.len(),
                    line: None,
                };
                let name = AstNode {
                    data: Identifier::new(&a.name),
                    span,
                };
                self.inside(None, &mut Vec::new(), a);
                let declared = self
                    .table
                    .lookup(ScopeId::CLASS, Namespace::Value, &name.data)
                    .is_some();
                self.refer(
                    ScopeId::CLASS,
                    &[Namespace::Value],
                    &name,
                    span,
                    ReferenceKind::DefaultProperty,
                );
                if !declared {
                    self.table.unresolved_defaults.push(UnresolvedName {
                        name: name.data,
                        span,
                    });
                }
            }
        }
    }

    fn record_switch(&mut self, statement: &AstNode<CodeStatement>, s: &SwitchStatement) {
        let labels = s
            .cases
            .iter()
            .filter_map(|case| match &case.type_ {
                SwitchCaseType::Expression(label) => Some(Operand::of(&label.data)),
                SwitchCaseType::Default => None,
            })
            .collect();
        self.table.switches.push(SwitchRecord {
            span: AstSpan {
                start: statement.span.start,
                end: s.predicate.span.end,
                line: None,
            },
            scope: self.scope,
            subject: Operand::of(&s.predicate.data),
            labels,
            has_default: s
                .cases
                .iter()
                .any(|case| matches!(case.type_, SwitchCaseType::Default)),
        });
    }

    fn body(&mut self, body: &AstNode<CodeStatementOrBlock>) {
        match &body.data {
            CodeStatementOrBlock::CodeStatement(s) => self.statement(s),
            CodeStatementOrBlock::CodeBlock(b) => {
                for s in &b.statements {
                    self.statement(s)
                }
            }
        }
    }

    fn statement(&mut self, statement: &AstNode<CodeStatement>) {
        match &statement.data {
            CodeStatement::Empty
            | CodeStatement::Break
            | CodeStatement::Continue
            | CodeStatement::JumpLabel(_)
            | CodeStatement::CompilerDirective(_) => {}
            CodeStatement::ConstDeclaration(c) => self.table.declare_const(self.scope, c),
            CodeStatement::Expression(e) => self.discarded(e),
            CodeStatement::Return(e) => {
                if let Some(e) = e {
                    if let Some(function) = self.table.function_of(self.scope) {
                        self.table.typed_values.push(TypedValue {
                            span: e.span,
                            scope: self.scope,
                            value: Operand::of(&e.data),
                            target: Target::Return(function),
                        });
                    }
                    self.expression(e)
                }
            }
            CodeStatement::Goto { label, .. } => {
                self.refer_here(&[Namespace::Label], label, ReferenceKind::Name)
            }
            CodeStatement::ForEach(f) => {
                self.expression(&f.predicate);
                self.body(&f.body);
            }
            CodeStatement::For(f) => {
                if let Some(init) = &f.init {
                    self.discarded(init)
                }
                if let Some(predicate) = &f.predicate {
                    self.condition("for", predicate)
                }
                if let Some(post) = &f.post {
                    self.discarded(post)
                }
                self.body(&f.body);
            }
            CodeStatement::Switch(s) => {
                self.record_switch(statement, s);
                self.expression(&s.predicate);
                for case in &s.cases {
                    if let SwitchCaseType::Expression(label) = &case.type_ {
                        let subject = Operand::of(&s.predicate.data);
                        self.typed(label, Target::Case { subject });
                        self.expression(label);
                    }
                    for statement in &case.statements {
                        self.statement(statement);
                    }
                }
            }
            CodeStatement::Conditional(c) => {
                self.condition("if", &c.if_statement.predicate);
                if let Some(body) = &c.if_statement.body {
                    self.body(body);
                }
                for elif in &c.elif_statements {
                    self.condition("else if", &elif.predicate);
                    self.body(&elif.body);
                }
                if let Some(e) = &c.else_statement {
                    self.body(&e.body);
                }
            }
            CodeStatement::While(w) => {
                self.condition("while", &w.predicate);
                self.body(&w.body);
            }
            CodeStatement::DoUntil(d) => {
                self.body(&d.body);
                if let Some(predicate) = &d.predicate {
                    self.condition("until", predicate);
                }
            }
        }
    }

    /// A statement's condition, which must be a `bool`.
    fn condition(&mut self, keyword: &str, predicate: &AstNode<Expression>) {
        let what = format!("the condition of `{keyword}`");
        self.typed(
            predicate,
            Target::Wants {
                what,
                wanted: Wanted::Bool,
            },
        );
        self.expression(predicate)
    }

    /// Records `expression` as a value put somewhere with a type.
    fn typed(&mut self, expression: &AstNode<Expression>, target: Target) {
        self.table.typed_values.push(TypedValue {
            span: expression.span,
            scope: self.scope,
            value: Operand::of(&expression.data),
            target,
        });
    }

    /// An expression whose value isn't used: a statement, or a `for` loop's
    /// init or post clause. There, `X++` changes `X` without using it.
    fn discarded(&mut self, expression: &AstNode<Expression>) {
        if let Expression::MonadicPreExpression { operand, verb }
        | Expression::MonadicPostExpression { operand, verb } = &unparenthesize(expression).data
        {
            if matches!(verb, MonadicVerb::Increment | MonadicVerb::Decrement)
                && self.write_target(operand)
            {
                return;
            }
        }
        self.expression(expression)
    }

    /// If `target` names a variable directly (`X`, `Self.X`, `default.X`),
    /// records a write to it and returns `true`.
    fn write_target(&mut self, target: &AstNode<Expression>) -> bool {
        const NAMESPACES: &[Namespace] = &[Namespace::Value, Namespace::Function];
        match &target.data {
            Expression::Identifier(name) => {
                self.refer_here(NAMESPACES, name, ReferenceKind::Write);
                true
            }
            Expression::MemberAccess { operand, target } if is_self(operand) => {
                let scope = self.table.object_scope(self.scope);
                self.refer(scope, NAMESPACES, target, target.span, ReferenceKind::Write);
                true
            }
            Expression::DefaultAccess { operand, target }
                if operand.as_ref().is_none_or(|o| is_self(o)) =>
            {
                self.refer_as(
                    ScopeId::CLASS,
                    &[Namespace::Value],
                    target,
                    target.span,
                    ReferenceKind::Write,
                    false,
                );
                true
            }
            Expression::MemberAccess { operand, target } => {
                self.changed(operand, None);
                self.member(Via::Object, operand, target, ReferenceKind::Write);
                true
            }
            Expression::DefaultAccess {
                operand: Some(operand),
                target,
            } => {
                self.changed(operand, None);
                self.member(Via::Default, operand, target, ReferenceKind::Write);
                true
            }
            _ => false,
        }
    }

    /// Records the names that changing `place` may change (see [`Change`]):
    /// every name along the way to it (`X`, `Self.X`, `Default.X`,
    /// `Obj.X`, and `Obj` too), through elements of arrays; nothing for an
    /// expression that isn't a place, such as a call.
    fn changed(&mut self, place: &AstNode<Expression>, call: Option<ChangeByCall>) {
        let mut place = place;
        loop {
            let (span, next) = match &place.data {
                Expression::Identifier(name) => (name.span, None),
                Expression::MemberAccess { operand, target }
                | Expression::DefaultAccess {
                    operand: Some(operand),
                    target,
                } => (target.span, Some(operand).filter(|o| !is_self(o))),
                Expression::DefaultAccess {
                    operand: None,
                    target,
                } => (target.span, None),
                Expression::ArrayAccess { operand, .. }
                | Expression::ParentheticalExpression(operand) => {
                    place = operand.as_ref();
                    continue;
                }
                _ => return,
            };
            let call = call.clone();
            self.table.changes.push(Change { span, call });
            match next {
                Some(next) => place = next.as_ref(),
                None => return,
            }
        }
    }

    /// Records the use of `target`, a member of `operand` (which isn't
    /// `Self`), and the references in `operand`.
    fn member(
        &mut self,
        via: Via,
        operand: &AstNode<Expression>,
        target: &AstNode<Identifier>,
        kind: ReferenceKind,
    ) {
        let base = || Operand::of(&operand.data);
        let of = match via {
            Via::Object => {
                super_class(operand).map_or_else(|| MemberOf::Object(base()), MemberOf::Super)
            }
            Via::Static => MemberOf::Static(base()),
            Via::Default => MemberOf::Default(base()),
        };
        self.table.member_uses.push(MemberUse {
            name: target.data.clone(),
            span: target.span,
            scope: self.scope,
            of,
            kind,
        });
        self.expression(operand);
    }

    /// The function being called in a call expression.
    fn callee(&mut self, operand: &AstNode<Expression>) {
        const NAMESPACES: &[Namespace] = &[Namespace::Function, Namespace::Value];
        match &operand.data {
            Expression::Identifier(name) => self.refer_here(NAMESPACES, name, ReferenceKind::Call),
            Expression::MemberAccess { operand, target } if is_self(operand) => {
                let scope = self.table.object_scope(self.scope);
                self.refer(scope, NAMESPACES, target, target.span, ReferenceKind::Call)
            }
            Expression::StaticAccess {
                operand: None,
                target,
            } => self.refer_as(
                ScopeId::CLASS,
                &[Namespace::Function],
                target,
                target.span,
                ReferenceKind::Call,
                false,
            ),
            Expression::MemberAccess { operand, target } => {
                self.member(Via::Object, operand, target, ReferenceKind::Call)
            }
            Expression::StaticAccess {
                operand: Some(operand),
                target,
            } => self.member(Via::Static, operand, target, ReferenceKind::Call),
            _ => self.expression(operand),
        }
    }

    /// Records the state and label named by `Goto('Label')` and
    /// `GotoState('State', 'Label')`.
    fn state_transition(
        &mut self,
        callee: &AstNode<Expression>,
        arguments: &AstNode<ExpressionList>,
    ) {
        let Expression::Identifier(function) = &callee.data else {
            return;
        };
        let names: Vec<Option<AstNode<Identifier>>> = arguments
            .expressions
            .iter()
            .map(|a| a.as_deref().and_then(name_literal))
            .collect();
        if function.eq_ignore_ascii_case("goto") {
            if let Some(Some(label)) = names.first() {
                self.refer_here(&[Namespace::Label], label, ReferenceKind::Name);
            }
        } else if function.eq_ignore_ascii_case("gotostate") {
            let label = names.get(1).and_then(|l| l.as_ref());
            match (arguments.expressions.first(), names.first()) {
                // `GotoState('State', 'Label')`
                (_, Some(Some(state))) => {
                    self.refer(
                        ScopeId::CLASS,
                        &[Namespace::State],
                        state,
                        state.span,
                        ReferenceKind::Name,
                    );
                    let state_scope = self
                        .table
                        .lookup(ScopeId::CLASS, Namespace::State, state)
                        .and_then(|id| self.table.scope_of(self.table.symbol(id).span.start));
                    if let (Some(label), Some(state_scope)) = (label, state_scope) {
                        self.refer(
                            state_scope,
                            &[Namespace::Label],
                            label,
                            label.span,
                            ReferenceKind::Name,
                        );
                    }
                }
                // `GotoState(SomeExpression, 'Label')`: it may be any state.
                (Some(Some(_)), _) => {
                    if let Some(label) = label {
                        self.refer_in_every_state(label);
                    }
                }
                // `GotoState( , 'Label')`: the current state.
                _ => {
                    if let Some(label) = label {
                        let scope = self.table.object_scope(self.scope);
                        self.refer(
                            scope,
                            &[Namespace::Label],
                            label,
                            label.span,
                            ReferenceKind::Name,
                        );
                    }
                }
            }
        }
    }

    /// Records a reference to `label` in every state that declares it.
    fn refer_in_every_state(&mut self, label: &AstNode<Identifier>) {
        let symbols: Vec<SymbolId> = self
            .table
            .scopes
            .iter()
            .filter(|s| matches!(s.kind, ScopeKind::State(_)))
            .flat_map(|s| s.declarations(Namespace::Label, label).iter().copied())
            .collect();
        for symbol in symbols {
            self.table.references.push(Reference {
                symbol,
                span: label.span,
                text: label.string.clone(),
                kind: ReferenceKind::Name,
                scope: self.scope,
                instance: true,
            });
        }
    }

    fn arguments(&mut self, callee: Operand, arguments: &AstNode<ExpressionList>, call: AstSpan) {
        if matches!(callee, Operand::Name(_) | Operand::Member(..)) {
            let spans = (arguments.expressions.iter())
                .map(|argument| {
                    let argument = argument.as_ref()?;
                    let name = match &argument.data {
                        Expression::Identifier(name) => Some(name.data.clone()),
                        _ => None,
                    };
                    Some((argument.span, name))
                })
                .collect();
            let values = Operand::arguments(arguments);
            self.table.calls.push(Call {
                span: call,
                scope: self.scope,
                callee: callee.clone(),
                arguments: spans,
                values,
            });
        }
        for (index, argument) in arguments.expressions.iter().enumerate() {
            let Some(argument) = argument else { continue };
            let mut inner = argument;
            while let Expression::ArrayAccess { operand, .. }
            | Expression::MemberAccess { operand, .. } = &inner.data
            {
                inner = operand;
            }
            if matches!(inner.data, Expression::DefaultAccess { .. }) {
                self.table.default_arguments.push(DefaultArgument {
                    span: argument.span,
                    scope: self.scope,
                    callee: callee.clone(),
                    index,
                });
            }
            let call = ChangeByCall {
                scope: self.scope,
                callee: callee.clone(),
                index,
            };
            self.changed(argument, Some(call));
            self.expression(argument);
        }
    }

    /// Records the class names an object literal writes: the class it's an
    /// object of, and for `class'...'` the class its path names.
    fn object_literal(&mut self, literal: &AstNode<Literal>) {
        let Literal::Object { type_, reference } = &literal.data else {
            return;
        };
        self.table.written.push(WrittenName {
            name: type_.data.clone(),
            span: type_.span,
            role: NameRole::ObjectClass,
        });
        // The reference is quoted, and ends the literal.
        let path = reference.trim_matches(['\'', '"']);
        let closed = reference.ends_with(['\'', '"']) && reference.len() > 1;
        let end = literal.span.end - usize::from(closed);
        let span = AstSpan {
            start: end - path.len(),
            end,
            line: None,
        };
        if type_.eq_ignore_ascii_case("class") {
            self.table.written.push(WrittenName {
                name: Identifier::new(path),
                span,
                role: NameRole::ClassPath,
            });
        } else {
            self.table.object_references.push(ObjectReference {
                class: type_.data.to_string(),
                path: path.to_string(),
                span,
            });
        }
    }

    /// The places a call's arguments must be of a type of their own:
    /// `assert`'s condition, and `Insert` and `Remove`'s (`int`s) of a dynamic
    /// array.
    fn checked_call_sites(
        &mut self,
        callee: &AstNode<Expression>,
        arguments: &AstNode<ExpressionList>,
    ) {
        let arguments: Vec<_> = arguments.expressions.iter().flatten().collect();
        match &callee.data {
            Expression::Identifier(name) if name.eq_ignore_ascii_case("assert") => {
                if let [condition] = arguments[..] {
                    self.condition("assert", condition);
                }
            }
            Expression::Identifier(name) if name.eq_ignore_ascii_case("arraycount") => {
                if let [argument] = arguments[..] {
                    self.typed(argument, Target::StaticArray);
                }
            }
            Expression::MemberAccess { operand, target }
                if target.eq_ignore_ascii_case("insert")
                    || target.eq_ignore_ascii_case("remove") =>
            {
                for argument in arguments {
                    let what = format!("an argument of `{}`", target.data.as_str());
                    let receiver = Operand::of(&operand.data);
                    self.typed(argument, Target::ArrayMethod { receiver, what });
                }
            }
            _ => {}
        }
    }

    /// Records the operator `expression` applies.
    fn operator_use(&mut self, expression: &AstNode<Expression>) {
        self.table.operator_uses.push(OperatorUse {
            span: expression.span,
            scope: self.scope,
            operand: Operand::of(&expression.data),
        });
    }

    fn expression(&mut self, expression: &AstNode<Expression>) {
        match &expression.data {
            Expression::Identifier(name) => self.refer_here(
                &[Namespace::Value, Namespace::Function],
                name,
                ReferenceKind::Read,
            ),
            Expression::Literal(literal) => self.object_literal(literal),
            Expression::New { arguments, type_ } => {
                if let Some(arguments) = arguments {
                    self.arguments(Operand::Unknown, arguments, expression.span);
                    // `new (Outer, Name, Flags) Class`
                    const PARTS: [(&str, Wanted); 3] = [
                        ("the outer object of `new`", Wanted::Object),
                        ("the name of `new`", Wanted::String),
                        ("the flags of `new`", Wanted::Int),
                    ];
                    for (argument, (what, wanted)) in arguments.expressions.iter().zip(PARTS) {
                        if let Some(argument) = argument {
                            let what = what.to_string();
                            self.typed(argument, Target::Wants { what, wanted });
                        }
                    }
                }
                let what = "the class of `new`".to_string();
                self.typed(
                    type_,
                    Target::Wants {
                        what,
                        wanted: Wanted::Class,
                    },
                );
                self.expression(type_);
            }
            Expression::MonadicPreExpression { operand, verb }
            | Expression::MonadicPostExpression { operand, verb } => {
                self.operator_use(expression);
                if matches!(verb, MonadicVerb::Increment | MonadicVerb::Decrement) {
                    self.changed(operand, None);
                }
                self.expression(operand)
            }
            Expression::DyadicExpression { lhs, verb, rhs } => {
                if !verb.is_assignment() {
                    self.operator_use(expression);
                }
                if verb.is_assignment() {
                    let target = Operand::of(&lhs.data);
                    self.table.typed_values.push(TypedValue {
                        span: rhs.span,
                        scope: self.scope,
                        value: Operand::of(&rhs.data),
                        target: if *verb == DyadicVerb::Assign {
                            Target::Assignment(target)
                        } else {
                            Target::Compound {
                                target,
                                operator: verb.to_string(),
                            }
                        },
                    });
                }
                // Compound assignments (`X += 1`) read `X`, but only to
                // update it, so they count as writes.
                if !(verb.is_assignment() && self.write_target(lhs)) {
                    if verb.is_assignment() {
                        self.changed(lhs, None);
                    }
                    self.expression(lhs);
                }
                self.expression(rhs);
            }
            Expression::Call { operand, arguments } => {
                self.checked_call_sites(operand, arguments);
                self.callee(operand);
                self.arguments(Operand::of(&operand.data), arguments, expression.span);
                self.state_transition(operand, arguments);
            }
            Expression::GlobalCall { name, arguments } => {
                // `global.F()` calls the class's version, not a state's.
                self.refer(
                    ScopeId::CLASS,
                    &[Namespace::Function],
                    name,
                    name.span,
                    ReferenceKind::Call,
                );
                self.arguments(Operand::Name(name.data.clone()), arguments, expression.span);
            }
            Expression::ArrayAccess { operand, argument } => {
                self.expression(operand);
                let what = "an array index".to_string();
                self.typed(
                    argument,
                    Target::Wants {
                        what,
                        wanted: Wanted::Int,
                    },
                );
                self.expression(argument);
            }
            Expression::DefaultAccess { operand, target } => match operand {
                Some(operand) if !is_self(operand) => {
                    self.member(Via::Default, operand, target, ReferenceKind::Read)
                }
                _ => self.refer_as(
                    ScopeId::CLASS,
                    &[Namespace::Value],
                    target,
                    target.span,
                    ReferenceKind::Read,
                    false,
                ),
            },
            Expression::StaticAccess { operand, target } => match operand {
                Some(operand) => self.member(Via::Static, operand, target, ReferenceKind::Read),
                None => self.refer_as(
                    ScopeId::CLASS,
                    &[Namespace::Function],
                    target,
                    target.span,
                    ReferenceKind::Read,
                    false,
                ),
            },
            Expression::MemberAccess { operand, target } => {
                if is_self(operand) {
                    let scope = self.table.object_scope(self.scope);
                    self.refer(
                        scope,
                        &[Namespace::Value, Namespace::Function],
                        target,
                        target.span,
                        ReferenceKind::Read,
                    );
                } else {
                    self.member(Via::Object, operand, target, ReferenceKind::Read);
                }
            }
            Expression::Cast { type_, operand } => {
                self.table.write_type(type_);
                self.expression(operand);
            }
            Expression::ParentheticalExpression(inner) => self.expression(inner),
        }
    }
}

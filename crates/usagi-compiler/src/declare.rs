//! Declarations from source: what UCC makes of a function's header
//! (`CompileDeclaration`, the function branch), so that the code can be
//! written for a class that isn't in a compiled package yet.

use usagi_core::ast::{
    FunctionArgumentModifier, FunctionDeclaration, FunctionModifierType, FunctionTypeType,
    NumericLiteral, PodType, Type,
};
use usagi_pkg::Scope;

use crate::Result;
use crate::bail;
use crate::env::Env;
use crate::types::{
    CPF_COERCE_PARM, CPF_OPTIONAL_PARM, CPF_OUT_PARM, CPF_PARM, CPF_RETURN_PARM, CPF_SKIP_PARM,
};

pub const FUNC_FINAL: u32 = 0x0000_0001;
pub const FUNC_DEFINED: u32 = 0x0000_0002;
pub const FUNC_ITERATOR: u32 = 0x0000_0004;
pub const FUNC_LATENT: u32 = 0x0000_0008;
pub const FUNC_PRE_OPERATOR: u32 = 0x0000_0010;
pub const FUNC_SINGULAR: u32 = 0x0000_0020;
pub const FUNC_SIMULATED: u32 = 0x0000_0100;
pub const FUNC_EXEC: u32 = 0x0000_0200;
pub const FUNC_NATIVE: u32 = 0x0000_0400;
pub const FUNC_EVENT: u32 = 0x0000_0800;
pub const FUNC_OPERATOR: u32 = 0x0000_1000;
pub const FUNC_STATIC: u32 = 0x0000_2000;
pub const FUNC_PUBLIC: u32 = 0x0002_0000;
pub const FUNC_PRIVATE: u32 = 0x0004_0000;
pub const FUNC_PROTECTED: u32 = 0x0008_0000;
pub const FUNC_DELEGATE: u32 = 0x0010_0000;

/// `CppTags`: how each character of an operator's symbol is written in the
/// name of its signature (`Core/Src` `UnScrCom.cpp`), from space.
const CPP_TAGS: [&str; 96] = [
    "Spc",
    "Not",
    "DoubleQuote",
    "Pound",
    "Concat",
    "Percent",
    "And",
    "SingleQuote",
    "OpenParen",
    "CloseParen",
    "Multiply",
    "Add",
    "Comma",
    "Subtract",
    "Dot",
    "Divide",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "Colon",
    "Semicolon",
    "Less",
    "Equal",
    "Greater",
    "Question",
    "At",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "OpenBracket",
    "Backslash",
    "CloseBracket",
    "Xor",
    "_",
    "Not",
    "a",
    "b",
    "c",
    "d",
    "e",
    "f",
    "g",
    "h",
    "i",
    "j",
    "k",
    "l",
    "m",
    "n",
    "o",
    "p",
    "q",
    "r",
    "s",
    "t",
    "u",
    "v",
    "w",
    "x",
    "y",
    "z",
    "OpenBrace",
    "Or",
    "CloseBrace",
    "Complement",
    "Or",
];

/// A parameter or return value as declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterHeader {
    pub name: String,
    /// The `CPF_` flags the declaration gives it (`CPF_Parm` and the
    /// modifiers').
    pub flags: u32,
}

/// What a function's declaration gives the `Function` object, before its
/// body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionHeader {
    /// The object's name: the name the function is called by, or an
    /// operator's signature (`EqualEqual_IntInt`).
    pub name: String,
    /// The name it's called by.
    pub friendly_name: String,
    /// `FUNC_` flags, without the network ones replication adds.
    pub flags: u32,
    /// The native number, or 0.
    pub native: u16,
    pub operator_precedence: u8,
    /// Its parameters in order, then its return value (`ReturnValue`) if
    /// it has one.
    pub parameters: Vec<ParameterHeader>,
}

/// The name a type has in an operator's signature.
fn signature_of(ty: &Type) -> String {
    match ty {
        Type::Pod(pod) => match pod {
            PodType::Byte => "Byte",
            PodType::Int => "Int",
            PodType::Float => "Float",
            PodType::String => "String",
            PodType::Name => "Name",
            PodType::Bool => "Bool",
        }
        .to_string(),
        Type::Array(_) => "Array".to_string(),
        Type::Class(_) => "Class".to_string(),
        Type::Struct(s) => s.data.name.string.clone(),
        Type::Enum(_) => "Byte".to_string(),
        Type::Identifier(i) => i.string.clone(),
    }
}

/// The header of a function: what `CompileDeclaration` makes of the words
/// before its body. `inherited` is the flags of the function it overrides,
/// if any.
pub fn function_header(
    declaration: &FunctionDeclaration,
    inherited: u32,
) -> Result<FunctionHeader> {
    let mut flags = FUNC_PUBLIC;
    let mut precedence = 0;
    let mut native = 0;
    let mut operator = false;
    let mut pre_operator = false;
    for ty in &declaration.types {
        match ty.type_ {
            FunctionTypeType::Function => {}
            FunctionTypeType::Event => flags |= FUNC_EVENT,
            FunctionTypeType::Delegate => flags |= FUNC_DELEGATE,
            FunctionTypeType::Operator => {
                flags |= FUNC_OPERATOR;
                operator = true;
                if let Some([argument]) = ty.arguments.as_deref() {
                    if let NumericLiteral::Integer(p) = argument.data {
                        if !(0..=255).contains(&p) {
                            bail!("Bad precedence value");
                        }
                        precedence = p as u8;
                    }
                }
            }
            FunctionTypeType::PreOperator => {
                flags |= FUNC_OPERATOR | FUNC_PRE_OPERATOR;
                operator = true;
                pre_operator = true;
            }
            FunctionTypeType::PostOperator => {
                flags |= FUNC_OPERATOR;
                operator = true;
            }
        }
    }
    for modifier in &declaration.modifiers {
        match modifier.data.type_ {
            FunctionModifierType::Native | FunctionModifierType::Intrinsic => {
                flags |= FUNC_NATIVE;
                if let Some(NumericLiteral::Integer(n)) = modifier
                    .data
                    .arguments
                    .first()
                    .map(|a| &a.data)
                    .map(|a| match a {
                        NumericLiteral::Integer(n) => NumericLiteral::Integer(*n),
                        NumericLiteral::Float(f) => NumericLiteral::Float(*f),
                    })
                {
                    native = u16::try_from(n)
                        .map_err(|_| crate::CompileError::new("Missing native id".to_string()))?;
                }
            }
            FunctionModifierType::Static => flags |= FUNC_STATIC,
            FunctionModifierType::Simulated => flags |= FUNC_SIMULATED,
            FunctionModifierType::Iterator => flags |= FUNC_ITERATOR,
            FunctionModifierType::Singular => flags |= FUNC_SINGULAR,
            FunctionModifierType::Latent => flags |= FUNC_LATENT,
            FunctionModifierType::Exec => flags |= FUNC_EXEC,
            FunctionModifierType::Final => flags |= FUNC_FINAL,
            FunctionModifierType::Private => {
                flags &= !FUNC_PUBLIC;
                flags |= FUNC_PRIVATE;
            }
            FunctionModifierType::Protected => {
                flags &= !FUNC_PUBLIC;
                flags |= FUNC_PROTECTED;
            }
            FunctionModifierType::Public => flags |= FUNC_PUBLIC,
        }
    }
    if flags & FUNC_NATIVE != 0 {
        if native != 0 && flags & FUNC_FINAL == 0 {
            bail!("Numbered native functions must be final");
        }
    } else {
        if flags & FUNC_LATENT != 0 {
            bail!("Only native functions may use 'Latent'");
        }
        if flags & FUNC_ITERATOR != 0 {
            bail!("Only native functions may use 'Iterator'");
        }
    }
    if declaration.body.is_some() {
        flags |= FUNC_DEFINED;
    }
    // `FuncInfo`'s flags are copied from the overridden function only
    // after the function has taken its own, so they never reach it.
    let _ = inherited;

    let friendly_name = declaration.name.data.string.clone();
    let mut name = friendly_name.clone();
    if operator {
        name = friendly_name
            .chars()
            .map(|c| {
                let index = (c as usize).wrapping_sub(32);
                CPP_TAGS.get(index).copied().unwrap_or("")
            })
            .collect();
        if !declaration.arguments.is_empty() {
            name.push('_');
            if pre_operator {
                name.push_str("Pre");
            }
            for argument in &declaration.arguments {
                name.push_str(&signature_of(&argument.data.type_));
            }
        }
    }

    let mut parameters = Vec::new();
    for argument in &declaration.arguments {
        let mut parameter = CPF_PARM;
        for modifier in &argument.data.modifiers {
            parameter |= match modifier {
                FunctionArgumentModifier::Coerce => CPF_COERCE_PARM,
                FunctionArgumentModifier::Optional => CPF_OPTIONAL_PARM,
                FunctionArgumentModifier::Out => CPF_OUT_PARM,
                FunctionArgumentModifier::Skip => CPF_SKIP_PARM,
            };
        }
        parameters.push(ParameterHeader {
            name: argument.data.name.data.identifier.data.string.clone(),
            flags: parameter,
        });
    }
    if declaration.return_type.is_some() {
        parameters.push(ParameterHeader {
            name: "ReturnValue".to_string(),
            flags: CPF_PARM | CPF_OUT_PARM | CPF_RETURN_PARM,
        });
    }
    Ok(FunctionHeader {
        name,
        friendly_name,
        flags,
        native,
        operator_precedence: precedence,
        parameters,
    })
}

/// The flags of the function `declaration` overrides in `class` (or the
/// state `state` of it), which its own header takes `FUNC_INHERIT` from.
pub fn inherited_flags(env: &Env, class: &Scope, state: Option<&str>, name: &str) -> Result<u32> {
    let packages = &env.packages;
    if let Some(state) = state {
        if let Some(own) = packages.find_state(class, state) {
            if let Some(parent) = packages.superclass(&own).flatten() {
                if let Some(function) = packages.find_in_state_chain(&parent, name) {
                    return Ok(function.flags);
                }
            }
        }
    }
    // A state's function overrides the class's own too (UCC looks through
    // each enclosing node, state then class, with their supers).
    let parent = if state.is_some() {
        Some(class.clone())
    } else {
        env.superclass(class)
    };
    let Some(parent) = parent else {
        return Ok(0);
    };
    Ok(match packages.find_functions(&parent, name) {
        Some(found) => found.first().map_or(0, |f| f.flags),
        None => 0,
    })
}

/// `FUNC_Net` and `FUNC_NetReliable` (`Core/Inc/UnStack.h`).
const FUNC_NET: u32 = 0x0000_0040;
const FUNC_NET_RELIABLE: u32 = 0x0000_0080;

/// The network flags of a function (`FUNC_NetFuncFlags`), which aren't
/// known until the second pass: those of the function it overrides
/// (`inherited`, its flags), else those its class's `replication` block
/// gives it (`own`: `Some(reliable)` if the block names it).
pub fn net_flags(inherited: u32, own: Option<bool>) -> u32 {
    let from_base = inherited & (FUNC_NET | FUNC_NET_RELIABLE);
    match own {
        Some(reliable) => from_base | FUNC_NET | if reliable { FUNC_NET_RELIABLE } else { 0 },
        None => from_base,
    }
}

pub const CPF_EDIT: u32 = 0x0000_0001;
pub const CPF_CONST: u32 = 0x0000_0002;
pub const CPF_INPUT: u32 = 0x0000_0004;
pub const CPF_EXPORT_OBJECT: u32 = 0x0000_0008;
pub const CPF_EDIT_CONST_ARRAY: u32 = 0x0000_0040;
pub const CPF_NATIVE: u32 = 0x0000_1000;
pub const CPF_TRANSIENT: u32 = 0x0000_2000;
pub const CPF_CONFIG: u32 = 0x0000_4000;
pub const CPF_LOCALIZED: u32 = 0x0000_8000;
pub const CPF_TRAVEL: u32 = 0x0001_0000;
pub const CPF_EDIT_CONST: u32 = 0x0002_0000;
pub const CPF_GLOBAL_CONFIG: u32 = 0x0004_0000;
pub const CPF_NO_EXPORT: u32 = 0x0080_0000;
pub const CPF_CACHE: u32 = 0x0100_0000;
pub const CPF_EDIT_INLINE: u32 = 0x0400_0000;
pub const CPF_ED_FINDABLE: u32 = 0x0800_0000;
pub const CPF_EDIT_INLINE_USE: u32 = 0x1000_0000;
pub const CPF_DEPRECATED: u32 = 0x2000_0000;
pub const CPF_EDIT_INLINE_NOTIFY: u32 = 0x4000_0000;
pub const CPF_AUTOMATED: u32 = 0x8000_0000;

/// A variable a `var` declaration makes, as UCC declares it
/// (`GetVarType`, `GetVarNameAndDim`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableHeader {
    pub name: String,
    /// The number of elements of a fixed array; 1 for any other.
    pub array_dim: i32,
    /// The `CPF_` flags the declaration gives it.
    pub flags: u32,
    /// Its editor category, or `None` if it has none.
    pub category: Option<String>,
    /// Whether it is private (`RF_Final` without `RF_Public`).
    pub private: bool,
    pub protected: bool,
}

/// The variables of a `var` declaration in class `class_name`, in order.
/// `constant` gives the value of a constant an array's size names,
/// `array_count` the size of the static array an `ArrayCount(...)` size
/// names, and
/// `auto_instanced` whether a class's objects are auto-instanced
/// (`CLASS_AutoInstancedProps`), which makes a variable of that type
/// editable inline and exportable when the property is saved
/// (`UObjectProperty::Serialize`).
pub fn variable_headers(
    class_name: &str,
    declaration: &usagi_core::ast::VarDeclaration,
    mut constant: impl FnMut(&str) -> Option<i32>,
    mut array_count: impl FnMut(&str) -> Option<i32>,
    mut auto_instanced: impl FnMut(&str) -> bool,
) -> Result<Vec<VariableHeader>> {
    use usagi_core::ast::VarModifier;
    let mut flags = 0;
    let mut private = false;
    let mut protected = false;
    for modifier in &declaration.modifiers {
        flags |= match modifier.data {
            VarModifier::Automated => {
                CPF_AUTOMATED | CPF_EDIT | CPF_EDIT_INLINE | CPF_EDIT_INLINE_NOTIFY
            }
            VarModifier::Cache => CPF_CACHE,
            VarModifier::Config => CPF_CONFIG,
            VarModifier::Const => CPF_CONST,
            VarModifier::Deprecated => CPF_DEPRECATED,
            VarModifier::EdFindable => CPF_ED_FINDABLE,
            VarModifier::EditConst => CPF_EDIT_CONST,
            VarModifier::EditConstArray => CPF_EDIT_CONST_ARRAY,
            VarModifier::EditInline => CPF_EDIT_INLINE,
            VarModifier::EditInlineNotify => CPF_EDIT_INLINE | CPF_EDIT_INLINE_NOTIFY,
            VarModifier::EditInlineUse => CPF_EDIT_INLINE | CPF_EDIT_INLINE_USE,
            VarModifier::Export => CPF_EXPORT_OBJECT,
            VarModifier::GlobalConfig => CPF_GLOBAL_CONFIG | CPF_CONFIG,
            VarModifier::Input => CPF_INPUT,
            VarModifier::Localized => CPF_LOCALIZED,
            VarModifier::Native => CPF_NATIVE,
            VarModifier::NoExport => CPF_NO_EXPORT,
            VarModifier::Private => {
                private = true;
                protected = false;
                0
            }
            VarModifier::Protected => {
                protected = true;
                0
            }
            VarModifier::Public => {
                private = false;
                0
            }
            VarModifier::Transient => CPF_TRANSIENT,
            VarModifier::Travel => CPF_TRAVEL,
        };
    }
    let mut category = None;
    if let Some(c) = &declaration.category {
        flags |= CPF_EDIT;
        if !c.data.is_empty() {
            category = Some(c.data.clone());
        }
    }
    // Editable with no category: the class's name.
    if flags & CPF_EDIT != 0 && category.is_none() {
        category = Some(class_name.to_string());
    }
    if let Type::Identifier(name) = &declaration.type_ {
        if auto_instanced(&name.string) {
            flags |= CPF_EDIT_INLINE | CPF_EXPORT_OBJECT;
        }
        // `UPointerProperty::Link` makes it transient.
        if name.string.eq_ignore_ascii_case("pointer") {
            flags |= CPF_TRANSIENT;
        }
    }
    names_to_headers(
        &declaration.names,
        flags,
        category,
        private,
        protected,
        &mut constant,
        &mut array_count,
    )
}

/// One header for each name of a declaration, with its fixed array size.
pub(crate) fn names_to_headers(
    names: &[usagi_core::ast::AstNode<usagi_core::ast::VarName>],
    flags: u32,
    category: Option<String>,
    private: bool,
    protected: bool,
    constant: &mut dyn FnMut(&str) -> Option<i32>,
    array_count: &mut dyn FnMut(&str) -> Option<i32>,
) -> Result<Vec<VariableHeader>> {
    use usagi_core::ast::VarSize;
    let mut headers = Vec::new();
    for name in names {
        let array_dim = match &name.data.size {
            None => 1,
            Some(size) => {
                let dim = match &size.data {
                    VarSize::IntegerLiteral(n) => match n.data {
                        NumericLiteral::Integer(n) => n,
                        NumericLiteral::Float(_) => bail!("Bad or missing array size"),
                    },
                    VarSize::Identifier(id) => match constant(&id.data.string) {
                        Some(n) => n,
                        None => bail!("Bad or missing array size"),
                    },
                    // UCC's `GetConstInt` takes `ArrayCount(array)`.
                    VarSize::ArrayCount(id) => match array_count(&id.data.string) {
                        Some(n) if n > 1 => n,
                        Some(_) => bail!("ArrayCount argument is not an array"),
                        None => bail!("Bad or missing expression in 'ArrayCount'"),
                    },
                };
                if dim <= 1 || dim > 2048 {
                    bail!("Illegal array size {dim}");
                }
                dim
            }
        };
        headers.push(VariableHeader {
            name: name.data.identifier.data.string.clone(),
            array_dim,
            flags,
            category: category.clone(),
            private,
            protected,
        });
    }
    Ok(headers)
}

/// The variable a delegate declaration makes: `__Name__Delegate`.
pub fn delegate_variable(friendly_name: &str) -> VariableHeader {
    VariableHeader {
        name: format!("__{friendly_name}__Delegate"),
        array_dim: 1,
        flags: 0,
        category: None,
        private: false,
        protected: false,
    }
}

/// The type of a variable, with the classes, enums and structs it names
/// found (`GetVarType`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarType {
    /// A byte, and the enum it takes its values from.
    Byte(Option<String>),
    Int,
    Bool,
    Float,
    Name,
    Str,
    /// An object of a class, by name.
    Object(String),
    /// A class (`class<Meta>`), by its meta class's name.
    Class(String),
    /// A struct: its path, or its name if it's declared in the same file.
    Struct(String),
    /// A dynamic array.
    Array(Box<VarType>),
    /// A native pointer.
    Pointer,
}

/// Finds what `ty` names, from `class`: first a class of that name in any
/// package, then an enum or struct in scope.
pub fn resolve_type(env: &Env, class: &Scope, ty: &Type) -> Result<VarType> {
    use crate::env::Field;
    Ok(match ty {
        Type::Pod(pod) => match pod {
            PodType::Byte => VarType::Byte(None),
            PodType::Int => VarType::Int,
            PodType::Float => VarType::Float,
            PodType::String => VarType::Str,
            PodType::Name => VarType::Name,
            PodType::Bool => VarType::Bool,
        },
        Type::Array(inner) => VarType::Array(Box::new(resolve_type(env, class, inner)?)),
        Type::Class(meta) => {
            let found = env.find_cls_by_name(class, &meta.data.string);
            match found {
                Ok(found) => VarType::Class(last_segment(&env.cls_path(&found))),
                Err(_) => bail!(
                    "'class': Limitor '{}' is not a class name",
                    meta.data.string
                ),
            }
        }
        Type::Enum(declaration) => VarType::Byte(Some(declaration.data.name.string.clone())),
        Type::Struct(declaration) => VarType::Struct(declaration.data.name.string.clone()),
        Type::Identifier(name) => {
            if name.string.eq_ignore_ascii_case("class") {
                return Ok(VarType::Class("Object".to_string()));
            }
            if name.string.eq_ignore_ascii_case("pointer") {
                return Ok(VarType::Pointer);
            }
            // `Class.Member`: an enum or struct of another class.
            let (owner, member) = match name.string.split_once('.') {
                Some((owner, member)) => (Some(owner), member),
                None => (None, name.string.as_str()),
            };
            let mut scope = class.clone();
            match owner {
                Some(owner) => match env.find_class_by_name(class, owner) {
                    Ok(found) => scope = found,
                    Err(_) => bail!("Unrecognized type '{}'", name.string),
                },
                None => {
                    if let Ok(found) = env.find_cls_by_name(class, member) {
                        return Ok(VarType::Object(last_segment(&env.cls_path(&found))));
                    }
                }
            }
            match env.find_type_field(&scope, member)? {
                Some(Field::Enum(scope)) => VarType::Byte(Some(last_segment(&env.path(&scope)))),
                Some(Field::Struct(scope)) => VarType::Struct(env.path(&scope)),
                _ => bail!("Unrecognized type '{}'", name.string),
            }
        }
    })
}

fn last_segment(path: &str) -> String {
    path.rsplit('.').next().unwrap_or(path).to_string()
}

/// The type of each variable of a `var` declaration. A size after the name
/// of a dynamic array's declaration (`array<int> V[2]`) replaces the
/// dynamic dimension (`GetVarNameAndDim` sets `ArrayDim` over the 0 that
/// marks a dynamic array), so it's a fixed array of the element type.
pub fn variable_types(
    env: &Env,
    class: &Scope,
    declaration: &usagi_core::ast::VarDeclaration,
) -> Vec<Result<VarType>> {
    types_of_names(env, class, &declaration.type_, &declaration.names)
}

fn types_of_names(
    env: &Env,
    class: &Scope,
    ty: &Type,
    names: &[usagi_core::ast::AstNode<usagi_core::ast::VarName>],
) -> Vec<Result<VarType>> {
    names
        .iter()
        .map(|name| match (ty, &name.data.size) {
            (Type::Array(inner), Some(_)) => resolve_type(env, class, inner),
            (ty, _) => resolve_type(env, class, ty),
        })
        .collect()
}

/// The type of each member of a struct, in order.
pub fn struct_member_types(
    env: &Env,
    class: &Scope,
    declaration: &usagi_core::ast::StructDeclaration,
) -> Vec<Result<VarType>> {
    declaration
        .members
        .iter()
        .flat_map(|m| types_of_names(env, class, &m.data.type_, &m.data.names))
        .collect()
}

/// A variable as `UProperty::Link` places it. `local_struct` gives the
/// size of a struct declared in the same file that isn't in a package yet.
pub fn layout_item(
    env: &Env,
    ty: &VarType,
    dim: i32,
    local_struct: &dyn Fn(&str) -> Option<usize>,
) -> Result<crate::env::LayoutItem> {
    use crate::env::LayoutItem;
    let dim = usize::try_from(dim.max(1)).unwrap_or(1);
    Ok(match ty {
        VarType::Byte(_) => LayoutItem::new(1, 1, dim),
        VarType::Int
        | VarType::Float
        | VarType::Name
        | VarType::Object(_)
        | VarType::Class(_)
        | VarType::Pointer => LayoutItem::new(4, 4, dim),
        VarType::Bool => LayoutItem::bool(dim),
        VarType::Str | VarType::Array(_) => LayoutItem::new(12, 4, dim),
        VarType::Struct(name) => {
            let size = match local_struct(name) {
                Some(size) => size,
                // By path: the class that declares it, then its name.
                None => match name.rsplit_once('.') {
                    Some((owner, member)) => {
                        let Some(owner) = env.packages.class_scope(owner) else {
                            bail!("Unrecognized type '{name}'");
                        };
                        match env.find_field(&owner, member)? {
                            Some(crate::env::Field::Struct(scope)) => env.struct_size(&scope)?,
                            _ => bail!("Unrecognized type '{name}'"),
                        }
                    }
                    None => bail!("Unrecognized type '{name}'"),
                },
            };
            LayoutItem::of_struct(size, dim)
        }
    })
}

/// The size of a struct in memory, as `UProperty::Link` works it out:
/// the size of the struct it extends (`parent_size`), then its members.
pub fn struct_size(
    env: &Env,
    parent_size: usize,
    header: &StructHeader,
    types: &[Result<VarType>],
    local_struct: &dyn Fn(&str) -> Option<usize>,
) -> Result<usize> {
    let mut items = Vec::new();
    for (member, ty) in header.members.iter().zip(types) {
        let ty = ty.clone()?;
        items.push(layout_item(env, &ty, member.array_dim, local_struct)?);
    }
    Ok(crate::env::layout_size(parent_size, &items))
}

/// The struct a `struct X extends Y` names: `Y` in scope, or `Class.Y`.
pub fn struct_parent(
    env: &Env,
    class: &Scope,
    declaration: &usagi_core::ast::StructDeclaration,
) -> Result<Option<Scope>> {
    let Some(parent) = &declaration.parent else {
        return Ok(None);
    };
    let (owner, member) = match parent.string.split_once('.') {
        Some((owner, member)) => (Some(owner), member),
        None => (None, parent.string.as_str()),
    };
    let scope = match owner {
        Some(owner) => match env.find_class_by_name(class, owner) {
            Ok(found) => found,
            Err(_) => bail!("'struct': Can't find parent struct class '{owner}'"),
        },
        None => class.clone(),
    };
    match env.find_field(&scope, member)? {
        Some(crate::env::Field::Struct(found)) => Ok(Some(found)),
        _ => bail!("'extends': Parent struct '{}' not found", parent.string),
    }
}

/// What a `const` declaration makes: its name and the value as written
/// (`CompileConst` keeps the text from just after the `=` to the end of the
/// value's token, spaces included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstHeader {
    pub name: String,
    pub value: String,
}

/// The constant `declaration` makes, with `source` the text it's in.
pub fn const_header(
    source: &str,
    declaration: &usagi_core::ast::ConstDeclaration,
) -> Result<ConstHeader> {
    // From just after the `=`, so with the space after it if there is one.
    let (name_end, span) = (declaration.name.span.end, &declaration.value.span);
    let start = source
        .get(name_end..span.start)
        .and_then(|between| between.find('='))
        .map(|at| name_end + at + 1);
    let Some(text) = start.and_then(|start| source.get(start..span.end)) else {
        bail!("const {}: Missing value", declaration.name.string);
    };
    Ok(ConstHeader {
        name: declaration.name.string.clone(),
        value: text.to_string(),
    })
}

/// The tags of an enum, checked as `CompileEnum` checks them.
pub fn enum_tags(declaration: &usagi_core::ast::EnumDeclaration) -> Result<Vec<String>> {
    let mut tags: Vec<String> = Vec::new();
    for tag in &declaration.values {
        if tags.iter().any(|t| t.eq_ignore_ascii_case(&tag.string)) {
            bail!("Duplicate enumeration tag {}", tag.string);
        }
        tags.push(tag.string.clone());
        if tags.len() > 255 {
            bail!("Exceeded maximum of 255 enumerators");
        }
    }
    if tags.is_empty() {
        bail!("Enumeration must contain at least one enumerator");
    }
    Ok(tags)
}

pub const STRUCT_NATIVE: u32 = 0x1;
pub const STRUCT_EXPORT: u32 = 0x2;
pub const STRUCT_LONG: u32 = 0x4;
pub const STRUCT_INIT: u32 = 0x8;
/// What a struct takes from the struct it extends (`STRUCT_Inherit`).
pub const STRUCT_INHERIT: u32 = STRUCT_LONG;

/// What a `struct` declaration makes: its flags and member variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructHeader {
    pub name: String,
    /// `STRUCT_` flags, taking the extended struct's `parent_flags`.
    pub flags: u32,
    pub members: Vec<VariableHeader>,
}

/// The struct `declaration` makes. `parent_flags` is the flags of the struct
/// it extends, if any. `constant` and `array_count` are as for
/// [`variable_headers`].
pub fn struct_header(
    declaration: &usagi_core::ast::StructDeclaration,
    parent_flags: u32,
    mut constant: impl FnMut(&str) -> Option<i32>,
    mut array_count: impl FnMut(&str) -> Option<i32>,
    mut auto_instanced: impl FnMut(&str) -> bool,
) -> Result<StructHeader> {
    use usagi_core::ast::{StructModifier, StructVarModifier};
    let mut flags = 0;
    for modifier in &declaration.modifiers {
        flags |= match modifier.data {
            StructModifier::Native => STRUCT_NATIVE,
            StructModifier::Export => STRUCT_EXPORT,
            StructModifier::Long => STRUCT_LONG,
            StructModifier::Init => STRUCT_INIT,
            StructModifier::Transient => 0,
        };
    }
    flags |= parent_flags & STRUCT_INHERIT;
    let name = declaration.name.data.string.clone();
    let mut members = Vec::new();
    for member in &declaration.members {
        let member = &member.data;
        let mut flags = 0;
        let (mut private, mut protected) = (false, false);
        for modifier in &member.modifiers {
            flags |= match modifier {
                StructVarModifier::Config => CPF_CONFIG,
                StructVarModifier::Const => CPF_CONST,
                StructVarModifier::EdFindable => CPF_ED_FINDABLE,
                StructVarModifier::EditConst => CPF_EDIT_CONST,
                StructVarModifier::EditConstArray => CPF_EDIT_CONST_ARRAY,
                StructVarModifier::EditInline => CPF_EDIT_INLINE,
                StructVarModifier::EditInlineNotify => CPF_EDIT_INLINE | CPF_EDIT_INLINE_NOTIFY,
                StructVarModifier::EditInlineUse => CPF_EDIT_INLINE | CPF_EDIT_INLINE_USE,
                StructVarModifier::Export => CPF_EXPORT_OBJECT,
                StructVarModifier::GlobalConfig => CPF_GLOBAL_CONFIG | CPF_CONFIG,
                StructVarModifier::Localized => CPF_LOCALIZED,
                StructVarModifier::NoExport => CPF_NO_EXPORT,
                StructVarModifier::Private => {
                    private = true;
                    protected = false;
                    0
                }
                StructVarModifier::Protected => {
                    protected = true;
                    0
                }
                StructVarModifier::Public => {
                    private = false;
                    0
                }
                StructVarModifier::Transient => CPF_TRANSIENT,
            };
        }
        if let Type::Identifier(class) = &member.type_ {
            if auto_instanced(&class.string) {
                flags |= CPF_EDIT_INLINE | CPF_EXPORT_OBJECT;
            }
            if class.string.eq_ignore_ascii_case("pointer") {
                flags |= CPF_TRANSIENT;
            }
        }
        // An editable member's category is the struct's name.
        let mut category = None;
        if member.is_editable {
            flags |= CPF_EDIT;
            category = Some(name.clone());
        }
        members.extend(names_to_headers(
            &member.names,
            flags,
            category,
            private,
            protected,
            &mut constant,
            &mut array_count,
        )?);
    }
    Ok(StructHeader {
        name,
        flags,
        members,
    })
}

/// The constants a function's code declares, wherever in it. UCC makes
/// them the class's (`CompileConst( Class )`).
pub fn function_consts(
    function: &usagi_core::ast::FunctionDeclaration,
) -> Vec<&usagi_core::ast::AstNode<usagi_core::ast::ConstDeclaration>> {
    use usagi_core::ast::{CodeStatement, CodeStatementOrBlock, FunctionBodyStatement};

    fn block<'a>(
        b: &'a CodeStatementOrBlock,
        out: &mut Vec<&'a usagi_core::ast::AstNode<usagi_core::ast::ConstDeclaration>>,
    ) {
        match b {
            CodeStatementOrBlock::CodeBlock(block) => {
                for s in &block.statements {
                    statement(&s.data, out);
                }
            }
            CodeStatementOrBlock::CodeStatement(s) => statement(&s.data, out),
        }
    }
    fn statement<'a>(
        s: &'a CodeStatement,
        out: &mut Vec<&'a usagi_core::ast::AstNode<usagi_core::ast::ConstDeclaration>>,
    ) {
        match s {
            CodeStatement::ConstDeclaration(c) => out.push(c),
            CodeStatement::ForEach(f) => block(&f.body.data, out),
            CodeStatement::For(f) => block(&f.body.data, out),
            CodeStatement::While(w) => block(&w.body.data, out),
            CodeStatement::DoUntil(d) => block(&d.body.data, out),
            CodeStatement::Switch(sw) => {
                for case in &sw.cases {
                    for s in &case.statements {
                        statement(&s.data, out);
                    }
                }
            }
            CodeStatement::Conditional(c) => {
                if let Some(body) = &c.if_statement.body {
                    block(&body.data, out);
                }
                for elif in &c.elif_statements {
                    block(&elif.body.data, out);
                }
                if let Some(e) = &c.else_statement {
                    block(&e.body.data, out);
                }
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    if let Some(body) = &function.body {
        for s in &body.statements {
            match s {
                FunctionBodyStatement::ConstDeclaration(c) => out.push(c),
                FunctionBodyStatement::CodeStatement(s) => statement(&s.data, &mut out),
                FunctionBodyStatement::LocalDeclaration(_) => {}
            }
        }
    }
    out
}

/// The constants a function's code declares after the declarations that
/// open its body (the `local`s and `const`s before its first command), in
/// the order the code has them. UCC's first pass stops at the first command,
/// so it makes these in the second pass, when it compiles the code.
pub fn late_consts(
    function: &usagi_core::ast::FunctionDeclaration,
) -> Vec<&usagi_core::ast::AstNode<usagi_core::ast::ConstDeclaration>> {
    use usagi_core::ast::FunctionBodyStatement;
    let Some(body) = &function.body else {
        return Vec::new();
    };
    let Some(first) = body.statements.iter().find_map(|s| match s {
        FunctionBodyStatement::CodeStatement(c) => Some(c.span.start),
        _ => None,
    }) else {
        return Vec::new();
    };
    let mut consts = function_consts(function);
    consts.retain(|c| c.span.start >= first);
    consts.sort_by_key(|c| c.span.start);
    consts
}

pub const CLASS_ABSTRACT: u32 = 0x0000_0001;
pub const CLASS_COMPILED: u32 = 0x0000_0002;
pub const CLASS_CONFIG: u32 = 0x0000_0004;
pub const CLASS_TRANSIENT: u32 = 0x0000_0008;
pub const CLASS_PARSED: u32 = 0x0000_0010;
pub const CLASS_LOCALIZED: u32 = 0x0000_0020;
pub const CLASS_SAFE_REPLACE: u32 = 0x0000_0040;
pub const CLASS_NO_EXPORT: u32 = 0x0000_0100;
pub const CLASS_PLACEABLE: u32 = 0x0000_0200;
pub const CLASS_PER_OBJECT_CONFIG: u32 = 0x0000_0400;
pub const CLASS_NATIVE_REPLICATION: u32 = 0x0000_0800;
pub const CLASS_EDIT_INLINE_NEW: u32 = 0x0000_1000;
pub const CLASS_COLLAPSE_CATEGORIES: u32 = 0x0000_2000;
pub const CLASS_EXPORT_STRUCTS: u32 = 0x0000_4000;
pub const CLASS_AUTO_INSTANCED_PROPS: u32 = 0x0020_0000;
pub const CLASS_HIDE_DROP_DOWN: u32 = 0x0040_0000;
pub const CLASS_NO_CACHE_EXPORT: u32 = 0x0080_0000;
pub const CLASS_PARSE_CONFIG: u32 = 0x0100_0000;
pub const CLASS_CACHEABLE: u32 = 0x0200_0000;
/// `CLASS_Inherit` (`Core/Inc/UnObjBas.h`).
const CLASS_INHERIT: u32 = CLASS_TRANSIENT
    | CLASS_CONFIG
    | CLASS_LOCALIZED
    | CLASS_SAFE_REPLACE
    | 0x0000_0080
    | CLASS_PER_OBJECT_CONFIG
    | CLASS_PLACEABLE
    | 0x0000_8000
    | 0x0001_0000
    | 0x0002_0000
    | 0x0004_0000
    | 0x0008_0000
    | CLASS_CACHEABLE;
/// `CLASS_ScriptInherit`: what a class takes from its superclass.
pub const CLASS_SCRIPT_INHERIT: u32 =
    CLASS_INHERIT | CLASS_EDIT_INLINE_NEW | CLASS_COLLAPSE_CATEGORIES | CLASS_AUTO_INSTANCED_PROPS;

/// What a class takes from the class it extends.
#[derive(Debug, Clone, Default)]
pub struct ParentClass {
    pub flags: u32,
    pub config_name: String,
    pub hide_categories: Vec<String>,
    /// Whether it's native (`RF_Native`).
    pub native: bool,
}

/// What a class declaration makes of the class record
/// (`CompileDeclaration` for `class`, then the end of the first pass).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassHeader {
    /// `CLASS_` flags as saved: with `CLASS_Parsed` and `CLASS_Compiled`.
    pub flags: u32,
    /// Whether the source says `native`. A class that C++ declares is
    /// native without it (`Console`, `SavedMove`): the existing class
    /// keeps `RF_Native`.
    pub native: bool,
    pub config_name: String,
    pub hide_categories: Vec<String>,
    pub guid: [u32; 4],
}

fn modifier_names(modifier: &usagi_core::ast::ClassModifier, what: &str) -> Result<Vec<String>> {
    use usagi_core::ast::Expression;
    let Some(arguments) = &modifier.arguments else {
        bail!("'{what}': Missing '('");
    };
    let mut names = Vec::new();
    for argument in &arguments.data.expressions {
        match argument.as_deref().map(|a| &a.data) {
            Some(Expression::Identifier(name)) => names.push(name.data.string.clone()),
            _ => bail!("{what}: Expected category name"),
        }
    }
    Ok(names)
}

/// The class `declaration` makes. `uses` says whether any of the class's own
/// variables has a `CPF_` flag, directly or through a struct or array it
/// holds.
pub fn class_header(
    declaration: &usagi_core::ast::ClassDeclaration,
    parent: Option<&ParentClass>,
    mut constant: impl FnMut(&str) -> Option<i32>,
    mut uses: impl FnMut(u32) -> bool,
) -> Result<ClassHeader> {
    use usagi_core::ast::{ClassModifierType as M, Expression, Literal, NumericLiteral};
    let mut flags = parent.map_or(0, |p| p.flags & CLASS_SCRIPT_INHERIT);
    // A class with no superclass starts with the config `System`
    // (`UClass::UClass`).
    let mut config_name = parent.map_or("System".to_string(), |p| p.config_name.clone());
    let mut hide_categories = parent.map_or(Vec::new(), |p| p.hide_categories.clone());
    let mut native = false;
    let mut guid = [0u32; 4];
    for modifier in &declaration.modifiers {
        match modifier.data.type_.data {
            M::Intrinsic | M::Native => {
                if parent.is_some_and(|p| !p.native) {
                    bail!("Native classes cannot expand non-native classes");
                }
                native = true;
            }
            M::NoExport => flags |= CLASS_NO_EXPORT,
            M::EditInlineNew => flags |= CLASS_EDIT_INLINE_NEW,
            M::NotEditInlineNew => flags &= !CLASS_EDIT_INLINE_NEW,
            M::Placeable => flags |= CLASS_PLACEABLE,
            M::NotPlaceable => flags &= !CLASS_PLACEABLE,
            M::HideDropDown => flags |= CLASS_HIDE_DROP_DOWN,
            M::NativeReplication => flags |= CLASS_NATIVE_REPLICATION,
            M::CacheExempt => flags |= CLASS_NO_CACHE_EXPORT,
            M::ExportStructs => flags |= CLASS_EXPORT_STRUCTS,
            M::DependsOn => {}
            M::PerObjectConfig => flags |= CLASS_PER_OBJECT_CONFIG,
            M::Abstract => flags |= CLASS_ABSTRACT,
            M::Instanced => flags |= CLASS_AUTO_INSTANCED_PROPS,
            M::Guid => {
                let Some(arguments) = &modifier.data.arguments else {
                    bail!("'Guid': Missing '('");
                };
                if arguments.data.expressions.len() != 4 {
                    bail!("'Guid': Missing ','");
                }
                for (slot, argument) in guid.iter_mut().zip(&arguments.data.expressions) {
                    *slot = match argument.as_deref().map(|a| &a.data) {
                        Some(Expression::Literal(l)) => match &l.data {
                            Literal::Numeric(n) => match n.data {
                                NumericLiteral::Integer(i) => i as u32,
                                NumericLiteral::Float(_) => bail!("Missing constant integer"),
                            },
                            _ => bail!("Missing constant integer"),
                        },
                        Some(Expression::Identifier(name)) => match constant(&name.data.string) {
                            Some(i) => i as u32,
                            None => bail!("Missing constant integer"),
                        },
                        _ => bail!("Missing constant integer"),
                    };
                }
            }
            M::Transient => flags |= CLASS_TRANSIENT,
            M::Config => {
                if let Some(arguments) = &modifier.data.arguments {
                    match arguments
                        .data
                        .expressions
                        .first()
                        .and_then(|a| a.as_deref())
                    {
                        Some(a) => match &a.data {
                            Expression::Identifier(name) => config_name = name.data.string.clone(),
                            _ => bail!("config: Missing configuration name"),
                        },
                        None => bail!("config: Missing configuration name"),
                    }
                }
            }
            M::SafeReplace => flags |= CLASS_SAFE_REPLACE,
            M::HideCategories => {
                for name in modifier_names(&modifier.data, "HideCategories")? {
                    hide_categories.push(name);
                }
            }
            M::ShowCategories => {
                for name in modifier_names(&modifier.data, "ShowCategories")? {
                    hide_categories.retain(|c| !c.eq_ignore_ascii_case(&name));
                }
            }
            M::CollapseCategories => flags |= CLASS_COLLAPSE_CATEGORIES,
            M::DontCollapseCategories => flags &= !CLASS_COLLAPSE_CATEGORIES,
            M::ParseConfig => flags |= CLASS_PARSE_CONFIG,
        }
    }
    if flags & CLASS_NO_EXPORT != 0 && !native {
        bail!("'noexport': Only valid for native classes");
    }
    // Once its first pass is done.
    flags |= CLASS_PARSED | CLASS_COMPILED;
    if uses(CPF_CONFIG) {
        flags |= CLASS_CONFIG;
    }
    if uses(CPF_LOCALIZED) {
        flags |= CLASS_LOCALIZED;
    }
    if uses(CPF_CACHE) {
        flags |= CLASS_CACHEABLE;
    }
    Ok(ClassHeader {
        flags,
        native,
        config_name,
        hide_categories,
        guid,
    })
}

fn compiled_type_has(env: &Env, ty: &usagi_pkg::Type, flag: u32) -> bool {
    use usagi_pkg::{StructRef, Type};
    match ty {
        Type::Array(inner) => compiled_type_has(env, inner, flag),
        Type::Struct(_, Some(StructRef::Script(scope))) => struct_has_flag(env, scope, flag),
        _ => false,
    }
}

/// Whether a compiled struct has a member with `flag`, in itself or the
/// structs it extends or holds (`ClassHasPropsWithFlagsStruct`).
pub fn struct_has_flag(env: &Env, structure: &Scope, flag: u32) -> bool {
    let mut current = Some(structure.clone());
    for _ in 0..64 {
        let Some(scope) = current else {
            return false;
        };
        let Some(properties) = env.packages.own_properties(&scope) else {
            return false;
        };
        if properties
            .iter()
            .any(|p| p.flags & flag != 0 || compiled_type_has(env, &p.ty, flag))
        {
            return true;
        }
        current = env.superclass(&scope);
    }
    false
}

/// Whether a variable of type `ty` has `flag` in what it holds: the type's
/// struct's members, or an array's elements. `local` gives the flags of
/// the members of a struct declared in the same file.
pub fn type_has_flag(
    env: &Env,
    ty: &VarType,
    flag: u32,
    local: &dyn Fn(&str) -> Option<bool>,
) -> bool {
    match ty {
        VarType::Array(inner) => type_has_flag(env, inner, flag, local),
        VarType::Struct(name) => match local(name) {
            Some(has) => has,
            None => match name.rsplit_once('.') {
                Some((owner, member)) => env
                    .packages
                    .class_scope(owner)
                    .and_then(|owner| env.find_type_field(&owner, member).ok().flatten())
                    .is_some_and(|f| match f {
                        crate::env::Field::Struct(scope) => struct_has_flag(env, &scope, flag),
                        _ => false,
                    }),
                None => false,
            },
        },
        _ => false,
    }
}

/// The packages a class imports (`PackageImports`): its own package, then
/// for each class it extends, that class's package and what it imports.
pub fn package_imports(env: &Env, class: &Scope) -> Vec<String> {
    let mut imports: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !imports.iter().any(|i| i.eq_ignore_ascii_case(name)) {
            imports.push(name.to_string());
        }
    };
    add(&class.package.name);
    let mut current = env.superclass(class);
    for _ in 0..64 {
        let Some(scope) = current else {
            break;
        };
        add(&scope.package.name);
        if let Ok((record, _)) = scope.package.class(scope.export) {
            for n in record.package_imports {
                add(scope.package.name(n.0 as usize));
            }
        }
        current = env.superclass(&scope);
    }
    imports
}

/// The names the engine fixes the indices of for the events it sends
/// (`NAME_PROBEMIN` to `NAME_PROBEMAX`, `Core/Inc/UnNames.h`): a state's
/// probe and ignore masks have a bit for each, by its index less 300.
const PROBE_NAMES: [(u32, &str); 63] = [
    (301, "Destroyed"),
    (302, "GainedChild"),
    (303, "LostChild"),
    (304, "Created"),
    (305, "Probe5"),
    (306, "Trigger"),
    (307, "UnTrigger"),
    (308, "Timer"),
    (309, "HitWall"),
    (310, "Falling"),
    (311, "Landed"),
    (312, "PhysicsVolumeChange"),
    (313, "Touch"),
    (314, "UnTouch"),
    (315, "Bump"),
    (316, "BeginState"),
    (317, "EndState"),
    (318, "BaseChange"),
    (319, "Attach"),
    (320, "Detach"),
    (321, "ActorEntered"),
    (322, "ActorLeaving"),
    (323, "ZoneChange"),
    (324, "AnimEnd"),
    (325, "EndedRotation"),
    (326, "InterpolateEnd"),
    (327, "EncroachingOn"),
    (328, "EncroachedBy"),
    (329, "NotifyTurningInPlace"),
    (330, "HeadVolumeChange"),
    (331, "PostTouch"),
    (332, "PawnEnteredVolume"),
    (333, "MayFall"),
    (334, "CheckDirectionChange"),
    (335, "PawnLeavingVolume"),
    (336, "Tick"),
    (337, "PlayerTick"),
    (338, "ModifyVelocity"),
    (339, "CheckMovementTransition"),
    (340, "SeePlayer"),
    (341, "EnemyNotVisible"),
    (342, "HearNoise"),
    (343, "UpdateEyeHeight"),
    (344, "SeeMonster"),
    (345, "SeeFriend"),
    (346, "SpecialHandling"),
    (347, "BotDesireability"),
    (348, "NotifyBump"),
    (349, "NotifyPhysicsVolumeChange"),
    (350, "AIHearSound"),
    (351, "NotifyHeadVolumeChange"),
    (352, "NotifyLanded"),
    (353, "NotifyHitWall"),
    (354, "PostNetReceive"),
    (355, "PreBeginPlay"),
    (356, "BeginPlay"),
    (357, "PostBeginPlay"),
    (358, "Probe58"),
    (359, "PhysicsChangedFor"),
    (360, "ActorEnteredVolume"),
    (361, "ActorLeavingVolume"),
    (362, "PrepareForMove"),
    (363, "All"),
];

/// The bit of a probe function in a state's masks, by name.
pub fn probe_bit(name: &str) -> Option<u64> {
    PROBE_NAMES
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(index, _)| 1u64 << (index - 300))
}

/// The probe mask of a class or state (`PostParse`): the probe functions it
/// defines, and those of the class or state it extends (`inherited`).
pub fn probe_mask<'a>(
    functions: impl IntoIterator<Item = &'a FunctionDeclaration>,
    inherited: u64,
) -> u64 {
    let mut mask = inherited;
    for function in functions {
        if function.body.is_some() {
            if let Some(bit) = probe_bit(&function.name.string) {
                mask |= bit;
            }
        }
    }
    mask
}

pub const STATE_EDITABLE: u32 = 0x0000_0001;
pub const STATE_AUTO: u32 = 0x0000_0002;
pub const STATE_SIMULATED: u32 = 0x0000_0004;

/// What a state declaration makes of the state's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateHeader {
    pub probe_mask: u64,
    pub ignore_mask: u64,
    /// `STATE_` flags.
    pub flags: u32,
}

/// The record of the state `declaration` makes. `inherited_probes` is the
/// probe mask of the state it extends, or overrides in a superclass.
pub fn state_header(
    declaration: &usagi_core::ast::StateDeclaration,
    inherited_probes: u64,
) -> StateHeader {
    use usagi_core::ast::{StateModifier, StateStatement};
    let mut flags = 0;
    if declaration.is_editable {
        flags |= STATE_EDITABLE;
    }
    for modifier in &declaration.modifiers {
        flags |= match modifier {
            StateModifier::Auto => STATE_AUTO,
            StateModifier::Simulated => STATE_SIMULATED,
        };
    }
    let functions = declaration.statements.iter().filter_map(|s| match s {
        StateStatement::FunctionDeclaration(f) => Some(&f.data),
        _ => None,
    });
    let mut ignore_mask = u64::MAX;
    for ignored in &declaration.ignores {
        if let Some(bit) = probe_bit(&ignored.string) {
            ignore_mask &= !bit;
        }
    }
    StateHeader {
        probe_mask: probe_mask(functions, inherited_probes),
        ignore_mask,
        flags,
    }
}

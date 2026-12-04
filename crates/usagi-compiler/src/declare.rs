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
                        .map_err(|_| crate::CompileError("Missing native id".to_string()))?;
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
    let Some(parent) = env.superclass(class) else {
        return Ok(0);
    };
    Ok(match packages.find_functions(&parent, name) {
        Some(found) => found.first().map_or(0, |f| f.flags),
        None => 0,
    })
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
/// `constant` gives the value of a constant an array's size names, and
/// `auto_instanced` whether a class's objects are auto-instanced
/// (`CLASS_AutoInstancedProps`), which makes a variable of that type
/// editable inline and exportable when the property is saved
/// (`UObjectProperty::Serialize`).
pub fn variable_headers(
    class_name: &str,
    declaration: &usagi_core::ast::VarDeclaration,
    mut constant: impl FnMut(&str) -> Option<i32>,
    mut auto_instanced: impl FnMut(&str) -> bool,
) -> Result<Vec<VariableHeader>> {
    use usagi_core::ast::{VarModifier, VarSize};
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
    }
    let dynamic = matches!(declaration.type_, Type::Array(_));
    let mut headers = Vec::new();
    for name in &declaration.names {
        let array_dim = match &name.data.size {
            None => 1,
            Some(size) => {
                if dynamic && matches!(declaration.type_, Type::Array(_)) {
                    // `array<T> V[N]` is a fixed array of arrays.
                }
                let dim = match &size.data {
                    VarSize::IntegerLiteral(n) => match n.data {
                        NumericLiteral::Integer(n) => n,
                        NumericLiteral::Float(_) => bail!("Bad or missing array size"),
                    },
                    VarSize::Identifier(id) => match constant(&id.data.string) {
                        Some(n) => n,
                        None => bail!("Bad or missing array size"),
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
    Struct(String),
    /// A dynamic array.
    Array(Box<VarType>),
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
            match env.find_field(&scope, member)? {
                Some(Field::Enum(scope)) => VarType::Byte(Some(last_segment(&env.path(&scope)))),
                Some(Field::Struct(scope)) => VarType::Struct(last_segment(&env.path(&scope))),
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
    declaration
        .names
        .iter()
        .map(|name| match (&declaration.type_, &name.data.size) {
            (Type::Array(inner), Some(_)) => resolve_type(env, class, inner),
            (ty, _) => resolve_type(env, class, ty),
        })
        .collect()
}

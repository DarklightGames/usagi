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

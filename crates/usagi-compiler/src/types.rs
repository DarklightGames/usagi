//! Types as UCC checks them (`FPropertyBase`, `Editor/Src/UnScrCom.h`), and
//! what converting one to another costs (`GetConversion`, `ConversionCost`).

use std::sync::Arc;

use usagi_pkg::{NativeStruct, Scope, StructRef};
use usagi_runtime::BaseType;

use crate::env::Env;
use crate::{Result, bail};

/// `CPF_Const`, `CPF_OptionalParm`, `CPF_OutParm`, `CPF_SkipParm`,
/// `CPF_ReturnParm`, `CPF_CoerceParm` (`Core/Inc/UnObjBas.h`).
pub const CPF_CONST: u32 = 0x0000_0002;
pub const CPF_OPTIONAL_PARM: u32 = 0x0000_0010;
pub const CPF_PARM: u32 = 0x0000_0080;
pub const CPF_OUT_PARM: u32 = 0x0000_0100;
pub const CPF_SKIP_PARM: u32 = 0x0000_0200;
pub const CPF_RETURN_PARM: u32 = 0x0000_0400;
pub const CPF_COERCE_PARM: u32 = 0x0000_0800;

/// A type's base kind (`EPropertyType`). Vectors and rotators are structs
/// of those names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    None,
    Byte,
    Int,
    Bool,
    Float,
    Object,
    Name,
    Delegate,
    Struct,
    Str,
    Pointer,
}

/// A class an object can be of. `Core.Class` is declared in C++ only: no
/// package exports it.
#[derive(Debug, Clone, PartialEq)]
pub enum Cls {
    /// `Core.Class`, the class of classes.
    Class,
    Script(Scope),
    /// A class the engine declares in C++ alone (`Engine.StaticMesh`).
    Native(Arc<NativeStruct>),
}

/// A type (`FPropertyBase`): what an expression is, or what a place wants.
#[derive(Debug, Clone, PartialEq)]
pub struct Ty {
    pub kind: Kind,
    /// 1 for a single value, 0 for a dynamic array, more for a static one.
    pub array_dim: i32,
    /// `CPF_` flags.
    pub flags: u32,
    /// A byte's enum.
    pub enumeration: Option<Scope>,
    /// An object's class (`PropertyClass`); `None` for `None`.
    pub class: Option<Cls>,
    /// The class a class holds (`MetaClass`).
    pub meta: Option<Scope>,
    pub structure: Option<StructRef>,
}

/// What a conversion token looks like (`CST_Max` is no conversion).
const MAX: u32 = 0xFF;
/// The compiler converts automatically (`AUTOCONVERT`).
const AUTOCONVERT: u32 = 0x100;
/// The conversion truncates (`TRUNCATE`).
const TRUNCATE: u32 = 0x200;
const CONVERT_MASK: u32 = !(AUTOCONVERT | TRUNCATE);

/// The cost of no conversion at all.
pub const NO_CONVERSION: i32 = i32::MAX;

impl Ty {
    pub fn of(kind: Kind) -> Ty {
        Ty {
            kind,
            array_dim: 1,
            flags: 0,
            enumeration: None,
            class: None,
            meta: None,
            structure: None,
        }
    }

    /// The same type as an r-value.
    pub fn without_out(&self) -> Ty {
        Ty {
            flags: self.flags & !CPF_OUT_PARM,
            ..self.clone()
        }
    }

    /// The type's base kind, as `GConversions` indexes it.
    fn base(&self, env: &Env) -> BaseType {
        match self.kind {
            Kind::None => BaseType::None,
            Kind::Byte => BaseType::Byte,
            Kind::Int => BaseType::Int,
            Kind::Bool => BaseType::Bool,
            Kind::Float => BaseType::Float,
            Kind::Object => BaseType::Object,
            Kind::Name => BaseType::Name,
            Kind::Delegate => BaseType::Delegate,
            Kind::Struct => BaseType::of_struct(&self.struct_name(env)),
            Kind::Str => BaseType::String,
            Kind::Pointer => BaseType::Pointer,
        }
    }

    fn struct_name(&self, env: &Env) -> String {
        self.structure
            .as_ref()
            .map(|s| env.struct_name(s))
            .unwrap_or_default()
    }

    /// The conversion from `src` to `self` (`GetConversion`): a cast token,
    /// with `AUTOCONVERT` and `TRUNCATE` set where they apply, or `MAX`.
    pub fn conversion(&self, src: &Ty, env: &Env) -> u32 {
        usagi_runtime::conversion(self.base(env), src.base(env)).map_or(MAX, |c| {
            u32::from(c.token)
                | if c.automatic { AUTOCONVERT } else { 0 }
                | if c.truncates { TRUNCATE } else { 0 }
        })
    }

    /// The cast token of a conversion (`Conversion & CONVERT_MASK`).
    pub fn cast_token(&self, src: &Ty, env: &Env) -> u8 {
        u8::try_from(self.conversion(src, env) & CONVERT_MASK).expect("a cast token is a byte")
    }

    /// Whether a value of type `other` can be put where `self` is wanted
    /// (`MatchesType`): the same type if `identity`, or one that
    /// generalizes to it.
    pub fn matches(&self, other: &Ty, identity: bool, env: &Env) -> bool {
        let mut identity = identity;
        // To an l-value, only an exact match with an l-value.
        if self.flags & CPF_OUT_PARM != 0 {
            if other.flags & CPF_CONST != 0 || other.flags & CPF_OUT_PARM == 0 {
                return false;
            }
            if self.kind != Kind::Struct {
                identity = true;
            }
        }
        if self.kind == Kind::None && (other.kind == Kind::None || !identity) {
            return true;
        }
        if self.kind != other.kind || self.array_dim != other.array_dim {
            return false;
        }
        match self.kind {
            Kind::Byte => {
                self.enumeration == other.enumeration || (self.enumeration.is_none() && !identity)
            }
            Kind::Object => {
                let Some(class) = &self.class else {
                    return true;
                };
                if identity {
                    self.class == other.class && self.meta == other.meta
                } else if let Some(other_class) = &other.class {
                    let is_class = *class == Cls::Class;
                    env.cls_is_child_of(other_class, class)
                        && (!is_class
                            || match (&other.meta, &self.meta) {
                                (Some(other_meta), Some(meta)) => env.is_child_of(other_meta, meta),
                                _ => true,
                            })
                } else {
                    // `None` matches every class.
                    true
                }
            }
            Kind::Struct => match (&self.structure, &other.structure) {
                (Some(a), Some(b)) if identity => a == b,
                (Some(a), Some(b)) => env.struct_is_child_of(b, a),
                _ => true,
            },
            _ => true,
        }
    }

    /// What converting `source` to `self` costs (`ConversionCost`), or
    /// [`NO_CONVERSION`].
    pub fn cost(&self, source: &Ty, env: &Env) -> i32 {
        let conversion = self.conversion(source, env);
        if self.matches(source, true, env) {
            0
        } else if self.flags & CPF_OUT_PARM != 0 {
            NO_CONVERSION
        } else if self.matches(source, false, env) {
            // A generalization: the fewer classes it crosses, the better.
            let mut result = 1;
            if source.kind == Kind::Object {
                if let (Some(from), Some(to)) = (&source.class, &self.class) {
                    let mut test = Some(from.clone());
                    while let Some(class) = test {
                        if class == *to {
                            break;
                        }
                        result += 1;
                        test = env.cls_superclass(&class);
                    }
                }
            }
            result
        } else if self.array_dim != 1 || source.array_dim != 1 {
            NO_CONVERSION
        } else if self.kind == Kind::Byte && self.enumeration.is_some() {
            NO_CONVERSION
        } else if self.kind == Kind::Object && self.class.is_some() {
            NO_CONVERSION
        } else if if self.flags & CPF_COERCE_PARM != 0 {
            conversion == MAX
        } else {
            conversion & AUTOCONVERT == 0
        } {
            NO_CONVERSION
        } else if conversion & TRUNCATE != 0 {
            104
        } else if matches!(source.kind, Kind::Int | Kind::Pointer | Kind::Byte)
            && self.kind == Kind::Float
        {
            103
        } else {
            101
        }
    }

    /// Whether `source` can be converted to `self` without a cast written
    /// out (`Conversion & AUTOCONVERT`, or any conversion for a coerced
    /// parameter).
    pub fn converts_automatically(&self, source: &Ty, env: &Env) -> bool {
        let conversion = self.conversion(source, env);
        if self.flags & CPF_COERCE_PARM != 0 {
            conversion != MAX
        } else {
            conversion & AUTOCONVERT != 0
        }
    }

    /// The size of a value in memory, as UCC writes it after a context
    /// (`FPropertyBase::GetSize`). Its table has no entry for strings and
    /// pointers, which are 0.
    pub fn size(&self, env: &Env) -> Result<i32> {
        let element = match self.kind {
            Kind::Byte => 1,
            Kind::Int | Kind::Bool | Kind::Float | Kind::Object | Kind::Name => 4,
            Kind::Delegate => 8,
            Kind::Struct => match &self.structure {
                Some(StructRef::Script(scope)) => {
                    i32::try_from(env.struct_size(scope)?).unwrap_or(i32::MAX)
                }
                _ => bail!("can't size a native struct"),
            },
            Kind::None | Kind::Str | Kind::Pointer => 0,
        };
        Ok(element * self.array_dim)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use usagi_pkg::Packages;

    use super::*;

    fn env() -> Env {
        Env::new(Arc::new(Packages::new(Vec::new())))
    }

    #[test]
    fn identical_types_cost_nothing_and_conversions_cost_more() {
        let env = env();
        let (int, float, byte, string) = (
            Ty::of(Kind::Int),
            Ty::of(Kind::Float),
            Ty::of(Kind::Byte),
            Ty::of(Kind::Str),
        );
        assert_eq!(int.cost(&int, &env), 0);
        // Widening is cheap, to float dearer, narrowing dearest.
        assert_eq!(int.cost(&byte, &env), 101);
        assert_eq!(float.cost(&int, &env), 103);
        assert_eq!(byte.cost(&int, &env), 104);
        // Nothing converts to a string by itself.
        assert_eq!(string.cost(&int, &env), NO_CONVERSION);
    }

    #[test]
    fn an_out_parameter_takes_only_an_exact_l_value() {
        let env = env();
        let out = Ty {
            flags: CPF_OUT_PARM,
            ..Ty::of(Kind::Int)
        };
        assert_eq!(out.cost(&Ty::of(Kind::Int), &env), NO_CONVERSION);
        assert_eq!(out.cost(&out, &env), 0);
        assert!(!out.matches(&Ty::of(Kind::Int), false, &env));
    }

    #[test]
    fn sizes_follow_the_engines_table() {
        let env = env();
        assert_eq!(Ty::of(Kind::Byte).size(&env).unwrap(), 1);
        assert_eq!(Ty::of(Kind::Float).size(&env).unwrap(), 4);
        assert_eq!(Ty::of(Kind::Delegate).size(&env).unwrap(), 8);
        // Strings have no entry in the table.
        assert_eq!(Ty::of(Kind::Str).size(&env).unwrap(), 0);
        let array = Ty {
            array_dim: 3,
            ..Ty::of(Kind::Int)
        };
        assert_eq!(array.size(&env).unwrap(), 12);
        assert!(Ty::of(Kind::Struct).size(&env).is_err());
    }
}

//! The conversions UnrealScript makes between base types, as UCC's
//! `GConversions` table lists them (`GetConversion`,
//! `Editor/Src/UnScrCom.cpp`): which exist, which the compiler makes
//! without a cast, and which lose part of the value. The compiler and the
//! type-checking lints both read it.

/// A type's base kind, as the table indexes it (`EPropertyType`, with the
/// structs it singles out).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BaseType {
    None,
    Byte,
    Int,
    Bool,
    Float,
    Object,
    Name,
    Delegate,
    /// The struct `Range`.
    Range,
    /// Any other struct.
    Struct,
    /// The struct `Vector`.
    Vector,
    /// The struct `Rotator`.
    Rotator,
    String,
    Pointer,
}

impl BaseType {
    /// The base type of a struct of this name: `Vector`, `Rotator` and
    /// `Range` have their own (any case, as UnrealScript's names).
    pub fn of_struct(name: &str) -> BaseType {
        match name.to_ascii_lowercase().as_str() {
            "vector" => BaseType::Vector,
            "rotator" => BaseType::Rotator,
            "range" => BaseType::Range,
            _ => BaseType::Struct,
        }
    }
}

/// A conversion the table has: its cast token (`ECastToken`), and its flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conversion {
    /// The `CST_` token written for it (`Core/Inc/UnStack.h`).
    pub token: u8,
    /// The compiler makes it without a cast (`AUTOCONVERT`).
    pub automatic: bool,
    /// It loses part of the value (`TRUNCATE`): int to byte, float to int
    /// or byte.
    pub truncates: bool,
}

/// The conversion from `from` to `to` (`GetConversion`), if there is one.
pub fn conversion(to: BaseType, from: BaseType) -> Option<Conversion> {
    use BaseType::*;
    const NO: u8 = 0;
    const AUTO: u8 = 1;
    const TRUNCATING: u8 = 2;
    let (token, flags) = match (to, from) {
        (Byte, Int) => (0x3D, TRUNCATING),
        (Byte, Bool) => (0x40, NO),
        (Byte, Float) => (0x43, TRUNCATING),
        (Byte, String) => (0x49, NO),
        (Int, Byte) => (0x3A, AUTO),
        (Int, Bool) => (0x41, NO),
        (Int, Float) => (0x44, TRUNCATING),
        (Int, String) => (0x4A, NO),
        (Bool, Byte) => (0x3B, NO),
        (Bool, Int) => (0x3E, NO),
        (Bool, Float) => (0x45, NO),
        (Bool, Object) => (0x47, NO),
        (Bool, Name) => (0x48, NO),
        (Bool, Vector) => (0x4F, NO),
        (Bool, Rotator) => (0x51, NO),
        (Bool, String) => (0x4B, NO),
        (Float, Byte) => (0x3C, AUTO),
        (Float, Int) => (0x3F, AUTO),
        (Float, Bool) => (0x42, NO),
        (Float, String) => (0x4C, NO),
        (Vector, Rotator) => (0x39, NO),
        (Vector, String) => (0x4D, NO),
        (Rotator, Vector) => (0x50, NO),
        (Rotator, String) => (0x4E, NO),
        (String, Byte) => (0x52, NO),
        (String, Int) => (0x53, NO),
        (String, Bool) => (0x54, NO),
        (String, Float) => (0x55, NO),
        (String, Object) => (0x56, NO),
        (String, Name) => (0x57, NO),
        (String, Vector) => (0x58, NO),
        (String, Rotator) => (0x59, NO),
        _ => return Option::None,
    };
    Some(Conversion {
        token,
        automatic: flags != NO,
        truncates: flags == TRUNCATING,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widening_is_automatic() {
        let c = conversion(BaseType::Float, BaseType::Int).unwrap();
        assert!(c.automatic && !c.truncates);
        assert_eq!(c.token, 0x3F);
        assert!(conversion(BaseType::Int, BaseType::Byte).unwrap().automatic);
    }

    #[test]
    fn narrowing_truncates() {
        for (to, from) in [
            (BaseType::Byte, BaseType::Int),
            (BaseType::Byte, BaseType::Float),
            (BaseType::Int, BaseType::Float),
        ] {
            let c = conversion(to, from).unwrap();
            assert!(c.automatic && c.truncates, "{to:?} from {from:?}");
        }
    }

    #[test]
    fn casts_need_saying() {
        let c = conversion(BaseType::String, BaseType::Object).unwrap();
        assert!(!c.automatic && !c.truncates);
        assert_eq!(conversion(BaseType::Name, BaseType::String), None);
        assert_eq!(conversion(BaseType::String, BaseType::Struct), None);
    }

    /// Every pair of base types, against `GConversions` as
    /// `Editor/Src/UnScrCom.cpp` lists it: the destination, the source, the
    /// token and its flags (`A` automatic, `T` truncating too).
    #[test]
    fn the_whole_table() {
        use BaseType::*;
        let all = [
            None, Byte, Int, Bool, Float, Object, Name, Delegate, Range, Struct, Vector, Rotator,
            String, Pointer,
        ];
        let table: &[(BaseType, BaseType, u8, &str)] = &[
            (Byte, Int, 0x3D, "T"),
            (Byte, Bool, 0x40, ""),
            (Byte, Float, 0x43, "T"),
            (Byte, String, 0x49, ""),
            (Int, Byte, 0x3A, "A"),
            (Int, Bool, 0x41, ""),
            (Int, Float, 0x44, "T"),
            (Int, String, 0x4A, ""),
            (Bool, Byte, 0x3B, ""),
            (Bool, Int, 0x3E, ""),
            (Bool, Float, 0x45, ""),
            (Bool, Object, 0x47, ""),
            (Bool, Name, 0x48, ""),
            (Bool, Vector, 0x4F, ""),
            (Bool, Rotator, 0x51, ""),
            (Bool, String, 0x4B, ""),
            (Float, Byte, 0x3C, "A"),
            (Float, Int, 0x3F, "A"),
            (Float, Bool, 0x42, ""),
            (Float, String, 0x4C, ""),
            (Vector, Rotator, 0x39, ""),
            (Vector, String, 0x4D, ""),
            (Rotator, Vector, 0x50, ""),
            (Rotator, String, 0x4E, ""),
            (String, Byte, 0x52, ""),
            (String, Int, 0x53, ""),
            (String, Bool, 0x54, ""),
            (String, Float, 0x55, ""),
            (String, Object, 0x56, ""),
            (String, Name, 0x57, ""),
            (String, Vector, 0x58, ""),
            (String, Rotator, 0x59, ""),
        ];
        for to in all {
            for from in all {
                let expected = table.iter().find(|(t, f, ..)| *t == to && *f == from).map(
                    |&(_, _, token, flags)| Conversion {
                        token,
                        automatic: !flags.is_empty(),
                        truncates: flags == "T",
                    },
                );
                assert_eq!(conversion(to, from), expected, "{to:?} from {from:?}");
            }
        }
    }

    #[test]
    fn structs_by_name() {
        assert_eq!(BaseType::of_struct("VECTOR"), BaseType::Vector);
        assert_eq!(BaseType::of_struct("Rotator"), BaseType::Rotator);
        assert_eq!(BaseType::of_struct("range"), BaseType::Range);
        assert_eq!(BaseType::of_struct("Plane"), BaseType::Struct);
    }
}

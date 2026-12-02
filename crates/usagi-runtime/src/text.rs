//! Values as text, as the engine exports them (`ExportTextItem`,
//! `UProperty::ExportText` and `UObject::ExportProperties` in
//! `Core/Src/UnProp.cpp` and `Core/Src/UnObj.cpp`): what T3D, an exported
//! class's `defaultproperties` and `.int` files hold.

use crate::types::{Property, Type};
use crate::value::{Value, Values, identical};

/// How values are exported: the engine's `PPF_` flags that change the text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    /// `PPF_Delimited`: strings and names in double quotes, and nothing for
    /// an empty one, as inside structs and arrays.
    pub delimited: bool,
    /// `PPF_LocalizedOnly`: only localized properties, and an array's
    /// elements that differ from its default, as DumpInt exports them.
    pub localized_only: bool,
}

impl Flags {
    pub const DELIMITED: Flags = Flags {
        delimited: true,
        localized_only: false,
    };
}

/// A value as text (`ExportTextItem`). `default` is the value it's
/// exported against, which drops a struct's members that are the same, and
/// with [`Flags::localized_only`] an array's elements; without one, they're
/// compared with zero. An unknown value is `<unknown>`, which T3D doesn't
/// have.
pub fn export_value(ty: &Type, value: &Value, default: Option<&Value>, flags: Flags) -> String {
    match (ty, value) {
        (Type::Byte(Some(enumeration)), Value::Byte(b)) => enumeration
            .values
            .get(usize::from(*b))
            .cloned()
            .unwrap_or_else(|| "(INVALID)".to_string()),
        (_, Value::Byte(b)) => b.to_string(),
        (_, Value::Int(i)) => i.to_string(),
        (_, Value::Bool(b)) => if *b { "True" } else { "False" }.to_string(),
        (_, Value::Float(f)) => float(*f),
        (_, Value::Object(Some(object))) => object.to_string(),
        (_, Value::Object(None)) => "None".to_string(),
        (_, Value::Name(name)) if !flags.delimited => name.clone(),
        (_, Value::Name(name)) if name.eq_ignore_ascii_case("None") => String::new(),
        (_, Value::Name(name)) => format!("\"{}\"", name),
        (_, Value::Str(text)) if !flags.delimited => text.clone(),
        (_, Value::Str(text)) if text.is_empty() => String::new(),
        (_, Value::Str(text)) => format!("\"{}\"", text),
        (_, Value::Delegate { object, function }) => match object {
            Some(object) => format!("{}.{}", object.name(), function),
            None => "None.None".to_string(),
        },
        (Type::Array(inner), Value::Array(elements)) => {
            let defaults = match default {
                Some(Value::Array(defaults)) => defaults.as_slice(),
                _ => &[],
            };
            let flags = Flags {
                delimited: true,
                ..flags
            };
            let mut text = Vec::with_capacity(elements.len());
            for (i, element) in elements.iter().enumerate() {
                let default = defaults.get(i);
                let zero;
                let base = match default {
                    Some(default) => default,
                    None => {
                        zero = Value::zero(inner);
                        &zero
                    }
                };
                if flags.localized_only && identical(inner, element, base) == Some(true) {
                    text.push(String::new());
                } else {
                    text.push(export_value(inner, element, default, flags));
                }
            }
            if text.is_empty() {
                String::new()
            } else {
                format!("({})", text.join(","))
            }
        }
        (Type::Struct(layout), Value::Struct(slots)) if slots.len() == layout.slots() => {
            let defaults = match default {
                Some(Value::Struct(defaults)) if defaults.len() == slots.len() => Some(defaults),
                _ => None,
            };
            let flags = Flags {
                delimited: true,
                ..flags
            };
            let mut members = Vec::new();
            for (i, property) in layout.properties().iter().enumerate() {
                if !property.is_ported() {
                    continue;
                }
                for index in 0..property.array_dim {
                    let slot = layout.slot(i, index).expect("in the layout");
                    let default = defaults.map(|defaults| &defaults[slot]);
                    let Some(text) = export_element(property, &slots[slot], default, flags) else {
                        continue;
                    };
                    if property.array_dim == 1 {
                        members.push(format!("{}={}", property.name, text));
                    } else {
                        members.push(format!("{}[{}]={}", property.name, index, text));
                    }
                }
            }
            if members.is_empty() {
                String::new()
            } else {
                format!("({})", members.join(","))
            }
        }
        _ => "<unknown>".to_string(),
    }
}

/// An element of a property as text, if it's exported
/// (`UProperty::ExportText`): unless it's the same as `default`, or zero
/// without one. With [`Flags::localized_only`], only a localized property's.
pub fn export_element(
    property: &Property,
    value: &Value,
    default: Option<&Value>,
    flags: Flags,
) -> Option<String> {
    if flags.localized_only && !property.is_localized() {
        return None;
    }
    let zero;
    let base = match default {
        Some(default) => default,
        None => {
            zero = Value::zero(&property.ty);
            &zero
        }
    };
    if identical(&property.ty, value, base) == Some(true) {
        return None;
    }
    Some(export_value(&property.ty, value, default, flags))
}

/// An object's values as the lines of its `defaultproperties`
/// (`UObject::ExportProperties`): `Name=Value`, `Name(1)=Value` for an
/// element of a static array, and each element of a dynamic array on its own
/// line, `Name(0)=Value`. Only what differs from `parent` is exported, or
/// from zero without one; a property the parent doesn't have is compared
/// with zero.
///
/// Like the engine, it exports nothing for a dynamic array that's shorter
/// than its parent's, so its text doesn't always give its values back.
pub fn export_properties(values: &Values, parent: Option<&Values>) -> Vec<String> {
    let layout = values.layout();
    let mut lines = Vec::new();
    for (i, property) in layout.properties().iter().enumerate() {
        if !property.is_ported() {
            continue;
        }
        for index in 0..property.array_dim {
            let value = values.get(i, index).expect("in the layout");
            let default = parent.and_then(|parent| values.inherited(parent, i, index));
            match (&property.ty, value) {
                (Type::Array(inner), Value::Array(elements)) => {
                    let defaults = match default {
                        Some(Value::Array(defaults)) => defaults.as_slice(),
                        _ => &[],
                    };
                    let element = Property {
                        ty: (**inner).clone(),
                        ..property.clone()
                    };
                    for (k, element_value) in elements.iter().enumerate() {
                        if let Some(text) = export_element(
                            &element,
                            element_value,
                            defaults.get(k),
                            Flags::DELIMITED,
                        ) {
                            lines.push(format!("{}({})={}", property.name, k, text));
                        }
                    }
                }
                _ => {
                    let Some(text) = export_element(property, value, default, Flags::DELIMITED)
                    else {
                        continue;
                    };
                    if property.array_dim == 1 {
                        lines.push(format!("{}={}", property.text_name(), text));
                    } else {
                        lines.push(format!("{}({})={}", property.text_name(), index, text));
                    }
                }
            }
        }
    }
    lines
}

/// A float as the engine writes it (`%f`).
fn float(value: f32) -> String {
    format!("{:.6}", value)
}

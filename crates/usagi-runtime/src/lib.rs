//! Unreal Engine 2 objects' properties and values, wherever their classes
//! come from: the layouts of classes and structs ([`Layout`]), values
//! ([`Value`], [`Values`]) compared as the engine compares them
//! ([`identical`]), classes' default properties worked out through their
//! superclasses ([`Defaults`]), values as text ([`text`]), and localization
//! files ([`localization`]).
//!
//! It doesn't read packages or source itself: a [`ClassSource`] gives it
//! classes, from compiled packages (`usagi-pkg`) or from source
//! (`usagi-core`), so defaults work out the same from either. The design is
//! in `docs/DEFAULTS.md` in the repository.

mod class;
mod compiled;
mod conversion;
mod defaults;
mod dumpint;
pub mod game;
pub mod import;
pub mod ini;
pub mod localization;
mod operators;
mod tags;
pub mod text;
mod types;
pub mod ucl;
mod value;

pub use class::{
    CLASS_ABSTRACT, CLASS_COLLAPSE_CATEGORIES, CLASS_CONFIG, CLASS_EDIT_INLINE_NEW,
    CLASS_LOCALIZED, CLASS_PER_OBJECT_CONFIG, CLASS_PLACEABLE, CLASS_TRANSIENT, ClassIndex,
    ClassInfo, IndexedClass, class_names,
};
pub use compiled::CompiledClasses;
pub use conversion::{BaseType, Conversion, conversion};
pub use defaults::{ClassLibrary, ClassSource, Defaults, MAX_CHAIN, NoLibrary};
pub use dumpint::{IntDump, dump_int};
pub use game::Game;
pub use operators::{Operator, OperatorKind, OperatorTable};
pub use tags::{TagError, changed_tags, tag_values};
pub use types::{
    CPF_CACHE, CPF_CONFIG, CPF_EDIT, CPF_EDIT_CONST, CPF_EXPORT_OBJECT, CPF_GLOBAL_CONFIG,
    CPF_LOCALIZED, CPF_NATIVE, CPF_NO_EXPORT, CPF_TRANSIENT, Enum, Layout, Property, Type,
};
pub use value::{Change, ObjectPath, Value, Values, identical};

/// The package reader the runtime reads with, for its types.
pub use usagi_pkg;

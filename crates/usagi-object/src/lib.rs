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

mod defaults;
pub mod import;
pub mod localization;
pub mod text;
mod types;
mod value;

pub use defaults::{ClassLibrary, ClassSource, Defaults, MAX_CHAIN, NoLibrary};
pub use types::{
    CPF_CACHE, CPF_CONFIG, CPF_EXPORT_OBJECT, CPF_GLOBAL_CONFIG, CPF_LOCALIZED, CPF_NATIVE,
    CPF_NO_EXPORT, CPF_TRANSIENT, Enum, Layout, Property, Type,
};
pub use value::{Change, ObjectPath, Value, Values, identical};

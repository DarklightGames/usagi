//! An UnrealScript compiler, ported from UCC (`Editor/Src/UnScrCom.cpp`):
//! see `docs/COMPILER.md`.
//!
//! [`Make`] compiles a mod's packages from source against the game's
//! compiled packages (`usagi build --compiler=usagi`), each package's
//! objects made by a [`Builder`]. [`compile_function`] turns the syntax tree
//! of a function into the [`Expr`](usagi_pkg::script::Expr)s UCC writes for
//! it. Objects and
//! names the code refers to are looked up by path through a [`Linker`], so
//! the same code can be linked into a package being written or checked
//! against one UCC wrote.

mod build;
mod cache;
mod compile;
mod declare;
mod defaults;
mod env;
mod exec;
mod import;
mod link;
pub mod make;
mod qsort;
mod types;

pub use build::{Builder, Source};
pub use compile::{
    Replicated, Replication, StateCode, compile_function, compile_replication, compile_state,
    compile_state_function,
};
pub use declare::{
    ClassHeader, ConstHeader, FunctionHeader, ParameterHeader, ParentClass, StateHeader,
    StructHeader, VarType, VariableHeader, class_header, const_header, delegate_variable,
    enum_tags, function_consts, function_header, inherited_flags, late_consts, layout_item,
    net_flags, package_imports, probe_bit, probe_mask, resolve_type, state_header, struct_has_flag,
    struct_header, struct_member_types, struct_parent, struct_size, type_has_flag,
    variable_headers, variable_types,
};
pub use env::{Env, EnvCache, Field, LayoutItem, Target, layout_size};
pub use import::{
    ClassText, Positions, class_text, code_position, replication_position, token_position,
};
pub use link::Linker;
pub use make::Make;
pub use types::{Cls, Kind, Ty};

/// Why code couldn't be compiled: the message UCC would give, or the
/// reason usagi can't compile it yet, and where in the sources, when that's
/// known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    pub message: String,
    /// The source file.
    pub file: Option<std::path::PathBuf>,
    /// The line in the file, counted from 1.
    pub line: Option<usize>,
}

impl CompileError {
    /// An error with no place yet.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            file: None,
            line: None,
        }
    }

    /// The error at `line`, unless it has a line already: the innermost
    /// place that failed is kept.
    pub fn at_line(mut self, line: usize) -> Self {
        if self.file.is_none() {
            self.line.get_or_insert(line);
        }
        self
    }

    /// The error in `file`, at `line` unless it has a line already, if it
    /// has no file yet.
    pub fn at(mut self, file: &std::path::Path, line: usize) -> Self {
        if self.file.is_none() {
            self.file = Some(file.to_path_buf());
            self.line.get_or_insert(line);
        }
        self
    }

    /// The error with `context` (the object it's about) before its message,
    /// if it has no file to say where it is.
    pub fn context(mut self, context: impl std::fmt::Display) -> Self {
        if self.file.is_none() {
            self.message = format!("{context}: {}", self.message);
        }
        self
    }
}

/// The message, after its place when it has one: `path:line: message`.
impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => write!(f, "{}:{line}: {}", file.display(), self.message),
            (Some(file), None) => write!(f, "{}: {}", file.display(), self.message),
            (None, Some(line)) => write!(f, "{} [line {line}]", self.message),
            (None, None) => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for CompileError {}

pub type Result<T> = std::result::Result<T, CompileError>;

/// An error, from a format string.
macro_rules! bail {
    ($($arg:tt)*) => {
        return Err($crate::CompileError::new(format!($($arg)*)))
    };
}
pub(crate) use bail;

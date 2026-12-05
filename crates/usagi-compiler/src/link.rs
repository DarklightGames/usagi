//! Where the objects and names code refers to are.

use usagi_pkg::ObjectRef;
use usagi_pkg::archive::NameRef;

/// Finds the objects and names that compiled code refers to, in the
/// package the code is for: by path (`Engine.Actor.Role`, in any case) and
/// by name. A package being written adds what it hasn't got; a check of
/// code against a package UCC wrote only looks.
pub trait Linker {
    /// The reference to the object at `path`, its package first.
    fn object(&mut self, path: &str) -> ObjectRef;

    /// The reference to the name `name`.
    fn name(&mut self, name: &str) -> NameRef;

    /// Notes that the code uses a member of an object of class `class`
    /// (`UClass::AddDependency`, shallow), once for each use, in the order
    /// UCC meets them. The class record lists them.
    fn depend(&mut self, _class: &str) {}

    /// Starts (`true`) or ends ignoring references: code UCC compiles only
    /// to read its type (`ArrayCount`) writes none.
    fn mute(&mut self, _on: bool) {}
}

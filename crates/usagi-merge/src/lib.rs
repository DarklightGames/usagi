//! Merging two versions of an Unreal Engine 2 package object by object, as
//! a merge tool merges text: the library behind `usagi-merge`.
//!
//! [`Merge`] compares the base with each side and lists every object that
//! differs, sorted into groups by [`Rules`]. [`Choices`] say which side each
//! object comes from (for the package, a group or an object), and
//! [`write()`] makes the merged package from them. [`git`] finds the
//! versions of a conflicted package in a repository, and [`Plan`] saves the
//! choices.

pub mod animation;
pub mod choices;
pub mod git;
pub mod groups;
pub mod model;
pub mod plan;
pub mod tui;
pub mod write;

pub use choices::{Broken, Choice, Choices, History, Resolved};
pub use groups::{DEFAULT_RULES, Rules};
pub use model::{Auto, Change, Merge, Object, Side, Version};
pub use plan::Plan;
pub use write::{Flags, Summary, Unwritten, summary, write};

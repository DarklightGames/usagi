//! The lints that look at other classes: they run on a class once the
//! [`Project`] is indexed, from what its [`SymbolTable`](crate::SymbolTable)
//! kept, without parsing the file again. Each is opt-in (see
//! [`Lint::needs_project`]).
//!
//! A lint reports a name only when the project knows the whole chain of the
//! class's parents, so a class whose parent isn't in the project is never
//! reported for what it might inherit.

use crate::ast::{
    FunctionArgumentModifier, FunctionModifierType, FunctionTypeType, Identifier, PodType,
    VarModifier,
};
use crate::defaults::{ClassRef, Library, SourceClasses};
use crate::fix::{Applicability, Edit, Fix, line_aware_deletion};
use crate::lint::Lint;
use crate::parser::ProgramError;
use crate::project::Declaration;
use crate::project::Name;
use crate::project::{ClassId, Lookup, Parent, Project};
use crate::project_refs::{Subject, Use, UseKind, Uses, check_rename};
use crate::suppression::Suppressions;
use crate::symbols::{
    Access, MemberOf, MemberUse, Namespace, Operand, ReferenceKind, ScopeId, ScopeKind, SymbolId,
    SymbolKind, TypeRef,
};
use crate::typing::{self, Typed};
use crate::{LineIndex, source};
use convert_case::{Case, Casing};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use usagi_runtime::import::Applied;
use usagi_runtime::text::{Flags, export_value};
use usagi_runtime::{CPF_CONFIG, Defaults, NoLibrary, Type, Value, Values, identical};

/// Whether the game's compiled packages declare a class named so.
pub type CompiledClass<'a> = dyn Fn(&str) -> bool + Sync + 'a;

/// The full paths of the objects in the game's compiled packages that a
/// reference of a class to a path (`SoundGroup`, `Package.Name`) can stand
/// for, as UCC looks it up (`usagi_pkg::Packages::objects_named`); `None`
/// if the path's package can't be found.
pub type ObjectsNamed<'a> = dyn Fn(&str, &str) -> Option<Vec<String>> + Sync + 'a;

/// What the project lints share between classes: the project, and what's
/// worked out from it once, such as classes' defaults.

pub struct Context<'p> {
    project: &'p Project,
    defaults: Defaults<SourceClasses<'p>>,
    /// The uses of functions in the project's code, worked out when R020
    /// first needs them.
    function_uses: OnceLock<FunctionUses>,
    /// The uses of variables and consts in the project, worked out when
    /// R021, R022 or R023 first needs them.
    value_uses: OnceLock<ValueUses>,
    /// How the project changes its variables, worked out when P002 first
    /// needs it.
    changed_values: OnceLock<ChangedValues>,
    /// Whether the game's compiled packages declare a class of a name,
    /// when they were given: C022 checks calls only then, since a call may
    /// be a cast to such a class.
    compiled: Option<&'p CompiledClass<'p>>,
    /// The objects a reference can stand for, when the game's compiled
    /// packages were given: S025 and C026 check references only then.
    objects: Option<&'p ObjectsNamed<'p>>,
    /// The packages the project has source for, in lowercase, worked out
    /// when C026 first needs them.
    source_packages: OnceLock<HashSet<String>>,
}

impl<'p> Context<'p> {
    /// The context, told whether the game's compiled packages declare a
    /// class of a name, which a name in code may be (a cast to a class no
    /// source declares).
    pub fn with_compiled(self, compiled: &'p CompiledClass<'p>) -> Context<'p> {
        Context {
            compiled: Some(compiled),
            ..self
        }
    }

    /// The context, told which objects in the game's compiled packages a
    /// reference can stand for.
    pub fn with_objects(self, objects: &'p ObjectsNamed<'p>) -> Context<'p> {
        Context {
            objects: Some(objects),
            ..self
        }
    }

    /// A context for `project`, whose classes extend `library`'s where they
    /// extend a class it doesn't have.
    pub fn new(project: &'p Project, library: &'p Library<'p>) -> Context<'p> {
        Context {
            project,
            defaults: Defaults::new(SourceClasses::new(project, library)),
            function_uses: OnceLock::new(),
            value_uses: OnceLock::new(),
            changed_values: OnceLock::new(),
            compiled: None,
            objects: None,
            source_packages: OnceLock::new(),
        }
    }

    pub fn project(&self) -> &'p Project {
        self.project
    }

    /// Classes' defaults, worked out from their source.
    pub fn defaults(&self) -> &Defaults<SourceClasses<'p>> {
        &self.defaults
    }

    /// The uses of variables and consts in the project.
    fn value_uses(&self) -> &ValueUses {
        self.value_uses.get_or_init(|| ValueUses::of(self.project))
    }

    /// How the project changes its variables.
    fn changed_values(&self) -> &ChangedValues {
        self.changed_values
            .get_or_init(|| ChangedValues::of(self.project))
    }

    /// The packages the project has source for, in lowercase.
    fn source_packages(&self) -> &HashSet<String> {
        self.source_packages.get_or_init(|| {
            (self.project.classes())
                .filter_map(|class| self.project.origin(class).package.as_deref())
                .map(str::to_lowercase)
                .collect()
        })
    }

    /// The uses of functions in the project's code.
    fn function_uses(&self) -> &FunctionUses {
        self.function_uses
            .get_or_init(|| FunctionUses::of(self.project))
    }
}

/// The problems the project lints find in `class`, with the lines of their
/// spans set and the ones that a suppression comment in `source` (the text of
/// the class's file) suppresses removed. Not filtered by the selection of
/// lints: that's up to the caller, with [`Lint::UndeclaredDefaultProperty`]
/// and the others.
pub fn lint(project: &Project, class: ClassId, source: &str) -> Vec<ProgramError> {
    lint_in(&Context::new(project, &NoLibrary), class, source)
}

/// [`lint`], sharing what's worked out between classes in `context`.
pub fn lint_in(context: &Context, class: ClassId, source: &str) -> Vec<ProgramError> {
    lint_selected(context, class, source, &|_| true)
}

/// [`lint_in`], running only the lints `enabled` says: the others' work,
/// some of which looks at the whole project, is skipped.
pub fn lint_selected(
    context: &Context,
    class: ClassId,
    source: &str,
    enabled: &dyn Fn(Lint) -> bool,
) -> Vec<ProgramError> {
    let mut errors = checks(context, class, Some(source), enabled);
    if errors.is_empty() {
        return errors;
    }
    let comments = source::comment_ranges(source);
    let lines = LineIndex::new(source);
    for error in &mut errors {
        error.span.line = Some(lines.line(error.span.start));
    }
    Suppressions::parse(source, &comments).retain(source, &mut errors);
    errors
}

/// The problems the project lints find in `class`, without lines or
/// suppressions.
pub fn check(project: &Project, class: ClassId) -> Vec<ProgramError> {
    check_in(&Context::new(project, &NoLibrary), class)
}

/// [`check`], sharing what's worked out between classes in `context`.
pub fn check_in(context: &Context, class: ClassId) -> Vec<ProgramError> {
    checks(context, class, None, &|_| true)
}

/// The project lints' problems in `class`, with fixes where they need the
/// text of the class's file, `source`, and it's given.
fn checks(
    context: &Context,
    class: ClassId,
    source: Option<&str>,
    enabled: &dyn Fn(Lint) -> bool,
) -> Vec<ProgramError> {
    let project = context.project;
    let mut errors = Vec::new();
    let any = |lints: &[Lint]| lints.iter().any(|&lint| enabled(lint));
    if any(&[Lint::UndeclaredDefaultProperty]) {
        undeclared_default_properties(project, class, &mut errors);
    }
    if any(&[Lint::UndeclaredName]) {
        undeclared_names(context, class, &mut errors);
    }
    if any(&[Lint::NonExhaustiveSwitch]) {
        non_exhaustive_switches(project, class, &mut errors);
    }
    if any(&[Lint::CouldBeStatic]) {
        could_be_static(project, class, &mut errors);
    }
    if any(&[Lint::CouldBeConst]) {
        could_be_const(context, class, source, &mut errors);
    }
    if any(&[Lint::ActorReferenceInObject]) {
        actor_references_in_objects(project, class, &mut errors);
    }
    if any(&[Lint::UnassignedObjectLocal, Lint::UnassignedBoolCondition]) {
        unassigned_object_locals(project, class, &mut errors);
    }
    if any(&[Lint::UnassignedOutArgument]) {
        unused_out_arguments(project, class, &mut errors);
    }
    if any(&[Lint::MissingArgument, Lint::TooManyArguments]) {
        call_arguments(context, class, &mut errors);
    }
    if any(&[Lint::TypeMismatch, Lint::ImplicitNarrowing]) {
        type_mismatches(context, class, &mut errors);
    }
    if any(&[Lint::DefaultAsOutArgument]) {
        default_out_arguments(project, class, &mut errors);
    }
    if any(&[Lint::RedundantDefaultProperty]) {
        redundant_default_properties(context, class, source, &mut errors);
    }
    if any(&[Lint::UnusedFunction]) {
        unused_functions(context, class, source, &mut errors);
    }
    if any(&[Lint::UnusedVariable, Lint::VariableSetButNeverRead]) {
        unused_variables(context, class, &mut errors);
    }
    if any(&[Lint::AmbiguousObjectReference]) {
        ambiguous_object_references(context, class, &mut errors);
    }
    if any(&[Lint::UnresolvedObjectReference]) {
        unresolved_object_references(context, class, &mut errors);
    }
    if any(&[Lint::UnusedConst]) {
        unused_consts(context, class, source, &mut errors);
    }
    errors.retain(|error| error.lint.is_none_or(enabled));
    errors
}

/// What deleting the text at `span` takes: its whole line, if nothing else
/// and no comment is on it; `None` otherwise.
fn line_deletion(source: &str, span: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let range = line_aware_deletion(source, span.clone());
    let comments = source::comment_ranges(&source[range.clone()]);
    (range != span && comments.is_empty()).then_some(range)
}

/// R019: `defaultproperties` lines that don't change the class's defaults.
/// Each property's lines are imported again without the line, on top of what
/// the class inherits; the line is redundant if the property comes out the
/// same. Properties are independent: a line only sets its own.
///
/// Each line is redundant given all the others, but two lines can each be
/// redundant only because of the other (`A=(1)` and `A(0)=1`), so fixes are
/// chosen one at a time: a line is deleted only if the property still comes
/// out the same without it and every line chosen before it, and only lines
/// that can be deleted whole are chosen.
fn redundant_default_properties(
    context: &Context,
    class: ClassId,
    source: Option<&str>,
    errors: &mut Vec<ProgramError>,
) {
    let lint = Lint::RedundantDefaultProperty;
    let defaults = context.defaults();
    let classes = defaults.source();
    let Some((values, parent)) = defaults.with_parent(&ClassRef::Source(class)) else {
        return;
    };
    let Some((block, _)) = context.project.table(class).default_properties() else {
        return;
    };
    let parsed = classes.default_properties(class);
    let layout = Arc::clone(values.layout());
    let inherited = || match &parent {
        Some(parent) => Values::inherit(Arc::clone(&layout), parent),
        None => Values::zero(Arc::clone(&layout)),
    };
    let applied = classes.import(class, &mut inherited(), None);
    // The property comes out as it does with every line when only `lines`
    // of its lines are imported.
    let unchanged = |property: usize, lines: &[usize]| -> bool {
        let mut without = inherited();
        classes.import(class, &mut without, Some(lines));
        let declared = &layout.properties()[property];
        (0..declared.array_dim).all(|index| {
            let (a, b) = (values.get(property, index), without.get(property, index));
            identical(&declared.ty, a.expect("in bounds"), b.expect("in bounds")) == Some(true)
        })
    };
    // The lines whose deletion is offered.
    let mut deleted: Vec<usize> = Vec::new();
    for (k, assignment) in parsed.assignments.iter().enumerate() {
        let Applied::Property(property) = applied[k] else {
            continue;
        };
        let declared = &layout.properties()[property];
        // A config property's inherited default is the value in UCC's
        // `.ini`, which the source doesn't say.
        if declared.flags & CPF_CONFIG != 0 {
            continue;
        }
        let lines_but = |skipped: &[usize]| -> Vec<usize> {
            (0..parsed.assignments.len())
                .filter(|i| !skipped.contains(i) && applied[*i] == Applied::Property(property))
                .collect()
        };
        if !unchanged(property, &lines_but(&[k])) {
            continue;
        }
        let span = block + assignment.span.start..block + assignment.span.end;
        let deletion = source
            .and_then(|source| line_deletion(source, span.clone()))
            .filter(|_| {
                let mut skipped = deleted.clone();
                skipped.push(k);
                unchanged(property, &lines_but(&skipped))
            });
        if deletion.is_some() {
            deleted.push(k);
        }
        let index = assignment.index.unwrap_or(0).max(0) as usize;
        // The element the line sets: of a dynamic array, `None` if the
        // array is shorter.
        let element = |values: &Values| -> Option<Value> {
            match (&declared.ty, assignment.index, values.get(property, 0)) {
                (Type::Array(_), Some(_), Some(Value::Array(elements))) => {
                    elements.get(index).cloned()
                }
                _ => values.get(property, index).cloned(),
            }
        };
        let element_type = match (&declared.ty, assignment.index) {
            (Type::Array(inner), Some(_)) => (**inner).clone(),
            (ty, _) => ty.clone(),
        };
        let value = element(&values).unwrap_or(Value::Unknown);
        let shown = match export_value(&element_type, &value, None, Flags::DELIMITED) {
            text if !text.is_empty() => text,
            _ => match element_type {
                Type::Str => "\"\"".to_string(),
                Type::Name => "None".to_string(),
                _ => "()".to_string(),
            },
        };
        let why = match element(&inherited()) {
            Some(base) if identical(&element_type, &value, &base) == Some(true) => {
                match context.project.parent(class) {
                    Parent::Class(parent) => {
                        format!("inherited from `{}`", context.project.name(*parent))
                    }
                    Parent::Missing(parent) => format!("inherited from `{}`", parent.as_str()),
                    _ => "its default".to_string(),
                }
            }
            None => "added by the line for a later element".to_string(),
            Some(_) => "set by another line".to_string(),
        };
        let name = match assignment.index {
            Some(i) => format!("{}({})", assignment.name, i),
            None => assignment.name.clone(),
        };
        errors.push(ProgramError {
            message: format!(
                "`{}` is already `{}` without this line, {}",
                name, shown, why
            ),
            span: crate::ast::AstSpan {
                start: span.start,
                end: span.end,
                line: None,
            },
            severity: lint.severity(),
            lint: Some(lint),
            fix: deletion.map(|range| Fix::safe("Remove the line", vec![Edit::delete(range)])),
            choices: Vec::new(),
        });
    }
}

/// Names used in code that neither the class's file nor any class it
/// extends declares, in any namespace the use could find, and that aren't
/// a class's name (`super(Class)`), an enum's or one of its values
/// anywhere (UCC finds another class's enum values through the type
/// expected, `Hint->Enum` in `FScriptCompiler::GetToken`, and enums in any
/// package, `Editor/Src/UnScrCom.cpp`), or a `const` a function of the
/// class's chain declares, or a class the game's compiled packages declare.
/// Calls are checked only when the context has those packages
/// ([`Context::with_compiled`]): one may be a cast to such a class.
/// Names the compiler itself knows in code, which nothing declares: its
/// own types, as casts (`FScriptCompiler::GetVarType`), and the words
/// `CompileExpr` and `CompileStatement` match (`Editor/Src/UnScrCom.cpp`:
/// `NAME_Self`, `NAME_Super`, `NAME_Default`, `NAME_Static`, `NAME_Global`,
/// `NAME_New`, `NAME_ArrayCount`, `NAME_Vect`, `NAME_Rot`, `NAME_Goto`,
/// `NAME_Assert`, `NAME_Stop`).
const COMPILER_NAMES: &[&str] = &[
    "bool",
    "byte",
    "float",
    "int",
    "name",
    "string",
    "pointer",
    "self",
    "super",
    "default",
    "static",
    "global",
    "new",
    "arraycount",
    "vect",
    "rot",
    "goto",
    "assert",
    "stop",
];

/// A name looked up in the class a class is `within` (its own or its
/// parents'), and the classes that extends, as UCC does when the class's
/// own chain doesn't have it (`bUseOuter` in `FScriptCompiler::CompileExpr`).
pub(crate) fn in_within(
    project: &Project,
    class: ClassId,
    namespaces: &[Namespace],
    name: &str,
) -> Lookup {
    let mut within = None;
    for c in project.chain(class) {
        if let Some(w) = project
            .table(c)
            .class()
            .and_then(|info| info.within.as_ref())
        {
            within = Some((c, w));
            break;
        }
    }
    let Some((from, within)) = within else {
        // Only asked once the chain is known to be complete.
        return Lookup::NotFound;
    };
    let Some(within) = project.class_from(from, within.as_str()) else {
        return Lookup::Unknown;
    };
    for &namespace in namespaces {
        let lookup = project.lookup(within, namespace, name);
        if lookup != Lookup::NotFound {
            return lookup;
        }
    }
    Lookup::NotFound
}

/// Whether a function in `class` or a class it extends declares a `const`
/// `name`: UCC finds it from the class's other functions too.
fn chain_const(project: &Project, class: ClassId, name: &str) -> bool {
    project.chain(class).any(|c| {
        (project.table(c).symbols().iter()).any(|symbol| {
            matches!(symbol.kind, SymbolKind::Const { .. })
                && symbol.name.as_str().eq_ignore_ascii_case(name)
        })
    })
}

fn undeclared_names(context: &Context, class: ClassId, errors: &mut Vec<ProgramError>) {
    let project = context.project;
    let lint = Lint::UndeclaredName;
    for unresolved in project.table(class).unresolved_uses() {
        let name = unresolved.name.as_str();
        // A call may be a cast to a class only compiled packages declare.
        let compiled = match (unresolved.kind, context.compiled) {
            (ReferenceKind::Call, None) => continue,
            (_, Some(compiled)) => compiled(name),
            (_, None) => false,
        };
        let found = |lookup: Lookup| lookup != Lookup::NotFound;
        if found(inherited_lookup(project, class, unresolved.scope, &unresolved.namespaces, name))
            || found(in_within(project, class, &unresolved.namespaces, name))
            || COMPILER_NAMES.iter().any(|n| n.eq_ignore_ascii_case(name))
            || project.class_from(class, name).is_some()
            // A cast to a struct or an enum (`vector(R)`, `ERenderStyle(B)`).
            || found(project.resolve_type(class, name))
            || project.is_global_name(name)
            || chain_const(project, class, name)
            || compiled
        {
            continue;
        }
        errors.push(ProgramError {
            message: format!(
                "`{name}` isn't declared in `{}` or any class it extends",
                project.name(class)
            ),
            span: unresolved.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

fn undeclared_default_properties(
    project: &Project,
    class: ClassId,
    errors: &mut Vec<ProgramError>,
) {
    let lint = Lint::UndeclaredDefaultProperty;
    for unresolved in project.table(class).unresolved_default_properties() {
        // A delegate is assigned there too, and is declared as a function.
        let declared = |namespace| project.lookup(class, namespace, &unresolved.name);
        if declared(Namespace::Value) == Lookup::NotFound
            && declared(Namespace::Function) == Lookup::NotFound
        {
            errors.push(ProgramError {
                message: format!(
                    "`{}` isn't declared in `{}` or any class it extends",
                    unresolved.name.as_str(),
                    project.name(class)
                ),
                span: unresolved.span,
                severity: lint.severity(),
                lint: Some(lint),
                fix: None,
                choices: Vec::new(),
            });
        }
    }
}

/// S025: object references that more than one object in the game's
/// packages matches. UCC finds an object by its name anywhere inside the
/// path's outer (`StaticFindObject` with `ANY_PACKAGE`), and of several,
/// takes the one it loaded last, which depends on what was loaded before.
/// A reference to the class's own package isn't checked: its objects are
/// being made, and its compiled copy may be out of date.
fn ambiguous_object_references(context: &Context, class: ClassId, errors: &mut Vec<ProgramError>) {
    let Some(objects) = context.objects else {
        return;
    };
    let lint = Lint::AmbiguousObjectReference;
    let project = context.project;
    let own = project.origin(class).package.as_deref();
    for reference in project.table(class).object_references() {
        let package = reference.path.split('.').next().unwrap_or_default();
        if own.is_some_and(|own| own.eq_ignore_ascii_case(package)) {
            continue;
        }
        let found = objects(&reference.class, &reference.path).unwrap_or_default();
        if found.len() < 2 {
            continue;
        }
        // One choice for each object that its full path would find alone:
        // not the one at the path as written, which the others still match.
        let choices = found
            .iter()
            .filter(|path| !path.eq_ignore_ascii_case(&reference.path))
            .filter(|path| objects(&reference.class, path).is_some_and(|f| f.len() == 1))
            .map(|path| Fix {
                title: format!("Use `{}'{path}'`", reference.class),
                edits: vec![Edit::replace(
                    reference.span.start..reference.span.end,
                    path.clone(),
                )],
                // It chooses which object the code refers to.
                applicability: Applicability::Unsafe,
            })
            .collect();
        errors.push(ProgramError {
            message: ambiguity(&reference.class, &reference.path, &found),
            span: reference.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices,
        });
    }
}

/// C026: object references that no object in the game's packages matches,
/// or whose package can't be found. In code, UCC finds an object constant
/// among the objects it has loaded (`StaticFindObject` with `ANY_PACKAGE`,
/// `Editor/Src/UnScrCom.cpp`) and fails with `Can't find`; in
/// `defaultproperties`, `UObjectProperty::ImportText` (`Core/Src/UnProp.cpp`)
/// logs an unresolved reference and leaves the property `None`. Not checked:
/// a path with no package (`Texture'Name'`), which any object of that name
/// may match, and a reference to a package the project has source for, as
/// its objects are being made and its compiled copy may be missing or out of
/// date.
fn unresolved_object_references(context: &Context, class: ClassId, errors: &mut Vec<ProgramError>) {
    let Some(objects) = context.objects else {
        return;
    };
    let lint = Lint::UnresolvedObjectReference;
    let project = context.project;
    let own = project.origin(class).package.as_deref();
    for reference in project.table(class).object_references() {
        let Some((package, _)) = reference.path.split_once('.') else {
            continue;
        };
        if own.is_some_and(|own| own.eq_ignore_ascii_case(package))
            || context.source_packages().contains(&package.to_lowercase())
        {
            continue;
        }
        let what = format!("`{}'{}'`", reference.class, reference.path);
        let message = match objects(&reference.class, &reference.path) {
            Some(found) if !found.is_empty() => continue,
            Some(_) => format!(
                "{what} matches no object: `{package}` has no `{}` of that name",
                reference.class
            ),
            None => format!("{what} matches no object: package `{package}` can't be found"),
        };
        errors.push(ProgramError {
            message,
            span: reference.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

/// What S025 says of a reference that the objects `found` (two or more)
/// match; the compiler says the same in strict mode.
pub fn ambiguity(class: &str, path: &str, found: &[String]) -> String {
    format!(
        "`{class}'{path}'` matches {} objects ({}), and UCC takes whichever it loaded last: write the full path of the one meant",
        found.len(),
        found.join(", ")
    )
}

/// How many missing values a message lists.
const MISSING_SHOWN: usize = 5;

fn non_exhaustive_switches(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::NonExhaustiveSwitch;
    let table = project.table(class);
    for switch in table.switches().iter().filter(|s| !s.has_default) {
        let Some(subject) = typing::type_of(project, class, switch.scope, &switch.subject) else {
            continue;
        };
        let Some(enum_) = typing::enum_of(project, &subject) else {
            continue;
        };
        // A label that isn't a value of this enum, or isn't known to be, says
        // nothing about which values are handled.
        let handled: Option<HashSet<SymbolId>> = switch
            .labels
            .iter()
            .map(|label| enum_value(project, class, enum_, label))
            .collect();
        let Some(handled) = handled else { continue };
        let missing: Vec<&str> = project
            .enum_values(enum_)
            .into_iter()
            .filter(|value| !handled.contains(value))
            .map(|value| project.table(enum_.class).symbol(value).name.as_str())
            .collect();
        if missing.is_empty() {
            continue;
        }
        let listed = missing
            .iter()
            .take(MISSING_SHOWN)
            .map(|name| format!("`{}`", name))
            .collect::<Vec<_>>()
            .join(", ");
        let more = match missing.len().saturating_sub(MISSING_SHOWN) {
            0 => String::new(),
            n => format!(" and {} more", n),
        };
        let enum_name = &project.symbol(enum_).name;
        errors.push(ProgramError {
            message: format!(
                "`switch` on `{}` has no `default` and doesn't handle {}{}",
                enum_name.as_str(),
                listed,
                more
            ),
            span: switch.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

/// The value of `enum_` that a `case` label is, if it is one: `Value` or
/// `Enum.Value`. A bare `Value` is looked for among the enum's own values, not
/// through the class's parents: the enum may be declared in a class that this
/// one only depends on (`dependson`), whose enum values UCC finds all the same.
fn enum_value(
    project: &Project,
    class: ClassId,
    enum_: Declaration,
    label: &Operand,
) -> Option<SymbolId> {
    let table = project.table(enum_.class);
    let named = |name: &Identifier| {
        project
            .enum_values(enum_)
            .into_iter()
            .find(|&value| table.symbol(value).name == *name)
    };
    match label {
        Operand::Name(name) => named(name),
        Operand::Member(owner, name) => {
            let Operand::Name(owner) = owner.as_ref() else {
                return None;
            };
            let written = project.resolve_type(class, owner).found()?;
            (written == enum_).then(|| named(name)).flatten()
        }
        _ => None,
    }
}

/// Functions that aren't plain, free-standing code: they are called by the
/// engine or by console commands on an object, or have no body.
const NEVER_STATIC: &[FunctionModifierType] = &[
    FunctionModifierType::Exec,
    FunctionModifierType::Iterator,
    FunctionModifierType::Latent,
    FunctionModifierType::Native,
    FunctionModifierType::Intrinsic,
    FunctionModifierType::Singular,
];

/// Whether a use of `name` needs an object, or `None` if the project can't
/// tell: a name that isn't declared anywhere in a complete chain of classes
/// (a class name in a cast, for one) needs nothing.
fn needs_object(
    project: &Project,
    class: ClassId,
    namespaces: &[Namespace],
    name: &str,
) -> Option<bool> {
    if ["self", "super", "global"]
        .iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        return Some(true);
    }
    for &namespace in namespaces {
        match project.lookup(class, namespace, name) {
            Lookup::Found(declaration) => {
                return Some(match &project.symbol(declaration).kind {
                    SymbolKind::Variable { .. } => true,
                    SymbolKind::Function { modifiers, .. } => {
                        !modifiers.contains(&FunctionModifierType::Static)
                    }
                    _ => false,
                });
            }
            Lookup::Unknown => return None,
            Lookup::NotFound => {}
        }
    }
    Some(false)
}

fn could_be_static(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::CouldBeStatic;
    let table = project.table(class);
    for (id, symbol) in table.iter() {
        let SymbolKind::Function {
            types,
            modifiers,
            has_body: true,
            ..
        } = &symbol.kind
        else {
            continue;
        };
        // Only a class's own plain functions: not a state's, not an event,
        // delegate or operator.
        if symbol.scope != crate::symbols::ScopeId::CLASS
            || types != &[FunctionTypeType::Function]
            || modifiers.contains(&FunctionModifierType::Static)
            || NEVER_STATIC.iter().any(|m| modifiers.contains(m))
        {
            continue;
        }
        let scope = table
            .scope_of(symbol.span.start)
            .expect("a function with a body has a scope");
        // Replicated, or used as a value (assigned to a delegate): it needs
        // an object.
        if table
            .references_to(id)
            .any(|r| !matches!(r.kind, ReferenceKind::Call | ReferenceKind::Name))
        {
            continue;
        }
        let declaration = Declaration { class, symbol: id };
        if project.overridden(declaration).is_some() || !project.overriders(declaration).is_empty()
        {
            continue;
        }
        if table.instance_use(scope).is_some() {
            continue;
        }
        let uses_object = table
            .unresolved_uses()
            .iter()
            .filter(|u| u.scope == scope && u.instance)
            .map(|u| needs_object(project, class, &u.namespaces, u.name.as_str()))
            .try_fold(false, |any, needs| needs.map(|needs| any || needs));
        if uses_object != Some(false) {
            continue;
        }
        errors.push(ProgramError {
            message: format!(
                "`{}` doesn't use the object it's called on, and could be `static`",
                symbol.name.as_str()
            ),
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

/// The `Actor` class: `Engine.Actor`, or failing that (when packages aren't
/// known) any class named `Actor`.
fn actor_class(project: &Project) -> Option<ClassId> {
    project
        .class("Engine.Actor")
        .or_else(|| project.class("Actor"))
}

/// How a type written in `class` holds a reference to an actor, if it does:
/// the actor class it names, after the members of structs it goes through
/// (`Inner.Pawn`, say). Arrays of either are looked through. `seen` holds the
/// structs already looked into, so a struct is looked into once.
fn actor_in_type(
    project: &Project,
    actor: ClassId,
    class: ClassId,
    type_: &TypeRef,
    seen: &mut HashSet<Declaration>,
) -> Option<(Vec<String>, ClassId)> {
    let name = match type_ {
        TypeRef::Array(inner) => return actor_in_type(project, actor, class, inner, seen),
        TypeRef::Named(name) => name,
        // `class<Actor>` is a reference to a class, which is never destroyed.
        TypeRef::Pod(_) | TypeRef::Class(_) => return None,
    };
    if let Some(named) = project.class_from(class, name) {
        return project
            .is_subclass(named, actor)
            .then(|| (Vec::new(), named));
    }
    let struct_ = project.resolve_type(class, name).found()?;
    if !matches!(project.symbol(struct_).kind, SymbolKind::Struct) || !seen.insert(struct_) {
        return None;
    }
    let table = project.table(struct_.class);
    let scope = table
        .scopes()
        .find(|(_, scope)| scope.kind == ScopeKind::Struct(struct_.symbol))
        .expect("a struct has a scope")
        .1;
    scope.symbols().iter().find_map(|&member| {
        let symbol = table.symbol(member);
        let type_ = symbol
            .kind
            .type_()
            .expect("a struct scope declares only members");
        let (mut path, found) = actor_in_type(project, actor, struct_.class, type_, seen)?;
        path.insert(0, symbol.name.as_str().to_string());
        Some((path, found))
    })
}

fn actor_references_in_objects(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::ActorReferenceInObject;
    let Some(actor) = actor_class(project) else {
        return;
    };
    // A class whose parents aren't all known may be an actor.
    if !project.is_complete(class) || project.is_subclass(class, actor) {
        return;
    }
    let table = project.table(class);
    for (_, symbol) in table.iter() {
        let SymbolKind::Variable { type_, .. } = &symbol.kind else {
            continue;
        };
        let Some((path, found)) = actor_in_type(project, actor, class, type_, &mut HashSet::new())
        else {
            continue;
        };
        let through = if path.is_empty() {
            String::new()
        } else {
            format!(" (through `{}`)", path.join("."))
        };
        errors.push(ProgramError {
            message: format!(
                "`{}` in `{}`, which isn't an actor, holds a reference to an actor (`{}`){}: \
                 the garbage collector can crash the game on it",
                symbol.name.as_str(),
                project.name(class),
                project.name(found),
                through,
            ),
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

/// Whether a type names a class, so that a value of it may be `None`: a
/// `class<...>`, or a name that is a class and not a struct or enum. `None`
/// if the project can't tell.
fn is_object_type(project: &Project, class: ClassId, type_: &TypeRef) -> Option<bool> {
    // Only C019's object locals get here: a named type or `class<...>`.
    let TypeRef::Named(name) = type_ else {
        return Some(true);
    };
    match project.resolve_type(class, name) {
        Lookup::Found(_) => Some(false),
        Lookup::Unknown => None,
        Lookup::NotFound => project.class_from(class, name).map(|_| true),
    }
}

/// The function a call's callee names, in `scope` of `class`: `F` (the
/// class's, or one it inherits) or `Obj.F` (of the class of `Obj`'s type).
pub fn called_function(
    project: &Project,
    class: ClassId,
    scope: crate::symbols::ScopeId,
    callee: &Operand,
) -> Option<Declaration> {
    match callee {
        Operand::Name(name) => match project
            .table(class)
            .lookup(scope, Namespace::Function, name)
        {
            Some(symbol) => Some(Declaration { class, symbol }),
            None => project.lookup(class, Namespace::Function, name).found(),
        },
        Operand::Member(base, name) => {
            if let Operand::Super(from) = base.as_ref() {
                let owner = match from {
                    Some(from) => project.class_from(class, from)?,
                    None => match project.parent(class) {
                        Parent::Class(parent) => *parent,
                        _ => return None,
                    },
                };
                return project.lookup(owner, Namespace::Function, name).found();
            }
            let base = typing::type_of(project, class, scope, base)?;
            if base.static_array {
                return None;
            }
            let (TypeRef::Named(type_name) | TypeRef::Class(type_name)) = &base.type_ else {
                return None;
            };
            let owner = project.class_from(base.class, type_name)?;
            project.lookup(owner, Namespace::Function, name).found()
        }
        _ => None,
    }
}

/// The names of `function`'s arguments, in order.
pub fn argument_names(project: &Project, function: Declaration) -> Vec<&str> {
    let table = project.table(function.class);
    let function_scope = table
        .scope_of(project.symbol(function).span.start)
        .expect("a function has a scope");
    (table.scope(function_scope).symbols().iter())
        .map(|&s| table.symbol(s))
        .filter(|symbol| matches!(symbol.kind, SymbolKind::Argument { .. }))
        .map(|symbol| symbol.name.as_str())
        .collect()
}

/// Whether the call can't assign its argument at `argument`: the function is
/// known, and that argument isn't `out`. An argument past the last one isn't.
fn cannot_assign(
    project: &Project,
    class: ClassId,
    scope: crate::symbols::ScopeId,
    (callee, argument): &(Operand, usize),
) -> bool {
    let Some(function) = called_function(project, class, scope, callee) else {
        // `Pawn(X)`, `EColor(X)`: a cast to a type, when no function has that
        // name.
        return matches!(callee, Operand::Name(name)
            if project.lookup(class, Namespace::Function, name) == Lookup::NotFound
                && (project.class_from(class, name).is_some()
                    || project.resolve_type(class, name).found().is_some()));
    };
    out_argument(project, function, *argument) != Some(true)
}

/// Whether `function`'s argument at `index` is `out`, if it has one.
fn out_argument(project: &Project, function: Declaration, index: usize) -> Option<bool> {
    let table = project.table(function.class);
    let function_scope = table
        .scope_of(project.symbol(function).span.start)
        .expect("a function has a scope");
    table
        .scope(function_scope)
        .symbols()
        .iter()
        .filter_map(|&s| match &table.symbol(s).kind {
            SymbolKind::Argument { modifiers, .. } => {
                Some(modifiers.contains(&FunctionArgumentModifier::Out))
            }
            _ => None,
        })
        .nth(index)
}

/// C023 and C024: a call of a function it can find, with an argument left
/// out that the function requires, or more arguments than it has. UCC reads
/// the arguments in order, one for each parameter: a parameter with no
/// expression is an error unless it's `optional`, and what follows the last
/// parameter must be the closing parenthesis
/// (`FScriptCompiler::CompileExpr`, `Editor/Src/UnScrCom.cpp`). Each
/// comma-separated slot counts, an empty one too (`F(A,,)`).
///
/// A function that can't be found isn't checked: it may be inherited from
/// a class outside the project, or the call a cast. Nor is an operator, nor
/// a call of one argument of a name that's also a class, a struct or an
/// enum (`Trigger(Other)` in a class with a function `Trigger`): UCC tries
/// a cast first, and a function call only when it isn't one
/// (`CompileDynamicCast`, `Editor/Src/UnScrCom.cpp`).
fn call_arguments(context: &Context, class: ClassId, errors: &mut Vec<ProgramError>) {
    let project = context.project;
    let table = project.table(class);
    for call in table.calls() {
        let Some(function) = checked_call(context, class, call) else {
            continue;
        };
        let parameters = parameters(project, function);
        let name = project.symbol(function).name.as_str();
        let missing: Vec<&str> = (parameters.iter().enumerate())
            .filter(|(i, (_, modifiers))| {
                !modifiers.contains(&FunctionArgumentModifier::Optional)
                    && !matches!(call.arguments.get(*i), Some(Some(_)))
            })
            .map(|(_, (name, _))| *name)
            .collect();
        if !missing.is_empty() {
            let lint = Lint::MissingArgument;
            let names: Vec<String> = missing.iter().map(|m| format!("`{m}`")).collect();
            errors.push(ProgramError {
                message: format!(
                    "call of `{name}` leaves out the argument{} {}",
                    if missing.len() == 1 { "" } else { "s" },
                    names.join(", ")
                ),
                span: call.span,
                severity: lint.severity(),
                lint: Some(lint),
                fix: None,
                choices: Vec::new(),
            });
        }
        if call.arguments.len() > parameters.len() {
            let lint = Lint::TooManyArguments;
            let span = match &call.arguments[parameters.len()] {
                Some((span, _)) => *span,
                None => call.span,
            };
            errors.push(ProgramError {
                message: format!(
                    "call of `{name}` has {} arguments, but it takes {}",
                    call.arguments.len(),
                    parameters.len()
                ),
                span,
                severity: lint.severity(),
                lint: Some(lint),
                fix: None,
                choices: Vec::new(),
            });
        }
    }
}

/// The function `call` calls, unless it's an operator, or may be a cast
/// (see [`call_arguments`]).
fn checked_call(
    context: &Context,
    class: ClassId,
    call: &crate::symbols::Call,
) -> Option<Declaration> {
    let project = context.project;
    if let (Operand::Name(name), [_]) = (&call.callee, call.arguments.as_slice())
        && (project.class_from(class, name).is_some()
            || project.resolve_type(class, name).found().is_some()
            || context.compiled.is_some_and(|compiled| compiled(name)))
    {
        return None;
    }
    let function = called_function(project, class, call.scope, &call.callee)?;
    let is_operator = matches!(
        &project.symbol(function).kind,
        SymbolKind::Function { types, .. } if types.iter().any(|t| matches!(
            t,
            FunctionTypeType::Operator
                | FunctionTypeType::PreOperator
                | FunctionTypeType::PostOperator
        ))
    );
    (!is_operator).then_some(function)
}

/// C025 and S024: values put where their type doesn't fit
/// (UCC fails with "Type mismatch"), or converted to a narrower type
/// without a cast. See [`crate::type_check`]: only types it knows for sure
/// are checked.
fn type_mismatches(context: &Context, class: ClassId, errors: &mut Vec<ProgramError>) {
    use crate::symbols::Target;
    use crate::type_check::{self as tc, Wants};
    let project = context.project;
    let table = project.table(class);
    let mut report = |lint: Lint, message: String, span: crate::ast::AstSpan| {
        errors.push(ProgramError {
            message,
            span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    };
    for typed in table.typed_values() {
        let (place, site) = match &typed.target {
            Target::Assignment(target) => {
                // Any conversion will do to a `coerce` parameter
                // (`CompileExpr`, `Editor/Src/UnScrCom.cpp`).
                if let Operand::Name(name) = target
                    && let Some(symbol) = table.lookup(typed.scope, Namespace::Value, name)
                    && matches!(
                        &table.symbol(symbol).kind,
                        SymbolKind::Argument { modifiers, .. }
                            if modifiers.contains(&crate::ast::FunctionArgumentModifier::Coerce)
                    )
                {
                    continue;
                }
                match tc::value_of(project, class, typed.scope, target) {
                    Some(place) => (place.ty, Site::Assignment),
                    None => continue,
                }
            }
            Target::Wants { what, wanted } => match tc::wanted(project, class, *wanted) {
                Some(place) => (place, Site::Named(what.clone())),
                None => continue,
            },
            Target::ArrayMethod { receiver, what } => {
                if !tc::is_dynamic_array(project, class, typed.scope, receiver) {
                    continue;
                }
                (
                    tc::Ty::Pod(crate::ast::PodType::Int),
                    Site::Named(what.clone()),
                )
            }
            Target::StaticArray => {
                // `ArrayCount` of a function that's declared is a call.
                let name = crate::ast::Identifier::new("arraycount");
                if project
                    .lookup(class, Namespace::Function, &name)
                    .found()
                    .is_some()
                {
                    continue;
                }
                if let Some(value) = tc::value_of(project, class, typed.scope, &typed.value)
                    && !matches!(value.ty, tc::Ty::Fixed(_))
                {
                    report(
                        Lint::TypeMismatch,
                        format!(
                            "the argument of `ArrayCount` must be a static array, not a `{}`",
                            value.ty.display(project)
                        ),
                        typed.span,
                    );
                }
                continue;
            }
            Target::Case { subject } => match tc::value_of(project, class, typed.scope, subject) {
                // A `None` subject has no type to hold the labels to.
                Some(subject) if subject.ty != tc::Ty::None => {
                    (subject.ty, Site::Named("a `case` label".to_string()))
                }
                _ => continue,
            },
            &Target::Return(symbol) => {
                let function = Declaration { class, symbol };
                match tc::return_type(project, function) {
                    Some(place) => (place, Site::Return(function)),
                    None => continue,
                }
            }
            Target::Compound { target, operator } => {
                compound_assignment(project, class, typed, target, operator, &mut report);
                continue;
            }
        };
        let Some(value) = tc::value_of(project, class, typed.scope, &typed.value) else {
            continue;
        };
        let (lint, message) = match judge(project, &place, Wants::default(), &value) {
            None => continue,
            Some(Judgement::Narrowing(message)) => (Lint::ImplicitNarrowing, message),
            Some(Judgement::Mismatch { from, to }) => (
                Lint::TypeMismatch,
                match site {
                    Site::Assignment => format!("a `{from}` can't be assigned to a `{to}`"),
                    Site::Return(function) => format!(
                        "`{}` returns a `{to}`, not a `{from}`",
                        project.symbol(function).name.as_str()
                    ),
                    Site::Named(what) => format!("{what} must be `{to}`, not `{from}`"),
                },
            ),
        };
        report(lint, message, typed.span);
    }
    for operator in table.operator_uses() {
        if let Some(message) =
            tc::operator_mismatch(project, class, operator.scope, &operator.operand)
        {
            report(Lint::TypeMismatch, message, operator.span);
        }
    }
    for call in table.calls() {
        let Some(function) = checked_call(context, class, call) else {
            continue;
        };
        let iterator = matches!(
            &project.symbol(function).kind,
            SymbolKind::Function { modifiers, .. }
                if modifiers.contains(&crate::ast::FunctionModifierType::Iterator)
        );
        let name = project.symbol(function).name.as_str();
        let parameters = tc::parameters(project, function);
        for (index, (parameter, operand)) in parameters.iter().zip(&call.values).enumerate() {
            let Some((span, _)) = call.arguments[index] else {
                continue;
            };
            let mut place = parameter.ty.clone();
            // An iterator's second parameter is of the class its first
            // argument names, if that's a constant (`CompileFunctionExpr`).
            if iterator
                && index == 1
                && let Operand::Cast(TypeRef::Class(c)) = &call.values[0]
            {
                place = project.class_from(class, c).map(tc::Ty::Object);
            }
            let Some(place) = place else { continue };
            let Some(value) = tc::value_of(project, class, call.scope, operand) else {
                continue;
            };
            let wants = parameter.wants;
            let parameter = parameter.name;
            // An `out` argument must be a variable ("Expecting a variable,
            // not a constant", `CompileExpr`).
            let variable = matches!(
                operand,
                Operand::Name(_) | Operand::Member(..) | Operand::Index(_) | Operand::Default(..)
            ) && value.constant.is_none();
            if wants.out && !variable {
                report(
                    Lint::TypeMismatch,
                    format!(
                        "argument `{parameter}` of `{name}` is `out`, so must be a variable, not a value"
                    ),
                    span,
                );
                continue;
            }
            match judge(project, &place, wants, &value) {
                None => {}
                Some(Judgement::Narrowing(message)) => {
                    report(Lint::ImplicitNarrowing, message, span)
                }
                Some(Judgement::Mismatch { from, to }) => report(
                    Lint::TypeMismatch,
                    if wants.out {
                        format!(
                            "argument `{parameter}` of `{name}` is `out`, so must be a variable of type `{to}`, not a `{from}`"
                        )
                    } else {
                        format!("argument `{parameter}` of `{name}` is a `{to}`, not a `{from}`")
                    },
                    span,
                ),
            }
        }
    }
}

/// A compound assignment (`Target += value`): the value as the overload of
/// the operator UCC picks takes it, which may narrow it (`B += I` is `byte
/// += byte`), or C025 if no overload takes the two (UCC fails with "Type
/// mismatch").
fn compound_assignment(
    project: &Project,
    class: ClassId,
    typed: &crate::symbols::TypedValue,
    target: &Operand,
    operator: &str,
    report: &mut dyn FnMut(Lint, String, crate::ast::AstSpan),
) {
    use crate::type_check::{self as tc, Overload};
    let (Some(target), Some(value)) = (
        tc::value_of(project, class, typed.scope, target),
        tc::value_of(project, class, typed.scope, &typed.value),
    ) else {
        return;
    };
    let operands = [target, value];
    match tc::pick_operator(
        project,
        class,
        FunctionTypeType::Operator,
        operator,
        &operands,
    ) {
        Overload::Unknown => {}
        Overload::NoneFits => {
            let [target, value] = operands.map(|v| v.ty.display(project).to_string());
            report(
                Lint::TypeMismatch,
                format!("no `{operator}` takes a `{target}` and a `{value}`"),
                typed.span,
            );
        }
        Overload::Picked(function) => {
            let parameters = tc::parameters(project, function);
            let parameter = &parameters[1];
            let place = parameter
                .ty
                .as_ref()
                .expect("a picked overload's types are known");
            if let Some(Judgement::Narrowing(message)) =
                judge(project, place, parameter.wants, &operands[1])
            {
                report(Lint::ImplicitNarrowing, message, typed.span);
            }
        }
    }
}

/// Where a value is put, for the message.
#[derive(Clone)]
enum Site {
    Assignment,
    Return(Declaration),
    /// A place with a type of its own, as "the condition of `if`".
    Named(String),
}

/// What's wrong with putting a value in a place.
enum Judgement {
    /// The value is converted to a narrower type without a cast.
    Narrowing(String),
    /// It doesn't fit: the types, as source writes them.
    Mismatch { from: String, to: String },
}

fn judge(
    project: &Project,
    place: &crate::type_check::Ty,
    wants: crate::type_check::Wants,
    value: &crate::type_check::Value,
) -> Option<Judgement> {
    use crate::type_check::{self as tc, Fit};
    let from = value.ty.display(project).to_string();
    let to = place.display(project).to_string();
    match tc::fit(project, place, &value.ty, wants) {
        Fit::Matches | Fit::Converted { truncates: false } => None,
        Fit::Converted { truncates: true } => {
            (value.constant.is_none_or(|c| !tc::constant_fits(project, place, c))).then(|| {
                Judgement::Narrowing(format!(
                    "`{from}` converted to `{to}` without a cast, which may lose part of it: write `{to}(...)` if it's meant"
                ))
            })
        }
        Fit::Mismatch => Some(Judgement::Mismatch { from, to }),
    }
}

/// `function`'s parameters, in order: each one's name and modifiers.
fn parameters(
    project: &Project,
    function: Declaration,
) -> Vec<(&str, &[FunctionArgumentModifier])> {
    let table = project.table(function.class);
    let scope =
        (table.scope_of(project.symbol(function).span.start)).expect("a function has a scope");
    (table.scope(scope).symbols().iter())
        .filter_map(|&s| match &table.symbol(s).kind {
            SymbolKind::Argument { modifiers, .. } => {
                Some((table.symbol(s).name.as_str(), modifiers.as_slice()))
            }
            _ => None,
        })
        .collect()
}

/// S023: a `default` access given as an `out` argument, which the function
/// may assign: that changes the class's default, not an object's value.
fn default_out_arguments(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::DefaultAsOutArgument;
    let table = project.table(class);
    for argument in table.default_arguments() {
        let Some(function) = called_function(project, class, argument.scope, &argument.callee)
        else {
            continue;
        };
        if out_argument(project, function, argument.index) != Some(true) {
            continue;
        }
        errors.push(ProgramError {
            message: format!(
                "a `default` value is passed as an `out` argument of `{}`, which may change the class's default",
                project.symbol(function).name.as_str()
            ),
            span: argument.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

/// C019 for object locals and C020 for `bool` locals tested in conditions.
fn unassigned_object_locals(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let table = project.table(class);
    for read in table.unassigned_reads() {
        let local = table.symbol(read.local);
        let type_ = local.kind.type_().expect("a local has a type");
        let (lint, value) = if *type_ == TypeRef::Pod(PodType::Bool) {
            (Lint::UnassignedBoolCondition, "False")
        } else {
            (Lint::UnassignedObjectLocal, "None")
        };
        if (lint == Lint::UnassignedObjectLocal
            && is_object_type(project, class, type_) != Some(true))
            || (lint == Lint::UnassignedBoolCondition && !read.condition)
            || !read
                .calls
                .iter()
                .all(|call| cannot_assign(project, class, read.scope, call))
        {
            continue;
        }
        errors.push(ProgramError {
            message: format!(
                "`{}` is always `{}` here: nothing can have assigned it",
                local.name.as_str(),
                value
            ),
            span: read.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

/// Whether `name` is assigned to a delegate in the `defaultproperties` of
/// `class` or a class that extends it.
fn assigned_in_defaults(project: &Project, class: ClassId, name: &Identifier) -> bool {
    project
        .table(class)
        .default_value_names()
        .iter()
        .any(|n| n == name)
        || project
            .children(class)
            .iter()
            .any(|&child| assigned_in_defaults(project, child, name))
}

/// S020: an `out` argument the function never uses, in a function whose
/// signature is its own. One that overrides another or is overridden, an
/// event or a delegate, or a function assigned to a delegate (in code or in
/// `defaultproperties`) must keep the signature it has.
fn unused_out_arguments(project: &Project, class: ClassId, errors: &mut Vec<ProgramError>) {
    let lint = Lint::UnassignedOutArgument;
    if !project.is_complete(class) {
        return;
    }
    let table = project.table(class);
    for (id, symbol) in table.iter() {
        let SymbolKind::Function {
            types,
            has_body: true,
            ..
        } = &symbol.kind
        else {
            continue;
        };
        let declaration = Declaration { class, symbol: id };
        if symbol.scope != crate::symbols::ScopeId::CLASS
            || table.function_is_stub(id)
            || assigned_in_defaults(project, class, &symbol.name)
            || types != &[FunctionTypeType::Function]
            || table
                .references_to(id)
                .any(|r| r.kind != ReferenceKind::Call)
            || project.overridden(declaration).is_some()
            || !project.overriders(declaration).is_empty()
        {
            continue;
        }
        let scope = table
            .scope_of(symbol.span.start)
            .expect("a function with a body has a scope");
        for &argument in table.scope(scope).symbols() {
            let SymbolKind::Argument { modifiers, .. } = &table.symbol(argument).kind else {
                continue;
            };
            if !modifiers.contains(&FunctionArgumentModifier::Out)
                || table.references_to(argument).next().is_some()
            {
                continue;
            }
            errors.push(ProgramError {
                message: format!(
                    "`{}` is an `out` argument, but `{}` never uses it",
                    table.symbol(argument).name.as_str(),
                    symbol.name.as_str()
                ),
                span: table.symbol(argument).span,
                severity: lint.severity(),
                lint: Some(lint),
                fix: None,
                choices: Vec::new(),
            });
        }
    }
}

/// The functions used in the project's code, each by the family it's of
/// (see [`family`]), and the names of those it couldn't tell, each with the
/// families of the functions they're used in.
#[derive(Default)]
struct FunctionUses {
    functions: HashMap<Declaration, Callers>,
    names: HashMap<Name, Callers>,
    /// The heads of the families with more than one function, which can't
    /// be removed alone: another may call it as `Super.F()`.
    families: HashSet<Declaration>,
    /// The families named where a function has to exist to compile: in a
    /// replication block, or a state's `ignores`.
    named: HashSet<Declaration>,
    /// The names in `ignores` lists that may be any function's.
    named_names: HashSet<Name>,
}

/// The families of the functions a function or name is used in (`None` for
/// a use in no function: state code, `defaultproperties`), up to two: as
/// many as it takes to tell whether any is other than a given one.
#[derive(Default)]
struct Callers(Vec<Option<Declaration>>);

impl Callers {
    fn add(&mut self, caller: Option<Declaration>) {
        if self.0.len() < 2 && !self.0.contains(&caller) {
            self.0.push(caller);
        }
    }

    /// Whether a use is in anything but the family `family`.
    fn other_than(&self, family: Declaration) -> bool {
        self.0.iter().any(|&caller| caller != Some(family))
    }
}

/// What a use of a name uses.
#[derive(Debug, PartialEq)]
pub(crate) enum Used {
    /// This declaration, of any kind.
    Declared(Declaration),
    /// Not a use of anything that's looked at.
    Other,
    /// What, isn't known: any function of that name may be.
    Unknown,
}

impl FunctionUses {
    /// The uses of functions in every class of `project`. Being named in
    /// the replication block or a state's `ignores` isn't a use.
    fn of(project: &Project) -> FunctionUses {
        let mut uses = FunctionUses::default();
        for class in project.classes() {
            let table = project.table(class);
            let mut add = |used: Used, name: &str, scope: Option<ScopeId>| {
                let caller = scope.and_then(|scope| match table.scope(scope).kind {
                    ScopeKind::Function(function) => Some(family(
                        project,
                        Declaration {
                            class,
                            symbol: function,
                        },
                    )),
                    _ => None,
                });
                match used {
                    Used::Declared(function)
                        if matches!(project.symbol(function).kind, SymbolKind::Function { .. }) =>
                    {
                        uses.functions
                            .entry(family(project, function))
                            .or_default()
                            .add(caller)
                    }
                    Used::Declared(_) | Used::Other => {}
                    Used::Unknown => {
                        if let Some(name) = project.interned(name) {
                            uses.names.entry(name).or_default().add(caller);
                        }
                    }
                }
            };
            for (symbol, _) in table
                .iter()
                .filter(|(_, s)| s.kind.namespace() == Namespace::Function)
            {
                let function = Declaration { class, symbol };
                let head = family(project, function);
                if head != function {
                    uses.families.insert(head);
                }
            }
            for reference in table.references() {
                if reference.kind == ReferenceKind::Replication
                    && matches!(
                        table.symbol(reference.symbol).kind,
                        SymbolKind::Function { .. }
                    )
                {
                    let function = Declaration {
                        class,
                        symbol: reference.symbol,
                    };
                    uses.named.insert(family(project, function));
                }
                if matches!(
                    reference.kind,
                    ReferenceKind::Call | ReferenceKind::Read | ReferenceKind::DefaultProperty
                ) && matches!(
                    table.symbol(reference.symbol).kind,
                    SymbolKind::Function { .. }
                ) {
                    let function = Declaration {
                        class,
                        symbol: reference.symbol,
                    };
                    add(
                        Used::Declared(function),
                        &reference.text,
                        Some(reference.scope),
                    );
                }
            }
            for name in table.unresolved_uses() {
                let used = inherited(project, class, name.scope, &name.namespaces, &name.name);
                add(used, name.name.as_str(), Some(name.scope));
            }
            for member in table.member_uses() {
                // A default value is a variable's.
                let used = match member.of {
                    MemberOf::Default(_) => Used::Other,
                    _ => member_used(project, class, member),
                };
                add(used, member.name.as_str(), Some(member.scope));
            }
            for name in table.default_value_names() {
                let (used, name) = default_value(project, class, name);
                add(used, name, None);
            }
            for name in table.ignored_functions() {
                match project.lookup(class, Namespace::Function, name) {
                    Lookup::Found(function) => {
                        uses.named.insert(family(project, function));
                    }
                    Lookup::NotFound => {}
                    Lookup::Unknown => {
                        uses.named_names.extend(project.interned(name));
                    }
                }
            }
        }
        uses
    }

    /// Whether removing `function`, the head of its family, leaves code that
    /// compiles: it's alone in its family, and nothing names it where a
    /// function has to exist.
    fn removable(&self, project: &Project, function: Declaration) -> bool {
        let name = project
            .interned(project.symbol(function).name.as_str())
            .expect("a declared name is interned");
        !self.families.contains(&function)
            && !self.named.contains(&function)
            && !self.named_names.contains(&name)
    }

    /// Whether `function`, of the family it's the head of, is used other
    /// than in the family's own functions.
    fn uses(&self, project: &Project, function: Declaration) -> bool {
        let name = project
            .interned(project.symbol(function).name.as_str())
            .expect("a declared name is interned");
        [self.functions.get(&function), self.names.get(&name)]
            .into_iter()
            .flatten()
            .any(|callers| callers.other_than(function))
    }
}

/// What a lookup found: a declaration, or nothing known.
fn used(lookup: Lookup) -> Used {
    match lookup {
        Lookup::Found(declaration) => Used::Declared(declaration),
        Lookup::NotFound | Lookup::Unknown => Used::Unknown,
    }
}

/// The function a name given as a value in the `defaultproperties` of
/// `class` (or a `Begin Object` block in it) may be, assigned to a delegate,
/// and its name: `F`, the class's; `Class.F`, that class's; or `Object.F`,
/// that of an object the block makes, whose class isn't known here.
fn default_value<'n>(project: &Project, class: ClassId, name: &'n Identifier) -> (Used, &'n str) {
    let (owner, function) = match name.as_str().rsplit_once('.') {
        None => (Some(class), name.as_str()),
        Some((qualifier, function)) => (project.class_from(class, qualifier), function),
    };
    let used = match owner {
        Some(owner) => used(project.lookup(owner, Namespace::Function, function)),
        None => Used::Unknown,
    };
    (used, function)
}

/// What a name used in `scope` of `class`, which the class's file doesn't
/// declare, is: the first of `namespaces` that has it, in the class or the
/// classes it extends (a function in state code, in the state first).
fn inherited(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    namespaces: &[Namespace],
    name: &Identifier,
) -> Used {
    used(inherited_lookup(
        project,
        class,
        scope,
        namespaces,
        name.as_str(),
    ))
}

/// [`inherited`]'s lookup: `NotFound` only if no namespace may have it.
pub(crate) fn inherited_lookup(
    project: &Project,
    class: ClassId,
    scope: ScopeId,
    namespaces: &[Namespace],
    name: &str,
) -> Lookup {
    let table = project.table(class);
    let state = match table.scope(table.object_scope(scope)).kind {
        ScopeKind::State(state) => Some(table.symbol(state).name.as_str()),
        _ => None,
    };
    for &namespace in namespaces {
        let lookup = match (namespace, state) {
            (Namespace::Function, Some(state)) => {
                project.lookup_function_in_state(class, state, name)
            }
            _ => project.lookup(class, namespace, name),
        };
        if lookup != Lookup::NotFound {
            return lookup;
        }
    }
    Lookup::NotFound
}

/// What a member of another object or class is: looked up in the class of
/// the type of what it's a member of, when that's known.
pub(crate) fn member_used(project: &Project, class: ClassId, member: &MemberUse) -> Used {
    let namespaces: &[Namespace] = match (&member.of, member.kind) {
        // A default value is a variable's.
        (MemberOf::Default(_), _) => &[Namespace::Value],
        (_, ReferenceKind::Call) => &[Namespace::Function, Namespace::Value],
        _ => &[Namespace::Value, Namespace::Function],
    };
    let owner = match &member.of {
        MemberOf::Object(base) => match typing::type_of(project, class, member.scope, base) {
            Some(Typed {
                type_: TypeRef::Named(name),
                static_array: false,
                class,
            }) => project.class_from(class, &name),
            _ => None,
        },
        MemberOf::Static(base) | MemberOf::Default(base) => {
            match typing::type_of(project, class, member.scope, base) {
                Some(Typed {
                    type_: TypeRef::Named(name) | TypeRef::Class(name),
                    static_array: false,
                    class,
                }) => project.class_from(class, &name),
                _ => None,
            }
        }
        MemberOf::Super(None) => match project.parent(class) {
            Parent::Class(parent) => Some(*parent),
            _ => None,
        },
        MemberOf::Super(Some(name)) => project.class_from(class, name),
    };
    let Some(owner) = owner else {
        return Used::Unknown;
    };
    for &namespace in namespaces {
        let lookup = project.lookup(owner, namespace, &member.name);
        if lookup != Lookup::NotFound {
            return used(lookup);
        }
    }
    Used::Unknown
}

/// The function at the head of `function`'s family: the one it overrides,
/// and the one that overrides, and so on up. A state's function overrides
/// the one its state would have without it: in the state it `extends`, in
/// the state of the same name in the class's parent, or the class's. A call
/// of any of a family's functions may run any other, so a family is used or
/// not as a whole.
pub(crate) fn family(project: &Project, function: Declaration) -> Declaration {
    let symbol = project.symbol(function);
    let table = project.table(function.class);
    let name = symbol.name.as_str();
    let ScopeKind::State(state) = table.scope(symbol.scope).kind else {
        let mut head = function;
        while let Some(overridden) = project.overridden(head) {
            head = overridden;
        }
        return head;
    };
    let state = table.symbol(state);
    let in_extended = || {
        let extended = state.kind.extends()?;
        project
            .lookup_function_in_state(function.class, extended.as_str(), name)
            .found()
    };
    let in_parent = || match project.parent(function.class) {
        Parent::Class(parent) => project
            .lookup_function_in_state(*parent, state.name.as_str(), name)
            .found(),
        _ => None,
    };
    let in_class = || {
        project
            .lookup(function.class, Namespace::Function, name)
            .found()
    };
    match in_extended().or_else(in_parent).or_else(in_class) {
        Some(overridden) => family(project, overridden),
        None => function,
    }
}

/// The modifiers of a function that something outside the project's code
/// may call: the console (`exec`) or the engine (`native` and the like).
const CALLED_FROM_OUTSIDE: &[FunctionModifierType] = &[
    FunctionModifierType::Exec,
    FunctionModifierType::Native,
    FunctionModifierType::Intrinsic,
    FunctionModifierType::Iterator,
    FunctionModifierType::Latent,
];

/// R020: a function nothing in the project uses, except the functions of
/// its own family (see [`family`]). A use is looked up as the compiler would,
/// through the type of what it's called on where that's known; where it
/// isn't, a use of the name keeps every function of that name. Only plain
/// functions, of a class whose whole chain is in the project and that isn't
/// native: not events, delegates or operators, not `exec` or native
/// functions, not private ones (R011's), and not one that overrides another,
/// since the engine may call it by the name it overrides.
///
/// The fix, which is unsafe (an animation or native code may call the
/// function by name), removes the declaration and the blank lines above it.
/// It's offered when `source` is given and the code compiles without the
/// function (see [`FunctionUses::removable`]).
fn unused_functions(
    context: &Context,
    class: ClassId,
    source: Option<&str>,
    errors: &mut Vec<ProgramError>,
) {
    let lint = Lint::UnusedFunction;
    let project = context.project;
    let table = project.table(class);
    if !project.is_complete(class) || table.class().is_some_and(|c| c.is_native) {
        return;
    }
    for (id, symbol) in table.iter() {
        let SymbolKind::Function {
            types, modifiers, ..
        } = &symbol.kind
        else {
            continue;
        };
        let function = Declaration { class, symbol: id };
        if types != &[FunctionTypeType::Function]
            || CALLED_FROM_OUTSIDE.iter().any(|m| modifiers.contains(m))
            || symbol.access == Access::Private
            || family(project, function) != function
            || context.function_uses().uses(project, function)
        {
            continue;
        }
        let fix = source
            .filter(|_| context.function_uses().removable(project, function))
            .map(|source| {
                let span = table
                    .declaration_span(id)
                    .expect("a function's declaration has a span");
                Fix {
                    title: format!("Remove the function `{}`", symbol.name.as_str()),
                    edits: vec![Edit::delete(function_deletion(
                        source,
                        span.start..span.end,
                    ))],
                    applicability: Applicability::Unsafe,
                }
            });
        let name = symbol.name.as_str();
        // A state's function that overrides nothing is often meant to
        // override a function the class doesn't have: misnamed, or another
        // class's.
        let message = match table.scope(symbol.scope).kind {
            ScopeKind::State(state) => format!(
                "`{}` is never used: it's declared in state `{}`, but `{}` has no function \
                 of that name for it to override, and nothing calls it",
                name,
                table.symbol(state).name.as_str(),
                project.name(class)
            ),
            _ => format!(
                "`{}` is never used: nothing in the project calls it or refers to it",
                name
            ),
        };
        errors.push(ProgramError {
            message,
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix,
            choices: Vec::new(),
        });
    }
}

/// What removing the declaration at `span` deletes: its lines, with a `//`
/// comment after it, and the blank lines above them, if nothing else is on
/// its lines; only the declaration, if something is.
fn function_deletion(source: &str, span: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let blank = |s: &str| s.chars().all(|c| matches!(c, ' ' | '\t' | '\r'));
    let line_start = |offset: usize| source[..offset].rfind('\n').map_or(0, |i| i + 1);
    let after = &source[span.end..];
    let rest = &after[..after.find('\n').unwrap_or(after.len())];
    let mut start = line_start(span.start);
    if !blank(&source[start..span.start]) || !(blank(rest) || rest.trim_start().starts_with("//")) {
        return span;
    }
    let end = (span.end + rest.len() + 1).min(source.len());
    while start > 0 {
        let above = line_start(start - 1);
        if !blank(&source[above..start - 1]) {
            break;
        }
        start = above;
    }
    start..end
}

/// How the project uses its variables and consts.
#[derive(Default)]
struct ValueUses {
    /// The variables and consts whose value is read in code.
    read: HashSet<Declaration>,
    /// The variables (or consts, which doesn't compile) assigned in code, or
    /// stepped, without being read there.
    written: HashSet<Declaration>,
    /// The variables `defaultproperties` sets.
    defaulted: HashSet<Declaration>,
    /// The names of uses that may be of any variable of that name, because
    /// what they're a member of isn't known.
    read_names: HashSet<Name>,
    written_names: HashSet<Name>,
    defaulted_names: HashSet<Name>,
}

impl ValueUses {
    /// The uses of variables and consts in every class of `project`. Being named in the
    /// replication block isn't a use, and neither is a string that happens
    /// to hold a name: native code and `GetPropertyText` aren't looked for.
    fn of(project: &Project) -> ValueUses {
        let mut uses = ValueUses::default();
        for class in project.classes() {
            let table = project.table(class);
            let mut add = |used: Used, name: &str, kind: ReferenceKind| {
                let (declared, names) = match kind {
                    ReferenceKind::Read | ReferenceKind::Call => {
                        (&mut uses.read, &mut uses.read_names)
                    }
                    ReferenceKind::Write => (&mut uses.written, &mut uses.written_names),
                    ReferenceKind::DefaultProperty => {
                        (&mut uses.defaulted, &mut uses.defaulted_names)
                    }
                    ReferenceKind::Replication | ReferenceKind::Name => return,
                };
                match used {
                    Used::Declared(value)
                        if matches!(
                            project.symbol(value).kind,
                            SymbolKind::Variable { .. } | SymbolKind::Const { .. }
                        ) =>
                    {
                        declared.insert(value);
                    }
                    Used::Unknown => names.extend(project.interned(name)),
                    // A function, enum value or the like.
                    _ => {}
                }
            };
            for reference in table.references() {
                if matches!(
                    table.symbol(reference.symbol).kind,
                    SymbolKind::Variable { .. } | SymbolKind::Const { .. }
                ) {
                    add(
                        Used::Declared(Declaration {
                            class,
                            symbol: reference.symbol,
                        }),
                        &reference.text,
                        reference.kind,
                    );
                }
            }
            for name in table.unresolved_uses() {
                let used = inherited(project, class, name.scope, &name.namespaces, &name.name);
                add(used, name.name.as_str(), name.kind);
            }
            for member in table.member_uses() {
                add(
                    member_used(project, class, member),
                    member.name.as_str(),
                    member.kind,
                );
            }
            // A subclass's `defaultproperties` sets what a parent declares.
            for name in table.unresolved_default_properties() {
                let used = used(project.lookup(class, Namespace::Value, &name.name));
                add(used, name.name.as_str(), ReferenceKind::DefaultProperty);
            }
            // A subobject's, those of its class.
            for name in table.object_defaults() {
                add(Used::Unknown, name.as_str(), ReferenceKind::DefaultProperty);
            }
        }
        uses
    }

    fn is_read(&self, value: Declaration, name: Name) -> bool {
        self.read.contains(&value) || self.read_names.contains(&name)
    }

    fn is_written(&self, value: Declaration, name: Name) -> bool {
        self.written.contains(&value) || self.written_names.contains(&name)
    }
}

/// The modifiers of a variable that something outside the project's code
/// may use: native code, the engine's loading of `.ini` and `.int` files and
/// its input, and the components it creates for an `automated` variable. A
/// `deprecated` variable is kept so that old packages still load.
const USED_FROM_OUTSIDE: &[VarModifier] = &[
    VarModifier::Native,
    VarModifier::Config,
    VarModifier::GlobalConfig,
    VarModifier::Localized,
    VarModifier::Input,
    VarModifier::Automated,
    VarModifier::Deprecated,
];

/// R021 and R022: a variable nothing in the project reads. R021 if nothing
/// assigns it either, in code or in `defaultproperties`; R022 if something
/// does, as setting one isn't using it.
///
/// Only variables of a class whose whole chain is in the project and that
/// isn't native, and not native, `config`, `localized`, `input`, `automated`
/// or `deprecated` ones, nor `private` ones (R011's). A use is looked up as
/// R020's are: through the type of what it's a member of, where that's
/// known; where it isn't, any variable of that name is kept. `var()`
/// variables are reported like the others: a level may set them, but if no
/// code reads them they do nothing.
fn unused_variables(context: &Context, class: ClassId, errors: &mut Vec<ProgramError>) {
    let project = context.project;
    let table = project.table(class);
    if !project.is_complete(class) || table.class().is_some_and(|c| c.is_native) {
        return;
    }
    for (id, symbol) in table.iter() {
        let SymbolKind::Variable { modifiers, .. } = &symbol.kind else {
            continue;
        };
        if symbol.scope != ScopeId::CLASS
            || symbol.access == Access::Private
            || USED_FROM_OUTSIDE.iter().any(|m| modifiers.contains(m))
        {
            continue;
        }
        let variable = Declaration { class, symbol: id };
        let name = project
            .interned(symbol.name.as_str())
            .expect("a declared name is interned");
        let uses = context.value_uses();
        if uses.is_read(variable, name) {
            continue;
        }
        let written = uses.is_written(variable, name);
        let defaulted = uses.defaulted.contains(&variable) || uses.defaulted_names.contains(&name);
        let (lint, message) = match (written, defaulted) {
            (false, false) => (
                Lint::UnusedVariable,
                format!(
                    "`{}` is never used: nothing in the project reads or sets it",
                    symbol.name.as_str()
                ),
            ),
            (written, defaulted) => (
                Lint::VariableSetButNeverRead,
                format!(
                    "`{}` is set but never read: it's {}, and nothing reads it",
                    symbol.name.as_str(),
                    match (written, defaulted) {
                        (true, true) => "assigned in code and set in `defaultproperties`",
                        (true, false) => "only assigned in code",
                        _ => "only set in `defaultproperties`",
                    }
                ),
            ),
        };
        errors.push(ProgramError {
            message,
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix: None,
            choices: Vec::new(),
        });
    }
}

/// R023: a const nothing in the project uses. Unlike a variable, a const can
/// only be used by name in UnrealScript: in its class's code (or its state's
/// or function's, where it's declared there), in the code of the classes
/// that extend it, or as a member, `Obj.NAME`, of an object of one of those
/// classes. A use is looked up as R020's are; where what it's of isn't
/// known, any const of that name is kept. Consts of native classes aren't
/// reported: they're exported to C++ as `UCONST_` macros. Unlike R020's and
/// R021's, a class whose parent isn't in the project is checked: nothing
/// outside it can use a const it declares, except its subclasses.
///
/// The fix, which is safe (nothing refers to the const, so the code means
/// the same without it), removes the declaration's line. It's offered when
/// `source` is given and nothing else, and no comment, is on the line.
fn unused_consts(
    context: &Context,
    class: ClassId,
    source: Option<&str>,
    errors: &mut Vec<ProgramError>,
) {
    let lint = Lint::UnusedConst;
    let project = context.project;
    let table = project.table(class);
    if table.class().is_some_and(|c| c.is_native) {
        return;
    }
    for (id, symbol) in table.iter() {
        if !matches!(symbol.kind, SymbolKind::Const { .. }) {
            continue;
        }
        let constant = Declaration { class, symbol: id };
        let name = project
            .interned(symbol.name.as_str())
            .expect("a declared name is interned");
        let uses = context.value_uses();
        if uses.is_read(constant, name) || uses.is_written(constant, name) {
            continue;
        }
        let fix = source.and_then(|source| {
            let span = table
                .declaration_span(id)
                .expect("a const's declaration has a span");
            line_deletion(source, span.start..span.end).map(|range| {
                Fix::safe(
                    format!("Remove the const `{}`", symbol.name.as_str()),
                    vec![Edit::delete(range)],
                )
            })
        });
        errors.push(ProgramError {
            message: format!(
                "`{}` is never used: nothing in the project refers to it",
                symbol.name.as_str()
            ),
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix,
            choices: Vec::new(),
        });
    }
}

/// How the project changes its variables, for P002: what's changed in code,
/// what's read through `default.`, and what's set in `defaultproperties`
/// other than the declaring class's.
#[derive(Default)]
struct ChangedValues {
    /// The variables assigned or stepped in code, changed through a part of
    /// them (`X.Y = ...`, `X[0] = ...`), or given to a call that may assign
    /// them (an `out` argument, or a function that can't be found).
    changed: HashSet<Declaration>,
    /// The variables whose default is read: `Default.X`, `Obj.Default.X`,
    /// `Class'Foo'.Default.X`.
    default_read: HashSet<Declaration>,
    /// The variables a subclass's `defaultproperties` sets.
    defaulted_elsewhere: HashSet<Declaration>,
    /// The variables used in code of a class other than their own, which
    /// P002's fix, in one file, can't rename.
    used_elsewhere: HashSet<Declaration>,
    /// The names of such uses that may be of any variable of that name,
    /// because what they're of isn't known (and of the properties a
    /// `Begin Object` block sets, whose class isn't followed).
    changed_names: HashSet<Name>,
    default_read_names: HashSet<Name>,
    defaulted_names: HashSet<Name>,
    used_names: HashSet<Name>,
}

impl ChangedValues {
    fn of(project: &Project) -> ChangedValues {
        let mut values = ChangedValues::default();
        for class in project.classes() {
            let table = project.table(class);
            // The names in code that may change through a part of them, or
            // a call, by where they start.
            let changes: HashSet<usize> = (table.changes().iter())
                .filter(|change| match &change.call {
                    None => true,
                    Some(call) => !cannot_assign(
                        project,
                        class,
                        call.scope,
                        &(call.callee.clone(), call.index),
                    ),
                })
                .map(|change| change.span.start)
                .collect();
            let mut add =
                |used: Used, name: &str, kind: ReferenceKind, start: usize, default: bool| {
                    let changed = kind == ReferenceKind::Write
                        || (kind == ReferenceKind::Read && changes.contains(&start));
                    let default_read = default && kind == ReferenceKind::Read;
                    let (declared, names) = match used {
                        Used::Declared(value) => (Some(value), None),
                        // Unknown: any variable of that name may be meant.
                        _ => (None, project.interned(name)),
                    };
                    let elsewhere = declared.is_none_or(|value| value.class != class);
                    for (yes, set, set_names) in [
                        (changed, &mut values.changed, &mut values.changed_names),
                        (
                            elsewhere,
                            &mut values.used_elsewhere,
                            &mut values.used_names,
                        ),
                        (
                            default_read,
                            &mut values.default_read,
                            &mut values.default_read_names,
                        ),
                    ] {
                        if yes {
                            set.extend(declared);
                            set_names.extend(names);
                        }
                    }
                };
            for reference in table.references() {
                let value = Declaration {
                    class,
                    symbol: reference.symbol,
                };
                let start = reference.span.start;
                add(
                    Used::Declared(value),
                    &reference.text,
                    reference.kind,
                    start,
                    !reference.instance,
                );
            }
            for name in table.unresolved_uses() {
                let used = inherited(project, class, name.scope, &name.namespaces, &name.name);
                let start = name.span.start;
                add(used, name.name.as_str(), name.kind, start, !name.instance);
            }
            for member in table.member_uses() {
                let used = member_used(project, class, member);
                let default = matches!(member.of, MemberOf::Default(_));
                add(
                    used,
                    member.name.as_str(),
                    member.kind,
                    member.span.start,
                    default,
                );
            }
            // A subclass's `defaultproperties` sets what a parent declares.
            for name in table.unresolved_default_properties() {
                match used(project.lookup(class, Namespace::Value, &name.name)) {
                    Used::Declared(value) => {
                        values.defaulted_elsewhere.insert(value);
                    }
                    _ => values
                        .defaulted_names
                        .extend(project.interned(name.name.as_str())),
                }
            }
            // A subobject's, those of its class.
            for name in table.object_defaults() {
                values
                    .defaulted_names
                    .extend(project.interned(name.as_str()));
            }
        }
        values
    }
}

/// The modifiers of a variable that P002 leaves alone, besides
/// [`USED_FROM_OUTSIDE`]: the engine sets a `travel` variable when the
/// player moves to another level.
const NEVER_CONST: &[VarModifier] = &[VarModifier::Travel];

/// The text of a const whose value is `value`, of a variable of `type_`, as
/// UCC reads a const's value: a single literal (`CompileConst`,
/// `Editor/Src/UnScrCom.cpp`). A const has its literal's type, not the
/// variable's, so a `float` is written with a `.`. It's written as the
/// formatter writes it (`true`, `vect(1.0, 2.0, 3.0)`), so that formatting
/// doesn't change a fixed file. `None` for a type a
/// const can't have, a value that can't be written, or one longer than UCC
/// keeps (1023 characters).
fn const_literal(
    project: &Project,
    class: ClassId,
    type_: &TypeRef,
    value: &Value,
) -> Option<String> {
    // UCC reads a number's exponent only in `defaultproperties`, so no
    // exponent: Rust writes a float in full. An `int` is a rotator's part.
    let number = |value: &Value| -> Option<String> {
        match value {
            Value::Int(i) => Some(i.to_string()),
            Value::Float(f) if f.is_finite() => {
                let text = f.to_string();
                Some(if text.contains('.') {
                    text
                } else {
                    text + ".0"
                })
            }
            _ => None,
        }
    };
    let text = match (type_, value) {
        (TypeRef::Pod(PodType::Bool), Value::Bool(b)) => {
            if *b { "true" } else { "false" }.to_string()
        }
        (TypeRef::Pod(PodType::Byte), Value::Byte(b)) => b.to_string(),
        (TypeRef::Pod(PodType::Int | PodType::Float), _) => number(value)?,
        (TypeRef::Pod(PodType::Name), Value::Name(n)) if !n.contains('\'') => format!("'{n}'"),
        (TypeRef::Pod(PodType::String), Value::Str(s)) => {
            format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
        }
        (TypeRef::Named(name), Value::Struct(slots)) => {
            // `vect` and `rot` make struct literals, of `Object`'s structs
            // (`GetToken`, `Editor/Src/UnScrCom.cpp`). So does `rng`, of a
            // `Range`, but usagi's parser and compiler don't read it.
            let literal = match name.as_str().to_ascii_lowercase().as_str() {
                "vector" => "vect",
                "rotator" => "rot",
                _ => return None,
            };
            let declared = project.resolve_type(class, name).found();
            if declared.is_none_or(|d| !project.name(d.class).eq_ignore_ascii_case("Object")) {
                return None;
            }
            let parts = slots.iter().map(number).collect::<Option<Vec<_>>>()?;
            format!("{literal}({})", parts.join(", "))
        }
        _ => return None,
    };
    (text.len() < 1024).then_some(text)
}

/// P002: a variable that only its own class's `defaultproperties` sets, or
/// that code reads but nothing sets (so it's always zero), so that every
/// object of the class (and of its subclasses) holds the same value, which
/// a `const` would hold without taking space in each. One that nothing
/// reads or sets is R021's.
///
/// Only variables of a class whose whole chain is in the project and that
/// isn't native, and only those a const can stand for: not `var()` ones,
/// which a level may set; not native, `config`, `localized`, `input`,
/// `automated`, `deprecated` or `travel` ones, which the engine sets; not
/// replicated ones; not arrays; and only of a type a literal can have
/// (not an enum, an object or a class). Not one whose default is read
/// (`Default.X`), which a const doesn't have. A use is looked up as R021's
/// is, and where what it's of isn't known, any variable of that name is
/// kept.
fn could_be_const(
    context: &Context,
    class: ClassId,
    source: Option<&str>,
    errors: &mut Vec<ProgramError>,
) {
    let lint = Lint::CouldBeConst;
    let project = context.project;
    let table = project.table(class);
    if !project.is_complete(class) || table.class().is_some_and(|c| c.is_native) {
        return;
    }
    let mut defaults = None;
    for (id, symbol) in table.iter() {
        let SymbolKind::Variable {
            type_,
            array_size: None,
            size_const: None,
            modifiers,
            category: None,
        } = &symbol.kind
        else {
            continue;
        };
        if symbol.scope != ScopeId::CLASS
            || (USED_FROM_OUTSIDE.iter().chain(NEVER_CONST)).any(|m| modifiers.contains(m))
        {
            continue;
        }
        // Whether its class's `defaultproperties` sets it, and its class's
        // code reads it; it isn't replicated.
        let (mut defaulted, mut read, mut replicated) = (false, false, false);
        for reference in table.references_to(id) {
            defaulted |= reference.kind == ReferenceKind::DefaultProperty;
            read |= reference.kind == ReferenceKind::Read;
            replicated |= reference.kind == ReferenceKind::Replication;
        }
        let variable = Declaration { class, symbol: id };
        let name = project
            .interned(symbol.name.as_str())
            .expect("a declared name is interned");
        let values = context.changed_values();
        // Code of another class may read it.
        read |= values.used_elsewhere.contains(&variable) || values.used_names.contains(&name);
        if !(defaulted || read)
            || replicated
            || values.changed.contains(&variable)
            || values.changed_names.contains(&name)
            || values.default_read.contains(&variable)
            || values.default_read_names.contains(&name)
            || values.defaulted_elsewhere.contains(&variable)
            || values.defaulted_names.contains(&name)
        {
            continue;
        }
        let defaults =
            defaults.get_or_insert_with(|| context.defaults().of(&ClassRef::Source(class)));
        let Some(literal) = (defaults.as_ref())
            .and_then(|values| values.find(symbol.name.as_str(), 0))
            .and_then(|value| const_literal(project, class, type_, value))
        else {
            continue;
        };
        let is_bool = matches!(type_, TypeRef::Pod(PodType::Bool));
        let what = match defaulted {
            true => "is only set in `defaultproperties`, and never changed".to_string(),
            false => format!("is never set, so it's always `{literal}`"),
        };
        let always = match (is_bool, defaulted) {
            (false, _) => String::new(),
            (true, true) => {
                format!("; it's always `{literal}`, so code that tests it always goes the same way")
            }
            (true, false) => "; code that tests it always goes the same way".to_string(),
        };
        let constant = const_name(symbol.name.as_str(), is_bool);
        let fix = source.and_then(|source| {
            let edits = const_edits(context, variable, &constant, &literal, source)?;
            Some(Fix {
                title: format!("Make `{}` the const `{constant}`", symbol.name.as_str()),
                edits,
                applicability: Applicability::Unsafe,
            })
        });
        errors.push(ProgramError {
            message: format!(
                "`{}` {what}: it could be `const {constant} = {literal};`, which takes no \
                 space in each object{always}",
                symbol.name.as_str(),
            ),
            span: symbol.span,
            severity: lint.severity(),
            lint: Some(lint),
            fix,
            choices: Vec::new(),
        });
    }
}

/// The name of the const P002 makes of a variable: in SCREAMING_SNAKE_CASE,
/// as N001 wants a const's, and without a `bool`'s `b` (`bUseFlash` is
/// `USE_FLASH`).
fn const_name(name: &str, is_bool: bool) -> String {
    let name = match name.strip_prefix('b') {
        Some(rest) if is_bool && rest.starts_with(|c: char| c.is_ascii_uppercase()) => rest,
        _ => name,
    };
    name.to_case(Case::Constant)
}

/// P002's fix, in the text of `variable`'s class's file, `source`: the
/// variable's declaration becomes `const NAME = literal;` (a declaration of
/// several names loses this one, and the const goes on the next line), the
/// `defaultproperties` lines that set it go, and the code that reads it
/// reads `NAME`.
///
/// `None` if that can't be done in the one file, or without losing a
/// comment: code of another class uses the variable (or a use of that name
/// may be of it), a `defaultproperties` line that sets it has something
/// else on it, or a declaration of several names has a comment in it. And
/// `None` if the new name would be taken for something else, as a rename
/// would refuse it (see [`check_rename`]).
fn const_edits(
    context: &Context,
    variable: Declaration,
    constant: &str,
    literal: &str,
    source: &str,
) -> Option<Vec<Edit>> {
    let project = context.project;
    let class = variable.class;
    let table = project.table(class);
    let symbol = project.symbol(variable);
    let name = project
        .interned(symbol.name.as_str())
        .expect("a declared name is interned");
    let values = context.changed_values();
    if values.used_elsewhere.contains(&variable) || values.used_names.contains(&name) {
        return None;
    }
    // The code that reads it, as a name or a member (`Self.X`, `Other.X`).
    let mut found = Vec::new();
    for reference in table.references_to(variable.symbol) {
        if reference.kind != ReferenceKind::DefaultProperty {
            let span = reference.span.start..reference.span.end;
            found.push(Use {
                class,
                span,
                kind: UseKind::Reference,
            });
        }
    }
    for member in table.member_uses() {
        if member_used(project, class, member) == Used::Declared(variable) {
            let span = member.span.start..member.span.end;
            found.push(Use {
                class,
                span,
                kind: UseKind::Member,
            });
        }
    }
    let uses = Uses {
        found,
        uncertain: Vec::new(),
    };
    check_rename(project, Subject::Declaration(variable), constant, &uses).ok()?;
    let mut edits: Vec<Edit> = (uses.found.into_iter())
        .map(|used| Edit::replace(used.span, constant))
        .collect();
    // The `defaultproperties` lines that set it, if any do.
    if let Some((block, _)) = table.default_properties() {
        let parsed = context.defaults().source().default_properties(class);
        for assignment in &parsed.assignments {
            if assignment.name.eq_ignore_ascii_case(symbol.name.as_str()) {
                let span = block + assignment.span.start..block + assignment.span.end;
                edits.push(Edit::delete(line_deletion(source, span)?));
            }
        }
    }
    // The declaration.
    let declaration = table
        .declaration_span(variable.symbol)
        .expect("a variable's declaration has a span");
    let text = format!("const {constant} = {literal};");
    let shared = table.iter().any(|(other, s)| {
        other != variable.symbol
            && matches!(s.kind, SymbolKind::Variable { .. })
            && table
                .declaration_span(other)
                .is_some_and(|d| d.start == declaration.start)
    });
    if !shared {
        edits.push(Edit::replace(declaration.start..declaration.end, text));
        return Some(edits);
    }
    if !source::comment_ranges(&source[declaration.start..declaration.end]).is_empty() {
        return None;
    }
    // `A, ` of `A, B`, or `, B`.
    let after = &source[symbol.span.end..declaration.end];
    let removed = match after.trim_start().strip_prefix(',') {
        Some(rest) => symbol.span.start..declaration.end - rest.trim_start().len(),
        None => {
            let before = &source[declaration.start..symbol.span.start];
            let comma = before
                .rfind(',')
                .expect("a name after the first follows a comma");
            declaration.start + comma..symbol.span.end
        }
    };
    edits.push(Edit::delete(removed));
    // The const, on a line of its own after the declaration's, indented as
    // it is.
    let line_start = source[..declaration.start].rfind('\n').map_or(0, |i| i + 1);
    let indent: String = (source[line_start..].chars())
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let edit = match source[declaration.end..].find('\n') {
        Some(i) => {
            let line_end = declaration.end + i + 1;
            Edit::replace(line_end..line_end, format!("{indent}{text}\n"))
        }
        // The file ends on the declaration's line.
        None => Edit::replace(source.len()..source.len(), format!("\n{indent}{text}")),
    };
    edits.push(edit);
    Some(edits)
}

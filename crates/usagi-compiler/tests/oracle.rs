//! Function bodies compiled and compared with what UCC wrote, for a mod
//! package on this machine. Ignored unless `USAGI_ORACLE_MOD` is the mod's
//! folder (`.../RedOrchestra/DarkestHourDev`) and `USAGI_ORACLE_SOURCE` the
//! folder with the packages' source (`.../RedOrchestra`): the compiled
//! packages are the oracle, and stay off the repository.
//!
//! `USAGI_ORACLE_PACKAGES` lists the packages to check (default
//! `DH_Artillery`), separated by commas. `USAGI_ORACLE_VERBOSE` prints every
//! function that isn't the same.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use usagi_compiler::{
    Env, Linker, VarType, compile_function, compile_replication, compile_state,
    compile_state_function, delegate_variable, function_header, inherited_flags, variable_headers,
    variable_types,
};
use usagi_core::ast::{ProgramStatement, StateStatement};
use usagi_core::source::decode;
use usagi_pkg::archive::NameRef;
use usagi_pkg::script::Expr;
use usagi_pkg::{Function, ObjectRef, Package, State};
use usagi_runtime::game::Game;

/// Finds objects in a package UCC wrote, by path.
struct OracleLinker {
    package: Arc<Package>,
    objects: HashMap<String, ObjectRef>,
    missing: Vec<String>,
    depends: Vec<String>,
}

impl OracleLinker {
    fn new(package: Arc<Package>) -> OracleLinker {
        let mut objects = HashMap::new();
        for i in 0..package.imports().len() {
            let object = ObjectRef::Import(i);
            if let Some(path) = package.full_path(object) {
                objects.insert(path.to_lowercase(), object);
            }
        }
        for i in 0..package.exports().len() {
            let object = ObjectRef::Export(i);
            if let Some(path) = package.full_path(object) {
                objects.insert(path.to_lowercase(), object);
            }
        }
        OracleLinker {
            package,
            objects,
            missing: Vec::new(),
            depends: Vec::new(),
        }
    }
}

impl OracleLinker {
    fn find_in_group(&self, path: &str) -> Option<ObjectRef> {
        let lower = path.to_lowercase();
        // A bare name is found in any package.
        let Some((package, name)) = lower.split_once('.') else {
            let suffix = format!(".{lower}");
            return self
                .objects
                .iter()
                .find(|(full, _)| full.ends_with(&suffix))
                .map(|(_, object)| *object);
        };
        let (prefix, suffix) = (format!("{package}."), format!(".{name}"));
        self.objects
            .iter()
            .find(|(full, _)| full.starts_with(&prefix) && full.ends_with(&suffix))
            .map(|(_, object)| *object)
    }
}

impl Linker for OracleLinker {
    fn depend(&mut self, class: &str) {
        self.depends.push(class.to_string());
    }

    fn object(&mut self, path: &str) -> ObjectRef {
        match self.objects.get(&path.to_lowercase()) {
            Some(object) => *object,
            // `Package.Name` for an object in a group of the package: UCC
            // finds it wherever it is in there.
            None if self.find_in_group(path).is_some() => self.find_in_group(path).unwrap(),
            None => {
                self.missing.push(path.to_string());
                ObjectRef::Null
            }
        }
    }

    fn name(&mut self, name: &str) -> NameRef {
        match self
            .package
            .names()
            .iter()
            .position(|n| n.name.eq_ignore_ascii_case(name))
        {
            Some(i) => NameRef(i as i32),
            None => {
                self.missing.push(format!("name {name}"));
                NameRef(-1)
            }
        }
    }
}

enum Declared<'a> {
    Const(usagi_compiler::ConstHeader),
    Enum(Vec<String>),
    Struct(&'a usagi_core::ast::StructDeclaration),
}

#[derive(Default)]
struct Tally {
    same: usize,
    different: Vec<String>,
    errors: HashMap<String, usize>,
    unsupported: HashMap<String, usize>,
}

fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            source_files(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
        {
            out.push(path);
        }
    }
}

fn check_package(game: &Game, source: &Path, package_name: &str, tally: &mut Tally) {
    let packages = Arc::new(game.packages());
    let env = Env::new(Arc::clone(&packages));
    let package = packages.get(package_name).expect("the package");
    let mut files = Vec::new();
    source_files(&source.join(package_name).join("Classes"), &mut files);
    assert!(!files.is_empty(), "no source for {package_name}");
    let precedences = usagi_core::Precedences::stock();
    for file in files {
        let text = decode(&std::fs::read(&file).expect("source"));
        let parsed =
            usagi_core::parse_program_with_precedences(&text, &Default::default(), &precedences)
                .expect("it parses");
        let mut class_name = None;
        for statement in &parsed.program.statements {
            if let ProgramStatement::ClassDeclaration(c) = &statement.data {
                class_name = Some(c.name.string.clone());
            }
        }
        let class_name = class_name.expect("a class");
        let path = format!("{package_name}.{class_name}");
        let class = packages.class_scope(&path).expect("the compiled class");
        let functions = packages.own_functions(&class).expect("its functions");
        if std::env::var("USAGI_DUMP_CLASS").is_ok() {
            let (c, _) = class.package.class(class.export).unwrap();
            let pk = &class.package;
            eprintln!(
                "CLASS {path}: flags {:#x} guid {:?} within {:?} config {:?} hide {:?} imports {:?} deps {:?} state {:?} super {:?}",
                c.flags,
                c.guid,
                c.within.and_then(|w| pk.full_path(w)),
                c.config_name.map(|n| pk.name(n.0 as usize).to_string()),
                c.hide_categories.as_ref().map(|h| h
                    .iter()
                    .map(|n| pk.name(n.0 as usize).to_string())
                    .collect::<Vec<_>>()),
                c.package_imports
                    .iter()
                    .map(|n| pk.name(n.0 as usize).to_string())
                    .collect::<Vec<_>>(),
                c.dependencies
                    .iter()
                    .map(|d| (pk.full_path(d.class), d.deep, d.script_text_crc))
                    .collect::<Vec<_>>(),
                (
                    c.state.probe_mask,
                    c.state.ignore_mask,
                    c.state.label_table_offset,
                    c.state.state_flags
                ),
                pk.full_path(c.state.structure.field.super_field),
            );
            let st = &c.state.structure;
            let tb = |o: ObjectRef| -> String {
                match o {
                    ObjectRef::Export(i) => {
                        let (tb, _) = pk
                            .read_native::<usagi_pkg::TextBuffer>(i, pk.native_start(i).unwrap())
                            .unwrap();
                        format!(
                            "pos {} top {} len {} flags {:?} name {}",
                            tb.pos,
                            tb.top,
                            tb.text.text().len(),
                            pk.exports()[i].flags,
                            pk.name(pk.exports()[i].object_name)
                        )
                    }
                    other => format!("{other:?}"),
                }
            };
            eprintln!(
                "CLASSREC {path}: line {} text_pos {} friendly {} sflags {:?} script {} script_text [{}] children {:?} next {:?} exportflags {:?}",
                st.line,
                st.text_pos,
                pk.name(st.friendly_name.0 as usize),
                st.struct_flags,
                st.script.exprs.len(),
                tb(st.script_text),
                st.children,
                st.field.next,
                pk.exports()[class.export].flags,
            );
        }
        // The class's variables.
        {
            let mut headers = Vec::new();
            let mut types: Vec<Result<VarType, usagi_compiler::CompileError>> = Vec::new();
            let mut failed = None;
            for statement in &parsed.program.statements {
                match &statement.data {
                    ProgramStatement::VarDeclaration(var) => {
                        let auto = |name: &str| {
                            env.find_class_by_name(&class, name)
                                .ok()
                                .and_then(|c| c.package.class(c.export).ok())
                                .is_some_and(|(c, _)| c.flags & 0x0020_0000 != 0)
                        };
                        let constant = |name: &str| -> Option<i32> {
                            for statement in &parsed.program.statements {
                                if let ProgramStatement::ConstDeclaration(c) = &statement.data {
                                    if c.data.name.string.eq_ignore_ascii_case(name) {
                                        if let usagi_core::ast::Literal::Numeric(n) =
                                            &c.data.value.data
                                        {
                                            if let usagi_core::ast::NumericLiteral::Integer(i) =
                                                n.data
                                            {
                                                return Some(i);
                                            }
                                        }
                                    }
                                }
                            }
                            match env.find_field(&class, name) {
                                Ok(Some(usagi_compiler::Field::Const(text))) => {
                                    text.trim().parse().ok()
                                }
                                _ => None,
                            }
                        };
                        match variable_headers(&class_name, &var.data, constant, |_| None, auto) {
                            Ok(h) => {
                                types.extend(variable_types(&env, &class, &var.data));
                                headers.extend(h)
                            }
                            Err(e) => failed = Some(e.to_string()),
                        }
                    }
                    ProgramStatement::FunctionDeclaration(f)
                        if f.data
                            .types
                            .iter()
                            .any(|t| t.type_ == usagi_core::ast::FunctionTypeType::Delegate) =>
                    {
                        headers.push(delegate_variable(&f.data.name.string));
                        types.push(Ok(VarType::Name));
                    }
                    _ => {}
                }
            }
            let label = format!("{path} (variables)");
            if let Some(e) = failed {
                tally.different.push(format!("{label}: error: {e}"));
            } else if let Some(own) = packages.own_properties(&class) {
                let mask = !(0x40_0000 | 0x20 | 0x200_0000);
                let ours: Vec<(String, i32, u32, String)> = headers
                    .iter()
                    .map(|h| {
                        (
                            h.name.to_lowercase(),
                            h.array_dim,
                            h.flags & mask,
                            h.category.clone().unwrap_or("None".into()).to_lowercase(),
                        )
                    })
                    .collect();
                let theirs: Vec<(String, i32, u32, String)> = own
                    .iter()
                    .map(|d| {
                        (
                            d.name.to_lowercase(),
                            d.array_dim,
                            d.flags & mask,
                            d.category.to_lowercase(),
                        )
                    })
                    .collect();
                // Their types, where it's not a delegate.
                let mut wrong_type = None;
                for (i, d) in own.iter().enumerate() {
                    let Some(ty) = types.get(i) else { break };
                    if d.name.starts_with("__") && d.name.ends_with("__Delegate") {
                        continue;
                    }
                    let norm = |p: &Option<String>| {
                        p.as_deref()
                            .map(|p| p.rsplit('.').next().unwrap_or(p).to_lowercase())
                    };
                    fn shape(
                        t: &usagi_pkg::Type,
                        norm: &dyn Fn(&Option<String>) -> Option<String>,
                        env: &Env,
                    ) -> String {
                        match t {
                            usagi_pkg::Type::Byte(e) => format!(
                                "byte {}",
                                e.as_ref()
                                    .map(|s| env.path(s).rsplit('.').next().unwrap().to_lowercase())
                                    .unwrap_or_default()
                            ),
                            usagi_pkg::Type::Int => "int".into(),
                            usagi_pkg::Type::Bool => "bool".into(),
                            usagi_pkg::Type::Float => "float".into(),
                            usagi_pkg::Type::Name => "name".into(),
                            usagi_pkg::Type::Str => "str".into(),
                            usagi_pkg::Type::Object { class, meta_class } => match meta_class {
                                Some(_) => {
                                    format!("class {}", norm(meta_class).unwrap_or_default())
                                }
                                None => format!("object {}", norm(class).unwrap_or_default()),
                            },
                            usagi_pkg::Type::Struct(name, _) => {
                                format!("struct {}", name.to_lowercase())
                            }
                            usagi_pkg::Type::Array(inner) => {
                                format!("array {}", shape(inner, norm, env))
                            }
                            other => format!("{other:?}"),
                        }
                    }
                    fn ours(t: &VarType) -> String {
                        match t {
                            VarType::Byte(e) => {
                                format!("byte {}", e.as_deref().unwrap_or("").to_lowercase())
                            }
                            VarType::Int => "int".into(),
                            VarType::Bool => "bool".into(),
                            VarType::Float => "float".into(),
                            VarType::Name => "name".into(),
                            VarType::Pointer => "Pointer".into(),
                            VarType::Str => "str".into(),
                            VarType::Object(c) => format!("object {}", c.to_lowercase()),
                            VarType::Class(c) => format!("class {}", c.to_lowercase()),
                            VarType::Struct(s) => format!(
                                "struct {}",
                                s.rsplit('.').next().unwrap_or(s).to_lowercase()
                            ),
                            VarType::Array(i) => format!("array {}", ours(i)),
                        }
                    }
                    let theirs_shape = shape(&d.ty, &norm, &env);
                    match ty {
                        Ok(t) => {
                            if ours(t) != theirs_shape {
                                wrong_type =
                                    Some(format!("{}: {} / {}", d.name, ours(t), theirs_shape));
                                break;
                            }
                        }
                        Err(e) => {
                            wrong_type = Some(format!("{}: {e}", d.name));
                            break;
                        }
                    }
                }
                if let Some(wrong) = wrong_type {
                    tally.different.push(format!("{label}: type {wrong}"));
                } else if ours == theirs {
                    tally.same += 1;
                } else {
                    let at = ours
                        .iter()
                        .zip(theirs.iter())
                        .position(|(a, b)| a != b)
                        .unwrap_or(ours.len().min(theirs.len()));
                    tally.different.push(format!(
                        "{label}: differs at {at} of {}/{}: {:?} / {:?}",
                        ours.len(),
                        theirs.len(),
                        ours.get(at),
                        theirs.get(at)
                    ));
                }
            }
        }
        // The class's consts, enums and structs.
        {
            let label = format!("{path} (types)");
            // What the source declares: by name.
            // Constants an array's size may name, and classes whose objects
            // are auto-instanced.
            let constant = |name: &str| -> Option<i32> {
                for statement in &parsed.program.statements {
                    if let ProgramStatement::ConstDeclaration(c) = &statement.data {
                        if c.data.name.string.eq_ignore_ascii_case(name) {
                            if let usagi_core::ast::Literal::Numeric(n) = &c.data.value.data {
                                if let usagi_core::ast::NumericLiteral::Integer(i) = n.data {
                                    return Some(i);
                                }
                            }
                        }
                    }
                }
                match env.find_field(&class, name) {
                    Ok(Some(usagi_compiler::Field::Const(text))) => text.trim().parse().ok(),
                    _ => None,
                }
            };
            let auto = |name: &str| {
                env.find_class_by_name(&class, name)
                    .ok()
                    .and_then(|c| c.package.class(c.export).ok())
                    .is_some_and(|(c, _)| c.flags & 0x0020_0000 != 0)
            };
            let mut declared: Vec<(String, Declared)> = Vec::new();
            for statement in &parsed.program.statements {
                match &statement.data {
                    ProgramStatement::ConstDeclaration(c) => {
                        match usagi_compiler::const_header(&text, &c.data) {
                            Ok(h) => declared.push((h.name.clone(), Declared::Const(h))),
                            Err(e) => tally.different.push(format!("{label}: error: {e}")),
                        }
                    }
                    ProgramStatement::EnumDeclaration(e) => {
                        match usagi_compiler::enum_tags(&e.data) {
                            Ok(t) => declared.push((e.data.name.string.clone(), Declared::Enum(t))),
                            Err(e) => tally.different.push(format!("{label}: error: {e}")),
                        }
                    }
                    ProgramStatement::StructDeclaration(st) => {
                        declared.push((st.data.name.string.clone(), Declared::Struct(&st.data)))
                    }
                    ProgramStatement::FunctionDeclaration(f) => {
                        declare_local_consts(&text, &f.data, &mut declared, tally, &label)
                    }
                    ProgramStatement::StateDeclaration(state) => {
                        for inner in &state.statements {
                            if let StateStatement::FunctionDeclaration(f) = inner {
                                declare_local_consts(&text, &f.data, &mut declared, tally, &label)
                            }
                        }
                    }
                    ProgramStatement::VarDeclaration(var) => {
                        match &var.data.type_ {
                            usagi_core::ast::Type::Enum(e) => {
                                match usagi_compiler::enum_tags(&e.data) {
                                    Ok(t) => declared
                                        .push((e.data.name.string.clone(), Declared::Enum(t))),
                                    Err(e) => tally.different.push(format!("{label}: error: {e}")),
                                }
                            }
                            usagi_core::ast::Type::Struct(st) => declared
                                .push((st.data.name.string.clone(), Declared::Struct(&st.data))),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            // What the package has: the class's children that are one of these.
            let mut compiled: Vec<(String, String, usize)> = Vec::new();
            if let Ok(Some(structure)) = package.structure(class.export) {
                let mut child = structure.children;
                for _ in 0..package.exports().len() {
                    let ObjectRef::Export(export) = child else {
                        break;
                    };
                    let entry = &package.exports()[export];
                    let kind = package.class_name(entry).to_string();
                    let name = package.name(entry.object_name).to_string();
                    if matches!(kind.as_str(), "Const" | "Enum" | "Struct") {
                        compiled.push((name, kind.clone(), export));
                    }
                    child = match kind.as_str() {
                        "Const" => package
                            .read_native::<usagi_pkg::Const>(
                                export,
                                package.native_start(export).unwrap(),
                            )
                            .map(|(c, _)| c.field.next),
                        "Enum" => package
                            .read_native::<usagi_pkg::Enum>(
                                export,
                                package.native_start(export).unwrap(),
                            )
                            .map(|(c, _)| c.field.next),
                        "Struct" => package
                            .read_native::<usagi_pkg::Struct>(
                                export,
                                package.native_start(export).unwrap(),
                            )
                            .map(|(c, _)| c.field.next),
                        _ => package
                            .read_native::<usagi_pkg::Field>(
                                export,
                                package.native_start(export).unwrap(),
                            )
                            .map(|(c, _)| c.next),
                    }
                    .unwrap_or(ObjectRef::Null);
                }
            }
            let mut names: Vec<String> = declared.iter().map(|(n, _)| n.to_lowercase()).collect();
            names.sort();
            let mut theirs: Vec<String> =
                compiled.iter().map(|(n, _, _)| n.to_lowercase()).collect();
            theirs.sort();
            if names != theirs {
                tally
                    .different
                    .push(format!("{label}: {names:?} / {theirs:?}"));
            }
            let mut local_sizes: HashMap<String, usize> = HashMap::new();
            for (name, what) in &declared {
                let Some((_, kind, export)) = compiled
                    .iter()
                    .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
                else {
                    continue;
                };
                let start = package.native_start(*export).unwrap();
                let wrong: Option<String> = match (what, kind.as_str()) {
                    (Declared::Const(h), "Const") => {
                        let (c, _) = package
                            .read_native::<usagi_pkg::Const>(*export, start)
                            .unwrap();
                        let value = c.value.text();
                        (value != h.value)
                            .then(|| format!("const {name}: {:?} / {:?}", h.value, value))
                    }
                    (Declared::Enum(tags), "Enum") => {
                        let (e, _) = package
                            .read_native::<usagi_pkg::Enum>(*export, start)
                            .unwrap();
                        let theirs: Vec<String> = e
                            .names
                            .iter()
                            .map(|n| package.name(n.0 as usize).to_lowercase())
                            .collect();
                        let ours: Vec<String> = tags.iter().map(|t| t.to_lowercase()).collect();
                        (ours != theirs).then(|| format!("enum {name}: {ours:?} / {theirs:?}"))
                    }
                    (Declared::Struct(st), "Struct") => check_struct(
                        &env,
                        &packages,
                        &package,
                        &class,
                        st,
                        *export,
                        &constant,
                        &auto,
                        &mut local_sizes,
                    ),
                    _ => Some(format!("{name}: kind {kind}")),
                };
                match wrong {
                    Some(w) => tally.different.push(format!("{label}: {w}")),
                    None => tally.same += 1,
                }
            }
        }
        // The class's record: flags, config, hidden categories, GUID, within.
        {
            let label = format!("{path} (class)");
            let wrong = check_class(&env, &packages, &class, &parsed.program, &text);
            match wrong {
                Some(w) => tally.different.push(format!("{label}: {w}")),
                None => tally.same += 1,
            }
        }
        let mut deps: HashMap<String, Vec<String>> = HashMap::new();
        // Every function with a body: the class's, then each state's.
        let mut jobs: Vec<(Option<String>, &usagi_core::ast::FunctionDeclaration)> = Vec::new();
        for statement in &parsed.program.statements {
            match &statement.data {
                ProgramStatement::FunctionDeclaration(declaration) => {
                    jobs.push((None, &declaration.data))
                }
                ProgramStatement::StateDeclaration(state) => {
                    for inner in &state.statements {
                        if let StateStatement::FunctionDeclaration(declaration) = inner {
                            jobs.push((Some(state.name.string.clone()), &declaration.data));
                        }
                    }
                }
                _ => {}
            }
        }
        // Each state's record: probe and ignore masks, flags and parent.
        for statement in &parsed.program.statements {
            let ProgramStatement::StateDeclaration(state) = &statement.data else {
                continue;
            };
            let label = format!("{path}.{} (state record)", state.name.string);
            let Some(scope) = packages.find_state(&class, &state.name.string) else {
                continue;
            };
            let (compiled, _) = package
                .read_native::<State>(scope.export, package.native_start(scope.export).unwrap())
                .expect("the state");
            // The state it extends or overrides, from the compiled record.
            let parent = package.full_path(compiled.structure.field.super_field);
            let inherited = match compiled.structure.field.super_field {
                ObjectRef::Null => 0,
                other => packages
                    .resolve(&package, other)
                    .and_then(|p| {
                        p.package
                            .read_native::<State>(p.export, p.package.native_start(p.export).ok()?)
                            .ok()
                    })
                    .map_or(0, |(s, _)| s.probe_mask),
            };
            let header = usagi_compiler::state_header(state, inherited);
            let _ = parent;
            if header.probe_mask != compiled.probe_mask
                || header.ignore_mask != compiled.ignore_mask
                || header.flags != compiled.state_flags
            {
                tally.different.push(format!(
                    "{label}: {:#x}, {:#x}, {:#x} / {:#x}, {:#x}, {:#x}",
                    header.probe_mask,
                    header.ignore_mask,
                    header.flags,
                    compiled.probe_mask,
                    compiled.ignore_mask,
                    compiled.state_flags
                ));
            } else {
                tally.same += 1;
            }
        }
        // Each state's code.
        for statement in &parsed.program.statements {
            let ProgramStatement::StateDeclaration(state) = &statement.data else {
                continue;
            };
            let label = format!("{path}.{} (state code)", state.name.string);
            let Some(scope) = packages.find_state(&class, &state.name.string) else {
                tally.different.push(format!("{label}: not in the package"));
                continue;
            };
            let (compiled, _) = package
                .read_native::<State>(scope.export, package.native_start(scope.export).unwrap())
                .expect("the state");
            let mut linker = OracleLinker::new(Arc::clone(&package));
            let result = compile_state(&env, &mut linker, &class, state, &text);
            deps.insert(
                format!("state {}", state.name.string.to_lowercase()),
                std::mem::take(&mut linker.depends),
            );
            match result {
                Ok(code) => {
                    let expected = &compiled.structure.script.exprs;
                    if &code.exprs == expected
                        && code.label_table_offset == compiled.label_table_offset
                        && linker.missing.is_empty()
                    {
                        tally.same += 1;
                    } else {
                        let at = code
                            .exprs
                            .iter()
                            .zip(expected.iter())
                            .position(|(a, b)| a != b)
                            .unwrap_or(code.exprs.len().min(expected.len()));
                        let show = |list: &Vec<Expr>| {
                            let end = (at + 1).min(list.len());
                            format!("{:?}", &list[at.min(list.len())..end])
                                .chars()
                                .take(600)
                                .collect::<String>()
                        };
                        tally.different.push(format!(
                            "{label}: differs at token {at} of {}/{} (table {} / {}, missing {:?})\n  ours:     {}\n  expected: {}",
                            code.exprs.len(),
                            expected.len(),
                            code.label_table_offset,
                            compiled.label_table_offset,
                            linker.missing,
                            show(&code.exprs),
                            show(expected)
                        ));
                    }
                }
                Err(e) => {
                    let full = e.to_string();
                    let message = full.split(" [line ").next().unwrap_or(&full).to_string();
                    if message.starts_with("not yet compiled") {
                        *tally.unsupported.entry(message).or_default() += 1;
                    } else {
                        *tally.errors.entry(message).or_default() += 1;
                        tally.different.push(format!("{label}: error: {full}"));
                    }
                }
            }
        }
        for (state, declaration) in jobs {
            let name = &declaration.name.string;
            let label = match &state {
                Some(state) => format!("{path}.{state}.{name}"),
                None => format!("{path}.{name}"),
            };
            let in_state;
            let found = match &state {
                None => functions.iter().find(|f| f.name.eq_ignore_ascii_case(name)),
                Some(state) => {
                    in_state = packages
                        .find_state_functions(&class, state, name)
                        .unwrap_or_default();
                    // The state of this class, not one it inherits.
                    in_state.iter().find(|f| {
                        env.path(&f.scope).to_lowercase()
                            == format!("{path}.{state}.{}", f.name).to_lowercase()
                    })
                }
            };
            let Some(function) = found else {
                tally.different.push(format!("{label}: not in the package"));
                continue;
            };
            // The header, from the declaration alone.
            {
                let inherited = inherited_flags(&env, &class, state.as_deref(), name).unwrap_or(0);
                let header = function_header(declaration, inherited);
                // What the replication block gives it, if it's in the class's.
                let own_net = if state.is_none() {
                    parsed
                        .program
                        .statements
                        .iter()
                        .filter_map(|s| match &s.data {
                            ProgramStatement::ReplicationBlock(b) => Some(b),
                            _ => None,
                        })
                        .flat_map(|b| &b.statements)
                        .find(|r| {
                            r.variables
                                .iter()
                                .any(|v| v.string.eq_ignore_ascii_case(name))
                        })
                        .map(|r| r.reliability == usagi_core::ast::ReplicationReliability::Reliable)
                } else {
                    None
                };
                let net = usagi_compiler::net_flags(inherited, own_net);
                let mask = !0x20_0000u32;
                let parms_mask = 0x10 | 0x80 | 0x100 | 0x200 | 0x400 | 0x800;
                let wrong = match header {
                    Err(e) => Some(format!("error: {e}")),
                    Ok(h) => {
                        let parameters: Vec<(String, u32)> = h
                            .parameters
                            .iter()
                            .map(|p| (p.name.to_lowercase(), p.flags & parms_mask))
                            .collect();
                        let expected: Vec<(String, u32)> = function
                            .parameters
                            .iter()
                            .map(|p| (p.name.to_lowercase(), p.flags & parms_mask))
                            .collect();
                        // A name has the spelling the engine saw first, so only the
                        // letters are compared.
                        if !h.name.eq_ignore_ascii_case(&function.name) {
                            Some(format!("name {} / {}", h.name, function.name))
                        } else if !h
                            .friendly_name
                            .eq_ignore_ascii_case(&function.friendly_name)
                        {
                            Some(format!(
                                "friendly {} / {}",
                                h.friendly_name, function.friendly_name
                            ))
                        } else if (h.flags | net) & mask != function.flags & mask {
                            Some(format!(
                                "flags {:#x} / {:#x}",
                                (h.flags | net) & mask,
                                function.flags & mask
                            ))
                        } else if h.native != function.native {
                            Some(format!("native {} / {}", h.native, function.native))
                        } else if h.operator_precedence != function.operator_precedence {
                            Some("precedence".to_string())
                        } else if parameters != expected {
                            Some(format!("parameters {parameters:?} / {expected:?}"))
                        } else {
                            None
                        }
                    }
                };
                if let Some(wrong) = wrong {
                    tally.different.push(format!("{label}: header {wrong}"));
                }
            }
            if declaration.body.is_none() {
                continue;
            }
            let (compiled, _) = package
                .read_native::<Function>(
                    function.scope.export,
                    package.native_start(function.scope.export).unwrap(),
                )
                .expect("the function");
            let mut linker = OracleLinker::new(Arc::clone(&package));
            let result = match &state {
                None => compile_function(&env, &mut linker, &class, function, declaration, &text),
                Some(state) => compile_state_function(
                    &env,
                    &mut linker,
                    &class,
                    state,
                    function,
                    declaration,
                    &text,
                ),
            };
            deps.insert(
                format!(
                    "fn {} {}",
                    state.as_deref().unwrap_or("").to_lowercase(),
                    declaration.name.string.to_lowercase()
                ),
                std::mem::take(&mut linker.depends),
            );
            match result {
                Ok(exprs) => {
                    let expected: &Vec<Expr> = &compiled.structure.script.exprs;
                    if &exprs == expected && linker.missing.is_empty() {
                        tally.same += 1;
                    } else {
                        // The first token that differs, and how the two
                        // lists differ in length.
                        let at = exprs
                            .iter()
                            .zip(expected.iter())
                            .position(|(a, b)| a != b)
                            .unwrap_or(exprs.len().min(expected.len()));
                        let show = |list: &Vec<Expr>| {
                            let end = (at + 1).min(list.len());
                            let text = format!("{:?}", &list[at.min(list.len())..end]);
                            text.chars().take(600).collect::<String>()
                        };
                        tally.different.push(format!(
                            "{label}: differs at token {at} of {}/{} (missing {:?})\n  ours:     {}\n  expected: {}",
                            exprs.len(),
                            expected.len(),
                            linker.missing,
                            show(&exprs),
                            show(expected)
                        ));
                    }
                }
                Err(e) => {
                    let full = e.to_string();
                    // The line is for the listing, not for the tally.
                    let message = full.split(" [line ").next().unwrap_or(&full).to_string();
                    if message.starts_with("not yet compiled") {
                        *tally.unsupported.entry(message).or_default() += 1;
                    } else {
                        // Group by what the message is about, without names.
                        *tally.errors.entry(message.clone()).or_default() += 1;
                        tally.different.push(format!("{label}: error: {full}"));
                    }
                }
            }
        }
        // The class's replication: the conditions, where the block is, and
        // what each condition governs.
        let mut replication_deps: Vec<String> = Vec::new();
        for statement in &parsed.program.statements {
            let ProgramStatement::ReplicationBlock(block) = &statement.data else {
                continue;
            };
            let label = format!("{path} (replication)");
            let mut linker = OracleLinker::new(Arc::clone(&package));
            let result = compile_replication(&env, &mut linker, &class, block, &text);
            replication_deps = std::mem::take(&mut linker.depends);
            let (record, _) = package.class(class.export).unwrap();
            let st = &record.state.structure;
            match result {
                Err(e) => {
                    let message = e.to_string();
                    if message.starts_with("not yet compiled") {
                        *tally.unsupported.entry(message).or_default() += 1;
                    } else {
                        tally.different.push(format!("{label}: error: {message}"));
                    }
                }
                Ok(rep) => {
                    let mut wrong: Option<String> = None;
                    if rep.script != st.script.exprs || !linker.missing.is_empty() {
                        wrong = Some(format!(
                            "script {:?} / {:?} (missing {:?})",
                            rep.script, st.script.exprs, linker.missing
                        ));
                    }
                    let place = usagi_compiler::replication_position(
                        &usagi_compiler::class_text(&text).script_text,
                    );
                    if wrong.is_none() && place != Some((st.line, st.text_pos)) {
                        wrong = Some(format!("position {place:?} / {:?}", (st.line, st.text_pos)));
                    }
                    for member in &rep.members {
                        if wrong.is_some() {
                            break;
                        }
                        let exports = package.exports();
                        let found = exports.iter().enumerate().find(|(_, e)| {
                            e.outer == ObjectRef::Export(class.export)
                                && package
                                    .name(e.object_name)
                                    .eq_ignore_ascii_case(&member.name)
                        });
                        let Some((index, _)) = found else {
                            wrong = Some(format!("{}: not in the package", member.name));
                            break;
                        };
                        if member.function {
                            let (f, _) = package
                                .read_native::<Function>(
                                    index,
                                    package.native_start(index).unwrap(),
                                )
                                .unwrap();
                            let flags = f.flags & 0xC0;
                            let expected = 0x40 | if member.reliable { 0x80 } else { 0 };
                            if flags != expected || f.rep_offset != Some(member.offset) {
                                wrong = Some(format!(
                                    "function {}: flags {flags:#x}/{expected:#x} offset {:?}/{}",
                                    member.name, f.rep_offset, member.offset
                                ));
                            }
                        } else {
                            let d = package.property_decl(index).unwrap();
                            if d.flags & 0x20 == 0 || d.rep_offset != Some(member.offset) {
                                wrong = Some(format!(
                                    "variable {}: flags {:#x} offset {:?}/{}",
                                    member.name, d.flags, d.rep_offset, member.offset
                                ));
                            }
                        }
                    }
                    match wrong {
                        None => tally.same += 1,
                        Some(w) => tally.different.push(format!("{label}: {w}")),
                    }
                }
            }
        }
        // The class's dependencies: itself and its superclass, then the
        // classes whose members the code reaches, in the order UCC compiles
        // it: a class's functions and states from the last declared back, a
        // state's functions, then its code.
        {
            let label = format!("{path} (dependencies)");
            let mut ours: Vec<String> = vec![path.clone()];
            if let Some(parent) = env.superclass(&class) {
                ours.push(env.path(&parent));
            }
            ours.extend(replication_deps.iter().cloned());
            for statement in parsed.program.statements.iter().rev() {
                match &statement.data {
                    ProgramStatement::FunctionDeclaration(f) => {
                        let key = format!("fn  {}", f.data.name.string.to_lowercase());
                        ours.extend(deps.get(&key).cloned().unwrap_or_default());
                    }
                    ProgramStatement::StateDeclaration(state) => {
                        let name = state.name.string.to_lowercase();
                        for inner in state.statements.iter().rev() {
                            if let StateStatement::FunctionDeclaration(f) = inner {
                                let key =
                                    format!("fn {name} {}", f.data.name.string.to_lowercase());
                                ours.extend(deps.get(&key).cloned().unwrap_or_default());
                            }
                        }
                        ours.extend(
                            deps.get(&format!("state {name}"))
                                .cloned()
                                .unwrap_or_default(),
                        );
                    }
                    _ => {}
                }
            }
            let (record, _) = class.package.class(class.export).unwrap();
            let theirs: Vec<String> = record
                .dependencies
                .iter()
                .map(|d| package.full_path(d.class).unwrap_or_default())
                .collect();
            // The checksum of each one's script text: from the source if the
            // class is among it, else from the package that holds it.
            let crc_of = |dep: &str| -> u32 {
                if dep.eq_ignore_ascii_case("core.class") {
                    return 0;
                }
                // The text of a class of a package that's already compiled is
                // the one it saved, whatever the source says now.
                if let Some(scope) = packages.class_scope(dep) {
                    let (record, _) = scope.package.class(scope.export).unwrap();
                    if let ObjectRef::Export(i) = record.state.structure.script_text {
                        let (tb, _) = scope
                            .package
                            .read_native::<usagi_pkg::TextBuffer>(
                                i,
                                scope.package.native_start(i).unwrap(),
                            )
                            .unwrap();
                        return usagi_pkg::str_crc(&tb.text.text());
                    }
                }
                let (pkg, name) = dep.split_once('.').unwrap();
                let file = source.join(pkg).join("Classes").join(format!("{name}.uc"));
                match std::fs::read(&file) {
                    Ok(bytes) => {
                        usagi_pkg::str_crc(&usagi_compiler::class_text(&decode(&bytes)).script_text)
                    }
                    Err(_) => 0,
                }
            };
            for (i, d) in record.dependencies.iter().enumerate() {
                let dep = package.full_path(d.class).unwrap_or_default();
                let deep = u32::from(i < 2);
                // The class itself: its own text, as this source gives it.
                let crc = if i == 0 {
                    usagi_pkg::str_crc(&usagi_compiler::class_text(&text).script_text)
                } else {
                    crc_of(&dep)
                };
                if d.deep != deep || d.script_text_crc != crc {
                    tally.different.push(format!(
                        "{label}: dependency {i} {dep}: deep {deep} / {}, checksum {crc} / {}",
                        d.deep, d.script_text_crc
                    ));
                    break;
                }
            }
            let lower = |v: &[String]| v.iter().map(|s| s.to_lowercase()).collect::<Vec<_>>();
            if lower(&ours) == lower(&theirs) {
                tally.same += 1;
            } else {
                let at = ours
                    .iter()
                    .zip(&theirs)
                    .position(|(a, b)| !a.eq_ignore_ascii_case(b))
                    .unwrap_or(ours.len().min(theirs.len()));
                tally.different.push(format!(
                    "{label}: differs at {at} of {}/{}: {:?} / {:?}\n  ours:   {:?}\n  theirs: {:?}",
                    ours.len(),
                    theirs.len(),
                    ours.get(at),
                    theirs.get(at),
                    &ours[at.saturating_sub(3)..(at + 4).min(ours.len())],
                    &theirs[at.saturating_sub(3)..(at + 4).min(theirs.len())]
                ));
            }
        }
        let _ = StateStatement::ConstDeclaration;
    }
}

#[test]
#[ignore = "needs a compiled mod, see the module's documentation"]
fn compiled_functions_are_the_same_as_uccs() {
    let (Ok(mod_dir), Ok(source)) = (
        std::env::var("USAGI_ORACLE_MOD"),
        std::env::var("USAGI_ORACLE_SOURCE"),
    ) else {
        panic!("set USAGI_ORACLE_MOD and USAGI_ORACLE_SOURCE");
    };
    let game = Game::find(Path::new(&mod_dir)).expect("a game");
    let packages = std::env::var("USAGI_ORACLE_PACKAGES").unwrap_or("DH_Artillery".to_string());
    let verbose = std::env::var("USAGI_ORACLE_VERBOSE").is_ok();
    let mut tally = Tally::default();
    for package in packages.split(',') {
        check_package(&game, Path::new(&source), package, &mut tally);
    }
    let mut unsupported: Vec<_> = tally.unsupported.iter().collect();
    unsupported.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    println!(
        "{} the same, {} different, {} not yet compiled",
        tally.same,
        tally.different.len(),
        unsupported.iter().map(|(_, n)| **n).sum::<usize>()
    );
    for (what, n) in unsupported.iter().take(20) {
        println!("  {n:5}  {what}");
    }
    let mut errors: Vec<_> = tally.errors.iter().collect();
    errors.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    for (what, n) in errors.iter().take(25) {
        println!("  {n:5}  error: {what}");
    }
    for d in tally
        .different
        .iter()
        .take(if verbose { usize::MAX } else { 5 })
    {
        println!("{d}");
    }
    assert!(
        tally.different.is_empty(),
        "{} functions differ",
        tally.different.len()
    );
}

/// The constants a function's body declares, which are the class's.
fn declare_local_consts<'a>(
    text: &str,
    f: &'a usagi_core::ast::FunctionDeclaration,
    declared: &mut Vec<(String, Declared<'a>)>,
    tally: &mut Tally,
    label: &str,
) {
    for c in usagi_compiler::function_consts(f) {
        match usagi_compiler::const_header(text, &c.data) {
            Ok(h) => declared.push((h.name.clone(), Declared::Const(h))),
            Err(e) => tally.different.push(format!("{label}: error: {e}")),
        }
    }
}

/// A struct from source, against the compiled one: its record, members,
/// C++ text and size.
#[allow(clippy::too_many_arguments)]
fn check_struct(
    env: &Env,
    packages: &usagi_pkg::Packages,
    package: &Arc<Package>,
    class: &usagi_pkg::Scope,
    st: &usagi_core::ast::StructDeclaration,
    export: usize,
    constant: &dyn Fn(&str) -> Option<i32>,
    auto: &dyn Fn(&str) -> bool,
    local_sizes: &mut HashMap<String, usize>,
) -> Option<String> {
    let name = &st.name.string;
    let start = package.native_start(export).unwrap();
    let (c, _) = package
        .read_native::<usagi_pkg::Struct>(export, start)
        .unwrap();
    let scope = usagi_pkg::Scope {
        package: Arc::clone(package),
        export,
    };
    // The struct it extends, and what it passes on.
    let parent = match usagi_compiler::struct_parent(env, class, st) {
        Ok(p) => p,
        Err(e) => return Some(format!("struct {name}: {e}")),
    };
    let mut parent_flags = 0;
    let mut parent_size = 0;
    if let Some(p) = &parent {
        let (pc, _) = p
            .package
            .read_native::<usagi_pkg::Struct>(p.export, p.package.native_start(p.export).unwrap())
            .unwrap();
        parent_flags = pc.struct_flags.unwrap_or(0);
        parent_size = match local_sizes.get(&name.to_lowercase()) {
            Some(_) => 0,
            None => env.struct_size(p).unwrap_or(0),
        };
        let theirs = package.full_path(c.field.super_field).unwrap_or_default();
        if !theirs.eq_ignore_ascii_case(&env.path(p)) {
            return Some(format!("struct {name}: super {} / {theirs}", env.path(p)));
        }
    } else if c.field.super_field != ObjectRef::Null {
        return Some(format!("struct {name}: has a super"));
    }
    let h = match usagi_compiler::struct_header(st, parent_flags, constant, |_| None, auto) {
        Ok(h) => h,
        Err(e) => return Some(format!("struct {name}: {e}")),
    };
    let own = packages.own_properties(&scope).unwrap_or_default();
    let mask = !(0x40_0000 | 0x20 | 0x200_0000);
    let a: Vec<_> = h
        .members
        .iter()
        .map(|m| {
            (
                m.name.to_lowercase(),
                m.array_dim,
                m.flags & mask,
                m.category.clone().unwrap_or("None".into()).to_lowercase(),
            )
        })
        .collect();
    let b: Vec<_> = own
        .iter()
        .map(|d| {
            (
                d.name.to_lowercase(),
                d.array_dim,
                d.flags & mask,
                d.category.to_lowercase(),
            )
        })
        .collect();
    if a != b {
        return Some(format!("struct {name}: members {a:?} / {b:?}"));
    }
    if h.flags != c.struct_flags.unwrap_or(0) {
        return Some(format!(
            "struct {name}: flags {} / {:?}",
            h.flags, c.struct_flags
        ));
    }
    if !package
        .name(c.friendly_name.0 as usize)
        .eq_ignore_ascii_case(name)
        || c.line != 0
        || c.text_pos != 0
        || c.script_text != ObjectRef::Null
    {
        return Some(format!("struct {name}: record"));
    }
    // The C++ text: a text buffer named CppText in the struct.
    let cpp = (0..package.exports().len()).find(|&i| {
        let e = &package.exports()[i];
        e.outer == ObjectRef::Export(export)
            && package.name(e.object_name).eq_ignore_ascii_case("CppText")
    });
    match (&st.cpp, cpp) {
        (None, None) => {}
        (Some(text), Some(i)) => {
            let (tb, _) = package
                .read_native::<usagi_pkg::TextBuffer>(i, package.native_start(i).unwrap())
                .unwrap();
            if tb.text.text() != *text {
                return Some(format!(
                    "struct {name}: cpp {:?} / {:?}",
                    text,
                    tb.text.text()
                ));
            }
        }
        (a, b) => return Some(format!("struct {name}: cpp {:?} / {:?}", a.is_some(), b)),
    }
    // The size, from the declared types and from the compiled ones.
    let types = usagi_compiler::struct_member_types(env, class, st);
    let local = local_sizes.clone();
    let lookup = move |n: &str| local.get(&n.to_lowercase()).copied();
    match usagi_compiler::struct_size(env, parent_size, &h, &types, &lookup) {
        Ok(size) => {
            local_sizes.insert(name.to_lowercase(), size);
            match env.struct_size(&scope) {
                Ok(compiled) if compiled != size => {
                    return Some(format!("struct {name}: size {size} / {compiled}"));
                }
                _ => {}
            }
        }
        Err(e) => return Some(format!("struct {name}: size: {e}")),
    }
    None
}

/// A class's record from its declaration, against the compiled one.
fn check_class(
    env: &Env,
    packages: &usagi_pkg::Packages,
    class: &usagi_pkg::Scope,
    program: &usagi_core::ast::Program,
    text: &str,
) -> Option<String> {
    let mut declaration = None;
    for statement in &program.statements {
        if let ProgramStatement::ClassDeclaration(c) = &statement.data {
            declaration = Some(c);
        }
    }
    let declaration = &declaration.expect("a class").data;
    let pk = &class.package;
    let name = |n: usagi_pkg::archive::NameRef| pk.name(n.0 as usize).to_string();
    let (record, _) = class.package.class(class.export).unwrap();
    // The superclass's record.
    let parent = env.superclass(class).map(|p| {
        let (pr, _) = p.package.class(p.export).unwrap();
        let ppk = &p.package;
        usagi_compiler::ParentClass {
            flags: pr.flags,
            config_name: pr
                .config_name
                .map(|n| ppk.name(n.0 as usize).to_string())
                .unwrap_or_default(),
            hide_categories: pr
                .hide_categories
                .as_ref()
                .map(|h| {
                    h.iter()
                        .map(|n| ppk.name(n.0 as usize).to_string())
                        .collect()
                })
                .unwrap_or_default(),
            native: p.package.exports()[p.export].flags.0 & 0x0400_0000 != 0,
        }
    });
    // What the class's variables hold.
    let mut flags_of_var: Vec<(u32, Option<VarType>)> = Vec::new();
    let mut local_structs: HashMap<String, u32> = HashMap::new();
    let constant = |name: &str| -> Option<i32> {
        for statement in &program.statements {
            if let ProgramStatement::ConstDeclaration(c) = &statement.data {
                if c.data.name.string.eq_ignore_ascii_case(name) {
                    if let usagi_core::ast::Literal::Numeric(n) = &c.data.value.data {
                        if let usagi_core::ast::NumericLiteral::Integer(i) = n.data {
                            return Some(i);
                        }
                    }
                }
            }
        }
        match env.find_field(class, name) {
            Ok(Some(usagi_compiler::Field::Const(text))) => text.trim().parse().ok(),
            _ => None,
        }
    };
    let auto = |n: &str| {
        env.find_class_by_name(class, n)
            .ok()
            .and_then(|c| c.package.class(c.export).ok())
            .is_some_and(|(c, _)| c.flags & 0x0020_0000 != 0)
    };
    for statement in &program.statements {
        match &statement.data {
            ProgramStatement::StructDeclaration(st) => {
                if let Ok(h) = usagi_compiler::struct_header(&st.data, 0, constant, |_| None, auto)
                {
                    let all = h.members.iter().fold(0, |a, m| a | m.flags);
                    local_structs.insert(st.data.name.string.to_lowercase(), all);
                }
            }
            ProgramStatement::VarDeclaration(var) => {
                if let Ok(h) = variable_headers(
                    &declaration.name.string,
                    &var.data,
                    constant,
                    |_| None,
                    auto,
                ) {
                    let types = variable_types(env, class, &var.data);
                    for (h, t) in h.iter().zip(types) {
                        flags_of_var.push((h.flags, t.ok()));
                    }
                }
            }
            _ => {}
        }
    }
    let local = |n: &str| -> Option<bool> { local_structs.get(&n.to_lowercase()).map(|f| *f != 0) };
    let local_flag = |n: &str, flag: u32| -> Option<bool> {
        local_structs.get(&n.to_lowercase()).map(|f| f & flag != 0)
    };
    let _ = local;
    let uses = |flag: u32| {
        flags_of_var.iter().any(|(f, t)| {
            // Config is only the variable's own; the others look inside.
            f & flag != 0
                || (flag != 0x4000
                    && t.as_ref().is_some_and(|t| {
                        usagi_compiler::type_has_flag(env, t, flag, &|n| local_flag(n, flag))
                    }))
        })
    };
    let header = match usagi_compiler::class_header(declaration, parent.as_ref(), |_| None, uses) {
        Ok(h) => h,
        Err(e) => return Some(format!("error: {e}")),
    };
    let _ = text;
    if header.flags != record.flags {
        return Some(format!("flags {:#x} / {:#x}", header.flags, record.flags));
    }
    let config = record.config_name.map(name).unwrap_or_default();
    if !header.config_name.eq_ignore_ascii_case(&config) {
        return Some(format!("config {} / {config}", header.config_name));
    }
    let hide: Vec<String> = record
        .hide_categories
        .as_ref()
        .map(|h| h.iter().map(|n| name(*n)).collect())
        .unwrap_or_default();
    let ours: Vec<String> = header
        .hide_categories
        .iter()
        .map(|c| c.to_lowercase())
        .collect();
    let theirs: Vec<String> = hide.iter().map(|c| c.to_lowercase()).collect();
    if ours != theirs {
        return Some(format!("hide {ours:?} / {theirs:?}"));
    }
    let guid = [record.guid.a, record.guid.b, record.guid.c, record.guid.d];
    if header.guid != guid {
        return Some(format!("guid {:?} / {guid:?}", header.guid));
    }
    let native = pk.exports()[class.export].flags.0 & 0x0400_0000 != 0;
    if header.native && !native {
        return Some(format!("native {} / {native}", header.native));
    }
    // Within: the declared class, or the superclass's.
    let within_ours = match &declaration.within {
        Some(w) => env
            .find_class_by_name(class, &w.string)
            .ok()
            .map(|c| env.path(&c)),
        None => match env.superclass(class) {
            Some(p) => {
                let (pr, _) = p.package.class(p.export).unwrap();
                pr.within.and_then(|w| p.package.full_path(w))
            }
            None => Some("Core.Object".to_string()),
        },
    };
    let within_theirs = record.within.and_then(|w| pk.full_path(w));
    if within_ours.clone().map(|w| w.to_lowercase())
        != within_theirs.clone().map(|w| w.to_lowercase())
    {
        return Some(format!("within {within_ours:?} / {within_theirs:?}"));
    }
    // Its state's record: the probe functions it defines, and that of the
    // class it extends; nothing ignored, no label table.
    let defined = program.statements.iter().filter_map(|s| match &s.data {
        ProgramStatement::FunctionDeclaration(f) => Some(&f.data),
        _ => None,
    });
    let inherited = parent_probe(env, class);
    let probe = usagi_compiler::probe_mask(defined, inherited);
    if probe != record.state.probe_mask
        || record.state.ignore_mask != u64::MAX
        || record.state.label_table_offset != 0xFFFF
        || record.state.state_flags != 0
    {
        return Some(format!(
            "state {probe:#x} / {:#x}, {:#x}, {:#x}, {:#x}",
            record.state.probe_mask,
            record.state.ignore_mask,
            record.state.label_table_offset,
            record.state.state_flags
        ));
    }
    // Its text and its place in the package.
    let st = &record.state.structure;
    let imported = usagi_compiler::class_text(text);
    let text_of = |o: ObjectRef| -> Option<String> {
        match o {
            ObjectRef::Export(i) => {
                let (tb, _) = pk
                    .read_native::<usagi_pkg::TextBuffer>(i, pk.native_start(i).unwrap())
                    .ok()?;
                if tb.pos != 0 || tb.top != 0 {
                    return Some(format!("<pos {} top {}>", tb.pos, tb.top));
                }
                Some(tb.text.text())
            }
            _ => None,
        }
    };
    if let Ok(dir) = std::env::var("USAGI_DUMP_TEXT") {
        if text_of(st.script_text).as_deref() != Some(imported.script_text.as_str()) {
            std::fs::write(
                format!("{dir}/{}.stored", declaration.name.string),
                text_of(st.script_text).unwrap_or_default(),
            )
            .unwrap();
            std::fs::write(
                format!("{dir}/{}.ours", declaration.name.string),
                &imported.script_text,
            )
            .unwrap();
        }
    }
    if text_of(st.script_text).as_deref() != Some(imported.script_text.as_str()) {
        return Some("script text".to_string());
    }
    if !pk
        .name(st.friendly_name.0 as usize)
        .eq_ignore_ascii_case(&declaration.name.string)
        || st.struct_flags.unwrap_or(0) != 0
    {
        return Some("record".to_string());
    }
    let has_replication = program
        .statements
        .iter()
        .any(|s| matches!(s.data, ProgramStatement::ReplicationBlock(_)));
    if !has_replication && (st.line != -1 || st.text_pos != -1 || !st.script.exprs.is_empty()) {
        return Some("replication record".to_string());
    }
    // `RF_Public | RF_Standalone | RF_LoadForClient | ...`, and `RF_Native`.
    let flags = pk.exports()[class.export].flags.0;
    let expected = 0x000F_0004
        | if header.native || native {
            0x0400_0000
        } else {
            0
        };
    if flags != expected {
        return Some(format!("object flags {expected:#x} / {flags:#x}"));
    }
    let imports: Vec<String> = record.package_imports.iter().map(|n| name(*n)).collect();
    let ours = usagi_compiler::package_imports(env, class);
    // Names are case-insensitive, and which spelling is saved is for the
    // table's writer to settle.
    let lower = |v: &[String]| v.iter().map(|s| s.to_lowercase()).collect::<Vec<_>>();
    if lower(&ours) != lower(&imports) {
        return Some(format!("imports {ours:?} / {imports:?}"));
    }
    let _ = packages;
    None
}

/// The probe mask of the class `class` extends.
fn parent_probe(env: &Env, class: &usagi_pkg::Scope) -> u64 {
    env.superclass(class).map_or(0, |p| {
        let (pr, _) = p.package.class(p.export).unwrap();
        pr.state.probe_mask
    })
}

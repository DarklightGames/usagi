//! Prints a compiled class's objects: `USAGI_DUMP=<package file>:<Class>`.
mod support;
use usagi_pkg::Package;

#[test]
#[ignore = "a tool"]
fn dump() {
    let spec = std::env::var("USAGI_DUMP").expect("USAGI_DUMP=file:Class");
    let (file, class) = spec.rsplit_once(':').unwrap();
    let package = Package::read(std::path::Path::new(file)).unwrap();
    let prefix = format!("{}.{}", package.name, class).to_lowercase();
    if std::env::var("USAGI_CHAIN").is_ok() {
        let scope = package
            .exports()
            .iter()
            .position(|e| {
                package.full_path(usagi_pkg::ObjectRef::Export(0)).is_some()
                    && false
                    && e.flags.0 == 0
            })
            .map(|_| 0);
        let _ = scope;
        let idx = (0..package.exports().len())
            .find(|i| {
                package
                    .full_path(usagi_pkg::ObjectRef::Export(*i))
                    .is_some_and(|p| p.to_lowercase() == prefix)
            })
            .unwrap();
        let (record, _) = package.class(idx).unwrap();
        let mut at = record.state.structure.children;
        let mut names = Vec::new();
        while let usagi_pkg::ObjectRef::Export(i) = at {
            let e = &package.exports()[i];
            names.push(format!(
                "{}:{}",
                package.name(e.object_name),
                package
                    .full_path(e.class)
                    .unwrap_or_default()
                    .rsplit('.')
                    .next()
                    .unwrap()
                    .to_string()
            ));
            let next = match package
                .full_path(e.class)
                .unwrap_or_default()
                .rsplit('.')
                .next()
                .unwrap()
            {
                "Function" => {
                    package
                        .read_native::<usagi_pkg::Function>(i, package.native_start(i).unwrap())
                        .unwrap()
                        .0
                        .structure
                        .field
                        .next
                }
                "State" => {
                    package
                        .read_native::<usagi_pkg::State>(i, package.native_start(i).unwrap())
                        .unwrap()
                        .0
                        .structure
                        .field
                        .next
                }
                "Struct" => {
                    package
                        .read_native::<usagi_pkg::Struct>(i, package.native_start(i).unwrap())
                        .unwrap()
                        .0
                        .field
                        .next
                }
                "Enum" => {
                    package
                        .read_native::<usagi_pkg::Enum>(i, package.native_start(i).unwrap())
                        .unwrap()
                        .0
                        .field
                        .next
                }
                "Const" => {
                    package
                        .read_native::<usagi_pkg::Const>(i, package.native_start(i).unwrap())
                        .unwrap()
                        .0
                        .field
                        .next
                }
                _ => package.property_decl(i).unwrap().field.next,
            };
            at = next;
        }
        println!("CHAIN {}", names.join(" "));
        return;
    }
    for i in 0..package.exports().len() {
        let path = package.full_path(usagi_pkg::ObjectRef::Export(i)).unwrap();
        let lower = path.to_lowercase();
        if lower == prefix || lower.starts_with(&format!("{prefix}.")) {
            let e = &package.exports()[i];
            println!(
                "#{i} {path} class {:?} super {:?} flags {:#x}\n    {}",
                package.full_path(e.class),
                package.full_path(e.super_struct),
                e.flags.0,
                support::describe::describe(&package, i)
            );
        }
    }
}

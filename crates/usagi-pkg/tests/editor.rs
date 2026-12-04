//! Changing a package and writing it again (`PackageEditor`).

mod common;

use std::sync::Arc;

use common::builder::Builder;
use usagi_pkg::archive::{Archive, LazyArray, Saver, Serialize};
use usagi_pkg::{Error, Mipmap, ObjectFlags, ObjectRef, Package, PackageEditor, Packages, Texture};

const FLAGS: ObjectFlags = ObjectFlags(0x0007_0004);

fn texture() -> Texture {
    Texture {
        mips: vec![Mipmap {
            data: LazyArray {
                seek_pos: None,
                items: vec![1, 2, 3, 4],
            },
            u_size: 2,
            v_size: 2,
            u_bits: 1,
            v_bits: 1,
        }],
    }
}

/// An export's data: no tagged properties (`None`), then a texture, as saved
/// at `offset`.
fn texture_data(offset: usize) -> Vec<u8> {
    let mut saver = Saver::new(128, 29).at(offset);
    saver.bytes(&mut vec![0], 0, "raw").unwrap();
    texture().serialize(&mut saver).unwrap();
    saver.into_bytes()
}

/// A package with a texture, `Thing`, saved where it is.
fn package() -> Arc<Package> {
    let mut b = Builder::new();
    let package = b.package("Engine");
    let class = b.import("Core", "Class", package, "Texture");
    let export = b.export(class, 0, "Thing");
    b.set_flags(export, FLAGS.0);
    b.set_data(export, texture_data(0));
    let offset = Package::from_bytes(&b.bytes()).unwrap().exports()[0]
        .serial_offset
        .unwrap();
    b.set_data(export, texture_data(offset as usize));
    let mut package = Package::from_bytes(&b.bytes()).unwrap();
    package.name = "MyPkg".to_string();
    Arc::new(package)
}

fn packages() -> Packages {
    Packages::new(Vec::new())
}

/// The mipmaps' pixels an export's texture has, which are the same wherever
/// the texture is saved.
fn mips(package: &Package, export: usize) -> Vec<Vec<u8>> {
    let texture: Texture = package.read_native(export, 1).unwrap().0;
    texture.mips.into_iter().map(|m| m.data.items).collect()
}

#[test]
fn a_package_that_isnt_changed_is_written_as_it_was() {
    let package = package();
    let mut editor = PackageEditor::new(package.clone());
    editor.keep_guid();
    let bytes = editor.to_bytes(&packages()).unwrap();
    // Only the summary's last generation is different: the engine saves it
    // with the counts (the test's package has zeros).
    let written = Package::from_bytes(&bytes).unwrap();
    assert_eq!(written.export_data(0), package.export_data(0));
    assert_eq!(written.names(), package.names());
    assert_eq!(written.imports(), package.imports());
    assert_eq!(written.exports(), package.exports());
    // And once it has them, writing is the identity.
    let mut editor = PackageEditor::new(Arc::new(written));
    editor.keep_guid();
    assert_eq!(editor.to_bytes(&packages()).unwrap(), bytes);
}

#[test]
fn adding_a_name_moves_the_data_and_what_is_in_it() {
    let package = package();
    let mut editor = PackageEditor::new(package.clone());
    let before = editor.names().len();
    let name = editor.name("BrandNewName");
    assert_eq!(name, before);
    // Names are case-insensitive, and not added twice.
    assert_eq!(editor.name("brandnewname"), name);
    assert_eq!(editor.name("BrandNewName"), name);
    assert_eq!(editor.find_name("BRANDNEWNAME"), Some(name));
    assert_eq!(editor.find_name("Absent"), None);
    assert_eq!(editor.names().len(), before + 1);

    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    assert_eq!(written.names().len(), before + 1);
    assert_eq!(written.names()[name].name, "BrandNewName");
    assert!(written.exports()[0].serial_offset > package.exports()[0].serial_offset);
    // The texture's mipmaps' offsets are those of where it is now.
    assert_eq!(
        written.export_data(0),
        texture_data(written.exports()[0].serial_offset.unwrap() as usize)
    );
    assert_eq!(mips(&written, 0), mips(&package, 0));
    // What was written is what's read as it was written: again, no changes.
    let mut again = PackageEditor::new(Arc::new(written));
    again.keep_guid();
    assert_eq!(again.to_bytes(&packages()).unwrap(), bytes);
}

#[test]
fn a_new_export_is_made_for_the_offset_it_gets() {
    let package = package();
    let mut editor = PackageEditor::new(package.clone());
    let class = ObjectRef::Import(1);
    let name = editor.name("Fresh");
    let outer = ObjectRef::Null;
    let export = editor.add(class, outer, "Fresh", FLAGS, |at| Ok(texture_data(at)));
    assert_eq!(export, ObjectRef::Export(1));
    assert_eq!(editor.exports()[1].object_name, name);
    assert_eq!(editor.exports().len(), 2);

    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    assert_eq!(written.exports().len(), 2);
    assert_eq!(written.object_name(export), Some("Fresh"));
    let at = written.exports()[1].serial_offset.unwrap() as usize;
    assert_eq!(written.export_data(1), texture_data(at));
    assert_eq!(mips(&written, 1), mips(&package, 0));
    // After the first one's data, and the original is as it was.
    assert_eq!(
        at,
        written.exports()[0].serial_offset.unwrap() as usize
            + written.exports()[0].serial_size as usize
    );
    assert_eq!(mips(&written, 0), mips(&package, 0));
    assert_eq!(package.exports().len(), 1);
}

#[test]
fn an_export_with_no_data_has_no_offset() {
    let mut editor = PackageEditor::new(package());
    let package_class = editor.import("Core", "Class", ObjectRef::Null, "Package");
    let class = package_class.unwrap();
    let group = editor.add_empty(class, ObjectRef::Null, "Group", FLAGS);
    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    let export = &written.exports()[1];
    assert_eq!(group, ObjectRef::Export(1));
    assert_eq!((export.serial_size, export.serial_offset), (0, None));
}

#[test]
fn imports_are_found_before_they_are_added() {
    let mut editor = PackageEditor::new(package());
    let imports = editor.imports().len();
    let engine = editor
        .import("Core", "Package", ObjectRef::Null, "Engine")
        .unwrap();
    // `Engine` is the package the original has.
    assert_eq!(engine, ObjectRef::Import(0));
    assert_eq!(editor.imports().len(), imports);
    let again = editor
        .import("core", "package", ObjectRef::Null, "ENGINE")
        .unwrap();
    assert_eq!(again, engine);
    let class = editor.import("Core", "Class", engine, "Cubemap").unwrap();
    assert_eq!(class, ObjectRef::Import(imports));
    assert_eq!(
        editor.import("Core", "Class", engine, "Cubemap").unwrap(),
        class
    );
    assert_eq!(editor.imports().len(), imports + 1);
    // An import is in an import, never in an export or one that isn't there.
    for outer in [ObjectRef::Export(0), ObjectRef::Import(50)] {
        match editor.import("Core", "Class", outer, "Nope") {
            Err(Error::Unwritable(message)) => assert!(message.contains("import"), "{}", message),
            other => panic!("expected an error, got {:?}", other),
        }
    }
    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    assert_eq!(written.object_name(class), Some("Cubemap"));
    assert_eq!(written.full_path(class).as_deref(), Some("Engine.Cubemap"));
}

#[test]
fn the_last_generation_gets_the_new_counts() {
    let mut editor = PackageEditor::new(package());
    editor.name("Another");
    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    let last = written.summary.generations.last().unwrap();
    assert_eq!(last.name_count as usize, written.names().len());
    assert_eq!(last.export_count as usize, written.exports().len());
}

#[test]
fn a_package_gets_a_new_guid_unless_it_keeps_its_own() {
    let package = package();
    let mut editor = PackageEditor::new(package.clone());
    let new = editor.summary.guid;
    assert_ne!(new, package.summary.guid);
    // A version 4 GUID, of the variant Windows makes.
    assert_eq!(new.b >> 28, 4);
    assert_eq!(new.c & 0xC0, 0x80);
    let written = Package::from_bytes(&editor.to_bytes(&packages()).unwrap()).unwrap();
    assert_eq!(written.summary.guid, new);
    // Another editor, another GUID.
    assert_ne!(PackageEditor::new(package.clone()).summary.guid, new);
    editor.keep_guid();
    assert_eq!(editor.summary.guid, package.summary.guid);
    assert!(Arc::ptr_eq(editor.package(), &package));
}

#[test]
fn a_package_is_saved_to_a_file_as_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = PackageEditor::new(package());
    editor.name("Saved");
    let path = dir.path().join("Out.utx");
    editor.save(&packages(), &path).unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        editor.to_bytes(&packages()).unwrap()
    );
    // Compressed, by the extension, and over a file that's there.
    let compressed = dir.path().join("Out.utx.uz2");
    std::fs::write(&compressed, b"old").unwrap();
    editor.save(&packages(), &compressed).unwrap();
    let on_disk = std::fs::read(&compressed).unwrap();
    let bytes = usagi_pkg::uz2::decompress(&on_disk).unwrap();
    assert_eq!(bytes, editor.to_bytes(&packages()).unwrap());
    // Nothing else is left in the folder.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn a_package_that_cant_be_saved_leaves_the_file_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Out.utx");
    std::fs::write(&path, b"old").unwrap();
    // Not writable: nothing is written.
    let mut editor = PackageEditor::new(package());
    editor.summary.file_version = 60;
    assert!(matches!(
        editor.save(&packages(), &path),
        Err(Error::Unwritable(_))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    // The folder isn't there.
    let editor = PackageEditor::new(package());
    let missing = dir.path().join("Nowhere").join("Out.utx");
    assert!(matches!(
        editor.save(&packages(), &missing),
        Err(Error::Io(_))
    ));
    // The path is a folder: it can't be replaced, and the temporary file
    // is removed.
    let folder = dir.path().join("Folder.utx");
    std::fs::create_dir(&folder).unwrap();
    assert!(matches!(
        editor.save(&packages(), &folder),
        Err(Error::Io(_))
    ));
    assert!(!dir.path().join("Folder.utx.usagi-tmp").exists());
}

#[test]
fn data_that_cant_be_written_again_is_refused_with_its_export() {
    // An actor with a byte after its properties: nothing says what it is.
    let mut b = Builder::new();
    let package = b.package("Engine");
    let class = b.import("Core", "Class", package, "Actor");
    let export = b.export(class, 0, "Odd");
    b.set_data(export, vec![0, 7]);
    let package = Arc::new(Package::from_bytes(&b.bytes()).unwrap());
    let editor = PackageEditor::new(package);
    match editor.to_bytes(&packages()) {
        Err(Error::Unwritable(message)) => {
            assert!(message.contains("export 1 (Odd)"), "{}", message)
        }
        other => panic!("expected an error, got {:?}", other),
    }
}

#[test]
fn a_failing_new_export_is_reported_with_its_name() {
    let mut editor = PackageEditor::new(package());
    editor.add(ObjectRef::Import(1), ObjectRef::Null, "Bad", FLAGS, |_| {
        Err(Error::InvalidData {
            offset: 0,
            reason: "made wrong".into(),
        })
    });
    match editor.to_bytes(&packages()) {
        Err(Error::InvalidData { reason, .. }) => {
            assert_eq!(reason, "export 2 (Bad): made wrong")
        }
        other => panic!("expected an error, got {:?}", other),
    }
}

#[test]
fn other_errors_are_reported_as_they_are() {
    let mut editor = PackageEditor::new(package());
    editor.add(ObjectRef::Import(1), ObjectRef::Null, "Bad", FLAGS, |_| {
        Err(Error::InvalidTable("made wrong".into()))
    });
    assert!(matches!(
        editor.to_bytes(&packages()),
        Err(Error::InvalidTable(message)) if message == "made wrong"
    ));
}

#[test]
fn tables_that_refer_to_objects_that_arent_there_are_refused() {
    let mut editor = PackageEditor::new(package());
    editor.add_empty(ObjectRef::Import(1), ObjectRef::Export(40), "Lost", FLAGS);
    assert!(matches!(
        editor.to_bytes(&packages()),
        Err(Error::InvalidTable(_))
    ));
}

#[test]
fn a_summary_that_cant_be_written_is_refused() {
    let mut editor = PackageEditor::new(package());
    editor.summary.file_version = 60;
    assert!(matches!(
        editor.to_bytes(&packages()),
        Err(Error::Unwritable(_))
    ));
}

#[test]
fn a_summary_with_no_generations_stays_so() {
    let mut editor = PackageEditor::new(package());
    editor.summary.generations.clear();
    let bytes = editor.to_bytes(&packages()).unwrap();
    assert!(
        Package::from_bytes(&bytes)
            .unwrap()
            .summary
            .generations
            .is_empty()
    );
}

#[test]
fn names_are_added_as_properties_are_written() {
    use usagi_pkg::{Property, PropertyType, Reading, Value, write_properties};
    let mut editor = PackageEditor::new(package());
    let property = Property {
        name: "BrandNew".to_string(),
        kind: PropertyType::Int,
        struct_name: None,
        array_index: 0,
        offset: 0,
        value_offset: 0,
        size: 0,
        tag_size: 0,
        value: Value::Int(5),
        reading: Reading::Declared,
    };
    let before = editor.names().len();
    let bytes = write_properties(&[property], &mut editor).unwrap();
    assert_eq!(editor.names().len(), before + 1);
    assert_eq!(bytes[0] as usize, before);
}

#[test]
fn groups_are_found_or_added_with_the_groups_on_the_way() {
    let mut editor = PackageEditor::new(package());
    assert_eq!(editor.group("").unwrap(), ObjectRef::Null);
    let walls = editor.group("Walls").unwrap();
    let brick = editor.group("Walls.Brick").unwrap();
    assert_eq!(editor.exports().len(), 3);
    assert_eq!(editor.group("walls.BRICK").unwrap(), brick);
    assert_eq!(editor.exports().len(), 3);
    assert_eq!(editor.exports()[2].outer, walls);
    assert_eq!(editor.find_export(walls, "brick"), Some(brick));
    assert_eq!(editor.find_export(walls, "Absent"), None);
    // A texture isn't a group to put things in.
    assert!(
        matches!(editor.group("Thing"), Err(Error::Unwritable(m)) if m.contains("isn't a group"))
    );

    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    // The path doesn't have the package's name, which this one hasn't got.
    assert_eq!(written.full_path(brick).as_deref(), Some(".Walls.Brick"));
    assert_eq!(
        written.full_path(written.exports()[1].class),
        Some("Core.Package".to_string())
    );
    // Groups hold nothing but the `None` that ends their properties.
    assert_eq!(written.export_data(1), [0]);
    assert_eq!(written.exports()[1].flags.0, 0x0007_0004);
}

#[test]
fn a_package_is_started_with_nothing_in_it() {
    use usagi_pkg::{PackageFlags, TRIPWIRE_PACKAGE_FILE_TAG};
    let mut editor = PackageEditor::create("Fresh", TRIPWIRE_PACKAGE_FILE_TAG, 128, 29).unwrap();
    assert_eq!(editor.package().name, "Fresh");
    assert_eq!(editor.summary.tag, TRIPWIRE_PACKAGE_FILE_TAG);
    assert_eq!(
        (editor.summary.version(), editor.summary.licensee_version()),
        (128, 29)
    );
    assert_eq!(editor.summary.package_flags, PackageFlags(1));
    assert!(editor.names().is_empty() && editor.exports().is_empty());

    // It's written as a package, and read back, with what's added to it.
    let group = editor.group("Walls").unwrap();
    assert_eq!(group, ObjectRef::Export(0));
    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    assert_eq!(written.exports().len(), 1);
    assert_eq!(written.summary.guid, editor.summary.guid);
    assert_eq!(written.summary.generations.len(), 1);

    // Two are never the same package.
    let other = PackageEditor::create("Fresh", TRIPWIRE_PACKAGE_FILE_TAG, 128, 29).unwrap();
    assert_ne!(other.summary.guid, editor.summary.guid);
}

#[test]
fn a_package_that_the_engine_wouldnt_read_isnt_started() {
    assert!(matches!(
        PackageEditor::create("Fresh", 0x1234_5678, 128, 29),
        Err(Error::NotAPackage { tag: 0x1234_5678 })
    ));
    assert!(matches!(
        PackageEditor::create("Fresh", usagi_pkg::PACKAGE_FILE_TAG, 67, 0),
        Err(Error::Unwritable(m)) if m.contains("heritage")
    ));
}

#[test]
fn a_new_exports_super_struct_is_set_and_written() {
    let mut editor = PackageEditor::new(package());
    let parent = editor.add_empty(ObjectRef::Import(1), ObjectRef::Null, "Parent", FLAGS);
    let child = editor.add_empty(ObjectRef::Import(1), ObjectRef::Null, "Child", FLAGS);
    assert_eq!(editor.exports()[2].super_struct, ObjectRef::Null);
    editor.set_super_struct(child, parent).unwrap();
    assert_eq!(editor.exports()[2].super_struct, parent);

    let bytes = editor.to_bytes(&packages()).unwrap();
    let written = Package::from_bytes(&bytes).unwrap();
    assert_eq!(written.exports()[2].super_struct, parent);
    assert_eq!(written.exports()[1].super_struct, ObjectRef::Null);
}

#[test]
fn only_an_export_can_have_a_super_struct() {
    let mut editor = PackageEditor::new(package());
    for object in [ObjectRef::Null, ObjectRef::Import(1), ObjectRef::Export(40)] {
        assert!(matches!(
            editor.set_super_struct(object, ObjectRef::Export(0)),
            Err(Error::Unwritable(_))
        ));
    }
}

#[test]
fn a_super_struct_that_isnt_there_is_refused_when_written() {
    let mut editor = PackageEditor::new(package());
    let child = editor.add_empty(ObjectRef::Import(1), ObjectRef::Null, "Child", FLAGS);
    editor
        .set_super_struct(child, ObjectRef::Export(40))
        .unwrap();
    assert!(matches!(
        editor.to_bytes(&packages()),
        Err(Error::InvalidTable(_))
    ));
}

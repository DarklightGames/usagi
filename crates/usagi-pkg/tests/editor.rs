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
    assert_eq!(written.names()[name].name.as_ref(), "BrandNewName");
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

/// An export's data made from a number that can be changed, counting how
/// often it's made.
struct Counted {
    value: Arc<std::sync::atomic::AtomicU64>,
    made: Arc<std::sync::atomic::AtomicUsize>,
}

impl Counted {
    fn new(value: u64) -> Counted {
        Counted {
            value: Arc::new(value.into()),
            made: Arc::default(),
        }
    }

    fn set(&self, value: u64) {
        self.value.store(value, std::sync::atomic::Ordering::SeqCst);
    }

    fn made(&self) -> usize {
        self.made.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Its version: the value.
    fn version(&self) -> impl Fn() -> u64 + Send + Sync + use<> {
        let value = Arc::clone(&self.value);
        move || value.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Its data: `size` bytes of the value.
    fn data(
        &self,
        size: usize,
    ) -> impl Fn(usize) -> usagi_pkg::Result<Vec<u8>> + Send + Sync + use<> {
        let (value, made) = (Arc::clone(&self.value), Arc::clone(&self.made));
        move |_| {
            made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(vec![
                value.load(std::sync::atomic::Ordering::SeqCst) as u8;
                size
            ])
        }
    }
}

#[test]
fn a_snapshot_is_the_package_as_it_is_made_again_only_where_it_changed() {
    let package = package();
    let mut editor = PackageEditor::new(package.clone());
    let packages = packages();
    let class = ObjectRef::Import(1);
    let versioned = Counted::new(1);
    editor.add_versioned(
        class,
        ObjectRef::Null,
        "Versioned",
        FLAGS,
        versioned.version(),
        versioned.data(3),
    );
    let plain = Counted::new(7);
    editor.add(class, ObjectRef::Null, "Plain", FLAGS, plain.data(2));
    editor.add_empty(class, ObjectRef::Null, "Empty", FLAGS);

    let first = editor.snapshot(&packages).unwrap();
    assert_eq!(first.name, "MyPkg");
    assert_eq!(first.exports().len(), 4);
    // Data is made for where the snapshot puts it, not the file.
    let at = first.exports()[0].serial_offset.unwrap() as usize;
    assert_eq!(first.export_data(0), texture_data(at));
    assert_eq!(mips(&first, 0), mips(&package, 0));
    assert_eq!(first.export_data(1), [1, 1, 1]);
    assert_eq!(first.export_data(2), [7, 7]);
    assert_eq!(first.export_data(3), [] as [u8; 0]);
    assert_eq!(first.summary.export_count, 4);
    assert_eq!(first.summary.name_count as usize, first.names().len());
    assert_eq!(first.size, 3 + 2 + package.export_data(0).len());
    assert!(format!("{first:?}").contains("bytes>"));
    assert_eq!(versioned.made(), 1);

    // Nothing changed: the versioned export isn't made again, the others
    // are and are the same, so they stay where they were.
    let second = editor.snapshot(&packages).unwrap();
    assert_eq!(versioned.made(), 1);
    assert_eq!(plain.made(), 2);
    assert_eq!(second, first);

    // What changed is made again, and put after the rest.
    versioned.set(2);
    plain.set(9);
    let third = editor.snapshot(&packages).unwrap();
    assert_eq!(versioned.made(), 2);
    assert_eq!(third.export_data(1), [2, 2, 2]);
    assert_eq!(third.export_data(2), [9, 9]);
    assert_eq!(third.export_data(0), first.export_data(0));
    assert_ne!(third, first);
    // The earlier snapshot keeps what it had.
    assert_eq!(first.export_data(1), [1, 1, 1]);
    // Writing the package isn't changed by any of it.
    let written = Package::from_bytes(&editor.to_bytes(&packages).unwrap()).unwrap();
    assert_eq!(written.export_data(1), [2, 2, 2]);
    assert_eq!(written.export_data(2), [9, 9]);
}

#[test]
fn a_snapshot_asks_only_the_exports_marked_changed_for_their_version() {
    let package = package();
    let mut editor = PackageEditor::new(package.clone());
    let packages = packages();
    let class = ObjectRef::Import(1);
    let changes = editor.track_changes();
    let versioned = Counted::new(1);
    editor.add_versioned(
        class,
        ObjectRef::Null,
        "Versioned",
        FLAGS,
        versioned.version(),
        versioned.data(3),
    );
    let first = editor.snapshot(&packages).unwrap();
    assert_eq!(editor.snapshot(&packages).unwrap(), first);
    // Marked: made again if it changed. A mark past the exports is no
    // matter.
    versioned.set(2);
    changes.mark(1);
    changes.mark(99);
    assert_eq!(
        editor.snapshot(&packages).unwrap().export_data(1),
        [2, 2, 2]
    );
    // All of them marked.
    versioned.set(3);
    changes.mark_all();
    assert_eq!(
        editor.snapshot(&packages).unwrap().export_data(1),
        [3, 3, 3]
    );
    assert_eq!(versioned.made(), 3);
}

#[test]
fn a_snapshot_is_compacted_when_its_data_is_mostly_old() {
    let mut editor = PackageEditor::new(package());
    let packages = packages();
    let class = ObjectRef::Import(1);
    // Big data that changes: the old copies pile up until they're more than
    // twice what's used and a megabyte.
    let big = Counted::new(0);
    editor.add_versioned(
        class,
        ObjectRef::Null,
        "Big",
        FLAGS,
        big.version(),
        big.data(400_000),
    );
    let plain = Counted::new(5);
    editor.add(class, ObjectRef::Null, "Plain", FLAGS, plain.data(2));
    for value in 1..=8 {
        big.set(value);
        let snapshot = editor.snapshot(&packages).unwrap();
        assert!(snapshot.export_data(1).iter().all(|&b| b == value as u8));
        assert_eq!(snapshot.export_data(1).len(), 400_000);
        assert_eq!(snapshot.export_data(2), [5, 5]);
        assert!(snapshot.size < 6 * 400_000, "{}", snapshot.size);
    }
    // Small changes, each in a chunk of its own, until there are too many.
    let small = Counted::new(0);
    editor.add_versioned(
        class,
        ObjectRef::Null,
        "Small",
        FLAGS,
        small.version(),
        small.data(1),
    );
    for value in 0..300 {
        small.set(value);
        let snapshot = editor.snapshot(&packages).unwrap();
        assert_eq!(snapshot.export_data(3), [value as u8]);
        assert_eq!(snapshot.export_data(2), [5, 5]);
        assert_eq!(snapshot.export_data(1).len(), 400_000);
    }
}

#[test]
fn a_snapshot_says_which_export_it_cant_make() {
    let mut editor = PackageEditor::new(package());
    let packages = packages();
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let failing = Arc::clone(&fail);
    editor.add(
        ObjectRef::Import(1),
        ObjectRef::Null,
        "Fickle",
        FLAGS,
        move |_| {
            if failing.load(std::sync::atomic::Ordering::SeqCst) {
                Err(Error::Unwritable("not now".into()))
            } else {
                Ok(vec![1])
            }
        },
    );
    editor.snapshot(&packages).unwrap();
    // Made again where it was.
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let Err(Error::Unwritable(message)) = editor.snapshot(&packages) else {
        panic!("it can't be made");
    };
    assert!(
        message.contains("Fickle") && message.contains("not now"),
        "{message}"
    );
    // And the first time.
    let mut editor = PackageEditor::new(package());
    editor.add(
        ObjectRef::Import(1),
        ObjectRef::Null,
        "Broken",
        FLAGS,
        |_| {
            Err(Error::InvalidData {
                offset: 3,
                reason: "bad".into(),
            })
        },
    );
    let Err(Error::InvalidData { offset, reason }) = editor.snapshot(&packages) else {
        panic!("it can't be made");
    };
    assert_eq!(offset, 3);
    assert!(reason.contains("Broken"), "{reason}");
}

#[test]
fn reordering_the_tables_keeps_names_and_snapshots_right() {
    let mut editor = PackageEditor::create("Ordered", 0x9E2A83C1, 128, 29).unwrap();
    let packages = packages();
    let core = editor
        .import("Core", "Package", ObjectRef::Null, "Core")
        .unwrap();
    let class = editor.import("Core", "Class", core, "Thing").unwrap();
    let a = Counted::new(1);
    let b = Counted::new(2);
    editor.add_versioned(class, ObjectRef::Null, "A", FLAGS, a.version(), a.data(1));
    editor.add_versioned(class, ObjectRef::Null, "B", FLAGS, b.version(), b.data(1));
    editor.snapshot(&packages).unwrap();
    let names = editor.names().len();
    let order: Vec<usize> = (0..names).rev().collect();
    let reorder = usagi_pkg::Reorder::new(order, vec![1, 0], vec![1, 0]);
    assert_eq!(reorder.object(ObjectRef::Null), ObjectRef::Null);
    assert_eq!(reorder.object(ObjectRef::Import(0)), ObjectRef::Import(1));
    assert_eq!(reorder.object(ObjectRef::Export(1)), ObjectRef::Export(0));
    editor.reorder(&reorder).unwrap();
    // Names are found where they are now.
    let b_name = editor.find_name("b").unwrap();
    assert_eq!(editor.names()[b_name].name.as_ref(), "B");
    assert_eq!(editor.exports()[0].object_name, b_name);
    // The snapshot's data follows the exports.
    let snapshot = editor.snapshot(&packages).unwrap();
    assert_eq!(snapshot.export_data(0), [2]);
    assert_eq!(snapshot.export_data(1), [1]);

    // Orders that aren't permutations, and data that can't move.
    let wrong = usagi_pkg::Reorder::new((0..names).collect(), vec![0, 0], vec![0, 5]);
    assert!(matches!(editor.reorder(&wrong), Err(Error::Unwritable(_))));
    let mut original = PackageEditor::new(package());
    let same = usagi_pkg::Reorder::new(
        (0..original.names().len()).collect(),
        (0..original.imports().len()).collect(),
        vec![0],
    );
    assert!(matches!(original.reorder(&same), Err(Error::Unwritable(_))));
}

#[test]
fn names_are_found_as_they_are_first_then_in_any_case() {
    let mut editor = PackageEditor::create("Named", 0x9E2A83C1, 128, 29).unwrap();
    let lower = editor.name("thing");
    // A name in another case is the same name.
    assert_eq!(editor.name("THING"), lower);
    assert_eq!(editor.find_name("Thing"), Some(lower));
    assert_eq!(editor.find_name("thing"), Some(lower));
    assert_eq!(editor.find_name("other"), None);
}

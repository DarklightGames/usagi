//! Writing the summary and the tables, and laying out a whole package.

mod common;

use common::builder::Builder;
use common::{ExportBytes, ImportBytes, PackageBytes, SummaryBytes, index, name};
use usagi_pkg::{Error, Package, Summary, TRIPWIRE_PACKAGE_FILE_TAG};

/// A small package with groups, imports, an export with no data and some
/// with data.
fn sample() -> Builder {
    let mut b = Builder::new();
    let class = b.core_class("Texture");
    let package = b.core_class("Package");
    let group = b.export(package, 0, "Walls");
    let brick = b.export(class, group, "Brick");
    b.set_data(brick, vec![1, 2, 3, 4, 5]);
    let wood = b.export(class, group, "Wood");
    b.set_data(wood, (0..=255).collect());
    b
}

fn assert_round_trips(bytes: &[u8]) {
    let package = Package::from_bytes(bytes).unwrap();
    assert_eq!(package.to_bytes().unwrap(), bytes);
}

#[test]
fn a_package_is_written_as_it_was_read() {
    assert_round_trips(&sample().bytes());
}

#[test]
fn an_empty_package_is_written_as_it_was_read() {
    assert_round_trips(&Builder::new().bytes());
}

#[test]
fn the_summary_is_written_as_it_was_read() {
    let bytes = sample().bytes();
    let summary = Summary::read(&bytes).unwrap();
    let written = summary.write().unwrap();
    assert_eq!(written, bytes[..written.len()]);
    assert_eq!(Summary::read(&written).unwrap(), summary);
}

#[test]
fn the_tag_flags_guid_and_generations_are_kept() {
    let mut package = PackageBytes {
        summary: SummaryBytes {
            tag: TRIPWIRE_PACKAGE_FILE_TAG,
            flags: 0x8005,
            guid: [1, 2, 3, 4],
            generations: vec![(1, 2), (3, 4), (5, 6)],
            ..SummaryBytes::default()
        },
        names: vec![name("None"), name("Thing")],
        imports: Vec::new(),
        exports: vec![ExportBytes {
            object_name: 1,
            size: 3,
            ..ExportBytes::default()
        }],
        data: Vec::new(),
    };
    assert_round_trips(&package.bytes());
    // The counts and offsets come from the tables, not the summary.
    package.summary.generations = vec![(9, 9)];
    let bytes = package.bytes();
    assert_eq!(
        Package::from_bytes(&bytes).unwrap().to_bytes().unwrap(),
        bytes
    );
}

#[test]
fn imports_with_outers_and_big_indices_are_written_as_read() {
    let mut b = Builder::new();
    for i in 0..300 {
        let package = b.package(&format!("Package{}", i));
        b.import("Core", "Texture", package, &format!("Thing{}", i));
    }
    assert_round_trips(&b.bytes());
}

#[test]
fn names_are_written_in_the_form_the_engine_uses() {
    let utf16 = |text: &str, flags: u32| {
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let mut out = index(-(units.len() as i32));
        out.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        out.extend_from_slice(&flags.to_le_bytes());
        out
    };
    let package = |names: Vec<Vec<u8>>| {
        PackageBytes {
            summary: SummaryBytes::default(),
            names,
            imports: Vec::new(),
            exports: Vec::new(),
            data: Vec::new(),
        }
        .bytes()
    };

    // Latin-1 with a character above 0x7F, an empty name (a count of 0),
    // and a name that needs UTF-16.
    let mut empty = index(0);
    empty.extend_from_slice(&0x70010u32.to_le_bytes());
    let mut latin1 = index(5);
    latin1.extend_from_slice(&[b'C', b'a', b'f', 0xE9, 0]);
    latin1.extend_from_slice(&0x70010u32.to_le_bytes());
    assert_round_trips(&package(vec![
        name("None"),
        latin1,
        empty.clone(),
        utf16("\u{65e5}\u{672c}", 0x40010),
    ]));

    // What the engine wouldn't write comes out in its form: an empty name
    // stored as just its terminator, and UTF-16 for text that's Latin-1.
    let mut terminator_only = index(1);
    terminator_only.push(0);
    terminator_only.extend_from_slice(&0x70010u32.to_le_bytes());
    let original = package(vec![name("None"), terminator_only, utf16("Plain", 0x70010)]);
    let rewritten = Package::from_bytes(&original).unwrap().to_bytes().unwrap();
    assert_ne!(rewritten, original);
    let expected = package(vec![name("None"), empty, name("Plain")]);
    assert_eq!(rewritten, expected);
    // Reading what was written gives the same names.
    let a = Package::from_bytes(&original).unwrap();
    let b = Package::from_bytes(&rewritten).unwrap();
    assert_eq!(a.names(), b.names());
}

#[test]
fn data_that_would_move_is_an_error() {
    // The second export's data is where the first's is, not after it.
    let package = |second: Option<i32>| PackageBytes {
        summary: SummaryBytes::default(),
        names: vec![name("None")],
        imports: Vec::new(),
        exports: vec![
            ExportBytes {
                size: 4,
                ..ExportBytes::default()
            },
            ExportBytes {
                size: 4,
                offset: second,
                ..ExportBytes::default()
            },
        ],
        data: Vec::new(),
    };
    let first = Package::from_bytes(&package(None).bytes())
        .unwrap()
        .exports()[0]
        .serial_offset
        .unwrap();
    let bytes = package(Some(first as i32)).bytes();
    let package = Package::from_bytes(&bytes).unwrap();
    match package.to_bytes() {
        Err(Error::Unwritable(message)) => {
            assert!(
                message.contains("export 2's data would move"),
                "{}",
                message
            )
        }
        other => panic!("expected an error, got {:?}", other),
    }
}

#[test]
fn an_older_package_cant_be_written() {
    let bytes = {
        let bytes = PackageBytes {
            summary: SummaryBytes {
                file_version: 67,
                ..SummaryBytes::default()
            },
            names: vec![name("None")],
            imports: Vec::new(),
            exports: Vec::new(),
            data: Vec::new(),
        }
        .bytes();
        bytes
    };
    let package = Package::from_bytes(&bytes).unwrap();
    let message = match package.summary.write() {
        Err(Error::Unwritable(message)) => message,
        other => panic!("expected an error, got {:?}", other),
    };
    assert!(message.contains("heritage"), "{}", message);
    assert!(matches!(package.to_bytes(), Err(Error::Unwritable(_))));
    assert_eq!(
        Error::Unwritable("x".into()).to_string(),
        "can't write the package: x"
    );
}

#[test]
fn exports_with_no_data_have_no_offset() {
    let bytes = PackageBytes {
        summary: SummaryBytes::default(),
        names: vec![name("None")],
        imports: vec![ImportBytes {
            class_package: 0,
            class_name: 0,
            outer: 0,
            object_name: 0,
        }],
        exports: vec![
            ExportBytes {
                size: 0,
                ..ExportBytes::default()
            },
            ExportBytes {
                size: 2,
                ..ExportBytes::default()
            },
        ],
        data: Vec::new(),
    }
    .bytes();
    assert_round_trips(&bytes);
}

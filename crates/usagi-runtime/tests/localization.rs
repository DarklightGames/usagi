//! Localization files, and objects' localized properties as their lines.

use std::sync::Arc;

use usagi_runtime::localization::{
    Against, ConfigFile, IntExport, STANDARD_SECTIONS, Section, Unknown, decode, encode,
    is_numeric, localized,
};
use usagi_runtime::{CPF_CACHE, CPF_LOCALIZED, Layout, Property, Type, Value, Values};

fn prop(name: &str, ty: Type) -> Property {
    Property::new(name, 1, 0, ty)
}

fn loc(name: &str, ty: Type) -> Property {
    Property {
        flags: CPF_LOCALIZED,
        ..prop(name, ty)
    }
}

fn text(s: &str) -> Value {
    Value::Str(s.to_string())
}

fn pairs(lines: &[(&str, &str)]) -> Vec<(String, String)> {
    lines
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn section(name: &str, lines: &[(&str, &str)]) -> Section {
    Section {
        name: name.to_string(),
        pairs: pairs(lines),
    }
}

#[test]
fn files_are_read_as_the_engine_reads_them() {
    let text = "Before=ignored\r\n\
                [Menu]\r\n\
                Title=\"Hello\"\r\n\
                Spaced=Hi   \r\n\
                Quoted=\"Both\"  \r\n\
                Lone=\"\n\
                \n\n\
                NoEquals\r\n\
                Key=a=b\r\n\
                [\r\n\
                [menu]\r\n\
                Title=Again\r\n\
                []\r\n\
                Empty=\r\n\
                [After]\0\r\nGone=1";
    let file = ConfigFile::read(text);
    assert_eq!(
        file.sections,
        [
            section(
                "Menu",
                &[
                    ("Title", "Hello"),
                    ("Spaced", "Hi"),
                    ("Quoted", "Both"),
                    ("Lone", ""),
                    ("Key", "a=b"),
                    // `[` alone isn't a section; `[menu]` carries on `[Menu]`.
                    ("Title", "Again"),
                ]
            ),
            section("", &[("Empty", "")]),
            section("After", &[]),
        ]
    );
    assert_eq!(file.section("MENU").unwrap().pairs.len(), 6);
    assert!(file.section("Nope").is_none());
}

#[test]
fn values_are_set_as_the_engine_sets_them() {
    let mut file = ConfigFile::default();
    assert!(file.set_string("Menu", "Title", "\"Hi\""));
    assert!(file.set_string("Menu", "Other", "1"));
    // The same value in another case is left as it is.
    assert!(!file.set_string("menu", "TITLE", "\"HI\""));
    // A different value replaces the first one, in place.
    assert!(file.set_string("Menu", "title", "\"Bye\""));
    assert!(file.set_string("Second", "A", "x"));
    assert_eq!(
        file.sections,
        [
            section("Menu", &[("Title", "\"Bye\""), ("Other", "1")]),
            section("Second", &[("A", "x")]),
        ]
    );
    assert_eq!(
        file.write(),
        "[Menu]\r\nTitle=\"Bye\"\r\nOther=1\r\n\r\n[Second]\r\nA=x\r\n\r\n"
    );
}

#[test]
fn files_are_compared_as_the_engine_compares_them() {
    let file = |sections: Vec<Section>| ConfigFile { sections };
    let a = file(vec![section("Menu", &[("Title", "\"Hello\"")])]);
    // Names and values in any case; values with or without quotes.
    assert!(a.same(&file(vec![section("MENU", &[("title", "hello")])])));
    assert!(file(vec![section("Menu", &[("Title", "Hello")])]).same(&a));
    assert!(a.same(&a.clone()));
    assert!(!a.same(&file(vec![section("Menu", &[("Title", "Bye")])])));
    assert!(!a.same(&file(vec![section("Other", &[("Title", "Hello")])])));
    assert!(!a.same(&file(vec![section("Menu", &[("Name", "Hello")])])));
    assert!(!a.same(&file(vec![section("Menu", &[])])));
    assert!(!a.same(&ConfigFile::default()));
    // A lone quote is both quotes.
    assert!(file(vec![section("M", &[("K", "\"")])]).same(&file(vec![section("M", &[("K", "")])])));
}

#[test]
fn bytes_are_decoded_and_encoded_as_the_engine_does() {
    assert_eq!(decode(b"[A]\r\nK=caf\xe9"), "[A]\r\nK=café");
    assert_eq!(decode(b"K=\xe9!"), "K=é!");
    let utf16le: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("Ж=1".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    assert_eq!(decode(&utf16le), "Ж=1");
    let utf16be: Vec<u8> = [0xfe, 0xff]
        .into_iter()
        .chain("Ж=1".encode_utf16().flat_map(u16::to_be_bytes))
        .collect();
    assert_eq!(decode(&utf16be), "Ж=1");
    // A mark in a file of odd length is two single bytes.
    assert_eq!(decode(&[0xff, 0xfe, b'A']), "ÿþA");
    assert_eq!(decode(&[0xff]), "ÿ");
    // Single bytes when every character fits, otherwise UTF-16.
    assert_eq!(encode("café"), b"caf\xe9");
    assert_eq!(encode("Ж=1"), utf16le);
    assert_eq!(encode(""), b"");
}

#[test]
fn numbers_are_digits_with_one_dot_and_one_dash() {
    for number in ["0", "12", "-3.5", "3-", ".", "-", "1.2-"] {
        assert!(is_numeric(number), "{}", number);
    }
    for other in ["", "1.2.3", "--1", "1e5", " 1", "+1", "x"] {
        assert!(!is_numeric(other), "{}", other);
    }
}

/// `Point`: a struct with a localized `Label`, a static array of localized
/// `Tags` and a `Hidden` int that isn't localized.
fn point() -> Arc<Layout> {
    let mut tags = loc("Tags", Type::Str);
    tags.array_dim = 2;
    Arc::new(Layout::new(
        "Point",
        vec![loc("Label", Type::Str), tags, prop("Hidden", Type::Int)],
    ))
}

fn point_value(label: &str, tags: [&str; 2], hidden: i32) -> Value {
    Value::Struct(vec![
        text(label),
        text(tags[0]),
        text(tags[1]),
        Value::Int(hidden),
    ])
}

/// `Base`'s properties, which every layout ends with.
fn base_properties() -> Vec<Property> {
    let mut names = loc("Names", Type::Str);
    names.array_dim = 2;
    vec![
        loc("Title", Type::Str),
        names,
        prop("Health", Type::Int),
        // A struct that isn't localized itself, but has localized members.
        prop("Where", Type::Struct(point())),
        loc("Count", Type::Int),
        loc("Speed", Type::Float),
        loc("List", Type::Array(Box::new(Type::Str))),
        loc("Tag", Type::Name),
    ]
}

fn base_values(layout: Arc<Layout>) -> Values {
    let mut values = Values::zero(layout);
    let own = values.layout().properties().len() - base_properties().len();
    let set = |values: &mut Values, i: usize, index: usize, value: Value| {
        assert!(values.set(own + i, index, value));
    };
    set(&mut values, 0, 0, text("Base title"));
    set(&mut values, 1, 0, text("First"));
    set(&mut values, 2, 0, Value::Int(100));
    set(&mut values, 3, 0, point_value("Here", ["a", ""], 7));
    set(&mut values, 4, 0, Value::Int(3));
    set(
        &mut values,
        6,
        0,
        Value::Array(vec![text("x"), text(""), text("z")]),
    );
    set(&mut values, 7, 0, Value::Name("Tagged".to_string()));
    values
}

#[test]
fn a_class_without_a_superclass_exports_its_values_that_arent_empty() {
    let layout = Arc::new(Layout::new("Base", base_properties()));
    let values = base_values(layout);
    let lines = localized(&values, Against::Superclass(None), false, None).unwrap();
    assert_eq!(
        lines,
        pairs(&[
            ("Title", "\"Base title\""),
            ("Names[0]", "\"First\""),
            // A struct's members are each on a line, if localized; an empty
            // string isn't exported.
            ("Where.Label", "\"Here\""),
            ("Where.Tags[0]", "\"a\""),
            // Zero is exported, if it's a number.
            ("Count", "3"),
            ("Speed", "0.000000"),
            // An array's elements that are empty are left empty.
            ("List", "(\"x\",,\"z\")"),
            ("Tag", "\"Tagged\""),
        ])
    );
}

#[test]
fn a_class_leaves_out_what_it_inherits_unchanged() {
    let base_layout = Arc::new(Layout::new("Base", base_properties()));
    let base = base_values(Arc::clone(&base_layout));
    // `Derived` declares its own `Motto`, and changes `Title` and a member
    // of `Where`.
    let mut properties = vec![loc("Motto", Type::Str)];
    properties.extend(base_properties());
    let layout = Arc::new(Layout::new("Derived", properties));
    let mut values = Values::inherit(Arc::clone(&layout), &base);
    assert!(values.set(0, 0, text("Mine")));
    assert!(values.set(1, 0, text("Derived title")));
    assert!(values.set(4, 0, point_value("Here", ["b", ""], 7)));
    let lines = localized(&values, Against::Superclass(Some(&base)), false, None).unwrap();
    assert_eq!(
        lines,
        pairs(&[
            ("Motto", "\"Mine\""),
            ("Title", "\"Derived title\""),
            ("Where.Tags[0]", "\"b\""),
        ])
    );

    // A property it declares itself is exported even if it's the same as
    // one with its name in the superclass.
    let mut values = Values::inherit(Arc::clone(&layout), &base);
    assert!(values.set(0, 0, text("Base title")));
    let lines = localized(&values, Against::Superclass(Some(&base)), false, None).unwrap();
    assert_eq!(lines, pairs(&[("Motto", "\"Base title\"")]));

    // With the cache's exception, a `CPF_Cache` property and a struct's
    // members are exported even when they're the same.
    let mut cached = base_properties();
    cached[0].flags |= CPF_CACHE;
    let base_layout = Arc::new(Layout::new("Base", cached.clone()));
    let base = base_values(Arc::clone(&base_layout));
    let layout = Arc::new(Layout::new("Derived", cached));
    let values = Values::inherit(layout, &base);
    let lines = localized(&values, Against::Superclass(Some(&base)), true, None).unwrap();
    assert_eq!(
        lines,
        pairs(&[
            ("Title", "\"Base title\""),
            ("Where.Label", "\"Here\""),
            ("Where.Tags[0]", "\"a\""),
        ])
    );
}

#[test]
fn an_object_is_compared_with_its_class() {
    let layout = Arc::new(Layout::new("Base", base_properties()));
    let class = base_values(Arc::clone(&layout));
    let mut values = class.clone();
    assert!(values.set(1, 1, text("Second")));
    let lines = localized(&values, Against::Class(&class), false, Some("Button")).unwrap();
    assert_eq!(lines, pairs(&[("Button.Names[1]", "\"Second\"")]));
}

#[test]
fn arrays_of_structs_export_their_localized_members() {
    let entries = prop("Entries", Type::Array(Box::new(Type::Struct(point()))));
    assert!(entries.is_localized());
    assert!(!prop("Plain", Type::Array(Box::new(Type::Int))).is_localized());
    let layout = Arc::new(Layout::new("Menu", vec![entries]));
    let mut values = Values::zero(layout);
    let entry = point_value("One", ["", "t"], 5);
    assert!(values.set(0, 0, Value::Array(vec![entry])));
    let lines = localized(&values, Against::Superclass(None), false, None).unwrap();
    assert_eq!(
        lines,
        pairs(&[("Entries", "((Label=\"One\",Tags[1]=\"t\"))")])
    );
}

#[test]
fn unknown_values_cant_be_exported() {
    let unknown = |properties: Vec<Property>, value: Value| {
        let layout = Arc::new(Layout::new("Bad", properties));
        let mut values = Values::zero(layout);
        values.set(0, 0, value);
        localized(&values, Against::Superclass(None), false, None)
    };
    let key = |key: &str| {
        Err(Unknown {
            key: key.to_string(),
        })
    };
    // A localized value that couldn't be read.
    assert_eq!(
        unknown(vec![loc("Title", Type::Str)], Value::Unknown),
        key("Title")
    );
    // A property of a type that can't be read may be localized.
    assert_eq!(
        unknown(vec![prop("Odd", Type::Unknown)], Value::Unknown),
        key("Odd")
    );
    let odd_struct = Type::Struct(Arc::new(Layout::new("Odd", vec![prop("X", Type::Unknown)])));
    assert_eq!(
        unknown(
            vec![prop("Where", odd_struct)],
            Value::Struct(vec![Value::Unknown])
        ),
        key("Where.X")
    );
    let odd_array = Type::Array(Box::new(Type::Unknown));
    assert_eq!(
        unknown(vec![prop("List", odd_array)], Value::Array(vec![])),
        key("List")
    );
    // A struct whose value doesn't fit it.
    assert_eq!(
        unknown(vec![prop("Where", Type::Struct(point()))], Value::Int(1)),
        key("Where")
    );
    let list = loc("List", Type::Array(Box::new(Type::Str)));
    assert_eq!(
        unknown(vec![list], Value::Array(vec![Value::Unknown])),
        key("List")
    );

    // A default that's unknown, or doesn't fit.
    let layout = Arc::new(Layout::new("Bad", vec![loc("Title", Type::Str)]));
    let mut values = Values::zero(Arc::clone(&layout));
    values.set(0, 0, text("Hi"));
    let mut class = Values::zero(Arc::clone(&layout));
    class.set(0, 0, Value::Int(1));
    assert_eq!(
        localized(&values, Against::Class(&class), false, None),
        key("Title")
    );
    let layout = Arc::new(Layout::new(
        "Bad",
        vec![prop("Where", Type::Struct(point()))],
    ));
    let values = Values::zero(Arc::clone(&layout));
    let mut class = Values::zero(layout);
    class.set(0, 0, Value::Unknown);
    assert_eq!(
        localized(&values, Against::Class(&class), false, None),
        key("Where")
    );
}

#[test]
fn an_export_keeps_the_standard_sections_of_the_file_it_replaces() {
    let existing = ConfigFile {
        sections: vec![
            section("Menu", &[("Title", "Old")]),
            section("public", &[("Object", "(Name=A.B)"), ("Count", "12")]),
            section("Language", &[("Language", "English")]),
            section("MyCommandlet", &[("HelpCmd", "my")]),
            section("Empty", &[]),
            section("General", &[]),
        ],
    };
    let mut int = IntExport::new(Some(&existing), &["MyCommandlet"]);
    int.add("Menu", &pairs(&[("Title", "\"New\""), ("Other", "\"x\"")]));
    int.add("MyCommandlet", &pairs(&[("HelpCmd", "MY")]));
    assert_eq!(int.properties(), 3);
    let file = int.finish(Some(&existing)).unwrap();
    assert_eq!(
        file.sections,
        [
            section("General", &[]),
            section("Language", &[("Language", "English")]),
            // Under the standard section's own name.
            section("Public", &[("Object", "(Name=A.B)"), ("Count", "12")]),
            // Kept as it was, since the new value is the same in any case.
            section("MyCommandlet", &[("HelpCmd", "my")]),
            section("Menu", &[("Title", "\"New\""), ("Other", "\"x\"")]),
        ]
    );
    assert!(STANDARD_SECTIONS.contains(&"Public"));
}

#[test]
fn an_export_writes_nothing_if_nothing_changes() {
    // Nothing exported, and no file.
    assert_eq!(IntExport::new(None, &[]).finish(None), None);
    let mut int = IntExport::new(None, &[]);
    int.add("Menu", &[]);
    assert_eq!(int.finish(None), None);
    // Only kept sections: nothing was set, so nothing is written.
    let existing = ConfigFile {
        sections: vec![section("Public", &[("A", "1")]), section("Menu", &[])],
    };
    assert_eq!(
        IntExport::new(Some(&existing), &[]).finish(Some(&existing)),
        None
    );
    // The same as before.
    let existing = ConfigFile {
        sections: vec![section("Menu", &[("Title", "Hi")])],
    };
    let mut int = IntExport::new(Some(&existing), &[]);
    int.add("Menu", &pairs(&[("Title", "\"Hi\"")]));
    assert_eq!(int.finish(Some(&existing)), None);
    // A new file.
    let mut int = IntExport::new(None, &[]);
    int.add("Menu", &pairs(&[("Title", "\"Hi\"")]));
    assert_eq!(
        int.finish(None).unwrap().sections,
        [section("Menu", &[("Title", "\"Hi\"")])]
    );
}

/// As `FConfigFile::Combine` makes a mod's configuration.
#[test]
fn a_file_is_combined_with_anothers_changes() {
    let mut file =
        ConfigFile::read("[Core.System]\nPaths=a\nPaths=b\nPaths=B\n[Two]\nKey=1\nKey=2\n");
    file.combine(
        "Before=any section\n[core.system]\n-paths=B\n+Paths=\"A\"\n+Paths=c\n\
         [Two]\nkey=3\nNew=4\n[Three]\n+Key=5\n",
    );
    assert_eq!(
        file.write(),
        "[Core.System]\r\nPaths=a\r\nPaths=c\r\n\r\n\
         [Two]\r\nKey=1\r\nKey=3\r\nNew=4\r\n\r\n\
         [Three]\r\nKey=5\r\n\r\n"
    );
}

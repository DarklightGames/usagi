//! The app as a whole, on a small game built for the test: keys in, what's
//! drawn out.

/// The package builder `usagi-pkg`'s tests use.
#[path = "../../usagi-pkg/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;

use common::builder::*;
use common::index;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;
use tempfile::TempDir;
use usagi_pkg::PropertyKind;
use usagi_runtime::{CPF_EDIT, Game};
use usagi_tui::{App, Data, Tab};

/// A game in `root`: `Core.u` with `Object`, and `Engine.u` with `Actor`
/// (an editable `Health` and `Skin`), `Material`, `Light` (which sets
/// `Health`), and in the package, `Lamp`, a light whose `Skin` is the
/// material `Walls.Brick`.
fn game(root: &Path) {
    let system = root.join("System");
    fs::create_dir_all(&system).unwrap();
    fs::write(system.join("Default.ini"), "[Core.System]\r\nPaths=*.u\r\n").unwrap();

    let mut b = Builder::new();
    b.class("Object", 0, 0, Vec::new());
    b.write(&system, "Core.u");

    let mut b = Builder::new();
    let core = b.package("Core");
    let object = b.import("Core", "Class", core, "Object");
    let package_class = b.core_class("Package");
    let actor = b.export(0, 0, "Actor");
    let material = b.export(0, 0, "Material");
    let light = b.export(0, 0, "Light");
    let walls = b.export(package_class, 0, "Walls");
    let brick = b.export(material, walls, "Brick");
    let lamp = b.export(light, 0, "Lamp");
    let health = b.property(actor, "Health", PropertyKind::Int, 1, CPF_EDIT, 0);
    let skin = b.property(
        actor,
        "Skin",
        PropertyKind::Object {
            class: ob(material),
        },
        1,
        CPF_EDIT,
        health,
    );
    b.set_class(actor, object, skin, Vec::new());
    b.set_class(material, object, 0, Vec::new());
    let defaults = b.simple("Health", INT, &ints(&[5]));
    b.set_class(light, actor, 0, defaults);
    b.set_data(brick, vec![0]);
    let mut tags = b.simple("Skin", OBJECT, &index(brick));
    tags.push(0);
    b.set_data(lamp, tags);
    b.write(&system, "Engine.u");
}

struct Run {
    _dir: TempDir,
    app: App,
    terminal: Terminal<TestBackend>,
}

impl Run {
    fn new() -> Run {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("MyGame");
        game(&root);
        let data = Data::new(Game::find(&root).unwrap());
        Run {
            _dir: dir,
            app: App::new(data, Picker::halfblocks()),
            terminal: Terminal::new(TestBackend::new(140, 30)).unwrap(),
        }
    }

    fn press(&mut self, code: KeyCode) -> &mut Self {
        self.app.key(KeyEvent::new(code, KeyModifiers::NONE));
        self
    }

    fn keys(&mut self, text: &str) -> &mut Self {
        for c in text.chars() {
            self.press(KeyCode::Char(c));
        }
        self
    }

    /// Finds `text` in the focused pane.
    fn find(&mut self, text: &str) -> &mut Self {
        self.press(KeyCode::Char('/'))
            .keys(text)
            .press(KeyCode::Enter)
    }

    /// What's on the screen, a line each.
    fn screen(&mut self) -> String {
        self.terminal.draw(|frame| self.app.draw(frame)).unwrap();
        let buffer = self.terminal.backend().buffer();
        let width = buffer.area.width as usize;
        buffer
            .content
            .chunks(width)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn shows(&mut self, text: &str) -> bool {
        self.screen().contains(text)
    }
}

#[test]
fn browsing_a_package() {
    let mut run = Run::new();
    let screen = run.screen();
    assert!(screen.contains("usagi ─ MyGame"), "{}", screen);
    assert!(screen.contains("▾ Scripts"));
    assert!(screen.contains("Engine.u"));
    // Opening a package shows its objects, and its summary.
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter);
    let screen = run.screen();
    assert!(screen.contains("Engine (8 objects)"), "{}", screen);
    assert!(screen.contains("Package'Engine'"));
    assert!(screen.contains("Light  Class"));
    // An object: its class's defaults, and its own values.
    run.find("Lamp");
    let screen = run.screen();
    assert!(screen.contains("Light'Engine.Lamp'"), "{}", screen);
    assert!(screen.contains("Material'Engine.Walls.Brick'"));
    let health = screen.lines().find(|l| l.contains("Health")).unwrap();
    assert!(
        health.contains('5') && health.contains("default"),
        "{}",
        health
    );
    let skin = screen.lines().find(|l| l.contains("Skin  ")).unwrap();
    assert!(skin.contains("own"), "{}", skin);
    // As T3D.
    run.press(KeyCode::Tab).press(KeyCode::Char('t'));
    let screen = run.screen();
    assert!(
        screen.contains("Begin Object Class=Light Name=Lamp"),
        "{}",
        screen
    );
    assert!(screen.contains("Skin=Material'Engine.Walls.Brick'"));
    run.press(KeyCode::Char('t'));
    // Every property, including the ones it doesn't set.
    run.press(KeyCode::Char('a'));
    assert!(run.shows("showing set properties"));
    assert!(!run.shows("Health"));
    run.press(KeyCode::Char('a')).press(KeyCode::Char('a'));
    assert!(run.shows("showing editable properties"));
}

#[test]
fn following_a_reference_and_back() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Lamp")
        .press(KeyCode::Tab)
        .find("Skin")
        .press(KeyCode::Enter);
    let screen = run.screen();
    assert!(
        screen.contains("Material'Engine.Walls.Brick'"),
        "{}",
        screen
    );
    assert!(!screen.contains("Light'Engine.Lamp'"));
    run.press(KeyCode::Backspace);
    assert!(run.shows("Light'Engine.Lamp'"));
    // Nowhere further back.
    run.press(KeyCode::Backspace);
    assert!(run.shows("nowhere to go back to"));
}

#[test]
fn groups_and_tables() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Walls");
    assert!(run.shows("a group, with 1 object directly inside it"));
    // The package's export table, and going to an export from it.
    run.find("Engine")
        .press(KeyCode::Tab)
        .press(KeyCode::Char(']'))
        .press(KeyCode::Char(']'))
        .press(KeyCode::Char(']'));
    assert!(run.shows("Engine.Walls.Brick"));
    run.find("Brick").press(KeyCode::Enter);
    assert!(run.shows("Material'Engine.Walls.Brick'"));
}

#[test]
fn the_classes_tab() {
    let mut run = Run::new();
    run.press(KeyCode::Char('2'));
    assert_eq!(run.app.tab, Tab::Classes);
    let screen = run.screen();
    assert!(screen.contains("Classes (4)"), "{}", screen);
    assert!(screen.contains("▾ Object  Core"));
    run.find("Light");
    let screen = run.screen();
    assert!(screen.contains("Class'Engine.Light'"), "{}", screen);
    assert!(screen.contains("extends Engine.Actor"));
    let health = screen.lines().find(|l| l.contains("Health")).unwrap();
    assert!(health.contains("own"), "{}", health);
    // A search that finds nothing says so, as it's typed and after.
    run.press(KeyCode::Char('/')).keys("Nothing");
    assert!(run.shows("/Nothing▏  not found"));
    // Backspace takes a letter off what's being searched for: "Mat"
    // finds `Material`.
    for _ in 0.."Nothing".len() {
        run.press(KeyCode::Backspace);
    }
    run.keys("Mat");
    assert!(!run.shows("not found"));
    assert!(run.shows("Class'Engine.Material'"));
    for _ in 0..3 {
        run.press(KeyCode::Backspace);
    }
    run.keys("Nothing").press(KeyCode::Enter);
    assert!(run.shows("Nothing isn't found here"));
}

#[test]
fn help_and_quitting() {
    let mut run = Run::new();
    run.press(KeyCode::Char('?'));
    assert!(run.shows(" Keys "));
    run.press(KeyCode::Char('x'));
    assert!(!run.shows(" Keys "));
    // A new picker, as after the font size changes, keeps what's shown.
    run.app.set_picker(Picker::halfblocks());
    assert!(run.shows("usagi ─ MyGame"));
    run.press(KeyCode::Char('q'));
    assert!(run.app.quit);
}

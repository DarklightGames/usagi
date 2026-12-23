//! Noticing that a game's packages changed.

use std::time::{Duration, SystemTime};

use super::*;
use crate::library::tests::{game, textures};

/// Gives a file a time `seconds` from now.
fn touch(path: &Path, seconds: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    (file.set_modified(SystemTime::now() + Duration::from_secs(seconds))).unwrap();
}

fn has(compiled: &mut Compiled, dir: &Path, path: &str) -> bool {
    let (packages, _) = compiled.get(dir).unwrap();
    !packages.objects_named("Texture", path).unwrap().is_empty()
}

#[test]
fn a_change_is_reported_once_it_settles() {
    let game = game();
    let dir = game.path();
    let my_tex = dir.join("Textures").join("MyTex.utx");
    let mut compiled = Compiled::default();
    assert!(!has(&mut compiled, dir, "MyTex.Moon"));
    assert!(!compiled.poll());

    textures(dir, &["Moon"]);
    touch(&my_tex, 10);
    assert!(!compiled.poll());
    // Still being written.
    touch(&my_tex, 20);
    assert!(!compiled.poll());
    assert!(compiled.poll());
    assert!(!compiled.poll());
    assert!(has(&mut compiled, dir, "MyTex.Moon"));
    assert!(!compiled.poll());
    assert!(!compiled.poll());
}

#[test]
fn a_time_alone_is_a_change_even_an_earlier_one() {
    let game = game();
    let dir = game.path();
    let my_tex = dir.join("Textures").join("MyTex.utx");
    let mut compiled = Compiled::default();
    compiled.get(dir);
    // The same bytes, so the same size.
    let file = std::fs::File::options().write(true).open(&my_tex).unwrap();
    (file.set_modified(SystemTime::now() - Duration::from_secs(1000))).unwrap();
    assert!(!compiled.poll());
    assert!(compiled.poll());
}

#[test]
fn a_change_one_document_found_is_reported_for_the_others() {
    let game = game();
    let dir = game.path();
    let mut compiled = Compiled::default();
    assert!(!has(&mut compiled, dir, "MyTex.Moon"));
    textures(dir, &["Moon"]);
    touch(&dir.join("Textures").join("MyTex.utx"), 10);
    // Linting a document reads the packages again before any check.
    assert!(has(&mut compiled, dir, "MyTex.Moon"));
    assert!(!compiled.poll());
    assert!(compiled.poll());
    assert!(!compiled.poll());
}

#[test]
fn reading_again_what_hasnt_changed_isnt_a_change() {
    let game = game();
    let mut compiled = Compiled::default();
    compiled.get(game.path());
    compiled.reload(game.path());
    assert!(!compiled.poll());
    assert!(!compiled.poll());
    // Nor is there anything to watch outside a game.
    let empty = tempfile::tempdir().unwrap();
    assert!(compiled.get(empty.path()).is_none());
    assert!(!compiled.poll());
}

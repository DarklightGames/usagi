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
use ratatui::style::Color;
use tempfile::TempDir;
use usagi_pkg::archive::FString;
use usagi_pkg::archive::{LazyArray, NameRef, Saver, Serialize};
use usagi_pkg::{
    AnimNotify, AnimSeq, BoneShape, BspNode, BspSurf, ColorStream, ConvexVolume, ConvexVolumeEdge,
    ConvexVolumeFace, ImpostorProps, JointPos, KAggregateGeom, KBox, KConvex, KDopNode, KDopTree,
    KDopTriangle, KMeshProps, LodMesh, Matrix, MeshAnimation, MeshBone, MeshCollision, Model,
    MotionChunk, NamedBone, ObjectRef, Poly, Polys, Primitive, PropertyKind, Quat, SkeletalMesh,
    Sphere, StaticLodModel, StaticMesh, StaticMeshInstance, StaticMeshLightInfo, StaticMeshSection,
    StaticMeshVertex, StaticMeshVertexStream, TerrainSector, TerrainSectorLightInfo, TextBuffer,
    Vector, VertMesh, ZoneProperties,
};
use usagi_runtime::{CPF_EDIT, Game};
use usagi_tui::{App, Data, Tab};

/// A game in `root`: `Core.u` with `Object`, and `Engine.u` with `Actor`
/// (an editable `Health` and `Skin`), `Material`, `Light` (which sets
/// `Health`), and in the package, `Lamp`, a light whose `Skin` is the
/// material `Walls.Brick`.
fn game(root: &Path) {
    let system = root.join("System");
    fs::create_dir_all(&system).unwrap();
    fs::write(
        system.join("Default.ini"),
        "[Core.System]\r\nPaths=*.u\r\nPaths=../Textures/Walls/*.utx\r\n",
    )
    .unwrap();

    let mut b = Builder::new();
    b.class("Object", 0, 0, Vec::new());
    b.write(&system, "Core.u");

    let walls = root.join("Textures").join("Walls");
    fs::create_dir_all(&walls).unwrap();
    Builder::new().write(&walls, "Bricks.utx");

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
    let engine = b.package("Engine");
    let polys_class = b.import("Engine", "Class", engine, "Polys");
    let polys = b.export(polys_class, 0, "Polys0");
    let text_class = b.core_class("TextBuffer");
    let script = b.export(text_class, actor, "ScriptText");
    // `var() array<int> Ids;` and `var() int Slots[3];`.
    let ids_inner = b.property(actor, "IdsInner", PropertyKind::Int, 1, 0, 0);
    let slots = b.property(actor, "Slots", PropertyKind::Int, 3, CPF_EDIT, 0);
    let ids = b.property(
        actor,
        "Ids",
        PropertyKind::Array {
            inner: ob(ids_inner),
        },
        1,
        CPF_EDIT,
        slots,
    );
    let health = b.property(actor, "Health", PropertyKind::Int, 1, CPF_EDIT, ids);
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
    let mut defaults = b.simple("Health", INT, &ints(&[5]));
    defaults.extend(b.simple("Ids", ARRAY, &[index(2), ints(&[11, 22])].concat()));
    defaults.extend(b.prop("Slots", INT, None, Some(1), &ints(&[7]), 4));
    b.set_class(light, actor, 0, defaults);
    b.set_data(brick, vec![0]);
    let mut tags = b.simple("Skin", OBJECT, &index(brick));
    tags.push(0);
    b.set_data(lamp, tags);
    // Actor's source: 40 lines, with CRLF, a tab and a Latin-1 `é`.
    let mut source = b"class Actor;\r\n\tvar int Health; // caf\xe9\r\n".to_vec();
    for n in 3..=40 {
        source.extend(format!("// line {}\r\n", n).bytes());
    }
    source.push(0);
    let text = b.saved(TextBuffer {
        pos: 0,
        top: 0,
        text: FString::Latin1(source),
    });
    b.set_data(script, [vec![0], text].concat());
    // Two polygons: a triangle with `Walls.Brick` on it, and a two-sided
    // quad with none.
    let v = |x: f32, y: f32, z: f32| Vector { x, y, z };
    let poly = |vertices: Vec<Vector>, flags: u32, material: ObjectRef| Poly {
        num_vertices: vertices.len() as i32,
        normal: v(0.0, 0.0, 1.0),
        texture_u: v(1.0, 0.0, 0.0),
        texture_v: v(0.0, 1.0, 0.0),
        vertices,
        flags,
        material,
        link: 0,
        brush_poly: -1,
        light_map_scale: Some(32.0),
        ..Poly::default()
    };
    let data = b.saved(Polys {
        max: 2,
        polys: vec![
            poly(
                vec![v(0.0, 0.0, 0.0), v(64.0, 0.0, 0.0), v(0.0, 64.0, 0.0)],
                0,
                ob(brick),
            ),
            poly(
                vec![
                    v(0.0, 0.0, -8.0),
                    v(128.0, 0.0, -8.0),
                    v(128.0, 128.0, -8.0),
                    v(0.0, 128.0, -8.0),
                ],
                0x100,
                ObjectRef::Null,
            ),
        ],
    });
    b.set_data(polys, [vec![0], data].concat());
    // Karma properties: a box and a convex hull.
    let karma_class = b.import("Engine", "Class", engine, "KMeshProps");
    let karma = b.export(karma_class, 0, "SoldierKarma");
    let mut transform = [0.0; 16];
    transform[14] = 32.0;
    let karma_data = KMeshProps {
        inertia_tensor: [1.0, 0.0, 0.0, 2.0, 0.0, 3.0],
        geometry: KAggregateGeom {
            boxes: vec![KBox {
                transform: Matrix(transform),
                x: 4.0,
                y: 5.0,
                z: 6.0,
            }],
            convex: Some(vec![KConvex {
                transform: Matrix::default(),
                vertices: vec![
                    Vector {
                        x: 1.0,
                        y: 2.0,
                        z: 3.0
                    };
                    4
                ],
            }]),
            ..KAggregateGeom::default()
        },
        ..KMeshProps::default()
    };
    b.set_data(karma, [vec![0], b.saved(karma_data)].concat());
    // A static mesh with two sections, and a `Materials` tag as the engine
    // stores it: an array of structs, each with its material and whether
    // it collides.
    let static_mesh_class = b.import("Engine", "Class", engine, "StaticMesh");
    let static_mesh = b.export(static_mesh_class, 0, "Crate");
    let mut element = b.simple("Material", OBJECT, &index(brick));
    element.extend(b.prop("EnableCollision", BOOL | 0x80, None, None, &[], 0));
    element.push(0);
    let mut materials = index(2);
    materials.extend(element.clone());
    materials.extend(element);
    let mut tags = b.simple("Materials", ARRAY, &materials);
    // A tag no class declares, which the engine skips.
    tags.extend(b.simple("Stray", INT, &ints(&[5])));
    tags.push(0);
    let section = |first: u16, triangles: u16| StaticMeshSection {
        first_index: first,
        min_vertex_index: 0,
        max_vertex_index: 7,
        num_triangles: triangles,
        num_primitives: triangles,
        is_strip: 0,
    };
    let static_mesh_data = StaticMesh {
        primitive: Primitive {
            bounding_sphere: Sphere {
                radius: Some(16.0),
                ..Sphere::default()
            },
            ..Primitive::default()
        },
        sections: vec![section(0, 10), section(30, 2)],
        vertex_stream: StaticMeshVertexStream {
            vertices: vec![StaticMeshVertex::default(); 8],
            revision: 1,
        },
        kdop_tree: KDopTree {
            nodes: vec![KDopNode::default(); 3],
            triangles: vec![KDopTriangle::default(); 12],
        },
        max_smoothing_angles: Some(vec![45.0]),
        k_physics_props: ob(karma),
        ..StaticMesh::default()
    };
    // Its raw triangles' lazy array holds where it ends in the file, so
    // it's written again once every export is in (see the end).
    b.set_data(
        static_mesh,
        [tags.clone(), b.saved(static_mesh_data.clone())].concat(),
    );
    // An instance of it, lit by `Lamp`.
    let instance_class = b.import("Engine", "Class", engine, "StaticMeshInstance");
    let instance = b.export(instance_class, 0, "CrateInstance");
    let instance_data = StaticMeshInstance {
        color_stream: ColorStream {
            colors: vec![usagi_pkg::Color::default(); 8],
            revision: 1,
        },
        lights: vec![StaticMeshLightInfo {
            light: ob(lamp),
            visibility_bits: vec![0b0000_0111],
            applied: 1,
        }],
    };
    b.set_data(instance, [vec![0], b.saved(instance_data)].concat());
    // A convex volume: one triangular face.
    let volume_class = b.import("Engine", "Class", engine, "ConvexVolume");
    let volume = b.export(volume_class, 0, "Wedge");
    let volume_data = ConvexVolume {
        primitive: Primitive {
            bounding_sphere: Sphere {
                radius: Some(1.0),
                ..Sphere::default()
            },
            ..Primitive::default()
        },
        faces: vec![ConvexVolumeFace {
            plane: usagi_pkg::Plane {
                normal: Vector {
                    x: 0.0,
                    y: 0.0,
                    z: 1.0,
                },
                w: 0.0,
            },
            vertices: vec![
                Vector {
                    x: 8.0,
                    y: 0.0,
                    z: 0.0,
                };
                3
            ],
        }],
        edges: vec![ConvexVolumeEdge::default(); 3],
        ..ConvexVolume::default()
    };
    b.set_data(volume, [vec![0], b.saved(volume_data)].concat());
    // A vertex-animated mesh with a sequence.
    let vert_class = b.import("Engine", "Class", engine, "VertMesh");
    let vert = b.export(vert_class, 0, "Flag");
    let vert_data = VertMesh {
        lod_mesh: LodMesh {
            internal_version: 4,
            impostor: Some((0, ImpostorProps::default())),
            skin_tesselation_factor: Some(0.0),
            primitive: Primitive {
                bounding_sphere: Sphere {
                    radius: Some(1.0),
                    ..Sphere::default()
                },
                ..Primitive::default()
            },
            ..LodMesh::default()
        },
        frame_verts: 40,
        anim_frames: 12,
        sequences: vec![AnimSeq {
            bookmark: Some(0.0),
            name: NameRef(b.name("Wave")),
            groups: Vec::new(),
            start_frame: 0,
            num_frames: 12,
            notifies: Vec::new(),
            rate: 24.0,
        }],
        ..VertMesh::default()
    };
    b.set_data(vert, [vec![0], b.saved(vert_data)].concat());
    // An object of a class that's nowhere, with a tag.
    let mystery_class = b.import("Engine", "Class", engine, "Mystery");
    let mystery = b.export(mystery_class, 0, "Puzzle");
    let mut puzzle = b.simple("Size", INT, &ints(&[3]));
    puzzle.push(0);
    b.set_data(mystery, puzzle);
    // A terrain sector, lit by `Lamp`.
    let sector_class = b.import("Engine", "Class", engine, "TerrainSector");
    let sector = b.export(sector_class, 0, "TerrainSector3");
    let sector_data = TerrainSector {
        info: ObjectRef::Null,
        quads_x: 16,
        quads_y: 16,
        offset_x: 32,
        offset_y: 16,
        light_infos: vec![TerrainSectorLightInfo {
            light: ob(lamp),
            visibility_bitmap: vec![0xFF, 0x0F],
        }],
        ..TerrainSector::default()
    };
    b.set_data(sector, [vec![0], b.saved(sector_data)].concat());
    // A model: the brush whose polygons are `Polys0`.
    let model_class = b.import("Engine", "Class", engine, "Model");
    let model = b.export(model_class, 0, "Model0");
    let model_data = Model {
        nodes: vec![BspNode::default(); 3],
        surfs: vec![BspSurf::default(); 2],
        zones: vec![ZoneProperties::default(); 2],
        polys: ob(polys),
        root_outside: 1,
        primitive: Primitive {
            bounding_sphere: Sphere {
                radius: Some(64.0),
                ..Sphere::default()
            },
            ..Primitive::default()
        },
        ..Model::default()
    };
    b.set_data(model, [vec![0], b.saved(model_data)].concat());
    // A skeletal mesh and its animation.
    let mesh_class = b.import("Engine", "Class", engine, "SkeletalMesh");
    let animation_class = b.import("Engine", "Class", engine, "MeshAnimation");
    let mesh = b.export(mesh_class, 0, "Soldier");
    let animation = b.export(animation_class, 0, "SoldierAnims");
    for name in ["root", "spine", "head", "weapon"] {
        b.name(name);
    }
    let name = |b: &mut Builder, text: &str| NameRef(b.name(text));
    let bone = |name: NameRef, parent: i32| MeshBone {
        name,
        parent,
        position: JointPos {
            position: Vector {
                x: 0.0,
                y: 0.0,
                z: 16.0,
            },
            orientation: Quat {
                w: 1.0,
                ..Quat::default()
            },
            length: 16.0,
            ..JointPos::default()
        },
        ..MeshBone::default()
    };
    let (root, spine, head, weapon) = (
        name(&mut b, "root"),
        name(&mut b, "spine"),
        name(&mut b, "head"),
        name(&mut b, "weapon"),
    );
    let mesh_data = SkeletalMesh {
        lod_mesh: LodMesh {
            internal_version: 4,
            materials: vec![ob(brick)],
            impostor: Some((0, ImpostorProps::default())),
            skin_tesselation_factor: Some(0.0),
            primitive: Primitive {
                bounding_sphere: Sphere {
                    radius: Some(10.0),
                    ..Sphere::default()
                },
                ..Primitive::default()
            },
            ..LodMesh::default()
        },
        ref_skeleton: vec![bone(root, 0), bone(spine, 0), bone(head, 1)],
        default_anim: ob(animation),
        skeletal_depth: 3,
        tag_aliases: vec![weapon],
        tag_names: vec![head],
        lod_models: vec![StaticLodModel::default()],
        raw_verts: LazyArray {
            seek_pos: None,
            items: vec![Vector::default(); 5],
        },
        authentication_key: Some(0),
        collision: Some(MeshCollision {
            spheres: vec![BoneShape {
                bone: head,
                size: 8.0,
                block_karma: Some(1),
                block_extent: Some((1, 1)),
                ..BoneShape::default()
            }],
            static_mesh: Some(ObjectRef::Null),
            ..MeshCollision::default()
        }),
        ..SkeletalMesh::default()
    };
    let animation_data = MeshAnimation {
        internal_version: 1,
        ref_bones: vec![
            NamedBone {
                name: root,
                flags: 0,
                parent: 0,
            },
            NamedBone {
                name: spine,
                flags: 0,
                parent: 0,
            },
        ],
        moves: vec![MotionChunk::default()],
        sequences: vec![AnimSeq {
            bookmark: Some(0.0),
            name: name(&mut b, "Fire"),
            groups: vec![name(&mut b, "Weapon")],
            start_frame: 0,
            num_frames: 30,
            notifies: vec![AnimNotify {
                time: 0.5,
                function: NameRef(0),
                object: Some(ob(brick)),
            }],
            rate: 15.0,
        }],
    };
    b.set_data(animation, [vec![0], b.saved(animation_data)].concat());
    // The mesh's lazy arrays hold where they end in the file: written
    // once to find where its data goes, then again for there.
    b.set_data(mesh, [vec![0], b.saved(mesh_data.clone())].concat());
    let laid_out = usagi_pkg::Package::from_bytes(&b.bytes()).unwrap();
    let offset = laid_out.exports()[mesh as usize - 1].serial_offset.unwrap() as usize + 1;
    let mut saver = Saver::new(128, 29).at(offset);
    let mut again = mesh_data;
    again.serialize(&mut saver).unwrap();
    b.set_data(mesh, [vec![0], saver.into_bytes()].concat());
    // The static mesh again, now that where its data goes is known.
    let laid_out = usagi_pkg::Package::from_bytes(&b.bytes()).unwrap();
    let offset = laid_out.exports()[static_mesh as usize - 1]
        .serial_offset
        .unwrap() as usize
        + tags.len();
    let mut saver = Saver::new(128, 29).at(offset);
    let mut again = static_mesh_data;
    again.serialize(&mut saver).unwrap();
    b.set_data(static_mesh, [tags, saver.into_bytes()].concat());
    b.write(&system, "Engine.u");
    script_package(&system);
}

/// `Script.u`: class `S`, with the operator `<` (native 150), a function
/// `Tick` with a local `L` and code, and a state `Idle` with a label.
fn script_package(system: &Path) {
    use usagi_pkg::script::{Call, Expr, Label};
    use usagi_pkg::{Function, State};
    let mut b = Builder::new();
    let class = b.export(0, 0, "S");
    let less = b.function(class, "Less_IntInt", "<", 0, 0, 0x1400, 150, 24);
    let tick = b.function_with_code(class, "Tick", vec![]);
    let l = b.property(tick, "L", PropertyKind::Int, 1, 0, 0);
    let mut structure = b.structure("Tick", 0, l);
    structure.field.next = ob(less);
    structure.script.exprs = vec![
        // 0
        Expr::Let {
            variable: Box::new(Expr::LocalVariable(ob(l))),
            value: Box::new(Expr::Native {
                index: 150,
                call: Call {
                    args: vec![Expr::IntZero, Expr::IntOne],
                    debug_info: None,
                },
            }),
        },
        // 10
        Expr::JumpIfNot {
            offset: 19,
            condition: Box::new(Expr::BoolVariable),
        },
        // 14
        Expr::LocalVariable(ob(l)),
        // 19
        Expr::Assert {
            line: 7,
            condition: Box::new(Expr::False),
        },
        Expr::Return(Box::new(Expr::Nothing)),
        Expr::EndOfScript,
    ];
    b.set_function(
        tick,
        Function {
            structure,
            ..Function::default()
        },
    );
    let begin = NameRef(b.name("Begin"));
    let idle = b.state_with_code(class, "Idle", vec![]);
    let mut state = b.structure("Idle", 0, 0);
    state.field.next = ob(tick);
    state.script.exprs = vec![
        Expr::Stop,
        Expr::Nothing,
        Expr::Nothing,
        Expr::LabelTable(vec![
            Label {
                name: begin,
                offset: 0,
            },
            Label {
                name: NameRef(0),
                offset: 0,
            },
        ]),
    ];
    let data = [
        vec![0],
        b.saved(State {
            structure: state,
            label_table_offset: 3,
            ..State::default()
        }),
    ]
    .concat();
    b.set_data(idle, data);
    b.set_class(class, 0, idle, Vec::new());
    b.write(system, "Script.u");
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
            app: App::new(data),
            terminal: Terminal::new(TestBackend::new(140, 30)).unwrap(),
        }
    }

    /// The game's folder.
    fn root(&self) -> std::path::PathBuf {
        self._dir.path().join("MyGame")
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

    /// The foreground colour of each cell of the first `text` on the screen.
    fn colours(&mut self, text: &str) -> Vec<Color> {
        let screen = self.screen();
        let (row, line) = screen
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(text))
            .unwrap_or_else(|| panic!("{} isn't on the screen:\n{}", text, screen));
        let column = line[..line.find(text).unwrap()].chars().count();
        let buffer = self.terminal.backend().buffer();
        (0..text.chars().count())
            .map(|i| buffer[(column as u16 + i as u16, row as u16)].fg)
            .collect()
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
    // Packages in their folders: System's open, the rest folded.
    assert!(screen.contains("▾ System"), "{}", screen);
    assert!(screen.contains("Engine.u"));
    assert!(screen.contains("▸ Textures"));
    assert!(!screen.contains("Bricks.utx"));
    // Opening a package shows its objects, and its summary.
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter);
    let screen = run.screen();
    assert!(screen.contains("Engine (23 objects)"), "{}", screen);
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
        .find("Skin");
    assert!(run.shows("Enter: go to Material'Engine.Walls.Brick'"));
    run.press(KeyCode::Enter);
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
    assert!(screen.contains("Classes (5)"), "{}", screen);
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
    run.press(KeyCode::Char('q'));
    assert!(run.app.quit);
}

#[test]
fn filtering_each_pane_on_its_own() {
    let mut run = Run::new();
    // The package list.
    run.press(KeyCode::Char('f')).keys("eng");
    assert!(run.shows("filter: eng▏"));
    run.press(KeyCode::Enter);
    let screen = run.screen();
    assert!(screen.contains("Packages [filter: eng]"), "{}", screen);
    assert!(screen.contains("Engine.u"));
    assert!(!screen.contains("Core.u"));
    // What matches is highlighted, in any case.
    let y = Color::Yellow;
    let r = Color::Reset;
    assert_eq!(run.colours("Engine.u"), [y, y, y, r, r, r, r, r]);
    // The object tree, by name or by class.
    run.press(KeyCode::Down).press(KeyCode::Enter);
    run.press(KeyCode::Char('f'))
        .keys("material")
        .press(KeyCode::Enter);
    let screen = run.screen();
    assert!(
        screen.contains("Engine (23 objects) [filter: material]"),
        "{}",
        screen
    );
    assert!(screen.contains("Brick  Material"));
    assert!(!screen.contains("Lamp"));
    // In a row's class too.
    let colours = run.colours("Brick  Material");
    assert!(colours[..7].iter().all(|&c| c != y), "{:?}", colours);
    assert!(colours[7..].iter().all(|&c| c == y), "{:?}", colours);
    // The list's filter is still on.
    assert!(screen.contains("Packages [filter: eng]"));
    // Backspace takes a letter off; Esc clears the filter of this pane only.
    run.press(KeyCode::Char('f'));
    for _ in 0.."material".len() {
        run.press(KeyCode::Backspace);
    }
    run.keys("lamp");
    assert!(run.shows("Lamp  Light"));
    run.press(KeyCode::Esc);
    let screen = run.screen();
    assert!(screen.contains("Actor  Class"), "{}", screen);
    assert!(!screen.contains("[filter: lamp]"));
    assert!(screen.contains("Packages [filter: eng]"));
    // The details can't be filtered.
    run.press(KeyCode::Tab).press(KeyCode::Char('f'));
    assert!(run.shows("only a list or tree can be filtered"));
}

#[test]
fn filtering_classes() {
    let mut run = Run::new();
    run.press(KeyCode::Char('2'))
        .press(KeyCode::Char('f'))
        .keys("light")
        .press(KeyCode::Enter);
    let screen = run.screen();
    assert!(screen.contains("[filter: light]"), "{}", screen);
    assert!(screen.contains("Light  Engine"));
    assert!(!screen.contains("Material  Engine"));
}

#[test]
fn enter_on_a_group_expands_it() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Walls");
    assert!(!run.shows("Brick  Material"));
    run.press(KeyCode::Enter);
    assert!(run.shows("Brick  Material"));
    // Still in the tree: Enter again folds it.
    run.press(KeyCode::Enter);
    assert!(!run.shows("Brick  Material"));
    // Enter on anything else moves to the details.
    run.find("Lamp")
        .press(KeyCode::Enter)
        .press(KeyCode::Char('t'));
    assert!(run.shows("Begin Object Class=Light Name=Lamp"));
}

#[test]
fn expanding_everything() {
    let mut run = Run::new();
    // The package list, with each file's size on disk.
    assert!(!run.shows("Bricks.utx"));
    run.press(KeyCode::Char('A'));
    let screen = run.screen();
    let size = std::fs::metadata(run.root().join("Textures/Walls/Bricks.utx"))
        .unwrap()
        .len();
    let row = screen.lines().find(|l| l.contains("Bricks.utx")).unwrap();
    assert!(row.contains(&format!("{} B┃", size)), "{}", screen);
    // A again changes nothing: it only expands.
    run.press(KeyCode::Char('A'));
    assert!(run.shows("Bricks.utx"));
    // The object tree, keeping the selection.
    run.find("Engine.u").press(KeyCode::Enter).find("Lamp");
    assert!(!run.shows("Brick  Material"));
    run.press(KeyCode::Char('A'));
    let screen = run.screen();
    assert!(screen.contains("Brick  Material"), "{}", screen);
    assert!(screen.contains("┌ Light'Engine.Lamp' ─"), "{}", screen);
    // Not in the details.
    run.press(KeyCode::Tab).press(KeyCode::Char('A'));
    assert!(run.shows("only a list or tree can be expanded"));
}

#[test]
fn sorting() {
    let mut run = Run::new();
    let at = |screen: &str, text: &str| screen.find(text).unwrap();
    // The package list: natural to start with, its folders by their sizes.
    assert!(run.shows("s sort: natural"));
    run.press(KeyCode::Char('s'));
    assert!(run.shows("s sort: alphabetical"));
    run.press(KeyCode::Char('s'));
    let screen = run.screen();
    assert!(screen.contains("s sort: size"), "{}", screen);
    assert!(
        at(&screen, "Engine.u") < at(&screen, "Core.u"),
        "{}",
        screen
    );
    // The object tree has its own, kept from one package to the next.
    run.press(KeyCode::Char('s'))
        .find("Engine.u")
        .press(KeyCode::Enter)
        .press(KeyCode::Char('s'));
    let screen = run.screen();
    assert!(screen.contains("Engine (23 objects)"), "{}", screen);
    assert!(at(&screen, "Actor  Class") < at(&screen, "Crate  StaticMesh"));
    run.press(KeyCode::Char('s'));
    let screen = run.screen();
    assert!(at(&screen, "Crate  StaticMesh") < at(&screen, "Flag  VertMesh"));
    assert!(at(&screen, "Flag  VertMesh") < at(&screen, "Lamp  Light"));
    run.press(KeyCode::BackTab)
        .find("Core.u")
        .press(KeyCode::Enter);
    assert!(run.shows("Core (1 objects)"));
    assert!(run.shows("s sort: size"));
    // Not in the details.
    run.press(KeyCode::Tab).press(KeyCode::Char('s'));
    assert!(run.shows("only a list or tree can be sorted"));
    // The class tree has no sizes: alphabetical goes back to natural.
    run.press(KeyCode::Char('2')).press(KeyCode::Char('s'));
    assert!(run.shows("s sort: alphabetical"));
    run.press(KeyCode::Char('s'));
    assert!(run.shows("s sort: natural"));
}

#[test]
fn reading_source_text() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("ScriptText");
    let screen = run.screen();
    assert!(
        screen.contains("TextBuffer'Engine.Actor.ScriptText'"),
        "{}",
        screen
    );
    assert!(screen.contains("40 lines"));
    // Line numbers; tabs expanded; Latin-1 read as the engine reads it.
    assert!(screen.contains(" 1 class Actor;"));
    assert!(
        screen.contains(" 2     var int Health; // café"),
        "{}",
        screen
    );
    assert!(!screen.contains("40 // line 40"));
    // A page down shows the end, and no further.
    run.press(KeyCode::Tab)
        .press(KeyCode::PageDown)
        .press(KeyCode::PageDown);
    let screen = run.screen();
    assert!(screen.contains("40 // line 40"), "{}", screen);
    assert!(!screen.contains(" 1 class Actor;"));
    run.press(KeyCode::Home);
    assert!(run.shows(" 1 class Actor;"));
    // Sideways, and back.
    run.press(KeyCode::Right);
    assert!(run.shows(" 1 tor;"));
    run.press(KeyCode::Left);
    assert!(run.shows(" 1 class Actor;"));
    // Finding a line scrolls to it.
    run.find("line 39");
    assert!(run.shows("39 // line 39"));
    run.press(KeyCode::Char('n'));
    assert!(run.shows("Health"));
}

#[test]
fn opening_arrays_in_the_properties() {
    let mut run = Run::new();
    run.press(KeyCode::Char('2'))
        .find("Light")
        .press(KeyCode::Tab);
    let screen = run.screen();
    let ids = screen.lines().find(|l| l.contains("Ids")).unwrap();
    assert!(
        ids.contains("▸ Ids") && ids.contains("(2 elements)") && ids.contains("own"),
        "{}",
        ids
    );
    let slots = screen.lines().find(|l| l.contains("Slots")).unwrap();
    assert!(
        slots.contains("▸ Slots") && slots.contains("(3 elements)"),
        "{}",
        slots
    );
    // → opens; the footer gives the element's type.
    run.find("Ids").press(KeyCode::Right);
    let screen = run.screen();
    assert!(screen.contains("▾ Ids"), "{}", screen);
    let first = screen.lines().find(|l| l.contains("[0]")).unwrap();
    assert!(first.contains("11"), "{}", first);
    assert!(screen.contains("array<int>"));
    // → again moves into it; ← from there goes back to it, and ← folds it.
    run.press(KeyCode::Right);
    assert!(
        run.screen()
            .lines()
            .any(|l| l.contains("[0]") && l.contains("11"))
    );
    run.press(KeyCode::Left).press(KeyCode::Left);
    assert!(run.shows("▸ Ids"));
    assert!(!run.shows("[1]"));
    // Enter opens and folds what isn't a reference: a static array's
    // elements, each with where its value comes from.
    run.find("Slots").press(KeyCode::Enter);
    let screen = run.screen();
    let second = screen.lines().find(|l| l.contains("[1]")).unwrap();
    assert!(second.contains('7') && second.contains("own"), "{}", second);
    let third = screen.lines().find(|l| l.contains("[2]")).unwrap();
    assert!(third.contains("inherited"), "{}", third);
    assert!(screen.contains("int[3]"));
    run.press(KeyCode::Enter);
    assert!(!run.shows("[2]"));
}

#[test]
fn the_property_filter_stays_from_one_object_to_the_next() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Lamp")
        .press(KeyCode::Tab)
        .press(KeyCode::Char('a'));
    assert!(run.shows("showing set properties"));
    // Another object, and a group in between.
    run.press(KeyCode::BackTab).find("Walls").find("Brick");
    assert!(run.shows("Material'Engine.Walls.Brick'"));
    assert!(run.shows("showing set properties"));
    // Each tab keeps its own.
    run.press(KeyCode::Char('2')).find("Light");
    assert!(run.shows("showing editable properties"));
}

#[test]
fn a_brushs_polygons() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Polys0");
    let screen = run.screen();
    assert!(screen.contains("Polys'Engine.Polys0'"), "{}", screen);
    assert!(screen.contains("2 polygons, 7 vertices"));
    assert!(screen.contains("bounds (0.0, 0.0, -8.0) – (128.0, 128.0, 0.0)"));
    assert!(screen.contains("materials  Material'Engine.Walls.Brick' ×1, None ×1"));
    // The first polygon is open, with its vertices.
    assert!(screen.contains("▾ [0]"));
    assert!(screen.contains("(64.0, 0.0, 0.0)"));
    assert!(screen.contains("(0.000, 0.000, 1.000)"));
    // Folded, the first polygon's rows go; the second folds open to its
    // flags.
    run.press(KeyCode::Tab).press(KeyCode::Left);
    assert!(run.shows("▸ [0]"));
    assert!(!run.shows("(64.0, 0.0, 0.0)"));
    run.find("[1]");
    assert!(run.shows("▸ [1]"));
    run.press(KeyCode::Right);
    assert!(run.shows("TwoSided"));
    // ← from inside goes back to it, and folds it.
    run.press(KeyCode::Down)
        .press(KeyCode::Left)
        .press(KeyCode::Left);
    assert!(!run.shows("TwoSided"));
    // Enter on the material goes to it, and back.
    run.press(KeyCode::Home)
        .press(KeyCode::Right)
        .find("Material");
    assert!(run.shows("Enter: go to Material'Engine.Walls.Brick'"));
    run.press(KeyCode::Enter);
    assert!(run.shows("Material'Engine.Walls.Brick'"));
    assert!(!run.shows("2 polygons"));
    run.press(KeyCode::Backspace);
    assert!(run.shows("2 polygons"));
    // Enter elsewhere folds. (Going back put the focus in the tree.)
    run.press(KeyCode::Tab)
        .find("Vertices")
        .press(KeyCode::Enter);
    assert!(!run.shows("(64.0, 0.0, 0.0)"));
}

#[test]
fn a_skeletal_mesh_and_its_animation() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Soldier");
    let screen = run.screen();
    assert!(
        screen.contains("SkeletalMesh'Engine.Soldier'"),
        "{}",
        screen
    );
    assert!(screen.contains("3 bones, 5 vertices, 1 LOD"));
    assert!(screen.contains("Summary │ Skeleton │ Tags │ Properties"));
    assert!(screen.contains("DefaultAnim      MeshAnimation'Engine.SoldierAnims'"));
    // Collision opens to its shapes.
    run.press(KeyCode::Tab)
        .find("Collision")
        .press(KeyCode::Right);
    assert!(run.shows("sphere radius 8.0"));
    // The skeleton: the root open, its child under it, which opens.
    run.press(KeyCode::Char(']'));
    let screen = run.screen();
    assert!(screen.contains("▾ root"), "{}", screen);
    assert!(screen.contains("(1 child)"));
    assert!(screen.contains("Length"));
    run.find("spine").press(KeyCode::Right);
    assert!(run.shows("head"));
    // Tags.
    run.press(KeyCode::Char(']'));
    assert!(run.shows("→ head"));
    // Properties, as any object's; and round to the summary again.
    run.press(KeyCode::Char(']'));
    assert!(run.shows("Engine.SkeletalMesh"));
    run.press(KeyCode::Char(']'));
    assert!(run.shows("Vertices"));
    // The animation: Enter on DefaultAnim goes to it.
    run.find("DefaultAnim").press(KeyCode::Enter);
    let screen = run.screen();
    assert!(
        screen.contains("MeshAnimation'Engine.SoldierAnims'"),
        "{}",
        screen
    );
    assert!(screen.contains("1 sequence, 2 bones, 30 frames"));
    assert!(screen.contains("Summary │ Sequences │ Bones │ Properties"));
    // A sequence, with its notify at its frame, which goes to its object.
    run.press(KeyCode::Tab).press(KeyCode::Char(']'));
    assert!(run.shows("30 frames, 15 fps, 2.00 s"));
    run.press(KeyCode::Right)
        .find("Notifies")
        .press(KeyCode::Right);
    let screen = run.screen();
    assert!(screen.contains("Weapon"), "{}", screen);
    assert!(screen.contains("frame 15.0"));
    run.press(KeyCode::Down);
    assert!(run.shows("Enter: go to Material'Engine.Walls.Brick'"));
    // Bones, by their parents.
    run.press(KeyCode::Char(']'));
    let screen = run.screen();
    assert!(screen.contains("▾ root"), "{}", screen);
    assert!(screen.contains("(1 child)"));
    let spine = screen.lines().find(|l| l.contains("spine")).unwrap();
    assert!(spine.contains("    spine"), "{}", spine);
    // [ goes back.
    run.press(KeyCode::Char('['));
    assert!(run.shows("Fire"));
}

#[test]
fn a_model() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Model0");
    let screen = run.screen();
    assert!(screen.contains("Model'Engine.Model0'"), "{}", screen);
    assert!(screen.contains("3 nodes, 2 surfaces, 2 zones"));
    assert!(screen.contains("Summary │ Properties"));
    let outside = screen.lines().find(|l| l.contains("RootOutside")).unwrap();
    assert!(outside.contains("yes"), "{}", outside);
    assert!(screen.contains("radius 64.0"));
    // Enter on its polygons goes to them.
    run.press(KeyCode::Tab).find("Polys");
    assert!(run.shows("Enter: go to Polys'Engine.Polys0'"));
    run.press(KeyCode::Enter);
    assert!(run.shows("2 polygons, 7 vertices"));
}

#[test]
fn karma_properties() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("SoldierKarma");
    let screen = run.screen();
    assert!(
        screen.contains("KMeshProps'Engine.SoldierKarma'"),
        "{}",
        screen
    );
    assert!(screen.contains("2 shapes"));
    assert!(screen.contains("Summary │ Shapes │ Properties"));
    assert!(screen.contains("(0.000, 2.000, 0.000)"));
    assert!(screen.contains("1 (4 vertices)"));
    run.press(KeyCode::Tab).press(KeyCode::Char(']'));
    let screen = run.screen();
    assert!(
        screen.contains("4.0 × 5.0 × 6.0 at (0.0, 0.0, 32.0)"),
        "{}",
        screen
    );
    run.find("Convex").press(KeyCode::Right);
    assert!(run.shows("(1.0, 2.0, 3.0)"));
}

#[test]
fn a_static_mesh() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Crate");
    let screen = run.screen();
    assert!(screen.contains("StaticMesh'Engine.Crate'"), "{}", screen);
    assert!(
        screen.contains("8 vertices, 12 triangles, 2 sections"),
        "{}",
        screen
    );
    assert!(screen.contains("Summary │ Sections │ Collision │ Properties"));
    assert!(screen.contains("Smoothing angles 45"));
    // Its native data's size, in its row and in the details' title.
    // Titled with the object; its size in its row, and at the right of
    // the details' first line.
    assert!(
        screen.contains("┌ StaticMesh'Engine.Crate' ─"),
        "{}",
        screen
    );
    let line = |screen: &str, text: &str| -> String {
        screen
            .lines()
            .find(|l| l.contains(text))
            .unwrap()
            .to_string()
    };
    assert!(
        line(&screen, "Crate  StaticMesh").contains("527 B┃"),
        "{}",
        screen
    );
    assert!(line(&screen, "8 vertices, 12 triangles").ends_with(" 527 B│"));
    // The material in the same package, with no native data, has none.
    run.find("Brick");
    let screen = run.screen();
    assert!(
        screen.contains("┌ Material'Engine.Walls.Brick' ─"),
        "{}",
        screen
    );
    assert!(!line(&screen, "class Engine.Material").ends_with(" B│"));
    // A class's own data counts, but not its defaults' tags.
    run.find("Actor");
    let screen = run.screen();
    assert!(
        line(&screen, "extends Core.Object").ends_with(" B│"),
        "{}",
        screen
    );
    run.find("Crate");
    // Sections, with their materials from the `Materials` tag.
    run.press(KeyCode::Tab).press(KeyCode::Char(']'));
    let screen = run.screen();
    assert!(
        screen.contains("10 triangles  Material'Engine.Walls.Brick'"),
        "{}",
        screen
    );
    run.press(KeyCode::Right);
    let screen = run.screen();
    let collision = screen
        .lines()
        .find(|l| l.contains("EnableCollision"))
        .unwrap();
    assert!(collision.contains("yes"), "{}", collision);
    assert!(screen.contains("0 – 7"));
    // Collision, and Enter on its Karma properties.
    run.press(KeyCode::Char(']'));
    assert!(run.shows("3 nodes (0 leaves), 12 triangles"));
    run.find("KPhysicsProps").press(KeyCode::Enter);
    assert!(run.shows("KMeshProps'Engine.SoldierKarma'"));
}

#[test]
fn a_static_mesh_instance() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("CrateInstance");
    let screen = run.screen();
    assert!(screen.contains("8 colours, 1 light"), "{}", screen);
    run.press(KeyCode::Tab).find("Lights").press(KeyCode::Right);
    let screen = run.screen();
    let light = screen
        .lines()
        .find(|l| l.contains("Light'Engine.Lamp'"))
        .unwrap();
    assert!(light.contains("3 vertices reached, applied"), "{}", light);
}

#[test]
fn a_convex_volume() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Wedge");
    let screen = run.screen();
    assert!(screen.contains("1 face, 3 edges"), "{}", screen);
    assert!(screen.contains("3 vertices, normal (0.000, 0.000, 1.000)"));
    run.press(KeyCode::Tab).find("[0]").press(KeyCode::Right);
    assert!(run.shows("(8.0, 0.0, 0.0)"));
}

#[test]
fn a_vert_mesh() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Flag");
    let screen = run.screen();
    assert!(
        screen.contains("40 vertices, 12 frames, 1 sequence"),
        "{}",
        screen
    );
    run.press(KeyCode::Tab).press(KeyCode::Char(']'));
    assert!(run.shows("12 frames, 24 fps, 0.50 s"));
}

#[test]
fn a_terrain_sector() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("TerrainSector3");
    let screen = run.screen();
    assert!(screen.contains("16 × 16 quads, 1 light"), "{}", screen);
    assert!(screen.contains("(32, 16)"));
    run.press(KeyCode::Tab).find("Lights").press(KeyCode::Right);
    assert!(run.shows("12 vertices reached"));
}

#[test]
fn tabs_stay_as_they_were_left() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Crate")
        .press(KeyCode::Tab)
        .press(KeyCode::Char(']'));
    assert!(run.shows("10 triangles  Material'Engine.Walls.Brick'"));
    // Another object, then the static mesh again: still its sections.
    run.press(KeyCode::BackTab).find("Lamp").find("Crate");
    assert!(run.shows("10 triangles  Material'Engine.Walls.Brick'"));
    // A package's tab, from one package to the next.
    run.find("Engine")
        .press(KeyCode::Tab)
        .press(KeyCode::Char(']'));
    assert!(run.shows("name") && run.shows("flags"));
    run.press(KeyCode::Tab)
        .press(KeyCode::Up)
        .press(KeyCode::Enter);
    let screen = run.screen();
    assert!(screen.contains("Package'Core'"), "{}", screen);
    assert!(screen.contains("#      name"), "{}", screen);
    // Each tab of the screen keeps its own: a class's tabs in Classes.
    run.press(KeyCode::Char('2')).find("Light");
    assert!(run.shows("showing editable properties"));
}

#[test]
fn a_native_class_s_properties() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Crate")
        .press(KeyCode::Tab)
        .press(KeyCode::Char(']'))
        .press(KeyCode::Char(']'))
        .press(KeyCode::Char(']'));
    let screen = run.screen();
    assert!(
        screen.contains("class Engine.StaticMesh (declared in C++)"),
        "{}",
        screen
    );
    // Its declarations from C++, its defaults from its constructor, and
    // its tags on top.
    let row = |screen: &str, name: &str| {
        screen
            .lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("{} in {}", name, screen))
            .to_string()
    };
    let box_collision = row(&screen, "UseSimpleBoxColl");
    assert!(
        box_collision.contains("True") && box_collision.contains("default"),
        "{}",
        box_collision
    );
    let materials = row(&screen, "Materials");
    assert!(
        materials.contains("(2 elements)") && materials.contains("own"),
        "{}",
        materials
    );
    // The tag nothing declares, under its own heading, and why.
    assert!(screen.contains("(stored, not read)"), "{}", screen);
    let stray = row(&screen, "Stray");
    assert!(stray.contains('5') && stray.contains("own"), "{}", stray);
    run.find("Stray");
    assert!(run.shows("its class declares no such property"));
    run.find("Materials");
    assert!(run.shows("declared by Engine.StaticMesh"));
}

#[test]
fn an_object_whose_class_is_nowhere() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Puzzle");
    let screen = run.screen();
    assert!(
        screen.contains("its class, Engine.Mystery, can't be found"),
        "{}",
        screen
    );
    assert!(screen.contains("(stored, not read)"), "{}", screen);
    let size = screen.lines().find(|l| l.contains("Size")).unwrap();
    assert!(size.contains('3') && size.contains("own"), "{}", size);
}

#[test]
fn a_functions_code() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Tick");
    let screen = run.screen();
    assert!(screen.contains("Function'Script.S.Tick'"), "{}", screen);
    assert!(screen.contains("5 statements"), "{}", screen);
    // Folded, a statement shows its operands on its line; natives by name.
    assert!(
        screen.contains("Let (LocalVariable L, Native 150 Script.S"),
        "{}",
        screen
    );
    assert!(screen.contains("0013  L1:"), "{}", screen);
    // In colour: labels and where jumps go, control flow, calls,
    // variables, constants, and the rest dimmed.
    let all = |colour: Color, n: usize| vec![colour; n];
    assert_eq!(run.colours("L1:"), all(Color::Yellow, 3));
    assert_eq!(run.colours("JumpIfNot"), all(Color::Magenta, 9));
    assert_eq!(run.colours("Native"), all(Color::Blue, 6));
    assert_eq!(run.colours("LocalVariable"), all(Color::Cyan, 13));
    assert_eq!(run.colours("False"), all(Color::Green, 5));
    assert_eq!(run.colours("EndOfScript"), all(Color::DarkGray, 11));
    assert_eq!(run.colours("000A"), all(Color::DarkGray, 4));
    // Open, its operands, by their roles.
    run.press(KeyCode::Tab).press(KeyCode::Right);
    let screen = run.screen();
    assert!(screen.contains("▾ 0000"), "{}", screen);
    assert!(screen.contains("0001  variable"), "{}", screen);
    assert!(screen.contains("0006  value"), "{}", screen);
    assert_eq!(run.colours("value"), vec![Color::DarkGray; 5]);
    assert_eq!(
        run.colours("Script.S.Less_IntInt"),
        vec![Color::LightBlue; 20]
    );
    assert!(
        screen.contains("Native 150 Script.S.Less_IntInt [<]"),
        "{}",
        screen
    );
    // A local: Enter goes to it.
    run.press(KeyCode::Down);
    assert!(run.shows("Enter: go to Script.S.Tick.L"));
    // A jump: Enter goes to where it jumps.
    run.find("JumpIfNot");
    assert!(run.shows("Enter: jump to 0013"));
    run.press(KeyCode::Enter).press(KeyCode::Right);
    assert!(run.shows("0016  condition"), "{}", run.screen());
    // What it declares, with where its source is.
    run.press(KeyCode::Char(']'));
    let screen = run.screen();
    assert!(screen.contains("FunctionFlags"), "{}", screen);
    assert!(screen.contains("Line"), "{}", screen);
    // The local, followed from the code.
    run.press(KeyCode::Char('['))
        .press(KeyCode::Home)
        .press(KeyCode::Down)
        .press(KeyCode::Enter);
    assert!(
        run.shows("IntProperty'Script.S.Tick.L'"),
        "{}",
        run.screen()
    );
}

#[test]
fn a_states_code() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Idle");
    let screen = run.screen();
    assert!(screen.contains("State'Script.S.Idle'"), "{}", screen);
    assert!(screen.contains("0000  Begin:"), "{}", screen);
    assert!(screen.contains("LabelTable Begin"), "{}", screen);
}

#[test]
fn maximizing_the_details() {
    let mut run = Run::new();
    run.press(KeyCode::Down)
        .press(KeyCode::Down)
        .press(KeyCode::Enter)
        .find("Lamp");
    // Not from the tree.
    run.press(KeyCode::Char('z'));
    assert!(run.shows("only the details can be maximized"));
    assert!(!run.app.maximized);
    // From the details: they fill the screen, without the other panes.
    run.press(KeyCode::Tab);
    assert!(run.shows("z maximize"));
    run.press(KeyCode::Char('z'));
    let screen = run.screen();
    assert!(run.app.maximized);
    assert!(screen.contains("Light'Engine.Lamp'"), "{}", screen);
    assert!(!screen.contains("Packages ─"), "{}", screen);
    assert!(!screen.contains("Engine (23 objects)"), "{}", screen);
    assert!(screen.contains("z restore"), "{}", screen);
    let top = screen.lines().nth(1).unwrap();
    assert!(top.starts_with("┏ Light'Engine.Lamp'"), "{}", top);
    // Keys still work in them.
    run.press(KeyCode::Char('t'));
    assert!(run.shows("Begin Object Class=Light Name=Lamp"));
    run.press(KeyCode::Char('t'));
    // Following a reference, and going back: still maximized, showing
    // what it refers to.
    run.find("Skin").press(KeyCode::Enter);
    let screen = run.screen();
    assert!(run.app.maximized);
    assert!(
        screen
            .lines()
            .nth(1)
            .unwrap()
            .starts_with("┏ Material'Engine.Walls.Brick'"),
        "{}",
        screen
    );
    run.press(KeyCode::Backspace);
    let screen = run.screen();
    assert!(run.app.maximized);
    assert!(
        screen
            .lines()
            .nth(1)
            .unwrap()
            .starts_with("┏ Light'Engine.Lamp'"),
        "{}",
        screen
    );
    // z again restores them.
    run.press(KeyCode::Char('z'));
    assert!(!run.app.maximized);
    assert!(run.shows("Engine (23 objects)"));
    // Once the details lose the focus, they're restored, and stay so when
    // they have it again.
    run.press(KeyCode::Char('z')).press(KeyCode::Tab);
    assert!(!run.app.maximized);
    assert!(run.shows("Engine (23 objects)"));
    run.press(KeyCode::BackTab);
    assert!(run.shows("Engine (23 objects)"));
    // And in the Classes tab.
    run.press(KeyCode::Char('2'))
        .find("Light")
        .press(KeyCode::Tab)
        .press(KeyCode::Char('z'));
    let screen = run.screen();
    assert!(!screen.contains("Classes (5)"), "{}", screen);
    assert!(screen.contains("Class'Engine.Light'"), "{}", screen);
}

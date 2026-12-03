//! Native data shown as tabs in the details pane: a skeletal mesh's
//! summary, skeleton and attachment tags; an animation's summary, sequences
//! and bones; a model's (BSP's) summary; Karma properties' mass and
//! shapes; a static mesh's summary, sections and collision; a static mesh
//! instance's lighting; a convex volume's faces; a vertex-animated mesh's
//! summary and sequences; and their properties.

use std::collections::HashSet;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Tabs};
use usagi_runtime::usagi_pkg::{
    AnimSeq, ConvexVolume, KMeshProps, MeshAnimation, MeshBone, Model, ObjectRef, Package, Quat,
    Scope, SkeletalMesh, StaticMesh, StaticMeshInstance, TerrainSector, VertMesh,
};

use crate::data::Data;
use crate::details::{Action, Details};
use crate::fold::{Build, FoldList, Row};
use crate::model::Filter;
use crate::polys::{direction, position};
use crate::ui::{DIM, HEADING, SELECTED};

/// A tab of a [`Tabbed`] view.
enum Tab {
    List(FoldList),
    /// The object's properties, as any object's.
    Properties(Box<Details>),
}

/// Native data shown as tabs, the last of which is the object's
/// properties.
pub struct Tabbed {
    title: String,
    about: String,
    tabs: Vec<(&'static str, Tab)>,
    tab: usize,
    /// What kind of object it shows (its class), for remembering its tab.
    pub kind: String,
}

impl Tabbed {
    pub fn key(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Char(']') => self.tab = (self.tab + 1) % self.tabs.len(),
            KeyCode::Char('[') => self.tab = (self.tab + self.tabs.len() - 1) % self.tabs.len(),
            _ => {
                return match &mut self.tabs[self.tab].1 {
                    Tab::List(list) => list.key(key),
                    Tab::Properties(details) => details.key(key),
                };
            }
        }
        Action::None
    }

    pub fn find(&mut self, query: &str, here: bool) -> bool {
        match &mut self.tabs[self.tab].1 {
            Tab::List(list) => list.find(query, here),
            Tab::Properties(details) => details.find(query, here),
        }
    }

    /// The tab showing.
    pub fn tab(&self) -> usize {
        self.tab
    }

    /// Shows a tab, or the last if there aren't that many.
    pub fn set_tab(&mut self, tab: usize) {
        self.tab = tab.min(self.tabs.len() - 1);
    }

    /// Which properties its properties tab shows.
    pub fn property_filter(&self) -> Option<Filter> {
        self.tabs.iter().find_map(|(_, tab)| match tab {
            Tab::Properties(details) => details.property_filter(),
            Tab::List(_) => None,
        })
    }

    pub fn hints(&self) -> &'static str {
        match &self.tabs[self.tab].1 {
            Tab::List(_) => "[ ] tab  ←→ fold  Enter follow  / find",
            Tab::Properties(details) => details.hints(),
        }
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let [header, tabs, body] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(self.title.clone(), HEADING),
                Line::styled(self.about.clone(), DIM),
            ]),
            header,
        );
        let titles: Vec<&str> = self.tabs.iter().map(|(title, _)| *title).collect();
        frame.render_widget(
            Tabs::new(titles).select(self.tab).highlight_style(SELECTED),
            tabs,
        );
        match &mut self.tabs[self.tab].1 {
            Tab::List(list) => list.draw(frame, body),
            Tab::Properties(details) => details.draw(frame, body),
        }
    }
}

/// Reads an object's native data as a `T`.
fn read<T: usagi_runtime::usagi_pkg::archive::Serialize>(scope: &Scope) -> Result<T, String> {
    let package = &scope.package;
    let start = package
        .native_start(scope.export)
        .map_err(|e| e.to_string())?;
    package
        .read_native::<T>(scope.export, start)
        .map(|(value, _)| value)
        .map_err(|e| e.to_string())
}

/// A name in a package's name table.
fn name(package: &Package, name: usagi_runtime::usagi_pkg::archive::NameRef) -> String {
    package.name(name.0 as usize).to_string()
}

/// A row for a reference to an object: Enter goes to it.
fn reference(package: &Package, depth: usize, label: &str, object: ObjectRef) -> Row {
    Row::new(depth, label, package.reference(object)).refers(package.full_path(object))
}

fn quat(q: Quat) -> String {
    format!("({:.3}, {:.3}, {:.3}, {:.3})", q.x, q.y, q.z, q.w)
}

/// How many of something, with its noun in the singular or the plural.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", n, if n == 1 { one } else { many })
}

/// A skeletal mesh's details: Summary, Skeleton, Tags and Properties.
pub fn skeletal_mesh(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let mesh: SkeletalMesh = read(scope)?;
    let package = Arc::clone(&scope.package);
    let mesh = Arc::new(mesh);
    let about = format!(
        "{}, {}, {}",
        count(mesh.ref_skeleton.len(), "bone", "bones"),
        count(vertices(&mesh), "vertex", "vertices"),
        count(mesh.lod_models.len(), "LOD", "LODs"),
    );
    let summary: Build = {
        let (package, mesh) = (Arc::clone(&package), Arc::clone(&mesh));
        Box::new(move |open| mesh_summary(&package, &mesh, open))
    };
    let skeleton: Build = {
        let (package, mesh) = (Arc::clone(&package), Arc::clone(&mesh));
        Box::new(move |open| skeleton_rows(&package, &mesh.ref_skeleton, open))
    };
    let tags: Build = {
        let (package, mesh) = (Arc::clone(&package), Arc::clone(&mesh));
        Box::new(move |_| {
            let rows: Vec<Row> = mesh
                .tag_aliases
                .iter()
                .zip(&mesh.tag_names)
                .map(|(alias, bone)| {
                    Row::new(
                        0,
                        name(&package, *alias),
                        format!("→ {}", name(&package, *bone)),
                    )
                })
                .collect();
            if rows.is_empty() {
                vec![Row::new(0, "(none)", "")]
            } else {
                rows
            }
        })
    };
    Ok(Tabbed {
        title: package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            ("Summary", Tab::List(FoldList::new(summary, []))),
            (
                "Skeleton",
                Tab::List(FoldList::new(skeleton, ["b0".to_string()]).with_name_width(32)),
            ),
            (
                "Tags",
                Tab::List(FoldList::new(tags, []).with_name_width(24)),
            ),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// How many vertices a mesh has: its raw vertices, as imported; or its
/// first LOD's points, or its points, if it has none (`Points` is empty in
/// meshes as shipped).
fn vertices(mesh: &SkeletalMesh) -> usize {
    let raw = mesh.raw_verts.items.len();
    let lod = mesh.lod_models.first().map_or(0, |m| m.points.items.len());
    [raw, lod, mesh.points.len()]
        .into_iter()
        .find(|&n| n > 0)
        .unwrap_or(0)
}

fn mesh_summary(package: &Package, mesh: &SkeletalMesh, open: &HashSet<String>) -> Vec<Row> {
    let lod = &mesh.lod_mesh;
    let primitive = &lod.primitive;
    let mut rows = vec![
        Row::new(
            0,
            "Bones",
            format!(
                "{} (depth {})",
                mesh.ref_skeleton.len(),
                mesh.skeletal_depth
            ),
        ),
        Row::new(0, "Vertices", vertices(mesh).to_string()),
        Row::new(0, "Faces", mesh.raw_faces.items.len().to_string()),
        Row::new(0, "Wedges", mesh.raw_wedges.items.len().to_string()),
        Row::new(0, "LODs", mesh.lod_models.len().to_string()).folding("lods"),
    ];
    if open.contains("lods") {
        for (i, model) in mesh.lod_models.iter().enumerate() {
            rows.push(Row::new(
                1,
                format!("[{}]", i),
                format!(
                    "{}, {}, display factor {}",
                    count(model.faces.items.len(), "face", "faces"),
                    count(model.points.items.len(), "point", "points"),
                    model.display_factor
                ),
            ));
        }
    }
    rows.push(Row::new(0, "Materials", lod.materials.len().to_string()).folding("materials"));
    if open.contains("materials") {
        for (i, material) in lod.materials.iter().enumerate() {
            rows.push(reference(package, 1, &format!("[{}]", i), *material));
        }
    }
    let bounds = &primitive.bounding_box;
    rows.push(Row::new(
        0,
        "Bounds",
        format!("{} – {}", position(bounds.min), position(bounds.max)),
    ));
    let sphere = &primitive.bounding_sphere;
    rows.push(Row::new(
        0,
        "Sphere",
        match sphere.radius {
            Some(radius) => format!("{} radius {:.1}", position(sphere.center), radius),
            None => position(sphere.center),
        },
    ));
    rows.push(Row::new(0, "Scale", direction(lod.scale)));
    rows.push(Row::new(0, "Origin", position(lod.origin)));
    let r = lod.rot_origin;
    rows.push(Row::new(
        0,
        "RotOrigin",
        format!("(Pitch={},Yaw={},Roll={})", r.pitch, r.yaw, r.roll),
    ));
    rows.push(reference(package, 0, "DefaultAnim", mesh.default_anim));
    if mesh.default_ref_mesh != ObjectRef::Null {
        rows.push(reference(
            package,
            0,
            "DefaultRefMesh",
            mesh.default_ref_mesh,
        ));
    }
    if let Some(collision) = &mesh.collision {
        let shapes = collision.spheres.len() + collision.boxes.len();
        rows.push(Row::new(0, "Collision", count(shapes, "shape", "shapes")).folding("collision"));
        if open.contains("collision") {
            for sphere in &collision.spheres {
                rows.push(Row::new(
                    1,
                    name(package, sphere.bone),
                    format!(
                        "sphere radius {:.1} at {}",
                        sphere.size,
                        position(sphere.offset)
                    ),
                ));
            }
            for shape in &collision.boxes {
                rows.push(Row::new(
                    1,
                    name(package, shape.bone),
                    format!("box {} at {}", position(shape.size), position(shape.offset)),
                ));
            }
            if let Some(static_mesh) = collision.static_mesh {
                rows.push(reference(package, 1, "StaticMesh", static_mesh));
            }
            rows.push(reference(
                package,
                1,
                "KPhysicsProps",
                collision.k_physics_props,
            ));
        }
    }
    rows
}

/// The skeleton, each bone under its parent; an open bone shows its
/// reference position before its children.
fn skeleton_rows(package: &Package, bones: &[MeshBone], open: &HashSet<String>) -> Vec<Row> {
    let tree: Vec<(String, i32)> = bones
        .iter()
        .map(|b| (name(package, b.name), b.parent))
        .collect();
    bone_tree(&tree, open, |i, depth| {
        let pos = &bones[i].position;
        vec![
            Row::new(depth, "Position", position(pos.position)),
            Row::new(depth, "Orientation", quat(pos.orientation)),
            Row::new(depth, "Length", format!("{:.1}", pos.length)),
        ]
    })
}

/// Bones (each a name and its parent's index; a root's is its own) as a
/// tree, each under its parent, in order. An open bone shows `details`
/// (given its index and the depth to show them at) before its children; a
/// bone folds if it has either.
fn bone_tree(
    bones: &[(String, i32)],
    open: &HashSet<String>,
    details: impl Fn(usize, usize) -> Vec<Row>,
) -> Vec<Row> {
    let parent_of = |i: usize| -> Option<usize> {
        let parent = usize::try_from(bones[i].1).ok()?;
        (parent != i && parent < bones.len()).then_some(parent)
    };
    let children = |i: usize| -> Vec<usize> {
        (0..bones.len())
            .filter(|&c| parent_of(c) == Some(i))
            .collect()
    };
    let roots: Vec<usize> = (0..bones.len())
        .filter(|&i| parent_of(i).is_none())
        .collect();
    let mut rows = Vec::new();
    // Depth first, children in order; a loop in the parents can't recur,
    // since a bone is visited once.
    let mut visited = vec![false; bones.len()];
    let mut stack: Vec<(usize, usize)> = roots.iter().rev().map(|&r| (r, 0)).collect();
    while let Some((i, depth)) = stack.pop() {
        if std::mem::replace(&mut visited[i], true) {
            continue;
        }
        let id = format!("b{}", i);
        let kids = children(i);
        let details = details(i, depth + 1);
        let value = if kids.is_empty() {
            String::new()
        } else {
            format!("({})", count(kids.len(), "child", "children"))
        };
        let mut row = Row::new(depth, bones[i].0.clone(), value);
        if !kids.is_empty() || !details.is_empty() {
            row = row.folding(id.clone());
        }
        rows.push(row);
        if !open.contains(&id) {
            continue;
        }
        rows.extend(details);
        stack.extend(kids.iter().rev().map(|&c| (c, depth + 1)));
    }
    rows
}

/// An animation's details: Summary, Sequences, Bones and Properties.
pub fn mesh_animation(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let animation: MeshAnimation = read(scope)?;
    let package = Arc::clone(&scope.package);
    let animation = Arc::new(animation);
    let frames: i64 = animation
        .sequences
        .iter()
        .map(|s| i64::from(s.num_frames))
        .sum();
    let about = format!(
        "{}, {}, {} frames",
        count(animation.sequences.len(), "sequence", "sequences"),
        count(animation.ref_bones.len(), "bone", "bones"),
        frames
    );
    let summary: Build = {
        let animation = Arc::clone(&animation);
        Box::new(move |_| {
            // Each key: a quaternion (16 bytes), a position (12) and a time
            // (4), as stored.
            let (mut quats, mut positions, mut times) = (0usize, 0usize, 0usize);
            for chunk in &animation.moves {
                for track in chunk.anim_tracks.iter().chain([&chunk.root_track]) {
                    quats += track.key_quat.len();
                    positions += track.key_pos.len();
                    times += track.key_time.len();
                }
            }
            let bytes = quats * 16 + positions * 12 + times * 4;
            vec![
                Row::new(0, "Sequences", animation.sequences.len().to_string()),
                Row::new(0, "Bones", animation.ref_bones.len().to_string()),
                Row::new(0, "Frames", frames.to_string()),
                Row::new(
                    0,
                    "Keys",
                    format!(
                        "{} rotations, {} positions, {} times ({:.1} KB)",
                        quats,
                        positions,
                        times,
                        bytes as f64 / 1024.0
                    ),
                ),
                Row::new(0, "Version", animation.internal_version.to_string()),
            ]
        })
    };
    let sequences: Build = {
        let (package, animation) = (Arc::clone(&package), Arc::clone(&animation));
        Box::new(move |open| sequence_rows(&package, &animation.sequences, open))
    };
    let bones: Build = {
        let (package, animation) = (Arc::clone(&package), Arc::clone(&animation));
        Box::new(move |open| {
            let tree: Vec<(String, i32)> = animation
                .ref_bones
                .iter()
                .map(|b| (name(&package, b.name), b.parent))
                .collect();
            bone_tree(&tree, open, |_, _| Vec::new())
        })
    };
    Ok(Tabbed {
        title: package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            ("Summary", Tab::List(FoldList::new(summary, []))),
            (
                "Sequences",
                Tab::List(FoldList::new(sequences, []).with_name_width(28)),
            ),
            (
                "Bones",
                Tab::List(FoldList::new(bones, ["b0".to_string()]).with_name_width(32)),
            ),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// The sequences, in stored order; an open one shows its fields and its
/// notifies.
fn sequence_rows(package: &Package, sequences: &[AnimSeq], open: &HashSet<String>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (i, sequence) in sequences.iter().enumerate() {
        let id = format!("s{}", i);
        let length = if sequence.rate > 0.0 {
            sequence.num_frames as f32 / sequence.rate
        } else {
            0.0
        };
        rows.push(
            Row::new(
                0,
                name(package, sequence.name),
                format!(
                    "{}, {} fps, {:.2} s",
                    count(sequence.num_frames.max(0) as usize, "frame", "frames"),
                    sequence.rate,
                    length
                ),
            )
            .folding(id.clone()),
        );
        if !open.contains(&id) {
            continue;
        }
        rows.push(Row::new(1, "StartFrame", sequence.start_frame.to_string()));
        let groups: Vec<String> = sequence.groups.iter().map(|g| name(package, *g)).collect();
        rows.push(Row::new(
            1,
            "Groups",
            if groups.is_empty() {
                "none".to_string()
            } else {
                groups.join(", ")
            },
        ));
        let notifies = format!("n{}", i);
        let mut row = Row::new(1, "Notifies", sequence.notifies.len().to_string());
        if !sequence.notifies.is_empty() {
            row = row.folding(notifies.clone());
        }
        rows.push(row);
        if open.contains(&notifies) {
            for notify in &sequence.notifies {
                // The time is a fraction of the sequence.
                let label = format!("frame {:.1}", notify.time * sequence.num_frames as f32);
                rows.push(match notify.object {
                    Some(object) if object != ObjectRef::Null => {
                        reference(package, 2, &label, object)
                    }
                    _ => Row::new(2, label, name(package, notify.function)),
                });
            }
        }
    }
    rows
}

/// A model's (a brush's or a level's BSP) details: Summary and Properties.
pub fn model(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let model: Model = read(scope)?;
    let package = Arc::clone(&scope.package);
    let about = format!(
        "{}, {}, {}",
        count(model.nodes.len(), "node", "nodes"),
        count(model.surfs.len(), "surface", "surfaces"),
        count(model.zones.len(), "zone", "zones"),
    );
    let summary: Build = Box::new(move |_| {
        let number = |label: &str, n: usize| Row::new(0, label, n.to_string());
        let yes = |b: u32| if b != 0 { "yes" } else { "no" }.to_string();
        let primitive = &model.primitive;
        let bounds = &primitive.bounding_box;
        let sphere = &primitive.bounding_sphere;
        vec![
            number("Nodes", model.nodes.len()),
            number("Surfaces", model.surfs.len()),
            number("Vertices", model.verts.len()),
            number("Points", model.points.len()),
            number("Vectors", model.vectors.len()),
            number("SharedSides", model.num_shared_sides.max(0) as usize),
            number("Zones", model.zones.len()),
            number("Leaves", model.leaves.len()),
            number("LeafHulls", model.leaf_hulls.len()),
            number("Bounds", model.bounds.len()),
            number("Lights", model.lights.len()),
            number("Sections", model.sections.len()),
            number("LightMaps", model.light_maps.len()),
            number("LightMapTextures", model.light_map_textures.len()),
            Row::new(
                0,
                "BoundingBox",
                format!("{} – {}", position(bounds.min), position(bounds.max)),
            ),
            Row::new(
                0,
                "BoundingSphere",
                match sphere.radius {
                    Some(radius) => format!("{} radius {:.1}", position(sphere.center), radius),
                    None => position(sphere.center),
                },
            ),
            Row::new(0, "RootOutside", yes(model.root_outside)),
            Row::new(0, "Linked", yes(model.linked)),
            reference(&package, 0, "Polys", model.polys),
        ]
    });
    Ok(Tabbed {
        title: scope.package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            (
                "Summary",
                Tab::List(FoldList::new(summary, []).with_name_width(20)),
            ),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// Karma physics properties' details: Summary (mass), Shapes and
/// Properties.
pub fn karma(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let props: KMeshProps = read(scope)?;
    let props = Arc::new(props);
    let geometry = &props.geometry;
    let convex = geometry.convex.as_deref().unwrap_or_default();
    let shapes =
        geometry.spheres.len() + geometry.boxes.len() + geometry.cylinders.len() + convex.len();
    let about = count(shapes, "shape", "shapes");
    let summary: Build = {
        let props = Arc::clone(&props);
        Box::new(move |_| {
            let t = props.inertia_tensor;
            let row = |a: f32, b: f32, c: f32| format!("({:.3}, {:.3}, {:.3})", a, b, c);
            let geometry = &props.geometry;
            let convex = geometry.convex.as_deref().unwrap_or_default();
            let vertices: usize = convex.iter().map(|c| c.vertices.len()).sum();
            vec![
                // The tensor is symmetric: its upper half is stored.
                Row::new(0, "Inertia X", row(t[0], t[1], t[2])),
                Row::new(0, "Inertia Y", row(t[1], t[3], t[4])),
                Row::new(0, "Inertia Z", row(t[2], t[4], t[5])),
                Row::new(0, "COMOffset", position(props.com_offset)),
                Row::new(0, "Spheres", geometry.spheres.len().to_string()),
                Row::new(0, "Boxes", geometry.boxes.len().to_string()),
                Row::new(0, "Cylinders", geometry.cylinders.len().to_string()),
                Row::new(
                    0,
                    "Convex hulls",
                    format!(
                        "{} ({})",
                        convex.len(),
                        count(vertices, "vertex", "vertices")
                    ),
                ),
            ]
        })
    };
    let shape_rows: Build = {
        let props = Arc::clone(&props);
        Box::new(move |open| {
            let geometry = &props.geometry;
            let mut rows = Vec::new();
            for (i, s) in geometry.spheres.iter().enumerate() {
                rows.push(Row::new(
                    0,
                    format!("Sphere [{}]", i),
                    format!(
                        "radius {:.1} at {}",
                        s.radius,
                        position(s.transform.origin())
                    ),
                ));
            }
            for (i, b) in geometry.boxes.iter().enumerate() {
                rows.push(Row::new(
                    0,
                    format!("Box [{}]", i),
                    format!(
                        "{:.1} × {:.1} × {:.1} at {}",
                        b.x,
                        b.y,
                        b.z,
                        position(b.transform.origin())
                    ),
                ));
            }
            for (i, c) in geometry.cylinders.iter().enumerate() {
                rows.push(Row::new(
                    0,
                    format!("Cylinder [{}]", i),
                    format!(
                        "radius {:.1}, height {:.1} at {}",
                        c.radius,
                        c.height,
                        position(c.transform.origin())
                    ),
                ));
            }
            for (i, c) in geometry.convex.iter().flatten().enumerate() {
                let id = format!("c{}", i);
                rows.push(
                    Row::new(
                        0,
                        format!("Convex [{}]", i),
                        format!(
                            "{} at {}",
                            count(c.vertices.len(), "vertex", "vertices"),
                            position(c.transform.origin())
                        ),
                    )
                    .folding(id.clone()),
                );
                if open.contains(&id) {
                    for (k, v) in c.vertices.iter().enumerate() {
                        rows.push(Row::new(1, format!("[{}]", k), position(*v)));
                    }
                }
            }
            if rows.is_empty() {
                rows.push(Row::new(0, "(none)", ""));
            }
            rows
        })
    };
    Ok(Tabbed {
        title: scope.package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            ("Summary", Tab::List(FoldList::new(summary, []))),
            ("Shapes", Tab::List(FoldList::new(shape_rows, []))),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// `yes` or `no`.
fn yes(b: bool) -> String {
    if b { "yes" } else { "no" }.to_string()
}

/// A bounding sphere as text: its centre, and its radius if it has one.
fn sphere_text(sphere: &usagi_runtime::usagi_pkg::Sphere) -> String {
    match sphere.radius {
        Some(radius) => format!("{} radius {:.1}", position(sphere.center), radius),
        None => position(sphere.center),
    }
}

/// A static mesh's material, as its section shows it: the material's
/// reference and path, and whether the section collides.
#[derive(Debug, Clone, Default)]
struct SectionMaterial {
    reference: Option<(String, Option<String>)>,
    collides: Option<bool>,
}

/// A static mesh's materials, by section, from its `Materials`: an array
/// of structs, each with a `Material` and `EnableCollision`, read by their
/// declarations (made in C++, by `UStaticMesh::StaticConstructor`). A
/// member that isn't stored is zero: no material, and no collision.
fn static_mesh_materials(data: &Data, scope: &Scope) -> Vec<SectionMaterial> {
    use usagi_runtime::usagi_pkg::{Reading, Value};
    let package = &scope.package;
    let Ok(tags) = data.packages().properties(package, scope.export) else {
        return Vec::new();
    };
    let Some(materials) = tags
        .flatten()
        .find(|t| t.reading == Reading::Declared && t.name.eq_ignore_ascii_case("Materials"))
    else {
        return Vec::new();
    };
    let Value::List(elements) = materials.value else {
        return Vec::new();
    };
    elements
        .iter()
        .map(|element| {
            let members: &[_] = match element {
                Value::Struct(members) => members,
                _ => &[],
            };
            let member = |name: &str| {
                members
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(name))
                    .map(|m| &m.value)
            };
            SectionMaterial {
                reference: match member("Material") {
                    Some(Value::Object(object)) if *object != ObjectRef::Null => {
                        Some((package.reference(*object), package.full_path(*object)))
                    }
                    _ => None,
                },
                collides: Some(matches!(member("EnableCollision"), Some(Value::Bool(true)))),
            }
        })
        .collect()
}

/// A static mesh's details: Summary, Sections, Collision and Properties.
pub fn static_mesh(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let mesh: StaticMesh = read(scope)?;
    let package = Arc::clone(&scope.package);
    let mesh = Arc::new(mesh);
    let materials = Arc::new(static_mesh_materials(data, scope));
    let triangles: usize = mesh
        .sections
        .iter()
        .map(|s| usize::from(s.num_triangles))
        .sum();
    let about = format!(
        "{}, {}, {}",
        count(mesh.vertex_stream.vertices.len(), "vertex", "vertices"),
        count(triangles, "triangle", "triangles"),
        count(mesh.sections.len(), "section", "sections"),
    );
    let summary: Build = {
        let mesh = Arc::clone(&mesh);
        Box::new(move |_| {
            let bounds = &mesh.bounding_box;
            let mut rows = vec![
                Row::new(0, "Vertices", mesh.vertex_stream.vertices.len().to_string()),
                Row::new(0, "Triangles", triangles.to_string()),
                Row::new(0, "Sections", mesh.sections.len().to_string()),
                Row::new(0, "UV channels", mesh.uv_streams.len().to_string()),
                Row::new(
                    0,
                    "Vertex colours",
                    yes(!mesh.color_stream.colors.is_empty()),
                ),
                Row::new(0, "Vertex alpha", yes(!mesh.alpha_stream.colors.is_empty())),
                Row::new(
                    0,
                    "Raw triangles",
                    mesh.raw_triangles.items.len().to_string(),
                ),
                Row::new(
                    0,
                    "BoundingBox",
                    format!("{} – {}", position(bounds.min), position(bounds.max)),
                ),
                Row::new(
                    0,
                    "BoundingSphere",
                    sphere_text(&mesh.primitive.bounding_sphere),
                ),
            ];
            if let Some(threshold) = mesh.smoothing_threshold {
                rows.push(Row::new(0, "Smoothing", format!("threshold {}", threshold)));
            }
            if let Some(angles) = &mesh.max_smoothing_angles {
                let angles: Vec<String> = angles.iter().map(|a| a.to_string()).collect();
                rows.push(Row::new(
                    0,
                    "Smoothing angles",
                    if angles.is_empty() {
                        "none".to_string()
                    } else {
                        angles.join(", ")
                    },
                ));
            }
            rows.push(Row::new(0, "Version", mesh.internal_version.to_string()));
            rows
        })
    };
    let sections: Build = {
        let mesh = Arc::clone(&mesh);
        Box::new(move |open| {
            let mut rows = Vec::new();
            for (i, section) in mesh.sections.iter().enumerate() {
                let id = format!("s{}", i);
                let material = materials.get(i).cloned().unwrap_or_default();
                let (text, path) = material
                    .reference
                    .unwrap_or_else(|| ("None".to_string(), None));
                rows.push(
                    Row::new(
                        0,
                        format!("[{}]", i),
                        format!(
                            "{}  {}",
                            count(usize::from(section.num_triangles), "triangle", "triangles"),
                            text
                        ),
                    )
                    .folding(id.clone()),
                );
                if !open.contains(&id) {
                    continue;
                }
                rows.push(Row::new(1, "Material", text).refers(path));
                rows.push(Row::new(1, "Triangles", section.num_triangles.to_string()));
                rows.push(Row::new(
                    1,
                    "Primitives",
                    section.num_primitives.to_string(),
                ));
                rows.push(Row::new(1, "FirstIndex", section.first_index.to_string()));
                // An empty section's are `INDEX_NONE`, as a `WORD`.
                let range = if section.min_vertex_index == u16::MAX {
                    "none".to_string()
                } else {
                    format!(
                        "{} – {}",
                        section.min_vertex_index, section.max_vertex_index
                    )
                };
                rows.push(Row::new(1, "Vertices", range));
                rows.push(Row::new(1, "Strip", yes(section.is_strip != 0)));
                if let Some(collides) = material.collides {
                    rows.push(Row::new(1, "EnableCollision", yes(collides)));
                }
            }
            if rows.is_empty() {
                rows.push(Row::new(0, "(none)", ""));
            }
            rows
        })
    };
    let collision: Build = {
        let (package, mesh) = (Arc::clone(&package), Arc::clone(&mesh));
        Box::new(move |_| {
            let leaves = mesh
                .kdop_tree
                .nodes
                .iter()
                .filter(|n| n.is_leaf != 0)
                .count();
            vec![
                reference(&package, 0, "CollisionModel", mesh.collision_model),
                Row::new(
                    0,
                    "kDOP tree",
                    format!(
                        "{} ({} leaves), {}",
                        count(mesh.kdop_tree.nodes.len(), "node", "nodes"),
                        leaves,
                        count(mesh.kdop_tree.triangles.len(), "triangle", "triangles")
                    ),
                ),
                reference(&package, 0, "KPhysicsProps", mesh.k_physics_props),
            ]
        })
    };
    Ok(Tabbed {
        title: package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            ("Summary", Tab::List(FoldList::new(summary, []))),
            (
                "Sections",
                Tab::List(FoldList::new(sections, []).with_name_width(22)),
            ),
            ("Collision", Tab::List(FoldList::new(collision, []))),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// A static mesh instance's details: Summary (its baked colours and the
/// lights on it) and Properties.
pub fn static_mesh_instance(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let instance: StaticMeshInstance = read(scope)?;
    let package = Arc::clone(&scope.package);
    let about = format!(
        "{}, {}",
        count(instance.color_stream.colors.len(), "colour", "colours"),
        count(instance.lights.len(), "light", "lights"),
    );
    let summary: Build = Box::new(move |open| {
        let mut rows = vec![
            Row::new(0, "Colours", instance.color_stream.colors.len().to_string()),
            Row::new(0, "Revision", instance.color_stream.revision.to_string()),
        ];
        let mut lights = Row::new(0, "Lights", instance.lights.len().to_string());
        if !instance.lights.is_empty() {
            lights = lights.folding("lights");
        }
        rows.push(lights);
        if open.contains("lights") {
            for light in &instance.lights {
                // A vertex the light reaches is a set bit.
                let reached: u32 = light.visibility_bits.iter().map(|b| b.count_ones()).sum();
                let mut row = reference(&package, 1, "", light.light);
                row.name = row.value.clone();
                row.value = format!(
                    "{} reached{}",
                    count(reached as usize, "vertex", "vertices"),
                    if light.applied != 0 { ", applied" } else { "" }
                );
                rows.push(row);
            }
        }
        rows
    });
    Ok(Tabbed {
        title: scope.package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            (
                "Summary",
                Tab::List(FoldList::new(summary, []).with_name_width(40)),
            ),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// A convex volume's details: Summary (its faces) and Properties.
pub fn convex_volume(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let volume: ConvexVolume = read(scope)?;
    let vertices: usize = volume.faces.iter().map(|f| f.vertices.len()).sum();
    let about = format!(
        "{}, {}",
        count(volume.faces.len(), "face", "faces"),
        count(volume.edges.len(), "edge", "edges"),
    );
    let summary: Build = Box::new(move |open| {
        let bounds = &volume.bounding_box;
        let mut rows = vec![
            Row::new(0, "Edges", volume.edges.len().to_string()),
            Row::new(0, "Vertices", vertices.to_string()),
            Row::new(
                0,
                "BoundingBox",
                format!("{} – {}", position(bounds.min), position(bounds.max)),
            ),
            Row::new(0, "Faces", volume.faces.len().to_string()),
        ];
        for (i, face) in volume.faces.iter().enumerate() {
            let id = format!("f{}", i);
            rows.push(
                Row::new(
                    1,
                    format!("[{}]", i),
                    format!(
                        "{}, normal {}",
                        count(face.vertices.len(), "vertex", "vertices"),
                        direction(face.plane.normal)
                    ),
                )
                .folding(id.clone()),
            );
            if open.contains(&id) {
                for (k, vertex) in face.vertices.iter().enumerate() {
                    rows.push(Row::new(2, format!("[{}]", k), position(*vertex)));
                }
            }
        }
        rows
    });
    Ok(Tabbed {
        title: scope.package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            ("Summary", Tab::List(FoldList::new(summary, []))),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// A vertex-animated mesh's details: Summary, Sequences and Properties.
pub fn vert_mesh(data: &Data, scope: &Scope, filter: Filter) -> Result<Tabbed, String> {
    let mesh: VertMesh = read(scope)?;
    let package = Arc::clone(&scope.package);
    let mesh = Arc::new(mesh);
    let about = format!(
        "{}, {}, {}",
        count(mesh.frame_verts.max(0) as usize, "vertex", "vertices"),
        count(mesh.anim_frames.max(0) as usize, "frame", "frames"),
        count(mesh.sequences.len(), "sequence", "sequences"),
    );
    let summary: Build = {
        let (package, mesh) = (Arc::clone(&package), Arc::clone(&mesh));
        Box::new(move |open| {
            let lod = &mesh.lod_mesh;
            let bounds = &lod.primitive.bounding_box;
            let mut rows = vec![
                Row::new(0, "Vertices", mesh.frame_verts.to_string()),
                Row::new(0, "Frames", mesh.anim_frames.to_string()),
                Row::new(0, "Faces", lod.faces.len().to_string()),
                Row::new(0, "Wedges", lod.wedges.len().to_string()),
                Row::new(0, "Sequences", mesh.sequences.len().to_string()),
                Row::new(0, "Materials", lod.materials.len().to_string()).folding("materials"),
            ];
            if open.contains("materials") {
                for (i, material) in lod.materials.iter().enumerate() {
                    rows.push(reference(&package, 1, &format!("[{}]", i), *material));
                }
            }
            rows.push(Row::new(
                0,
                "Bounds",
                format!("{} – {}", position(bounds.min), position(bounds.max)),
            ));
            rows.push(Row::new(
                0,
                "Sphere",
                sphere_text(&lod.primitive.bounding_sphere),
            ));
            rows.push(Row::new(0, "Scale", direction(lod.scale)));
            rows.push(Row::new(0, "Origin", position(lod.origin)));
            rows
        })
    };
    let sequences: Build = {
        let (package, mesh) = (Arc::clone(&package), Arc::clone(&mesh));
        Box::new(move |open| sequence_rows(&package, &mesh.sequences, open))
    };
    Ok(Tabbed {
        title: package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![
            ("Summary", Tab::List(FoldList::new(summary, []))),
            (
                "Sequences",
                Tab::List(FoldList::new(sequences, []).with_name_width(28)),
            ),
            (
                "Properties",
                Tab::Properties(Box::new(Details::properties(data, scope.clone(), filter))),
            ),
        ],
        tab: 0,
        kind: String::new(),
    })
}

/// A terrain sector's details: a summary only (it's lighting and layout the
/// editor works out, not something to edit).
pub fn terrain_sector(scope: &Scope) -> Result<Tabbed, String> {
    let sector: TerrainSector = read(scope)?;
    let package = Arc::clone(&scope.package);
    let about = format!(
        "{} × {} quads, {}",
        sector.quads_x,
        sector.quads_y,
        count(sector.light_infos.len(), "light", "lights")
    );
    let summary: Build = Box::new(move |open| {
        let bounds = sector.bounds.bounding_box();
        let mut rows = vec![
            reference(&package, 0, "TerrainInfo", sector.info),
            Row::new(
                0,
                "Quads",
                format!("{} × {}", sector.quads_x, sector.quads_y),
            ),
            Row::new(
                0,
                "Offset",
                format!("({}, {})", sector.offset_x, sector.offset_y),
            ),
            Row::new(
                0,
                "BoundingBox",
                format!("{} – {}", position(bounds.min), position(bounds.max)),
            ),
        ];
        let mut lights = Row::new(0, "Lights", sector.light_infos.len().to_string());
        if !sector.light_infos.is_empty() {
            lights = lights.folding("lights");
        }
        rows.push(lights);
        if open.contains("lights") {
            for light in &sector.light_infos {
                let reached: u32 = light.visibility_bitmap.iter().map(|b| b.count_ones()).sum();
                let mut row = reference(&package, 1, "", light.light);
                row.name = row.value.clone();
                row.value = format!("{} reached", count(reached as usize, "vertex", "vertices"));
                rows.push(row);
            }
        }
        rows
    });
    Ok(Tabbed {
        title: scope.package.reference(ObjectRef::Export(scope.export)),
        about,
        tabs: vec![(
            "Summary",
            Tab::List(FoldList::new(summary, []).with_name_width(40)),
        )],
        tab: 0,
        kind: String::new(),
    })
}

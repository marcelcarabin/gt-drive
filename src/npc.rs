//! People: pedestrians on the pavements and paths, and cyclists on the bike lanes and road
//! edges. They follow the foot/cycle network (OSM paths) and the sides of the streets, keep to
//! the right, turn at junctions, and live in a ring around the player. Low-poly figures.

use crate::car::{layer_road_top, Car};
use crate::map::RoadKind;
use crate::MapRes;
#[cfg(not(target_arch = "wasm32"))]
use bevy::camera::visibility::VisibilityRange;
use bevy::prelude::*;
use std::collections::HashMap;

const PEDS: usize = 22;
const CYCLISTS: usize = 8;
const KEEP: f32 = 150.0;
const SPAWN_MIN: f32 = 12.0;
const SPAWN_MAX: f32 = 110.0;
const NODE: f32 = 2.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Ped,
    Cyclist,
}

#[derive(Component)]
struct Npc {
    kind: Kind,
    road: usize,
    to: usize,
    dir: i32,
    pos: Vec2,
    heading: f32,
    speed: f32,
    cruise: f32,
    /// Distance walked, for the walking bob.
    phase: f32,
    /// Seconds left lying knocked down, or None while walking.
    down: Option<f32>,
    /// Horizontal direction the car flung this one, used for the fall.
    knock_dir: Vec2,
}

/// The walkable network: each road's polyline, the sideways offset a walker keeps from its
/// centreline (into the pavement/bike lane), and whether it is a footpath.
#[derive(Resource)]
struct Foot {
    roads: Vec<FootRoad>,
    nodes: HashMap<(i32, i32), Vec<(usize, bool)>>,
}

struct FootRoad {
    pts: Vec<Vec2>,
    /// Half the carriageway width; walkers step `edge + margin` to the right of the centre.
    half: f32,
    is_path: bool,
}

#[derive(Resource)]
struct NpcAssets {
    /// A unit cube and a unit sphere, scaled per body part.
    cube: Handle<Mesh>,
    sphere: Handle<Mesh>,
    wheel: Handle<Mesh>,
    shirts: Vec<Handle<StandardMaterial>>,
    trousers: Vec<Handle<StandardMaterial>>,
    skins: Vec<Handle<StandardMaterial>>,
    hairs: Vec<Handle<StandardMaterial>>,
    frame: Handle<StandardMaterial>,
    rng: u32,
}

/// Which jointed limb this is, so the walk cycle can swing it.
#[derive(Component, Clone, Copy)]
enum Limb {
    LegL,
    LegR,
    ArmL,
    ArmR,
}

impl NpcAssets {
    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as f32 / u32::MAX as f32
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (walk, animate).chain());
}

fn cell(p: Vec2) -> (i32, i32) {
    ((p.x / NODE).round() as i32, (p.y / NODE).round() as i32)
}

fn half_width(kind: RoadKind) -> f32 {
    match kind {
        RoadKind::Motorway | RoadKind::Primary => 3.75,
        RoadKind::Secondary => 3.2,
        RoadKind::Tertiary => 3.0,
        RoadKind::Residential => 2.8,
        RoadKind::Service => 2.2,
        RoadKind::Track => 1.5,
        _ => 1.0, // Path, foot/cycleway
    }
}

pub fn setup(mut commands: Commands, map: Res<MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let mut roads = Vec::new();
    for r in &map.0.roads {
        // People use footpaths and the quieter streets; not motorways or rail/tram.
        let ok = matches!(r.kind, RoadKind::Path | RoadKind::Service | RoadKind::Track | RoadKind::Residential | RoadKind::Tertiary | RoadKind::Secondary);
        if ok && r.pts.len() >= 2 {
            roads.push(FootRoad { pts: r.pts.clone(), half: half_width(r.kind), is_path: matches!(r.kind, RoadKind::Path | RoadKind::Track) });
        }
    }
    let mut nodes: HashMap<(i32, i32), Vec<(usize, bool)>> = HashMap::new();
    for (i, fr) in roads.iter().enumerate() {
        nodes.entry(cell(fr.pts[0])).or_default().push((i, false));
        nodes.entry(cell(*fr.pts.last().unwrap())).or_default().push((i, true));
    }

    let mut mat = |r: f32, g: f32, b: f32, rough: f32| mats.add(StandardMaterial { base_color: Color::srgb(r, g, b), perceptual_roughness: rough, ..default() });
    let shirts = [[0.80, 0.26, 0.24], [0.20, 0.34, 0.64], [0.24, 0.50, 0.36], [0.85, 0.78, 0.40], [0.90, 0.90, 0.92], [0.72, 0.46, 0.66], [0.15, 0.16, 0.20], [0.92, 0.52, 0.18]]
        .iter()
        .map(|&[r, g, b]| mat(r, g, b, 0.9))
        .collect();
    let trousers = [[0.16, 0.18, 0.24], [0.30, 0.26, 0.20], [0.12, 0.12, 0.14], [0.40, 0.40, 0.42], [0.22, 0.28, 0.34]]
        .iter()
        .map(|&[r, g, b]| mat(r, g, b, 0.9))
        .collect();
    let skins = [[0.86, 0.66, 0.52], [0.72, 0.52, 0.40], [0.56, 0.38, 0.28], [0.94, 0.78, 0.66]]
        .iter()
        .map(|&[r, g, b]| mat(r, g, b, 0.75))
        .collect();
    let hairs = [[0.08, 0.06, 0.05], [0.30, 0.18, 0.08], [0.55, 0.42, 0.20], [0.52, 0.52, 0.54]]
        .iter()
        .map(|&[r, g, b]| mat(r, g, b, 0.8))
        .collect();
    commands.insert_resource(NpcAssets {
        cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        sphere: meshes.add(Sphere::new(0.5)),
        wheel: meshes.add(Torus { minor_radius: 0.03, major_radius: 0.32 }),
        shirts,
        trousers,
        skins,
        hairs,
        frame: mat(0.1, 0.1, 0.12, 0.4),
        rng: 0x2545_F491,
    });
    commands.insert_resource(Foot { roads, nodes });
}

fn pick_spawn(foot: &Foot, a: &mut NpcAssets, centre: Vec2, kind: Kind) -> Option<Npc> {
    for _ in 0..24 {
        let road = (a.rand() * foot.roads.len() as f32) as usize % foot.roads.len();
        let fr = &foot.roads[road];
        // Cyclists prefer paths; pedestrians anywhere.
        if kind == Kind::Cyclist && !fr.is_path && a.rand() < 0.5 {
            continue;
        }
        let seg = (a.rand() * (fr.pts.len() - 1) as f32) as usize;
        let pos = fr.pts[seg];
        let d = pos.distance(centre);
        if d < SPAWN_MIN || d > SPAWN_MAX {
            continue;
        }
        let forward = a.rand() < 0.5;
        let to = if forward { (seg + 1).min(fr.pts.len() - 1) } else { seg.max(1) - 1 };
        let cruise = match kind {
            Kind::Ped => 1.1 + a.rand() * 0.5,
            Kind::Cyclist => 4.5 + a.rand() * 1.8,
        };
        let v = (fr.pts[to] - pos).normalize_or_zero();
        return Some(Npc { kind, road, to, dir: if forward { 1 } else { -1 }, pos, heading: v.y.atan2(v.x), speed: cruise * 0.5, cruise, phase: 0.0, down: None, knock_dir: Vec2::ZERO });
    }
    None
}

/// Build an articulated low-poly person: head with hair, torso, two jointed arms and legs with
/// shoes. A cyclist is the same body, seated and leaning, over two wheels.
fn spawn_npc(commands: &mut Commands, a: &mut NpcAssets, npc: Npc, ground: f32) {
    let cyclist = npc.kind == Kind::Cyclist;
    let pick = |v: &[Handle<StandardMaterial>], r: f32| v[(r * v.len() as f32) as usize % v.len()].clone();
    let (r1, r2, r3, r4) = (a.rand(), a.rand(), a.rand(), a.rand());
    let shirt = pick(&a.shirts, r1);
    let trouser = pick(&a.trousers, r2);
    let skin = pick(&a.skins, r3);
    let hair = pick(&a.hairs, r4);
    let shoe = a.frame.clone();
    let (cube, sphere, wheel, frame) = (a.cube.clone(), a.sphere.clone(), a.wheel.clone(), a.frame.clone());
    // One scaled, offset cube or sphere part.
    let part = |mesh: &Handle<Mesh>, mat: &Handle<StandardMaterial>, at: Vec3, size: Vec3| (Mesh3d(mesh.clone()), MeshMaterial3d(mat.clone()), Transform { translation: at, scale: size, ..default() });
    // A jointed limb: the joint pivots at `hip`, the mesh hangs `len` below it.
    let hips_y: f32 = if cyclist { 0.70 } else { 0.92 };
    let lean: f32 = if cyclist { 0.9 } else { 0.0 };
    let tf = Transform::from_xyz(npc.pos.x, ground, npc.pos.y).with_rotation(Quat::from_rotation_y(-npc.heading));

    let mut ec = commands.spawn((npc, tf, Visibility::default()));
    // VisibilityRange triggers Bevy's broken WebGL2 binding-14 layout; native only.
    #[cfg(not(target_arch = "wasm32"))]
    ec.insert(VisibilityRange { start_margin: 0.0..0.0, end_margin: 170.0..185.0, use_aabb: true });
    ec.with_children(|c| {
            // Torso, pitched forward for a cyclist.
            let torso_c = Vec3::new(lean.sin() * 0.18, hips_y + 0.30 * lean.cos(), 0.0);
            c.spawn((Mesh3d(cube.clone()), MeshMaterial3d(shirt.clone()), Transform { translation: torso_c, rotation: Quat::from_rotation_z(lean), scale: Vec3::new(0.26, 0.56, 0.34), ..default() }));
            // Head + hair, above the torso.
            let head_c = Vec3::new(lean.sin() * 0.42, hips_y + 0.62 * lean.cos(), 0.0);
            c.spawn(part(&sphere, &skin, head_c, Vec3::splat(0.26)));
            c.spawn(part(&sphere, &hair, head_c + Vec3::new(lean.sin() * 0.03, 0.05, 0.0), Vec3::new(0.29, 0.22, 0.29)));
            // Arms: jointed at the shoulders, swing along the walk.
            let sh_y = hips_y + 0.48 * lean.cos();
            for (limb, z) in [(Limb::ArmL, 0.22f32), (Limb::ArmR, -0.22)] {
                let fixed = if cyclist { -0.8 } else { 0.0 };
                c.spawn((limb, Transform::from_xyz(lean.sin() * 0.3, sh_y, z).with_rotation(Quat::from_rotation_z(fixed)), Visibility::default())).with_children(|arm| {
                    arm.spawn(part(&cube, &shirt, Vec3::new(0.0, -0.22, 0.0), Vec3::new(0.11, 0.46, 0.12)));
                    arm.spawn(part(&sphere, &skin, Vec3::new(0.0, -0.46, 0.0), Vec3::splat(0.1)));
                });
            }
            // Legs: jointed at the hips.
            for (limb, z) in [(Limb::LegL, 0.1f32), (Limb::LegR, -0.1)] {
                c.spawn((limb, Transform::from_xyz(0.0, hips_y, z), Visibility::default())).with_children(|leg| {
                    leg.spawn(part(&cube, &trouser, Vec3::new(0.0, -0.44, 0.0), Vec3::new(0.14, 0.9, 0.17)));
                    leg.spawn(part(&cube, &shoe, Vec3::new(0.07, -0.9, 0.0), Vec3::new(0.3, 0.09, 0.16)));
                });
            }
            if cyclist {
                for x in [0.56f32, -0.56] {
                    c.spawn((Mesh3d(wheel.clone()), MeshMaterial3d(frame.clone()), Transform::from_xyz(x, 0.32, 0.0).with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2))));
                }
                c.spawn(part(&cube, &frame, Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.05, 0.06, 0.05)));
            }
        });
}

/// Swing the arms and legs so the figures walk (or pedal, for a cyclist).
fn animate(npcs: Query<&Npc>, mut limbs: Query<(&Limb, &ChildOf, &mut Transform)>) {
    for (limb, parent, mut t) in &mut limbs {
        let Ok(npc) = npcs.get(parent.parent()) else { continue };
        if npc.down.is_some() {
            continue; // Limbs freeze while knocked flat.
        }
        let cyclist = npc.kind == Kind::Cyclist;
        if cyclist {
            // Pedal: legs rotate out of phase; arms stay on the bars.
            let a = npc.phase * 3.0;
            let swing = match limb {
                Limb::LegL => a.sin() * 0.6 - 0.3,
                Limb::LegR => (a + std::f32::consts::PI).sin() * 0.6 - 0.3,
                _ => continue,
            };
            t.rotation = Quat::from_rotation_z(swing);
        } else {
            let a = npc.phase * 2.6;
            // Arms swing opposite their same-side leg; movement scales with pace.
            let amp = 0.25 + (npc.speed * 0.2).min(0.35);
            let s = a.sin() * amp;
            let swing = match limb {
                Limb::LegL => s,
                Limb::LegR => -s,
                Limb::ArmL => -s * 0.8,
                Limb::ArmR => s * 0.8,
            };
            t.rotation = Quat::from_rotation_z(swing);
        }
    }
}

fn walk(time: Res<Time>, foot: Option<Res<Foot>>, assets: Option<ResMut<NpcAssets>>, cars: Query<&Car>, mut q: Query<(Entity, &mut Npc, &mut Transform)>, mut commands: Commands) {
    let (Some(foot), Some(mut a)) = (foot, assets) else { return };
    let Ok(player) = cars.single() else { return };
    let dt = time.delta_secs().min(0.05);
    let ground = layer_road_top();

    let (mut peds, mut cyclists) = (0, 0);
    for (_, n, _) in &q {
        match n.kind {
            Kind::Ped => peds += 1,
            Kind::Cyclist => cyclists += 1,
        }
    }
    for _ in peds..PEDS {
        if let Some(n) = pick_spawn(&foot, &mut a, player.pos, Kind::Ped) {
            spawn_npc(&mut commands, &mut a, n, ground);
        }
    }
    for _ in cyclists..CYCLISTS {
        if let Some(n) = pick_spawn(&foot, &mut a, player.pos, Kind::Cyclist) {
            spawn_npc(&mut commands, &mut a, n, ground);
        }
    }

    for (e, mut n, mut tf) in &mut q {
        if n.pos.distance(player.pos) > KEEP {
            if let Some(fresh) = pick_spawn(&foot, &mut a, player.pos, n.kind) {
                // Keep the entity (and its figure); just relocate its state.
                let kind = n.kind;
                *n = fresh;
                n.kind = kind;
            } else {
                commands.entity(e).despawn();
                continue;
            }
        }
        // Knocked flat: lie still, count down, then pop back up on relocate above.
        if let Some(t) = n.down {
            let left = t - dt;
            if left <= 0.0 {
                // Up again: drop it somewhere fresh next frame via the recycle path.
                n.pos += Vec2::splat(KEEP);
                continue;
            }
            n.down = Some(left);
            // Tip the body flat, away from the car, and slide a little on the first beat.
            let slide = (0.3 - (1.8 - left)).max(0.0) / 0.3;
            let step = n.knock_dir * (n.speed.max(6.0) * slide * dt);
            n.pos += step;
            let axis = Vec3::new(n.knock_dir.y, 0.0, -n.knock_dir.x).normalize_or(Vec3::X);
            tf.translation = Vec3::new(n.pos.x, ground + 0.3, n.pos.y);
            tf.rotation = Quat::from_axis_angle(axis, std::f32::consts::FRAC_PI_2);
            continue;
        }
        // Car runs it over? Knock it flat for 1.8s.
        if n.pos.distance(player.pos) < 3.0 && player.speed().abs() > 3.0 {
            n.down = Some(1.8);
            n.knock_dir = (n.pos - player.pos).normalize_or(Vec2::X);
            continue;
        }
        // A cyclist slows if the player car is right on top of it; pedestrians just walk.
        let fwd = Vec2::from_angle(n.heading);
        let mut ceiling = n.cruise;
        if n.kind == Kind::Cyclist {
            let ahead = (player.pos - n.pos).dot(fwd);
            if ahead > 0.0 && (player.pos - n.pos).length() < 5.0 {
                ceiling = 0.0;
            }
        }
        let rate = if ceiling < n.speed { 6.0 } else { 2.0 };
        n.speed += (ceiling - n.speed) * (dt * rate).min(1.0);

        advance(&foot, &mut a, &mut n, dt);
        n.phase += n.speed * dt;

        // Walking bob: a gentle up-down with stride; cyclists sit steady.
        let bob = if n.kind == Kind::Ped { (n.phase * 4.0).sin().abs() * 0.04 } else { 0.0 };
        tf.translation = Vec3::new(n.pos.x, ground + bob, n.pos.y);
        tf.rotation = Quat::from_rotation_y(-n.heading);
    }
}

fn advance(foot: &Foot, a: &mut NpcAssets, n: &mut Npc, dt: f32) {
    let mut budget = n.speed * dt;
    for _ in 0..8 {
        let fr = &foot.roads[n.road];
        let pts = &fr.pts;
        let to = n.to.min(pts.len() - 1);
        let seg_dir = {
            let prev = if n.dir > 0 { pts[to.max(1) - 1] } else { pts[(to + 1).min(pts.len() - 1)] };
            (pts[to] - prev).normalize_or_zero()
        };
        // Keep to the right; on a street step out to the pavement, on a path hug the side.
        let off = if fr.is_path { 0.6 } else { fr.half + 1.0 };
        let target = pts[to] + seg_dir.perp() * off;
        let step = target - n.pos;
        let dist = step.length();
        if dist < 1e-3 || dist <= budget {
            n.pos = target;
            budget -= dist;
            let next = n.to as i32 + n.dir;
            if next < 0 || next >= pts.len() as i32 {
                turn_at_junction(foot, a, n, pts[to]);
            } else {
                n.to = next as usize;
                let nd = (pts[n.to.min(pts.len() - 1)] - pts[to]).normalize_or_zero();
                n.heading = nd.y.atan2(nd.x);
            }
        } else {
            let v = step / dist;
            n.pos += v * budget;
            n.heading = v.y.atan2(v.x);
            break;
        }
    }
}

fn turn_at_junction(foot: &Foot, a: &mut NpcAssets, n: &mut Npc, at: Vec2) {
    let here = cell(at);
    let current = n.road;
    let options: Vec<(usize, bool)> = foot.nodes.get(&here).map(|v| v.iter().copied().filter(|&(r, _)| r != current).collect()).unwrap_or_default();
    if options.is_empty() {
        n.dir = -n.dir;
        let fr = &foot.roads[n.road];
        let to = n.to.min(fr.pts.len() - 1);
        let next = (to as i32 + n.dir).clamp(0, fr.pts.len() as i32 - 1) as usize;
        n.to = next;
        let nd = (fr.pts[next] - fr.pts[to]).normalize_or_zero();
        n.heading = nd.y.atan2(nd.x);
        return;
    }
    let pick = (a.rand() * options.len() as f32) as usize % options.len();
    let (road, end) = options[pick];
    let fr = &foot.roads[road];
    n.road = road;
    if end {
        n.dir = -1;
        n.to = fr.pts.len().saturating_sub(2);
    } else {
        n.dir = 1;
        n.to = 1.min(fr.pts.len() - 1);
    }
    let from = if end { *fr.pts.last().unwrap() } else { fr.pts[0] };
    let nd = (fr.pts[n.to] - from).normalize_or_zero();
    n.heading = nd.y.atan2(nd.x);
}

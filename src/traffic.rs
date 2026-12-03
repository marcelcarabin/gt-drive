//! Moving traffic: a pool of low-poly cars that follow the drivable roads, keep to the right,
//! turn at junctions, and slow for each other and for the player. They live in a ring around
//! the player and recycle when left behind. They appear out of sight (behind the player or far
//! off), slow for the player in their lane, and are solid: hitting one knocks the player away.

use crate::car::{layer_road_top, Car};
use crate::MapRes;
#[cfg(not(target_arch = "wasm32"))]
use bevy::camera::visibility::VisibilityRange;
use std::collections::HashMap;
use bevy::prelude::*;

/// How many cars are kept alive at once.
const N: usize = 16;
/// Cars live within this ring of the player; past the outer one they recycle ahead.
const KEEP: f32 = 260.0;
const SPAWN_MIN: f32 = 28.0;
/// Ahead of the player a car only appears this far off, so none pops in in plain view.
const SPAWN_AHEAD_MIN: f32 = 140.0;
const SPAWN_MAX: f32 = 180.0;
/// Right-hand lane offset from the road centreline, metres.
const LANE: f32 = 2.3;
/// A gap to the car (or player) ahead before braking, metres.
const GAP: f32 = 7.5;
/// Quantise road endpoints to this grid to find junctions, metres.
const NODE: f32 = 2.0;

#[derive(Component)]
struct Traffic {
    /// Index into the drivable-road list.
    road: usize,
    /// The point we are heading towards, and which way we walk the polyline.
    to: usize,
    dir: i32,
    pos: Vec2,
    heading: f32,
    speed: f32,
    cruise: f32,
    /// The heading the body shows: eases after the path direction, so corners are a turn,
    /// not a snap.
    look: f32,
}

/// The drivable road network, built once.
#[derive(Resource)]
struct Net {
    /// Each drivable road: its polyline and its cruising speed (m/s).
    roads: Vec<(Vec<Vec2>, f32)>,
    /// Junction lookup: grid cell -> (road index, which end: false=first point, true=last).
    nodes: HashMap<(i32, i32), Vec<(usize, bool)>>,
}

#[derive(Resource)]
struct Assets_ {
    meshes: Vec<Handle<Mesh>>,
    mat: Handle<StandardMaterial>,
    rng: u32,
}

impl Assets_ {
    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as f32 / u32::MAX as f32
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, drive_traffic);
}

fn cell(p: Vec2) -> (i32, i32) {
    ((p.x / NODE).round() as i32, (p.y / NODE).round() as i32)
}

pub fn setup(mut commands: Commands, map: Res<MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    // Build the drivable network from the map.
    let mut roads = Vec::new();
    for r in &map.0.roads {
        // Real streets only: no service lanes, field tracks or dirt.
        use crate::map::RoadKind as K;
        if matches!(r.kind, K::Motorway | K::Primary | K::Secondary | K::Tertiary | K::Residential) && !r.dirt && r.pts.len() >= 2 {
            use crate::map::RoadKind::*;
            let cruise = match r.kind {
                Motorway | Primary => 16.5,
                Secondary => 13.5,
                Tertiary => 11.5,
                _ => 8.5,
            };
            roads.push((r.pts.clone(), cruise));
        }
    }
    let mut nodes: HashMap<(i32, i32), Vec<(usize, bool)>> = HashMap::default();
    for (i, (pts, _)) in roads.iter().enumerate() {
        nodes.entry(cell(pts[0])).or_default().push((i, false));
        nodes.entry(cell(*pts.last().unwrap())).or_default().push((i, true));
    }

    // Prebuild a handful of car meshes in varied colours and shapes.
    let paints: [[f32; 4]; 7] = [
        srgb(220, 222, 226), // white
        srgb(32, 36, 42),    // dark grey
        srgb(150, 24, 28),   // red
        srgb(30, 52, 104),   // blue
        srgb(90, 96, 104),   // silver
        srgb(24, 60, 48),    // green
        srgb(120, 96, 40),   // tan
    ];
    let mesh_handles: Vec<Handle<Mesh>> = paints
        .iter()
        .enumerate()
        .map(|(i, &p)| meshes.add(crate::props::traffic_car_mesh(i % 2 == 0, p)))
        .collect();
    let mat = mats.add(crate::props::car_material());

    commands.insert_resource(Net { roads, nodes });
    commands.insert_resource(Assets_ { meshes: mesh_handles, mat, rng: 0x1234_5678 });
}

/// Pick a spawn on some road within the ring of `centre`, facing along it. Returns the
/// state and world position, or None if nothing suitable turned up.
fn pick_spawn(net: &Net, assets: &mut Assets_, centre: Vec2, facing: Vec2) -> Option<Traffic> {
    for _ in 0..48 {
        let road = (assets.rand() * net.roads.len() as f32) as usize % net.roads.len();
        let (pts, cruise) = &net.roads[road];
        let seg = (assets.rand() * (pts.len() - 1) as f32) as usize;
        let pos = pts[seg];
        let d = pos.distance(centre);
        if d < SPAWN_MIN || d > SPAWN_MAX {
            continue;
        }
        // In front of the player (where the camera looks) only far away.
        if (pos - centre).dot(facing) > 0.0 && d < SPAWN_AHEAD_MIN {
            continue;
        }
        let forward = assets.rand() < 0.5;
        let (dir, to) = if forward { (1, (seg + 1).min(pts.len() - 1)) } else { (-1, seg.max(1) - 1) };
        let heading = {
            let t = pts[to.min(pts.len() - 1)];
            let v = (t - pos).normalize_or_zero();
            v.y.atan2(v.x)
        };
        return Some(Traffic { road, to, dir, pos, heading, speed: *cruise * 0.6, cruise: *cruise, look: heading });
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn drive_traffic(
    time: Res<Time>,
    net: Option<Res<Net>>,
    assets: Option<ResMut<Assets_>>,
    mut cars: Query<&mut Car>,
    mut q: Query<(Entity, &mut Traffic, &mut Transform)>,
    mut commands: Commands,
    settings: Res<crate::settings::Settings>,
) {
    // Switched off in the settings: clear the roads.
    if !settings.traffic {
        for (e, _, _) in &q {
            commands.entity(e).despawn();
        }
        return;
    }
    let (Some(net), Some(mut assets)) = (net, assets) else { return };
    let Ok(mut player) = cars.single_mut() else { return };
    let dt = time.delta_secs().min(0.05);
    let ground = layer_road_top();

    // Top up the pool.
    let live = q.iter().count();
    for _ in live..N {
        if let Some(t) = pick_spawn(&net, &mut assets, player.pos, player.forward()) {
            let n = assets.meshes.len();
            let k = (assets.rand() * n as f32) as usize % n;
            let mesh = assets.meshes[k].clone();
            let tf = Transform::from_xyz(t.pos.x, ground, t.pos.y).with_rotation(Quat::from_rotation_y(-t.heading));
            let mut ec = commands.spawn((t, Mesh3d(mesh), MeshMaterial3d(assets.mat.clone()), tf));
            // VisibilityRange triggers Bevy's broken WebGL2 binding-14 layout; native only.
            #[cfg(not(target_arch = "wasm32"))]
            ec.insert(VisibilityRange { start_margin: 0.0..0.0, end_margin: 500.0..520.0, use_aabb: true });
            let _ = &ec;
        }
    }

    // Snapshot the other cars' positions/headings for mutual yielding.
    let others: Vec<(Vec2, f32)> = q.iter().map(|(_, t, _)| (t.pos, t.heading)).collect();

    for (e, mut t, mut tf) in &mut q {
        // Recycle when left far behind.
        if t.pos.distance(player.pos) > KEEP {
            if let Some(n) = pick_spawn(&net, &mut assets, player.pos, player.forward()) {
                *t = n;
            } else {
                commands.entity(e).despawn();
                continue;
            }
        }

        let fwd = Vec2::from_angle(t.heading);
        // Someone close ahead? Match their pace or stop.
        let mut ceiling = t.cruise;
        // The player ahead in (or near) this lane: ease off from 30 m and stop short of them.
        let to_player = player.pos - t.pos;
        let player_ahead = to_player.dot(fwd);
        if player_ahead > 0.0 && player_ahead < 30.0 && to_player.perp_dot(fwd).abs() < 2.8 {
            ceiling = ceiling.min((player_ahead - 6.0).max(0.0) * 0.8);
        }
        for (op, _) in &others {
            let ahead = (*op - t.pos).dot(fwd);
            let side = (*op - t.pos).perp_dot(fwd).abs();
            if ahead > 0.1 && ahead < GAP && side < 2.0 {
                ceiling = ceiling.min((ahead - 2.0).max(0.0) * 2.0);
            }
        }
        // Ease the speed towards the ceiling (brake harder than accelerate).
        let rate = if ceiling < t.speed { 6.0 } else { 2.0 };
        t.speed += (ceiling - t.speed) * (dt * rate).min(1.0);

        advance(&net, &mut assets, &mut t, dt);

        // Physical collision: each car is three circles down its length (a car-shaped outline,
        // as the buildings use), so passing an oncoming car a lane over is not a crash. The
        // deepest overlapping pair pushes the player clear and bleeds off speed into the hit.
        const R: f32 = 0.95; // circle radius: about half a car's width
        const OFF: [f32; 3] = [1.35, 0.0, -1.35];
        let (pf, tfwd) = (player.forward(), fwd);
        let mut worst: Option<(f32, Vec2)> = None;
        for a in OFF {
            for b in OFF {
                let d = (player.pos + pf * a) - (t.pos + tfwd * b);
                let depth = 2.0 * R - d.length();
                if depth > 0.0 && worst.is_none_or(|w| depth > w.0) {
                    worst = Some((depth, if d.length() > 1e-3 { d.normalize() } else { pf.perp() }));
                }
            }
        }
        if let Some((depth, n)) = worst {
            let old = player.vel.length();
            player.pos += n * depth;
            let into = player.vel.dot(n);
            if into < 0.0 {
                // As with walls: a quarter of the speed into it comes back, at most 2 m/s.
                player.vel += n * (-into + (-into * 0.25).min(2.0));
                player.impact = player.impact.max(-into);
                // The other driver stamps on the brakes.
                t.speed *= 0.3;
            }
            player.vel = player.vel.clamp_length_max(old);
            t.pos -= n * depth * 0.3;
        }

        let turn = (t.heading - t.look + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        t.look += turn * (dt * 6.0).min(1.0);
        tf.translation = Vec3::new(t.pos.x, ground, t.pos.y);
        tf.rotation = Quat::from_rotation_y(-t.look);
    }
}

/// Walk the car `speed * dt` metres along its road, keeping to the right lane, and turn at a
/// junction when it runs off the end.
fn advance(net: &Net, assets: &mut Assets_, t: &mut Traffic, dt: f32) {
    let mut budget = t.speed * dt;
    for _ in 0..8 {
        let (pts, _) = &net.roads[t.road];
        let to = t.to.min(pts.len() - 1);
        // Aim at the centreline point, offset into the right-hand lane.
        let seg_dir = {
            let prev = if t.dir > 0 { pts[to.max(1) - 1] } else { pts[(to + 1).min(pts.len() - 1)] };
            (pts[to] - prev).normalize_or_zero()
        };
        let right = seg_dir.perp();
        let target = pts[to] + right * LANE;
        let step = target - t.pos;
        let dist = step.length();
        if dist < 1e-3 || dist <= budget {
            // Reached this point; spend the distance and move on.
            t.pos = target;
            budget -= dist;
            let next = t.to as i32 + t.dir;
            if next < 0 || next >= pts.len() as i32 {
                // Hit a junction node: choose a road to continue on.
                turn_at_junction(net, assets, t, pts[to]);
            } else {
                t.to = next as usize;
                let nd = (pts[t.to.min(pts.len() - 1)] - pts[to]).normalize_or_zero();
                t.heading = nd.y.atan2(nd.x);
            }
        } else {
            let v = step / dist;
            t.pos += v * budget;
            t.heading = v.y.atan2(v.x);
            break;
        }
    }
}

/// At the node `at` (an endpoint of the current road), pick a connected road to carry on down;
/// U-turn if it is a dead end.
fn turn_at_junction(net: &Net, assets: &mut Assets_, t: &mut Traffic, at: Vec2) {
    let here = cell(at);
    let current = t.road;
    let mut options: Vec<(usize, bool)> = net.nodes.get(&here).map(|v| v.iter().copied().filter(|&(r, _)| r != current).collect()).unwrap_or_default();
    if options.is_empty() {
        // Dead end: turn around on the same road.
        t.dir = -t.dir;
        let (pts, _) = &net.roads[t.road];
        let to = t.to.min(pts.len() - 1);
        let next = (to as i32 + t.dir).clamp(0, pts.len() as i32 - 1) as usize;
        t.to = next;
        let nd = (pts[next] - pts[to]).normalize_or_zero();
        t.heading = nd.y.atan2(nd.x);
        return;
    }
    let pick = (assets.rand() * options.len() as f32) as usize % options.len();
    let (road, end) = options.swap_remove(pick);
    let (pts, cruise) = &net.roads[road];
    t.road = road;
    t.cruise = *cruise;
    // Start from the matching end and walk inward.
    if end {
        t.dir = -1;
        t.to = pts.len().saturating_sub(2);
    } else {
        t.dir = 1;
        t.to = 1.min(pts.len() - 1);
    }
    let from = if end { *pts.last().unwrap() } else { pts[0] };
    let nd = (pts[t.to] - from).normalize_or_zero();
    t.heading = nd.y.atan2(nd.x);
}

/// An 8-bit sRGB colour as the linear-ish float vertex colour the car builder expects.
fn srgb(r: u8, g: u8, b: u8) -> [f32; 4] {
    let f = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    [f(r), f(g), f(b), 1.0]
}

//! Street furniture: concrete utility poles with sagging lines and plot fences in the
//! villages, street lamps and bus shelters in the city, and parked cars. Everything is
//! merged into one mesh per ~400 m tile and material, and placed by hashing positions,
//! so the town looks the same on every start.

use crate::map::*;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::VisibilityRange;
use bevy::image::{ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::{AttributeQuantization, Indices, MeshAttributeCompressionFlags, MeshCompressionArgs, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::collections::{HashMap, HashSet};

const TILE: f32 = 400.0;
/// How far a flat detail on a car stands off the surface under it.
const PROUD: f32 = 0.02;
/// The player's home pin (the main street), projected like main.rs does.
const HOME_LATLON: (f64, f64) = (0.0, 0.0);
/// Piața Unirii: the middle of the city.
const UNIRII_LATLON: (f64, f64) = (45.7577, 21.2291);
/// No parked cars this close to home.
const HOME_CAR_CLEAR: f32 = 25.0;
/// No poles or fences this close to home (the car starts on the pin itself).
const HOME_CLEAR: f32 = 14.0;

/// A parked car: scenery for now, listed so the player's car can collide with it later.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct ParkedCar {
    /// Middle of the car in map metres.
    pub pos: Vec2,
    /// Radians, same convention as the player's car: forward is (cos, sin).
    pub heading: f32,
    /// Half length and half width in metres.
    pub half: Vec2,
}

#[derive(Resource, Default)]
pub struct ParkedCars(#[allow(dead_code)] pub Vec<ParkedCar>);

fn proj(ll: (f64, f64)) -> Vec2 {
    crate::proj(ll.0, ll.1)
}

/// Village or city? Villages are near a village or hamlet, or well away from the centre.
fn is_village(map: &Map, p: Vec2) -> bool {
    p.distance(proj(UNIRII_LATLON)) > 4500.0
        || map
            .places
            .iter()
            .any(|pl| matches!(pl.kind.as_str(), "village" | "hamlet") && pl.pos.distance_squared(p) < 1500.0 * 1500.0)
}

// ---------------------------------------------------------------- deterministic chance

fn hash(a: u64) -> u64 {
    let mut z = a.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A seed from a position (to half a metre) and what is being decided there.
fn seed_at(p: Vec2, salt: u64) -> u64 {
    let (x, y) = ((p.x * 2.0).round() as i64 as u64, (p.y * 2.0).round() as i64 as u64);
    hash(hash(x ^ salt.wrapping_mul(0x1000_0001)) ^ y)
}

/// 0..1 from a seed.
fn hf(a: u64) -> f32 {
    (hash(a) >> 40) as f32 / (1u64 << 24) as f32
}

// ---------------------------------------------------------------- where things may go

fn cell(p: Vec2, size: f32) -> (i32, i32) {
    ((p.x / size).floor() as i32, (p.y / size).floor() as i32)
}

const SEG_CELL: f32 = 32.0;
/// Widest margin `Streets::clear` can be asked about.
const SEG_PAD: f32 = 4.0;

/// Road and rail segments (footpaths left out) and junction points, in grids.
struct Streets {
    segs: HashMap<(i32, i32), Vec<(Vec2, Vec2, f32)>>,
    junctions: HashMap<(i32, i32), Vec<Vec2>>,
}

impl Streets {
    fn new(map: &Map) -> Streets {
        let mut segs: HashMap<(i32, i32), Vec<(Vec2, Vec2, f32)>> = HashMap::new();
        let key = |p: Vec2| ((p.x * 10.0).round() as i32, (p.y * 10.0).round() as i32);
        let mut uses: HashMap<(i32, i32), (u32, Vec2, bool)> = HashMap::new();
        for r in &map.roads {
            if r.kind == RoadKind::Path {
                continue;
            }
            let hw = r.width / 2.0;
            for s in r.pts.windows(2) {
                let pad = Vec2::splat(hw + SEG_PAD);
                let (a, b) = (cell(s[0].min(s[1]) - pad, SEG_CELL), cell(s[0].max(s[1]) + pad, SEG_CELL));
                for y in a.1..=b.1 {
                    for x in a.0..=b.0 {
                        segs.entry((x, y)).or_default().push((s[0], s[1], hw));
                    }
                }
            }
            if r.kind.drivable() {
                for (i, p) in r.pts.iter().enumerate() {
                    let e = uses.entry(key(*p)).or_insert((0, *p, false));
                    e.0 += 1;
                    e.2 |= i == 0 || i + 1 == r.pts.len();
                }
            }
        }
        // A junction is any end of a road, or a point two roads share.
        let mut junctions: HashMap<(i32, i32), Vec<Vec2>> = HashMap::new();
        for (n, p, end) in uses.into_values() {
            if n >= 2 || end {
                junctions.entry(cell(p, SEG_CELL)).or_default().push(p);
            }
        }
        Streets { segs, junctions }
    }

    /// Is `p` at least `margin` (at most SEG_PAD) outside every road and railway?
    fn clear(&self, p: Vec2, margin: f32) -> bool {
        self.segs
            .get(&cell(p, SEG_CELL))
            .is_none_or(|v| v.iter().all(|&(a, b, hw)| closest_on_segment(p, a, b).distance_squared(p) >= (hw + margin) * (hw + margin)))
    }

    /// Is there a junction within `d` (at most SEG_CELL) of `p`?
    fn near_junction(&self, p: Vec2, d: f32) -> bool {
        let c = cell(p, SEG_CELL);
        (-1..=1).any(|y| (-1..=1).any(|x| self.junctions.get(&(c.0 + x, c.1 + y)).is_some_and(|v| v.iter().any(|j| j.distance_squared(p) < d * d))))
    }
}

/// Spots already taken, to keep posts from bunching where roads run side by side.
#[derive(Default)]
struct Taken(HashMap<(i32, i32), Vec<Vec2>>);

impl Taken {
    /// Takes `p` unless something else sits within `d` (at most 32 m).
    fn claim(&mut self, p: Vec2, d: f32) -> bool {
        let c = cell(p, 32.0);
        let busy = (-1..=1).any(|y| (-1..=1).any(|x| self.0.get(&(c.0 + x, c.1 + y)).is_some_and(|v| v.iter().any(|q| q.distance_squared(p) < d * d))));
        if !busy {
            self.0.entry(c).or_default().push(p);
        }
        !busy
    }
}

fn in_building(map: &Map, p: Vec2) -> bool {
    map.buildings_near(p).any(|b| p.cmpge(b.min).all() && p.cmple(b.max).all() && point_in_polygon(p, &b.ring))
}

/// Does a building come within about `m` of `p`?
fn building_close(map: &Map, p: Vec2, m: f32) -> bool {
    [Vec2::ZERO, Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y].iter().any(|o| in_building(map, p + *o * m))
}

fn near_water(map: &Map, p: Vec2) -> bool {
    [Vec2::ZERO, Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y].iter().any(|o| map.in_water(p + *o * 7.0))
}

/// Several OSM ways of one street joined end to end, so spacing and wires run on.
struct Chain {
    kind: RoadKind,
    width: f32,
    pts: Vec<Vec2>,
    /// Distance along the chain at each point.
    cum: Vec<f32>,
}

impl Chain {
    fn len(&self) -> f32 {
        *self.cum.last().unwrap_or(&0.0)
    }

    /// The point and direction `s` metres along.
    fn at(&self, s: f32) -> (Vec2, Vec2) {
        let i = self.cum.partition_point(|&c| c <= s).clamp(1, self.pts.len() - 1);
        let (a, b) = (self.pts[i - 1], self.pts[i]);
        let l = self.cum[i] - self.cum[i - 1];
        let t = if l > 1e-4 { ((s - self.cum[i - 1]) / l).clamp(0.0, 1.0) } else { 0.0 };
        (a.lerp(b, t), (b - a).normalize_or_zero())
    }
}

fn chains(map: &Map, keep: impl Fn(&Road) -> bool) -> Vec<Chain> {
    let key = |p: Vec2| ((p.x * 10.0).round() as i32, (p.y * 10.0).round() as i32);
    let list: Vec<&Road> = map.roads.iter().filter(|r| !r.bridge && r.pts.len() >= 2 && keep(r)).collect();
    let mut ends: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, r) in list.iter().enumerate() {
        ends.entry(key(r.pts[0])).or_default().push(i);
        ends.entry(key(r.pts[r.pts.len() - 1])).or_default().push(i);
    }
    let mut used = vec![false; list.len()];
    let mut out = Vec::new();
    for i in 0..list.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let first = list[i];
        let mut pts = first.pts.clone();
        // Grow from the far end, turn round, grow from the other end.
        for _ in 0..2 {
            loop {
                let tip = pts[pts.len() - 1];
                let Some(here) = ends.get(&key(tip)) else { break };
                let next = here.iter().copied().find(|&j| {
                    let r = list[j];
                    // Named streets carry on through junctions; unnamed ones only where two ends meet.
                    !used[j] && r.kind == first.kind && r.name == first.name && (!r.name.is_empty() || here.len() == 2)
                });
                let Some(j) = next else { break };
                used[j] = true;
                let r = &list[j].pts;
                if key(r[0]) == key(tip) {
                    pts.extend_from_slice(&r[1..]);
                } else {
                    pts.extend(r.iter().rev().skip(1));
                }
            }
            pts.reverse();
        }
        let mut cum = vec![0.0];
        for s in pts.windows(2) {
            cum.push(cum[cum.len() - 1] + s[0].distance(s[1]));
        }
        out.push(Chain {
            kind: first.kind,
            width: first.width,
            pts,
            cum,
        });
    }
    out
}

// ---------------------------------------------------------------- meshes

fn srgb(r: u8, g: u8, b: u8) -> [f32; 4] {
    let c = Color::srgb_u8(r, g, b).to_linear();
    [c.red, c.green, c.blue, 1.0]
}

fn shade(c: [f32; 4], k: f32) -> [f32; 4] {
    [c[0] * k, c[1] * k, c[2] * k, c[3]]
}

#[derive(Default)]
struct Mb {
    pos: Vec<[f32; 3]>,
    nrm: Vec<[f32; 3]>,
    col: Vec<[f32; 4]>,
    uv: Vec<[f32; 2]>,
    idx: Vec<u32>,
}

impl Mb {
    fn v(&mut self, p: Vec3, n: Vec3, c: [f32; 4]) -> u32 {
        self.pos.push(p.into());
        self.nrm.push(n.into());
        self.col.push(c);
        // A plain white spot of the fence picture; only fence meshes keep these.
        self.uv.push(PLAIN_UV);
        (self.pos.len() - 1) as u32
    }

    /// A flat fan: a middle point and the ring round it, facing along `out`.
    fn fan(&mut self, centre: Vec3, ring: &[Vec3], out: Vec3, c: [f32; 4]) {
        let n = out.normalize_or_zero();
        let hub = self.v(centre, n, c);
        let first = self.pos.len() as u32;
        for p in ring {
            self.v(*p, n, c);
        }
        let flip = (ring[0] - centre).cross(ring[1] - centre).dot(out) < 0.0;
        for i in 0..ring.len() as u32 {
            let (a, b) = (first + i, first + (i + 1) % ring.len() as u32);
            self.idx.extend_from_slice(&if flip { [hub, b, a] } else { [hub, a, b] });
        }
    }

    /// A flat four-cornered face (corners in order round it), turned to face along `out`.
    fn face(&mut self, mut q: [Vec3; 4], out: Vec3, c: [f32; 4]) {
        let mut n = (q[2] - q[0]).cross(q[3] - q[1]).normalize_or_zero();
        if n.dot(out) < 0.0 {
            q.reverse();
            n = -n;
        }
        let i = [self.v(q[0], n, c), self.v(q[1], n, c), self.v(q[2], n, c), self.v(q[3], n, c)];
        self.idx.extend_from_slice(&[i[0], i[1], i[2], i[0], i[2], i[3]]);
    }

    /// A box without its bottom: centre, horizontal unit axis `f`, half sizes along f, up, and across.
    fn block(&mut self, c: Vec3, f: Vec3, h: Vec3, col: [f32; 4]) {
        let (x, y, z) = (f * h.x, Vec3::Y * h.y, f.cross(Vec3::Y) * h.z);
        let p = |a: f32, b: f32, d: f32| c + x * a + y * b + z * d;
        self.face([p(1., -1., -1.), p(1., -1., 1.), p(1., 1., 1.), p(1., 1., -1.)], x, col);
        self.face([p(-1., -1., -1.), p(-1., -1., 1.), p(-1., 1., 1.), p(-1., 1., -1.)], -x, col);
        self.face([p(-1., -1., 1.), p(1., -1., 1.), p(1., 1., 1.), p(-1., 1., 1.)], z, col);
        self.face([p(-1., -1., -1.), p(1., -1., -1.), p(1., 1., -1.), p(-1., 1., -1.)], -z, col);
        self.face([p(-1., 1., -1.), p(1., 1., -1.), p(1., 1., 1.), p(-1., 1., 1.)], y, col);
    }

    /// An upright tapered post on the ground at `p`.
    fn post(&mut self, p: Vec2, height: f32, r0: f32, r1: f32, sides: u32, col: [f32; 4]) {
        let base = Vec3::new(p.x, 0.0, p.y);
        let top = base + Vec3::Y * height;
        let dir = |k: u32| {
            let a = (k as f32 + 0.5) / sides as f32 * std::f32::consts::TAU;
            Vec3::new(a.cos(), 0.0, a.sin())
        };
        for i in 0..sides {
            let (d0, d1) = (dir(i), dir(i + 1));
            self.face([base + d0 * r0, base + d1 * r0, top + d1 * r1, top + d0 * r1], d0 + d1, col);
        }
        let cap: Vec<Vec3> = (0..sides).map(|i| top + dir(i) * r1).collect();
        self.fan(top, &cap, Vec3::Y, col);
    }

    /// An upright sheet from `a` to `b` (heights y0..y1) showing one row of the fence
    /// picture. Drawn from both sides.
    fn panel(&mut self, a: Vec2, b: Vec2, y0: f32, y1: f32, row: u32, col: [f32; 4]) {
        let n = v3((b - a).perp().normalize_or_zero(), 0.0);
        let (top, bottom) = ((row as f32 + 0.015) / ROWS as f32, (row as f32 + 0.985) / ROWS as f32);
        let i = [self.v(v3(a, y0), n, col), self.v(v3(b, y0), n, col), self.v(v3(b, y1), n, col), self.v(v3(a, y1), n, col)];
        for (k, uv) in i.iter().zip([[0.0, bottom], [1.0, bottom], [1.0, top], [0.0, top]]) {
            self.uv[*k as usize] = uv;
        }
        self.idx.extend_from_slice(&[i[0], i[1], i[2], i[0], i[2], i[3]]);
    }

    /// A hanging wire from `a` to `b`: two crossed ribbons following the sag.
    fn wire(&mut self, a: Vec3, b: Vec3, sag: f32, col: [f32; 4]) {
        const N: u32 = 6;
        let d = b - a;
        let side = Vec3::new(-d.z, 0.0, d.x).normalize_or_zero();
        for (off, n) in [(Vec3::Y * 0.014, side), (side * 0.014, Vec3::Y)] {
            let first = self.pos.len() as u32;
            for i in 0..=N {
                let t = i as f32 / N as f32;
                let p = a + d * t - Vec3::Y * (sag * 4.0 * t * (1.0 - t));
                self.v(p - off, n, col);
                self.v(p + off, n, col);
            }
            for i in 0..N {
                let k = first + i * 2;
                self.idx.extend_from_slice(&[k, k + 2, k + 3, k, k + 3, k + 1]);
            }
        }
    }

    fn mesh(self, textured: bool) -> Option<Mesh> {
        if self.idx.is_empty() {
            return None;
        }
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.nrm);
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.col);
        if textured {
            m.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv);
        }
        m.insert_indices(Indices::U32(self.idx));
        // Normals, colours, texture coordinates and indices packed to save memory.
        // Positions stay as floats: with Bevy 0.20.1's packed positions nothing drew.
        let packing = MeshCompressionArgs {
            compress_indices: true,
            quantize_attributes: vec![(Mesh::ATTRIBUTE_COLOR.id, AttributeQuantization::Unorm16)].into(),
            compress_attributes: MeshAttributeCompressionFlags::COMPRESS_NORMAL | MeshAttributeCompressionFlags::COMPRESS_UV0,
        };
        // On failure Bevy hands the mesh back; it still draws, only bigger.
        Some(m.compressed_mesh(&packing).unwrap_or_else(|(m, errors)| {
            warn_once!("props: mesh not packed: {errors:?}");
            m
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Layer {
    /// Poles, lamps, shelters.
    Solid,
    Wire,
    Fence,
    /// Glossy: parked cars and shelter glass.
    Car,
}

#[derive(Default)]
struct Tiles(HashMap<((i32, i32), Layer), Mb>);

impl Tiles {
    fn at(&mut self, p: Vec2, l: Layer) -> &mut Mb {
        self.0.entry((cell(p, TILE), l)).or_default()
    }
}

fn v3(p: Vec2, y: f32) -> Vec3 {
    Vec3::new(p.x, y, p.y)
}

// ---------------------------------------------------------------- village: poles and wires

const POLE_H: f32 = 9.0;

fn utility_poles(map: &Map, streets: &Streets, tiles: &mut Tiles, home: Vec2) -> usize {
    let concrete = srgb(168, 165, 156);
    let arm = srgb(92, 90, 86);
    let insulator = srgb(214, 214, 206);
    let cable = srgb(34, 34, 36);
    let mut taken = Taken::default();
    let mut count = 0;
    for c in chains(map, |r| matches!(r.kind, RoadKind::Residential | RoadKind::Tertiary | RoadKind::Secondary)) {
        if c.len() < 20.0 {
            continue;
        }
        // One side only: whichever faces north-east-ish, however the way was drawn.
        let ends = c.pts[c.pts.len() - 1] - c.pts[0];
        let side = if ends.perp().dot(Vec2::new(0.35, -1.0)) >= 0.0 { 1.0 } else { -1.0 };
        let mut last: Option<(Vec2, Vec2)> = None;
        let mut s = 6.0 + 8.0 * hf(seed_at(c.pts[0], 1));
        while s < c.len() {
            let (q, d) = c.at(s);
            s += 35.0;
            let right = d.perp();
            let p = q + right * side * (c.width / 2.0 + 2.0);
            if !is_village(map, p) {
                last = None;
                continue;
            }
            // A spot on a side road or in a wall is left out; the wires span it.
            if !streets.clear(p, 0.5) || building_close(map, p, 0.3) || near_water(map, p) || p.distance(home) < HOME_CLEAR || !taken.claim(p, 14.0) {
                continue;
            }
            count += 1;
            let b = tiles.at(p, Layer::Solid);
            b.post(p, POLE_H, 0.18, 0.105, 6, shade(concrete, 0.9 + 0.2 * hf(seed_at(p, 2))));
            let across = v3(right, 0.0);
            b.block(v3(p, POLE_H - 0.3), across, Vec3::new(0.62, 0.05, 0.05), arm);
            // Insulators are tiny: one flat piece each, gone with the wires.
            let w = tiles.at(p, Layer::Wire);
            for off in [-0.52, 0.0, 0.52] {
                let y = if off == 0.0 { POLE_H + 0.02 } else { POLE_H - 0.25 };
                let q = p + right * off;
                w.face(
                    [v3(q - right * 0.04, y), v3(q + right * 0.04, y), v3(q + right * 0.04, y + 0.16), v3(q - right * 0.04, y + 0.16)],
                    v3(d, 0.0),
                    insulator,
                );
            }
            if let Some((prev, prev_right)) = last {
                if prev.distance(p) < 80.0 {
                    let w = tiles.at((prev + p) / 2.0, Layer::Wire);
                    // Keep the wires from crossing if the road's direction has swung round.
                    let flip = if prev_right.dot(right) < 0.0 { -1.0 } else { 1.0 };
                    let sag = 0.25 + prev.distance(p) * 0.008;
                    for off in [-0.52, 0.0, 0.52] {
                        let y = if off == 0.0 { POLE_H + 0.17 } else { POLE_H - 0.1 };
                        w.wire(v3(prev + prev_right * off * flip, y), v3(p + right * off, y), sag, cable);
                    }
                }
            }
            last = Some((p, right));
        }
    }
    count
}

// ---------------------------------------------------------------- village: fences

const PANEL: f32 = 2.5;
/// Height of the ground behind the fences, where driveway cars stand.
const GARDEN_Y: f32 = 0.02;

#[derive(Clone, Copy)]
enum FenceStyle {
    Mesh,
    Concrete,
    Iron,
    Sheet,
}

/// One fence panel from `a` to `b`, with its post at `a`.
fn fence_panel(m: &mut Mb, a: Vec2, b: Vec2, style: FenceStyle, tint: u64) {
    let along = v3((b - a).normalize_or_zero(), 0.0);
    match style {
        FenceStyle::Mesh => {
            let post = if tint % 2 == 0 { srgb(150, 146, 138) } else { srgb(72, 98, 74) };
            let wire = if tint % 2 == 0 { srgb(150, 156, 156) } else { srgb(84, 118, 88) };
            m.block(v3(a, 0.78), along, Vec3::new(0.045, 0.78, 0.045), post);
            m.panel(a, b, 0.1, 1.5, 0, wire);
        }
        FenceStyle::Iron => {
            // The picture holds the low wall (shown in this colour) and the dark ironwork.
            let stone = [srgb(206, 192, 168), srgb(166, 104, 80), srgb(172, 168, 160)][(tint % 3) as usize];
            m.block(v3(a, 0.86), along, Vec3::new(0.17, 0.86, 0.17), stone);
            m.panel(a, b, 0.0, 1.62, 1, stone);
        }
        FenceStyle::Concrete => {
            let c = [srgb(176, 172, 162), srgb(188, 180, 164), srgb(158, 156, 150)][(tint % 3) as usize];
            m.block(v3(a, 0.82), along, Vec3::new(0.09, 0.82, 0.09), shade(c, 0.85));
            m.panel(a, b, 0.06, 1.58, 2, c);
        }
        FenceStyle::Sheet => {
            let c = [srgb(98, 68, 54), srgb(86, 92, 98), srgb(124, 52, 44), srgb(62, 84, 66)][(tint % 4) as usize];
            m.block(v3(a, 0.82), along, Vec3::new(0.065, 0.82, 0.065), shade(c, 0.65));
            m.panel(a, b, 0.12, 1.56, 3, c);
        }
    }
}

const ROWS: u32 = 4;
/// A white texel in the sheet-metal row, used by everything that isn't a fence panel.
const PLAIN_UV: [f32; 2] = [3.5 / 256.0, 3.5 / 4.0 + 0.001];

/// The fence picture, one panel per row: welded mesh, wall with ironwork, concrete slabs,
/// sheet metal. See-through parts have no alpha. Mip levels are built here, so thin bars
/// fade evenly with distance instead of sparkling.
fn fence_texture() -> Image {
    let (w, h, row_h) = (256u32, 128 * ROWS, 128u32);
    let mut data = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let (row, py) = (y / row_h, y % row_h);
            let f = py as f32 / row_h as f32; // 0 at the top of the fence
            let grain = (hash((x / 2) as u64 * 977 + (y / 2) as u64) % 12) as u8;
            // Brightness, and None where you can see through.
            let v: Option<u8> = match row {
                0 => {
                    let upright = x % 21 < 2;
                    let level = [4, 30, 62, 94, 120].iter().any(|&k| py >= k && py < k + 3);
                    (upright && py >= 4 || level).then_some(255)
                }
                1 => {
                    if f > 0.72 {
                        // The wall: a coping stone over staggered blocks.
                        let course = (py - 92) / 12;
                        let joint = (py - 92) % 12 == 0 || (x + course * 21) % 42 < 2;
                        Some(if f < 0.77 {
                            255 - grain
                        } else if joint {
                            175
                        } else {
                            222 - grain
                        })
                    } else {
                        let bar = x % 15;
                        let top = if (x / 15) % 2 == 0 { 2 } else { 12 };
                        // Spear points taper over the first few pixels.
                        let half = if py < top + 8 { (py.saturating_sub(top) as f32 / 8.0) * 2.5 } else { 1.7 };
                        let upright = py >= top && (bar as f32 - 7.0).abs() <= half;
                        let rail = (20..26).contains(&py) || (80..86).contains(&py);
                        (upright || rail).then_some(52)
                    }
                }
                2 => {
                    let slab = py % 43;
                    let seam = slab < 2;
                    // A raised frame moulded into each slab.
                    let inset = (7..36).contains(&slab) && (14..242).contains(&x);
                    let frame = inset && (slab < 10 || slab >= 33 || x < 19 || x >= 237);
                    Some(if seam {
                        130
                    } else if frame {
                        198
                    } else {
                        238 - grain
                    })
                }
                _ => Some(match x % 20 {
                    _ if py < 5 => 150,
                    0..10 => 255,
                    10..13 => 205,
                    13..18 => 182,
                    _ => 120,
                }),
            };
            let i = ((y * w + x) * 4) as usize;
            let v8 = v.unwrap_or(120);
            data[i..i + 4].copy_from_slice(&[v8, v8, v8, if v.is_some() { 255 } else { 0 }]);
        }
    }
    let mut img = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data.clone(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    // Each level averages 2x2 of the one before, colours weighted by how solid they are.
    let (mut level, mut lw, mut lh, mut levels) = (data.clone(), w, h, 1);
    let mut all = data;
    while levels < 6 {
        let (nw, nh) = (lw / 2, lh / 2);
        let mut next = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let quad = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| (((y * 2 + dy) * lw + x * 2 + dx) * 4) as usize);
                let alpha: u32 = quad.iter().map(|&i| level[i + 3] as u32).sum();
                let i = ((y * nw + x) * 4) as usize;
                for c in 0..3 {
                    next[i + c] = if alpha > 0 {
                        (quad.iter().map(|&q| level[q + c] as u32 * level[q + 3] as u32).sum::<u32>() / alpha) as u8
                    } else {
                        120
                    };
                }
                next[i + 3] = (alpha / 4) as u8;
            }
        }
        all.extend_from_slice(&next);
        (level, lw, lh) = (next, nw, nh);
        levels += 1;
    }
    img.data = Some(all);
    img.texture_descriptor.mip_level_count = levels;
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    });
    img
}

/// Is there a house a front garden's depth behind this bit of fence line?
fn house_behind(map: &Map, p: Vec2, out: Vec2) -> bool {
    [1.5, 5.0, 9.0, 13.0, 17.0].iter().any(|&k| {
        let q = p + out * k;
        map.buildings_near(q)
            .any(|b| matches!(b.kind, BuildingKind::House | BuildingKind::Other) && q.cmpge(b.min - 3.0).all() && q.cmple(b.max + 3.0).all())
    })
}

fn fences(map: &Map, streets: &Streets, tiles: &mut Tiles, cars: &mut CarPark, home: Vec2) -> usize {
    // The way from the home pin down to the main street stays open.
    let street = map
        .roads
        .iter()
        .filter(|r| r.name == "Strada Mare" && r.kind.drivable())
        .flat_map(|r| r.pts.windows(2).map(|s| closest_on_segment(home, s[0], s[1])))
        .min_by(|a, b| a.distance(home).total_cmp(&b.distance(home)))
        .unwrap_or(home);
    let open = |p: Vec2| p.distance(home) < HOME_CLEAR || closest_on_segment(p, home, street).distance(p) < 5.0;
    // Fences already built, so two streets don't fence the same strip twice.
    let mut taken = Taken::default();
    let mut count = 0;
    for c in chains(map, |r| matches!(r.kind, RoadKind::Residential | RoadKind::Tertiary | RoadKind::Secondary)) {
        for side in [-1.0f32, 1.0] {
            let off = c.width / 2.0 + 3.0;
            let line = |s: f32| {
                let (q, d) = c.at(s);
                (q + d.perp() * side * off, d.perp() * side)
            };
            let mut plot_start = 0.0;
            while plot_start + PANEL <= c.len() {
                let (here, _) = line(plot_start);
                let seed = seed_at(here, 10);
                let panels = 5 + (seed % 5) as usize;
                let plot = plot_start;
                plot_start += panels as f32 * PANEL;
                if !is_village(map, here) || hf(seed ^ 1) < 0.08 {
                    continue;
                }
                let style = match (hf(seed ^ 2) * 100.0) as u32 {
                    0..28 => FenceStyle::Mesh,
                    28..50 => FenceStyle::Concrete,
                    50..76 => FenceStyle::Iron,
                    _ => FenceStyle::Sheet,
                };
                let tint = hash(seed ^ 3);
                // The driveway: two panels left out.
                let gate = 1 + (hash(seed ^ 4) % (panels as u64 - 3)) as usize;
                for k in 0..panels {
                    let s = plot + k as f32 * PANEL;
                    if s + PANEL > c.len() {
                        break;
                    }
                    let ((a, na), (b, _)) = (line(s), line(s + PANEL));
                    let mid = (a + b) / 2.0;
                    let chord = a.distance(b);
                    // Sharp bends stretch or fold the offset line.
                    if !(1.2..3.6).contains(&chord) || !house_behind(map, mid, na) {
                        continue;
                    }
                    let free = [a, mid, b].iter().all(|&p| streets.clear(p, 1.3) && !in_building(map, p) && !open(p));
                    if !free || near_water(map, mid) {
                        continue;
                    }
                    if k == gate || k == gate + 1 {
                        if k == gate && hf(seed ^ 5) < 0.1 {
                            // Someone's car on the driveway, nose in or backed in.
                            let centre = (a + line(s + 2.0 * PANEL).0) / 2.0 + na * 2.6;
                            let way = if hf(seed ^ 6) < 0.5 { na } else { -na };
                            cars.try_park(map, streets, tiles, centre, way, GARDEN_Y, 0.0);
                        }
                        continue;
                    }
                    if !taken.claim(mid, 1.6) {
                        continue;
                    }
                    count += 1;
                    let m = tiles.at(mid, Layer::Fence);
                    fence_panel(m, a, b, style, tint);
                    // Close the run with a post before a gate or the end of the plot.
                    if k + 1 == panels || k + 1 == gate {
                        let post = if matches!(style, FenceStyle::Iron) {
                            Vec3::new(0.17, 0.86, 0.17)
                        } else {
                            Vec3::new(0.07, 0.82, 0.07)
                        };
                        m.block(v3(b, post.y), v3((b - a).normalize_or_zero(), 0.0), post, srgb(126, 120, 110));
                    }
                }
            }
        }
    }
    count
}

// ---------------------------------------------------------------- city: shelters and lamps

fn bus_shelter(tiles: &mut Tiles, p: Vec2, d: Vec2, toward_road: Vec2) {
    let frame = srgb(64, 68, 74);
    let f = v3(d, 0.0);
    let back = -toward_road;
    let b = tiles.at(p, Layer::Solid);
    for x in [-1.7, 0.0, 1.7] {
        b.post(p + d * x + back * 0.65, 2.45, 0.04, 0.04, 4, frame);
    }
    for x in [-1.7, 1.7] {
        b.post(p + d * x - back * 0.45, 2.45, 0.04, 0.04, 4, frame);
    }
    b.block(v3(p + back * 0.05, 2.5), f, Vec3::new(1.95, 0.06, 0.85), srgb(150, 40, 36));
    b.block(v3(p + back * 0.35, 0.5), f, Vec3::new(1.2, 0.03, 0.18), srgb(130, 96, 62));
    for x in [-1.0, 1.0] {
        b.block(v3(p + d * x + back * 0.35, 0.25), f, Vec3::new(0.04, 0.23, 0.12), frame);
    }
    // The stop sign.
    let sign = p + d * 2.5 - back * 0.45;
    b.post(sign, 2.6, 0.04, 0.04, 4, srgb(150, 152, 156));
    b.block(v3(sign, 2.65), f, Vec3::new(0.27, 0.27, 0.025), srgb(30, 84, 170));
    // Glass: back wall and one end.
    let glass = srgb(96, 128, 140);
    let g = tiles.at(p, Layer::Car);
    g.block(v3(p + back * 0.65, 1.35), f, Vec3::new(1.66, 0.85, 0.015), glass);
    g.block(v3(p - d * 1.7 + back * 0.15, 1.35), f, Vec3::new(0.015, 0.85, 0.46), glass);
}

fn city_furniture(map: &Map, streets: &Streets, tiles: &mut Tiles, home: Vec2) -> (usize, usize) {
    let main = chains(map, |r| matches!(r.kind, RoadKind::Primary | RoadKind::Secondary | RoadKind::Tertiary));
    let free = |p: Vec2, m: f32| !is_village(map, p) && streets.clear(p, m) && !building_close(map, p, 0.4) && !map.in_water(p) && p.distance(home) >= HOME_CLEAR;
    let mut taken = Taken::default();
    // Shelters first, so lamps keep out of them.
    let mut stops = Taken::default();
    let mut shelters = 0;
    for c in &main {
        let mut s = 60.0 + 200.0 * hf(seed_at(c.pts[0], 20));
        while s < c.len() {
            let (q, d) = c.at(s);
            s += 420.0 + 200.0 * hf(seed_at(q, 21));
            let side = if hf(seed_at(q, 22)) < 0.5 { 1.0 } else { -1.0 };
            let right = d.perp() * side;
            let p = q + right * (c.width / 2.0 + 2.1);
            if [-1.8, 0.0, 2.6].iter().all(|&x| free(p + d * x, 0.9)) && !streets.near_junction(p, 18.0) && stops.claim(p, 30.0) {
                bus_shelter(tiles, p, d * side, -right);
                for x in [-1.8, 1.8] {
                    taken.claim(p + d * x, 1.0);
                }
                shelters += 1;
            }
        }
    }
    let pole = srgb(74, 78, 82);
    let lens = srgb(226, 224, 204);
    let mut lamps = 0;
    for c in &main {
        let mut s = 8.0 + 10.0 * hf(seed_at(c.pts[0], 23));
        while s < c.len() {
            let (q, d) = c.at(s);
            s += 30.0;
            for side in [-1.0f32, 1.0] {
                let right = d.perp() * side;
                let p = q + right * (c.width / 2.0 + 1.6);
                if !free(p, 0.7) || !taken.claim(p, 13.0) {
                    continue;
                }
                lamps += 1;
                let b = tiles.at(p, Layer::Solid);
                let inward = -right;
                let f = v3(inward, 0.0);
                let height = if c.kind == RoadKind::Tertiary { 7.4 } else { 8.2 };
                b.post(p, 0.5, 0.17, 0.15, 6, pole);
                b.post(p, height, 0.11, 0.065, 6, pole);
                b.block(v3(p + inward * 0.75, height - 0.03), f, Vec3::new(0.8, 0.04, 0.04), pole);
                b.block(v3(p + inward * 1.7, height - 0.02), f, Vec3::new(0.34, 0.085, 0.16), shade(pole, 1.25));
                let y = height - 0.115;
                let across = inward.perp();
                let corner = |x: f32, z: f32| v3(p + inward * (1.72 + x) + across * z, y);
                b.face([corner(-0.22, -0.11), corner(0.22, -0.11), corner(0.22, 0.11), corner(-0.22, 0.11)], -Vec3::Y, lens);
            }
        }
    }
    (lamps, shelters)
}

// ---------------------------------------------------------------- parked cars

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Hatch,
    Sedan,
}

impl Shape {
    fn length(self) -> f32 {
        if self == Shape::Hatch { 4.1 } else { 4.5 }
    }
}

const CAR_HALF_W: f32 = 0.87;

/// A low-poly parked car standing at `at`, wheels on height `ground`, nose along `way`.
fn car_model(m: &mut Mb, at: Vec2, way: Vec2, ground: f32, shape: Shape, paint: [f32; 4]) {
    let f = v3(way, 0.0);
    let r = f.cross(Vec3::Y);
    let origin = v3(at, ground);
    // Car frame: x forward, y up, z right.
    let w = |x: f32, y: f32, z: f32| origin + f * x + Vec3::Y * y + r * z;
    let l = shape.length() / 2.0;
    let dark = srgb(20, 20, 22);
    let glass = srgb(26, 34, 42);

    // Lower body: cross-sections from the tail to the nose: x, underside, shoulder height, half width.
    let nose = if shape == Shape::Hatch { 0.88 } else { 0.9 };
    let stations: [(f32, f32, f32, f32); 5] = [
        (-l, 0.42, 0.90, 0.78),
        (-l + 0.22, 0.24, 0.98, 0.86),
        (l - 1.15, 0.24, 0.93, CAR_HALF_W),
        (l - 0.22, 0.26, 0.73, 0.83),
        (l, 0.38, 0.62, 0.73),
    ];
    // Round the section: (z as a share of half width, height as a mix of underside and shoulder).
    let section = |(x, b, t, hw): (f32, f32, f32, f32)| {
        [
            (x, b, hw * 0.92),
            (x, b + 0.14, hw),
            (x, t - 0.13, hw),
            (x, t, hw * nose),
            (x, t, -hw * nose),
            (x, t - 0.13, -hw),
            (x, b + 0.14, -hw),
            (x, b, -hw * 0.92),
        ]
        .map(|(x, y, z)| w(x, y, z))
    };
    for s in stations.windows(2) {
        let (a, b) = (section(s[0]), section(s[1]));
        let mid = w((s[0].0 + s[1].0) / 2.0, 0.6, 0.0);
        for i in 0..7 {
            let q = [a[i], b[i], b[i + 1], a[i + 1]];
            let c = (q[0] + q[1] + q[2] + q[3]) / 4.0;
            // The sills are bare dark plastic.
            let col = if i == 0 || i == 6 { dark } else { paint };
            m.face(q, c - mid, col);
        }
    }
    for (k, st) in [stations[0], stations[4]].iter().enumerate() {
        let s = section(*st);
        let out = if k == 0 { -f } else { f };
        m.face([s[0], s[1], s[6], s[7]], out, dark);
        m.face([s[1], s[2], s[5], s[6]], out, paint);
        m.face([s[2], s[3], s[4], s[5]], out, paint);
    }

    // Greenhouse: x at the belt (rear, front) and at the roof (rear, front).
    let (belt_r, belt_f, roof_r, roof_f, belt_y_r, roof_y) = match shape {
        Shape::Hatch => (-l + 0.08, l - 1.22, -l + 0.42, l - 1.95, 0.96, 1.47),
        Shape::Sedan => (-l + 0.8, l - 1.35, -l + 1.38, l - 2.12, 0.96, 1.43),
    };
    let (bw, rw) = (0.80, 0.63);
    let belt_y_f = 0.92;
    for side in [-1.0f32, 1.0] {
        let q = [
            w(belt_r, belt_y_r, bw * side),
            w(belt_f, belt_y_f, bw * side),
            w(roof_f, roof_y, rw * side),
            w(roof_r, roof_y, rw * side),
        ];
        m.face(q, r * side + Vec3::Y * 0.3, glass);
        // The middle pillar, a whisker outside the glass.
        let x = (roof_r + roof_f) / 2.0;
        let p = |x: f32, t: f32| w(x, belt_y_r - 0.02 + (roof_y - belt_y_r + 0.02) * t, (bw + (rw - bw) * t + PROUD) * side);
        m.face([p(x - 0.05, 0.0), p(x + 0.05, 0.0), p(x + 0.05, 1.0), p(x - 0.05, 1.0)], r * side + Vec3::Y * 0.3, dark);
        // The thick rear pillar in body colour.
        let p = |x: f32, t: f32| {
            let y0 = belt_y_r - 0.02;
            w(x, y0 + (roof_y - y0) * t, (bw + (rw - bw) * t + 1.5 * PROUD) * side)
        };
        m.face([p(belt_r, 0.0), p(belt_r + 0.3, 0.0), p(roof_r + 0.14, 1.0), p(roof_r, 1.0)], r * side + Vec3::Y * 0.3, paint);
    }
    m.face([w(belt_f, belt_y_f, -bw), w(belt_f, belt_y_f, bw), w(roof_f, roof_y, rw), w(roof_f, roof_y, -rw)], f + Vec3::Y, glass);
    m.face([w(belt_r, belt_y_r, -bw), w(belt_r, belt_y_r, bw), w(roof_r, roof_y, rw), w(roof_r, roof_y, -rw)], Vec3::Y - f, glass);
    let crown = (roof_r + roof_f) / 2.0;
    for (x0, y0, x1, y1) in [(roof_r, roof_y, crown, roof_y + 0.045), (crown, roof_y + 0.045, roof_f, roof_y)] {
        m.face([w(x0, y0, -rw), w(x0, y0, rw), w(x1, y1, rw), w(x1, y1, -rw)], Vec3::Y, paint);
    }

    // Lamps and number plates, just proud of the end caps.
    for (x, out, lamp, y, half) in [(-l - PROUD, -f, srgb(150, 16, 14), 0.77, 0.75), (l + PROUD, f, srgb(222, 228, 232), 0.55, 0.70)] {
        for side in [-1.0f32, 1.0] {
            let q = |z: f32, dy: f32| w(x, y + dy, z * side);
            m.face([q(half - 0.32, -0.055), q(half, -0.055), q(half, 0.055), q(half - 0.32, 0.055)], out, lamp);
        }
        let q = |z: f32, dy: f32| w(x, 0.54 + dy, z);
        m.face([q(-0.26, -0.058), q(0.26, -0.058), q(0.26, 0.058), q(-0.26, 0.058)], out, srgb(226, 226, 222));
    }

    // Wheels: eight-sided tyres with silver hubs.
    let (radius, tyre, hub) = (0.31, srgb(16, 16, 17), srgb(150, 153, 158));
    for x in [-l + 0.78, l - 0.80] {
        for side in [-1.0f32, 1.0] {
            let (zo, zi) = ((CAR_HALF_W + 0.015) * side, (CAR_HALF_W - 0.22) * side);
            let ring = |i: usize, rad: f32, z: f32| {
                let a = (i as f32 + 0.5) / 8.0 * std::f32::consts::TAU;
                w(x + a.cos() * rad, radius + a.sin() * rad, z)
            };
            for i in 0..8 {
                let q = [ring(i, radius, zi), ring(i + 1, radius, zi), ring(i + 1, radius, zo), ring(i, radius, zo)];
                let c = (q[0] + q[1] + q[2] + q[3]) / 4.0;
                m.face(q, c - w(x, radius, (zi + zo) / 2.0), tyre);
            }
            for (rad, z, col) in [(radius, zo, tyre), (radius * 0.62, zo + PROUD * side, hub)] {
                let disc: [Vec3; 8] = std::array::from_fn(|i| ring(i, rad, z));
                m.fan(w(x, radius, z), &disc, r * side, col);
            }
        }
    }
}

/// Everything parked so far.
#[derive(Default)]
struct CarPark {
    cars: Vec<ParkedCar>,
    taken: Taken,
    home: Vec2,
}

impl CarPark {
    /// Parks a car if its footprint stays at least `road_gap` outside every road (a negative
    /// gap lets it overlap the edge of the carriageway) and clear of buildings and water.
    fn try_park(&mut self, map: &Map, streets: &Streets, tiles: &mut Tiles, at: Vec2, way: Vec2, ground: f32, road_gap: f32) {
        if at.distance(self.home) < HOME_CAR_CLEAR + 2.3 {
            return;
        }
        let seed = seed_at(at, 30);
        let shape = if hf(seed ^ 1) < 0.62 { Shape::Hatch } else { Shape::Sedan };
        let half = Vec2::new(shape.length() / 2.0, CAR_HALF_W);
        let right = way.perp();
        for x in [-1.0, 0.0, 1.0] {
            for z in [-1.0, 1.0] {
                let c = at + way * half.x * x + right * half.y * z;
                if !streets.clear(c, road_gap) || in_building(map, c) || map.in_water(c) {
                    return;
                }
            }
        }
        if !self.taken.claim(at, 3.4) {
            return;
        }
        // Silver, white, grey and black are the common ones.
        let paint = match (hf(seed ^ 2) * 100.0) as u32 {
            0..23 => srgb(176, 180, 186),
            23..44 => srgb(226, 228, 228),
            44..62 => srgb(104, 108, 114),
            62..78 => srgb(28, 29, 32),
            78..89 => srgb(32, 48, 92),
            _ => srgb(150, 28, 26),
        };
        car_model(tiles.at(at, Layer::Car), at, way, ground, shape, paint);
        self.cars.push(ParkedCar {
            pos: at,
            heading: way.y.atan2(way.x),
            half,
        });
    }
}

/// Cars along the kerbs of city side streets, thickest among the blocks of flats.
fn kerb_parking(map: &Map, streets: &Streets, tiles: &mut Tiles, cars: &mut CarPark) {
    let mut flats = HashSet::new();
    for b in map.buildings.iter().filter(|b| b.kind == BuildingKind::Apartments) {
        let c = cell((b.min + b.max) / 2.0, 48.0);
        for y in -1..=1 {
            for x in -1..=1 {
                flats.insert((c.0 + x, c.1 + y));
            }
        }
    }
    // The road surface the player's car sits on.
    let ground = crate::car::layer_road_top() - 0.04;
    for c in chains(map, |r| r.kind == RoadKind::Residential && !r.dirt && r.width >= 5.0) {
        // Half on the pavement, as parked in town: the lane stays open.
        let off = c.width / 2.0 + 0.22;
        for side in [-1.0f32, 1.0] {
            let mut s = 12.0 + 4.0 * hf(seed_at(c.pts[0], 31 + (side > 0.0) as u64));
            while s < c.len() - 12.0 {
                let (q, d) = c.at(s);
                let seed = seed_at(q, 33 + (side > 0.0) as u64);
                s += 5.6 + 1.2 * hf(seed ^ 1);
                let share = if flats.contains(&cell(q, 48.0)) { 0.30 } else { 0.085 };
                if hf(seed) > share || is_village(map, q) || streets.near_junction(q, 12.0) {
                    continue;
                }
                // Skip bends, where a straight car can't follow the kerb.
                let (before, after) = (c.at(s - 8.5).1, c.at(s - 4.0).1);
                if before.dot(after) < 0.97 {
                    continue;
                }
                let right = d.perp() * side;
                // The car's inner edge sits 0.65 m in from its own kerb, so allow a little
                // more than that; anything reaching deeper into a road is turned down.
                cars.try_park(map, streets, tiles, q + right * off, d * side, ground, -0.75);
            }
        }
    }
}

// ---------------------------------------------------------------- build

pub fn build(mut commands: Commands, map: Res<crate::MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    let started = std::time::Instant::now();
    let map = &map.0;
    let home = proj(HOME_LATLON);
    let streets = Streets::new(map);
    let mut tiles = Tiles::default();
    let mut cars = CarPark { home, ..default() };

    let poles = utility_poles(map, &streets, &mut tiles, home);
    let panels = fences(map, &streets, &mut tiles, &mut cars, home);
    let driveways = cars.cars.len();
    let (lamps, shelters) = city_furniture(map, &streets, &mut tiles, home);
    kerb_parking(map, &streets, &mut tiles, &mut cars);

    let matte = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.9,
        reflectance: 0.25,
        ..default()
    });
    let thin = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.8,
        reflectance: 0.25,
        cull_mode: None,
        ..default()
    });
    let fence = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(images.add(fence_texture())),
        alpha_mode: AlphaMode::AlphaToCoverage,
        perceptual_roughness: 0.85,
        reflectance: 0.25,
        cull_mode: None,
        ..default()
    });
    let gloss = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.28,
        reflectance: 0.55,
        ..default()
    });

    let mut triangles = [0usize; 4];
    let mut vertices = 0;
    let draws = tiles.0.len();
    for ((_, layer), b) in tiles.0 {
        triangles[layer as usize] += b.idx.len() / 3;
        vertices += b.pos.len();
        let Some(mesh) = b.mesh(layer == Layer::Fence) else { continue };
        // Small things drop out sooner. Distances are to the middle of each tile's mesh.
        let (mat, far) = match layer {
            Layer::Solid => (matte.clone(), 1500.0),
            Layer::Wire => (thin.clone(), 600.0),
            Layer::Fence => (fence.clone(), 650.0),
            Layer::Car => (gloss.clone(), 800.0),
        };
        let range = VisibilityRange {
            start_margin: 0.0..0.0,
            end_margin: far..far,
            use_aabb: true,
        };
        let mut e = commands.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(mat), range));
        if layer == Layer::Wire {
            e.insert(NotShadowCaster);
        }
    }
    info!(
        "props: {poles} utility poles, {panels} fence panels, {lamps} street lamps, {shelters} bus shelters, {} parked cars ({driveways} on driveways); {draws} meshes, {vertices} vertices, triangles solid/wire/fence/car {triangles:?}, built in {:.2?}",
        cars.cars.len(),
        started.elapsed()
    );
    commands.insert_resource(ParkedCars(cars.cars));
}

//! Moșnița Veche's street furniture: concrete utility poles with sagging lines and village
//! lamps, plot fences and gates, front gardens, fruit trees, sheds and pergolas in the
//! yards, parked cars, a bus stop on Strada Mare, and road, street name and village signs.
//! Everything is merged into one mesh per ~400 m tile and material, and placed by hashing
//! positions, so the village looks the same on every start.

use crate::map::*;
use bevy::asset::RenderAssetUsages;
#[cfg(not(target_arch = "wasm32"))]
use bevy::camera::visibility::VisibilityRange;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::{AttributeQuantization, Indices, MeshAttributeCompressionFlags, MeshCompressionArgs, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::collections::{HashMap, HashSet};
use std::f32::consts::{PI, TAU};

/// Tile edge in metres. Do not shrink it: at 220 m this world became ~5400 meshes and the web build fell from ~50 to ~17 fps (per-mesh CPU cost).
const TILE: f32 = 800.0;
/// How far a flat detail (lamp, plate, lettering) stands off the surface under it.
const PROUD: f32 = 0.02;
/// Porches reach this far out from house walls, beyond the building outline.
const PORCH: f32 = 2.0;
/// The player's home pin (the main street) as (latitude, longitude).
pub const HOME_PLOT_LATLON: (f64, f64) = (0.0, 0.0);
/// The home plot is built by hand elsewhere: no prop reaches within this many metres of
/// the pin. The one exception is the utility poles and lines along Strada Mare itself
/// (without their lamps or cables to houses).
pub const HOME_PLOT_RADIUS: f32 = 70.0;
/// Heights of the ground things stand on: back gardens, and the gravel shoulder and verge.
const GARDEN_Y: f32 = 0.03;
const VERGE_Y: f32 = crate::world::layer::ROAD - 0.03;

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

// ---------------------------------------------------------------- deterministic chance

fn hash(a: u64) -> u64 {
    let mut z = a.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A seed from a position (to half a metre) and what is being decided there.
/// The phone world (see touch::lite): the same props, built cheaper. They were 8M vertices.
fn lite() -> bool {
    crate::touch::lite()
}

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
    name: String,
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
            name: first.name.clone(),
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

    /// A triangle turned to face along `out`.
    fn tri(&mut self, a: Vec3, mut b: Vec3, mut c: Vec3, out: Vec3, col: [f32; 4]) {
        let mut n = (b - a).cross(c - a).normalize_or_zero();
        if n.dot(out) < 0.0 {
            std::mem::swap(&mut b, &mut c);
            n = -n;
        }
        let i = [self.v(a, n, col), self.v(b, n, col), self.v(c, n, col)];
        self.idx.extend_from_slice(&i);
    }

    /// An upright rectangle facing the horizontal direction `out`.
    fn rect(&mut self, c: Vec3, out: Vec3, half_w: f32, half_h: f32, col: [f32; 4]) {
        let x = out.cross(Vec3::Y).normalize_or_zero() * half_w;
        let y = Vec3::Y * half_h;
        self.face([c - x - y, c + x - y, c + x + y, c - x + y], out, col);
    }

    /// A flat stroke of lettering from `a` to `b` on a face looking along `out`.
    fn stroke(&mut self, a: Vec3, b: Vec3, out: Vec3, width: f32, col: [f32; 4]) {
        let d = (b - a).normalize_or_zero();
        let side = d.cross(out).normalize_or_zero() * width / 2.0;
        let (a, b) = (a - d * width * 0.45, b + d * width * 0.45);
        self.face([a - side, b - side, b + side, a + side], out, col);
    }

    /// A round-ish bar of radius `r` from `a` to `b`, with closed ends.
    fn beam(&mut self, a: Vec3, b: Vec3, r: f32, col: [f32; 4]) {
        let d = (b - a).normalize_or_zero();
        let u = d.any_orthonormal_vector();
        let w = d.cross(u);
        let ring = |c: Vec3| -> [Vec3; 5] { std::array::from_fn(|i| c + (u * (i as f32 / 5.0 * TAU).cos() + w * (i as f32 / 5.0 * TAU).sin()) * r) };
        let (p, q) = (ring(a), ring(b));
        for i in 0..5 {
            let j = (i + 1) % 5;
            let out = (p[i] + p[j]) / 2.0 - a;
            self.face([p[i], p[j], q[j], q[i]], out, col);
        }
        // Phones: open ends (two fans of six points each; too small to see).
        if lite() {
            return;
        }
        self.fan(a, &p, -d, shade(col, 1.25));
        self.fan(b, &q, d, shade(col, 1.25));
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
    fn panel(&mut self, a: Vec2, b: Vec2, y0: f32, y1: f32, row: u32, u: f32, col: [f32; 4]) {
        let n = v3((b - a).perp().normalize_or_zero(), 0.0);
        let (top, bottom) = ((row as f32 + 0.015) / ROWS as f32, (row as f32 + 0.985) / ROWS as f32);
        let i = [self.v(v3(a, y0), n, col), self.v(v3(b, y0), n, col), self.v(v3(b, y1), n, col), self.v(v3(a, y1), n, col)];
        for (k, uv) in i.iter().zip([[0.0, bottom], [u, bottom], [u, top], [0.0, top]]) {
            self.uv[*k as usize] = uv;
        }
        self.idx.extend_from_slice(&[i[0], i[1], i[2], i[0], i[2], i[3]]);
    }

    /// A hanging wire from `a` to `b`: two crossed ribbons following the sag.
    fn wire(&mut self, a: Vec3, b: Vec3, sag: f32, thick: f32, col: [f32; 4]) {
        // Phones: one upright ribbon in four pieces.
        let (n_steps, ribbons): (u32, usize) = if lite() { (4, 1) } else { (6, 2) };
        let d = b - a;
        let side = Vec3::new(-d.z, 0.0, d.x).normalize_or_zero();
        for (off, n) in [(Vec3::Y * thick, side), (side * thick, Vec3::Y)].into_iter().take(ribbons) {
            let first = self.pos.len() as u32;
            for i in 0..=n_steps {
                let t = i as f32 / n_steps as f32;
                let p = a + d * t - Vec3::Y * (sag * 4.0 * t * (1.0 - t));
                self.v(p - off, n, col);
                self.v(p + off, n, col);
            }
            for i in 0..n_steps {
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
        // Phones pack in pieces that are joined up (`Tiles::at`): 32-bit indices, and texture
        // coordinates left as floats, as each piece would get its own range.
        let packing = if lite() {
            MeshCompressionArgs {
                compress_indices: false,
                quantize_attributes: vec![(Mesh::ATTRIBUTE_COLOR.id, AttributeQuantization::Unorm16)].into(),
                compress_attributes: MeshAttributeCompressionFlags::COMPRESS_NORMAL,
            }
        } else {
            MeshCompressionArgs {
                compress_indices: true,
                quantize_attributes: vec![(Mesh::ATTRIBUTE_COLOR.id, AttributeQuantization::Unorm16)].into(),
                compress_attributes: MeshAttributeCompressionFlags::COMPRESS_NORMAL | MeshAttributeCompressionFlags::COMPRESS_UV0,
            }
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
    /// Poles, lamps, pillars, sheds, trunks and signs.
    Solid,
    /// Fruit, flowers and other things too small to see far off.
    Small,
    Wire,
    Fence,
    Leaf,
    /// Glossy: parked cars and shelter glass.
    Car,
}

impl Layer {
    /// Drawn with the fence picture or the leaf texture.
    fn textured(self) -> bool {
        matches!(self, Layer::Fence | Layer::Leaf)
    }
}

#[derive(Default)]
struct Tiles {
    open: HashMap<((i32, i32), Layer), Mb>,
    /// Phones: what has been packed of each tile and layer so far (see `at`).
    packed: HashMap<((i32, i32), Layer), Mesh>,
}

/// Phones: a builder is packed onto its tile's mesh once it holds this many vertices.
const CHUNK: usize = 8192;

impl Tiles {
    fn at(&mut self, p: Vec2, l: Layer) -> &mut Mb {
        let key = (cell(p, TILE), l);
        // Phones: loose vertices take ~80 bytes each (with the growing room), packed ones ~30.
        // Packing as we go kept ~150 MB of the wasm heap from being needed all at once.
        if lite() && self.open.get(&key).is_some_and(|b| b.pos.len() >= CHUNK) {
            let full = self.open.remove(&key).unwrap_or_default();
            self.pack(key, full);
        }
        self.open.entry(key).or_default()
    }

    fn pack(&mut self, key: ((i32, i32), Layer), b: Mb) {
        let Some(mesh) = b.mesh(key.1.textured()) else { return };
        match self.packed.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut e) => {
                if let Err(err) = e.get_mut().merge(&mesh) {
                    warn_once!("props: mesh not merged: {err:?}");
                }
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(mesh);
            }
        }
    }

    /// Every tile's finished mesh, by layer.
    fn finish(mut self) -> Vec<(Layer, Mesh)> {
        let open = std::mem::take(&mut self.open);
        let mut out = Vec::new();
        for (key, b) in open {
            if lite() {
                self.pack(key, b);
            } else if let Some(m) = b.mesh(key.1.textured()) {
                out.push((key.1, m));
            }
        }
        out.extend(self.packed.into_iter().map(|(key, m)| (key.1, m)));
        out
    }
}

fn v3(p: Vec2, y: f32) -> Vec3 {
    Vec3::new(p.x, y, p.y)
}

/// Does something reaching `reach` metres from `p` stay off the home plot?
fn off_home_plot(home: Vec2, p: Vec2, reach: f32) -> bool {
    p.distance(home) >= HOME_PLOT_RADIUS + reach
}

/// The same for something stretched from `a` to `b`.
fn span_off_home_plot(home: Vec2, a: Vec2, b: Vec2, reach: f32) -> bool {
    off_home_plot(home, closest_on_segment(home, a, b), reach)
}

/// Distance between the segments `a`-`b` and `c`-`d`.
fn segment_gap(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> f32 {
    if crossing(a, b, c, d).is_some() {
        return 0.0;
    }
    let near = |p: Vec2, x: Vec2, y: Vec2| closest_on_segment(p, x, y).distance(p);
    near(a, c, d).min(near(b, c, d)).min(near(c, a, b)).min(near(d, a, b))
}

/// Where along `a`-`b` (0..1) it crosses `c`-`d`.
fn crossing(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> Option<f32> {
    let (r, s) = (b - a, d - c);
    let den = r.perp_dot(s);
    if den.abs() < 1e-6 {
        return None;
    }
    let t = (c - a).perp_dot(s) / den;
    let u = (c - a).perp_dot(r) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some(t)
}

const KEEP_CELL: f32 = 24.0;
/// Widest margin `Capsules::hits` can be asked about.
const KEEP_PAD: f32 = 4.0;

/// Segments with a radius, in a grid: places other things must stay out of.
#[derive(Default)]
struct Capsules {
    cells: HashMap<(i32, i32), Vec<(Vec2, Vec2, f32)>>,
}

impl Capsules {
    fn add(&mut self, a: Vec2, b: Vec2, r: f32) {
        let pad = Vec2::splat(r + KEEP_PAD);
        let (lo, hi) = (cell(a.min(b) - pad, KEEP_CELL), cell(a.max(b) + pad, KEEP_CELL));
        for y in lo.1..=hi.1 {
            for x in lo.0..=hi.0 {
                self.cells.entry((x, y)).or_default().push((a, b, r));
            }
        }
    }

    fn spot(&mut self, p: Vec2, r: f32) {
        self.add(p, p, r);
    }

    /// Does a circle of radius `margin` (at most KEEP_PAD) at `p` touch anything?
    fn hits(&self, p: Vec2, margin: f32) -> bool {
        self.cells
            .get(&cell(p, KEEP_CELL))
            .is_some_and(|v| v.iter().any(|&(a, b, r)| closest_on_segment(p, a, b).distance_squared(p) < (r + margin) * (r + margin)))
    }

    /// Does the segment `c`-`d` (a few metres long) come within `margin` of anything?
    fn crosses(&self, c: Vec2, d: Vec2, margin: f32) -> bool {
        self.cells
            .get(&cell((c + d) / 2.0, KEEP_CELL))
            .is_some_and(|v| v.iter().any(|&(a, b, r)| segment_gap(a, b, c, d) < r + margin))
    }
}

// ---------------------------------------------------------------- house paths and drives

/// A path from a front door, or a drive from a garage, out to the street.
#[derive(Clone, Copy)]
struct Drive {
    /// At the house.
    at: Vec2,
    /// At the edge of the asphalt.
    end: Vec2,
    width: f32,
    garage: bool,
}

/// The same numbers world.rs draws for each building, so its doors can be found again.
struct Dice {
    seed: u64,
    n: u64,
}

impl Dice {
    fn f(&mut self) -> f32 {
        self.n += 1;
        hf(self.seed ^ self.n.wrapping_mul(0x2545_F491_4F6C_DD1D))
    }
    fn chance(&mut self, p: f32) -> bool {
        self.f() < p
    }
    fn index(&mut self, n: usize) -> usize {
        ((self.f() * n as f32) as usize).min(n - 1)
    }
}

fn signed_area(r: &[Vec2]) -> f32 {
    (0..r.len()).map(|i| r[i].perp_dot(r[(i + 1) % r.len()])).sum::<f32>() / 2.0
}

fn centroid(r: &[Vec2]) -> Vec2 {
    r.iter().copied().sum::<Vec2>() / r.len() as f32
}

#[derive(Clone, Copy, PartialEq)]
enum Use {
    House,
    Outbuilding,
    Other,
}

fn use_of(bl: &Building) -> Use {
    let footprint = signed_area(&bl.ring).abs();
    match bl.kind {
        BuildingKind::Church => Use::Other,
        BuildingKind::Shed => Use::Outbuilding,
        BuildingKind::Industrial if footprint < 90.0 => Use::Outbuilding,
        BuildingKind::Industrial => Use::Other,
        _ if footprint < 48.0 || bl.height < 3.0 => Use::Outbuilding,
        _ if footprint > 420.0 => Use::Other,
        _ => Use::House,
    }
}

/// The wall looking at the street, as (start, direction along, outward, length).
fn front_wall(map: &Map, ring: &[Vec2], mid: Vec2) -> Option<(Vec2, Vec2, Vec2, f32)> {
    let n = ring.len();
    let turn = signed_area(ring).signum();
    let street = map.nearest_road(mid, 45.0).map(|r| (r.0 - mid).normalize_or_zero()).unwrap_or(Vec2::Y);
    (0..n)
        .filter_map(|i| {
            let (a, c) = if turn > 0.0 { (ring[(i + 1) % n], ring[i]) } else { (ring[i], ring[(i + 1) % n]) };
            let len = a.distance(c);
            let out = -(ring[(i + 1) % n] - ring[i]).normalize_or_zero().perp() * turn;
            (len > 2.2).then(|| (a, (c - a) / len, out, len))
        })
        .max_by(|a, b| (a.2.dot(street) * a.3.min(7.0)).total_cmp(&(b.2.dot(street) * b.3.min(7.0))))
}

/// Where the front door or garage door of building `i` is: its place on the wall, which way
/// it faces and whether it is a garage. This follows the dice rolls in world.rs's `house`
/// and `outbuilding`; if those change, gates drift off their paths but nothing breaks.
fn doorway(map: &Map, bl: &Building) -> Option<(Vec2, Vec2, bool)> {
    let mut dice = Dice { seed: hash(bl.id ^ 0xB1D), n: 0 };
    let c = centroid(&bl.ring);
    match use_of(bl) {
        // Old village houses have their door on the yard side and no path to the street.
        Use::House if crate::world::old_kind(map, bl).is_some() => None,
        Use::House => {
            let two = bl.height >= 4.8;
            dice.f();
            if two {
                dice.f();
            }
            dice.f(); // window frames
            if !(11..=14).contains(&dice.index(20)) {
                dice.f(); // shutter colour
            }
            dice.f(); // plinth
            if two {
                dice.f();
            }
            let (a, along, out, len) = front_wall(map, &bl.ring, c)?;
            let t = if len < 4.4 { len / 2.0 } else { len * (0.3 + 0.4 * dice.f()) };
            Some((a + along * t + out * 0.9, out, false))
        }
        Use::Outbuilding => {
            dice.f();
            dice.f();
            if dice.index(6) >= 3 {
                // Rendered walls take their colour from the seed, with no extra roll.
            }
            let (a, along, out, len) = front_wall(map, &bl.ring, c)?;
            let garage = map.nearest_road(c, 26.0).is_some() && len > 2.9 && dice.chance(0.7);
            garage.then(|| (a + along * len / 2.0, out, true))
        }
        Use::Other => None,
    }
}

/// All the paths and drives world.rs paints, as it routes them.
fn house_drives(map: &Map) -> Vec<Drive> {
    let clear_way = |a: Vec2, b: Vec2| {
        let n = (a.distance(b) / 1.5).ceil().max(1.0) as i32;
        (1..=n).all(|k| !in_building(map, a.lerp(b, k as f32 / n as f32)))
    };
    map.buildings
        .iter()
        .filter_map(|bl| {
            let (at, out, garage) = doorway(map, bl)?;
            let (near, _, road) = map.nearest_road(at + out * 4.0, 26.0)?;
            let to = near - at;
            if to.normalize_or_zero().dot(out) < 0.55 || to.length() > 24.0 {
                return None;
            }
            let ahead = to.dot(out);
            let half = road.width / 2.0;
            let end = at + out * (ahead - half + 0.1).max(0.0) + (to - out * ahead) * (1.0 - half / ahead.max(0.1)).clamp(0.0, 1.0);
            (end.distance(at) >= 0.8 && clear_way(at + out * 0.3, end)).then_some(Drive {
                at,
                end,
                width: if garage { 2.8 } else { 1.2 },
                garage,
            })
        })
        .collect()
}

/// Everything the placing passes need to ask about.
struct Site<'a> {
    map: &'a Map,
    streets: Streets,
    home: Vec2,
    /// The bus stops, sign posts and poles.
    keep: Capsules,
    /// House paths and drives.
    paths: Capsules,
    drives: Vec<Drive>,
    /// Where world.rs plants its garden trees, near enough.
    trees: Capsules,
}

/// world.rs's garden trees and bushes (some it leaves out; keeping clear of all is harmless).
fn garden_trees(map: &Map) -> Capsules {
    let mut out = Capsules::default();
    for b in &map.buildings {
        if signed_area(&b.ring).abs() < 48.0 {
            continue;
        }
        let c = (b.min + b.max) / 2.0;
        let reach = (b.max - b.min).max_element() / 2.0;
        for k in 0..4u64 {
            let s = hash(b.id << 8 | k);
            if hf(s) <= 0.36 {
                out.spot(c + Vec2::from_angle(hf(s ^ 1) * TAU) * (reach + 2.2 + 8.0 * hf(s ^ 2)), 1.0);
            }
        }
    }
    out
}

fn home_street_point(map: &Map, home: Vec2) -> Vec2 {
    map.roads
        .iter()
        .filter(|r| r.name == "Strada Mare" && r.kind.drivable())
        .flat_map(|r| r.pts.windows(2).map(|s| closest_on_segment(home, s[0], s[1])))
        .min_by(|a, b| a.distance(home).total_cmp(&b.distance(home)))
        .unwrap_or(home)
}

/// County roads and Strada Mare have painted ditches along them (as in world.rs).
fn ditched(kind: RoadKind, name: &str) -> bool {
    matches!(kind, RoadKind::Secondary | RoadKind::Tertiary) || name == "Strada Mare"
}

// ---------------------------------------------------------------- poles, wires and lamps

const POLE_H: f32 = 9.0;

/// Concrete poles along one side of the village streets, three wires sagging between them,
/// a lamp on every other one and now and then a cable dropping to a house.
fn utility_poles(site: &mut Site, tiles: &mut Tiles) -> (usize, usize, Vec<Vec2>) {
    let map = site.map;
    let concrete = srgb(172, 168, 158);
    let steel = srgb(112, 114, 116);
    let arm = srgb(92, 90, 86);
    let insulator = srgb(214, 214, 206);
    let cable = srgb(34, 34, 36);
    let mut taken = Taken::default();
    let (mut count, mut lamps) = (0, 0);
    let mut placed = Vec::new();
    for c in chains(map, |r| matches!(r.kind, RoadKind::Residential | RoadKind::Tertiary | RoadKind::Secondary)) {
        if c.len() < 20.0 {
            continue;
        }
        // One side only: whichever faces north-east-ish, however the way was drawn.
        let ends = c.pts[c.pts.len() - 1] - c.pts[0];
        let side = if ends.perp().dot(Vec2::new(0.35, -1.0)) >= 0.0 { 1.0 } else { -1.0 };
        // Beside a ditch the poles stand between the shoulder and the near bank.
        let off = c.width / 2.0 + if ditched(c.kind, &c.name) { 1.45 } else { 2.2 };
        let mut last: Option<(Vec2, Vec2)> = None;
        // Only the main street's own line may pass through the home plot.
        let main_line = c.name == "Strada Mare";
        let mut s = 6.0 + 8.0 * hf(seed_at(c.pts[0], 1));
        let mut n = 0;
        while s < c.len() {
            let (q, d) = c.at(s);
            s += 35.0;
            let right = d.perp() * side;
            let p = q + right * off;
            // A spot on a side road, a drive or in a wall is left out; the wires span it.
            if !site.streets.clear(p, 0.5)
                || building_close(map, p, 0.3)
                || near_water(map, p)
                || !(main_line || off_home_plot(site.home, p, 0.7))
                || site.keep.hits(p, 0.3)
                || site.paths.hits(p, 0.2)
                || !taken.claim(p, 14.0)
            {
                continue;
            }
            count += 1;
            n += 1;
            placed.push(p);
            let seed = seed_at(p, 2);
            let b = tiles.at(p, Layer::Solid);
            b.post(p, POLE_H, 0.18, 0.105, if lite() { 5 } else { 7 }, shade(concrete, 0.9 + 0.2 * hf(seed)));
            let across = v3(right, 0.0);
            b.block(v3(p, POLE_H - 0.3), across, Vec3::new(0.62, 0.05, 0.05), arm);
            if n % 2 == 0 && off_home_plot(site.home, p, 2.0) {
                // The village street light: a bent steel arm out over the road.
                lamps += 1;
                let inward = -right;
                let (foot, knee, head) = (v3(p + inward * 0.1, 6.6), v3(p + inward * 0.6, 7.15), v3(p + inward * 1.35, 7.25));
                b.beam(foot, knee, 0.03, steel);
                b.beam(knee, head, 0.03, steel);
                let f = v3(inward, 0.0);
                b.block(v3(p + inward * 1.55, 7.25), f, Vec3::new(0.3, 0.075, 0.13), srgb(150, 154, 156));
                let across = inward.perp();
                let lens = |x: f32, z: f32| v3(p + inward * (1.58 + x) + across * z, 7.25 - 0.075 - PROUD);
                b.face([lens(-0.18, -0.09), lens(0.18, -0.09), lens(0.18, 0.09), lens(-0.18, 0.09)], -Vec3::Y, srgb(234, 230, 206));
            }
            // Insulators are tiny: one flat piece each, gone with the wires.
            let w = tiles.at(p, Layer::Wire);
            for o in [-0.52, 0.0, 0.52] {
                let y = if o == 0.0 { POLE_H + 0.02 } else { POLE_H - 0.25 };
                let q = p + right * o;
                w.face(
                    [v3(q - right * 0.04, y), v3(q + right * 0.04, y), v3(q + right * 0.04, y + 0.16), v3(q - right * 0.04, y + 0.16)],
                    v3(d, 0.0),
                    insulator,
                );
            }
            if let Some((prev, prev_right)) = last {
                if prev.distance(p) < 80.0 && (main_line || span_off_home_plot(site.home, prev, p, 0.6)) {
                    let w = tiles.at((prev + p) / 2.0, Layer::Wire);
                    // Keep the wires from crossing if the road's direction has swung round.
                    let flip = if prev_right.dot(right) < 0.0 { -1.0 } else { 1.0 };
                    let sag = 0.25 + prev.distance(p) * 0.008;
                    for o in [-0.52, 0.0, 0.52] {
                        let y = if o == 0.0 { POLE_H + 0.17 } else { POLE_H - 0.1 };
                        w.wire(v3(prev + prev_right * o * flip, y), v3(p + right * o, y), sag, 0.011, cable);
                    }
                    // A thinner telephone cable lower down, drooping more.
                    w.wire(v3(prev, 6.15), v3(p, 6.15), sag * 1.5, 0.012, cable);
                }
            }
            // Service drop to the nearest house wall.
            if hf(seed ^ 7) < 0.55 {
                let mut best: Option<(f32, Vec2, f32)> = None;
                for k in [4.0, 10.0, 16.0] {
                    for along in [-8.0, 0.0, 8.0] {
                        for bl in map.buildings_near(p + right * k + d * along).filter(|b| use_of(b) == Use::House) {
                            for i in 0..bl.ring.len() {
                                let w = closest_on_segment(p, bl.ring[i], bl.ring[(i + 1) % bl.ring.len()]);
                                let dist = w.distance(p);
                                if dist < 20.0 && best.is_none_or(|b| dist < b.0) {
                                    best = Some((dist, w, bl.height.clamp(3.2, 6.0) - 0.3));
                                }
                            }
                        }
                    }
                }
                if let Some((dist, wall, h)) = best.filter(|b| span_off_home_plot(site.home, p, b.1, 0.2)) {
                    tiles.at(p, Layer::Wire).wire(v3(p, POLE_H - 1.0), v3(wall, h), 0.15 + dist * 0.012, 0.008, cable);
                }
            }
            last = Some((p, right));
        }
    }
    for p in &placed {
        site.keep.spot(*p, 0.3);
    }
    (count, lamps, placed)
}

// ---------------------------------------------------------------- plants

/// An icosahedron's corners and faces, once subdivided if `fine`, all on the unit sphere.
fn ball(fine: bool) -> (Vec<Vec3>, Vec<[usize; 3]>) {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let mut v: Vec<Vec3> = [
        (-1.0, t, 0.0),
        (1.0, t, 0.0),
        (-1.0, -t, 0.0),
        (1.0, -t, 0.0),
        (0.0, -1.0, t),
        (0.0, 1.0, t),
        (0.0, -1.0, -t),
        (0.0, 1.0, -t),
        (t, 0.0, -1.0),
        (t, 0.0, 1.0),
        (-t, 0.0, -1.0),
        (-t, 0.0, 1.0),
    ]
    .iter()
    .map(|&(x, y, z)| Vec3::new(x, y, z).normalize())
    .collect();
    let mut f: Vec<[usize; 3]> = vec![
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    if fine {
        let mut mids = HashMap::new();
        let mut out = Vec::new();
        for [a, b, c] in f {
            let mut mid = |i: usize, j: usize, v: &mut Vec<Vec3>| {
                *mids.entry((i.min(j), i.max(j))).or_insert_with(|| {
                    v.push(((v[i] + v[j]) / 2.0).normalize());
                    v.len() - 1
                })
            };
            let (ab, bc, ca) = (mid(a, b, &mut v), mid(b, c, &mut v), mid(c, a, &mut v));
            out.extend([[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]);
        }
        f = out;
    }
    (v, f)
}

struct Balls {
    coarse: (Vec<Vec3>, Vec<[usize; 3]>),
    fine: (Vec<Vec3>, Vec<[usize; 3]>),
}

/// A lumpy mass of leaves. `taper` above zero pulls the top in to a point.
fn foliage(m: &mut Mb, mesh: &(Vec<Vec3>, Vec<[usize; 3]>), c: Vec3, radius: Vec3, taper: f32, col: [f32; 4], seed: u64) {
    let first = m.pos.len() as u32;
    for (i, v) in mesh.0.iter().enumerate() {
        let lump = 0.8 + 0.4 * hf(seed ^ (i as u64).wrapping_mul(0x9E37));
        let narrow = 1.0 - taper * (v.y * 0.5 + 0.5);
        let p = c + Vec3::new(v.x * narrow, v.y, v.z * narrow) * radius * lump;
        let n = (*v / radius.max(Vec3::splat(0.05))).normalize_or_zero();
        // Darker underneath, as leaves shade each other.
        m.v(p, n, shade(col, 0.78 + 0.28 * (v.y * 0.5 + 0.5)));
        *m.uv.last_mut().unwrap() = [(p.x + p.z * 0.57) / 0.9, (p.y + p.z * 0.42) / 0.9];
    }
    for f in &mesh.1 {
        m.idx.extend(f.map(|i| first + i as u32));
    }
}

/// Small bright points (fruit, flowers) dotted over a ball of radius `r` at `c`.
fn dots(m: &mut Mb, c: Vec3, r: Vec3, n: u64, size: f32, col: [f32; 4], seed: u64) {
    // Phones: a third of them, a little bigger.
    let (n, size) = if lite() { (n.div_ceil(3), size * 1.3) } else { (n, size) };
    for k in 0..n {
        let s = hash(seed ^ (k << 7));
        let a = hf(s) * TAU;
        let y = hf(s ^ 1) * 1.5 - 0.6;
        let ring = (1.0 - y * y).max(0.0).sqrt();
        let out = Vec3::new(a.cos() * ring, y, a.sin() * ring);
        let p = c + out * r;
        let u = out.any_orthonormal_vector();
        let w = out.cross(u);
        let tip = p + out * size;
        let base = [p + u * size, p - u * size * 0.5 + w * size * 0.87, p - u * size * 0.5 - w * size * 0.87];
        // Phones: one flat triangle a dot.
        if lite() {
            m.tri(base[0], base[1], base[2], out, col);
            continue;
        }
        for i in 0..3 {
            let (a, b) = (base[i], base[(i + 1) % 3]);
            m.tri(tip, a, b, (tip + a + b) / 3.0 - p, col);
        }
    }
}

const GREENS: [(u8, u8, u8); 6] = [(86, 128, 52), (104, 144, 58), (74, 112, 50), (122, 150, 60), (92, 132, 66), (134, 146, 56)];

fn green(seed: u64) -> [f32; 4] {
    let (r, g, b) = GREENS[(hash(seed) % 6) as usize];
    srgb(r, g, b)
}

fn bush(tiles: &mut Tiles, balls: &Balls, p: Vec2, r: f32, seed: u64) {
    let c = v3(p, r * 0.65);
    let radius = Vec3::new(r, r * 0.82, r);
    foliage(tiles.at(p, Layer::Leaf), if r > 0.68 { &balls.fine } else { &balls.coarse }, c, radius, 0.0, green(seed), seed);
    // Hydrangea, roses or lilac on some.
    if hf(seed ^ 3) < 0.28 {
        let petal = [srgb(236, 232, 224), srgb(196, 44, 56), srgb(224, 108, 150), srgb(140, 120, 196), srgb(238, 196, 52)][(hash(seed ^ 4) % 5) as usize];
        dots(tiles.at(p, Layer::Small), c, radius * 0.97, 14, 0.07, petal, seed);
    }
}

/// A clipped conifer, as beside many Romanian front doors and fences.
fn thuja(tiles: &mut Tiles, balls: &Balls, p: Vec2, h: f32, seed: u64) {
    let col = shade(srgb(62, 104, 54), 0.9 + 0.25 * hf(seed));
    foliage(tiles.at(p, Layer::Leaf), &balls.fine, v3(p, h * 0.5), Vec3::new(h * 0.19, h * 0.52, h * 0.19), 0.75, col, seed);
}

/// A patch of garden flowers.
fn flowers(tiles: &mut Tiles, balls: &Balls, p: Vec2, seed: u64) {
    let r = 0.3 + 0.25 * hf(seed);
    foliage(tiles.at(p, Layer::Leaf), &balls.coarse, v3(p, 0.1), Vec3::new(r, 0.17, r), 0.0, green(seed ^ 1), seed);
    let petals = [srgb(232, 52, 48), srgb(246, 190, 30), srgb(240, 240, 234), srgb(216, 70, 160), srgb(246, 120, 30)];
    let one = petals[(hash(seed ^ 2) % 5) as usize];
    let two = petals[(hash(seed ^ 3) % 5) as usize];
    let b = tiles.at(p, Layer::Small);
    dots(b, v3(p, 0.14), Vec3::new(r, 0.18, r), 9, 0.06, one, seed ^ 4);
    dots(b, v3(p, 0.14), Vec3::new(r * 0.7, 0.2, r * 0.7), 5, 0.055, two, seed ^ 5);
}

/// A yard fruit tree: apple, plum, apricot, pear or cherry, with a whitewashed trunk.
fn fruit_tree(tiles: &mut Tiles, balls: &Balls, p: Vec2, seed: u64) {
    let s = 0.82 + 0.4 * hf(seed);
    let bark = srgb(96, 74, 56);
    let wood = tiles.at(p, Layer::Solid);
    wood.post(p, 1.5 * s, 0.12 * s, 0.09 * s, if lite() { 4 } else { 6 }, bark);
    if hf(seed ^ 1) < 0.6 && !lite() {
        // Limewashed against sun and insects, the village habit.
        wood.post(p, 0.75 * s, 0.128 * s, 0.118 * s, 6, srgb(228, 226, 216));
    }
    let fork = v3(p, 1.35 * s);
    let leaf = green(seed ^ 2);
    let (fruit, fruits) = [
        (srgb(196, 36, 32), 18),
        (srgb(86, 40, 112), 21),
        (srgb(236, 140, 28), 18),
        (srgb(196, 190, 56), 12),
        (srgb(136, 12, 26), 24),
    ][(hash(seed ^ 3) % 5) as usize];
    for k in 0..3u64 {
        let a = Vec2::from_angle(hf(seed ^ 4) * TAU + k as f32 * 2.1);
        let tip = fork + Vec3::new(a.x * 0.65, 0.7 + 0.35 * hf(seed ^ (5 + k)), a.y * 0.65) * s;
        if !lite() {
            tiles.at(p, Layer::Solid).beam(fork, tip, 0.045 * s, bark);
        }
        let r = Vec3::new(0.95, 0.74, 0.95) * s * (0.85 + 0.3 * hf(seed ^ (9 + k)));
        foliage(tiles.at(p, Layer::Leaf), &balls.fine, tip, r, 0.0, shade(leaf, 0.92 + 0.08 * k as f32), seed ^ (k * 77));
        dots(tiles.at(p, Layer::Small), tip, r * 0.98, fruits / 3, 0.055, fruit, seed ^ (k * 13));
    }
}

/// A clipped hedge from `a` to `b`: a rounded body with a ragged surface.
fn hedge(tiles: &mut Tiles, a: Vec2, b: Vec2, tall: f32, seed: u64) {
    let steps: u32 = if lite() { 2 } else { 4 };
    // The cross-section: (across, up) as shares of the half-width and height.
    const SHAPE: [(f32, f32); 6] = [(-0.8, 0.0), (-1.0, 0.55), (-0.62, 0.97), (0.62, 0.97), (1.0, 0.55), (0.8, 0.0)];
    let col = shade(srgb(70, 112, 48), 0.9 + 0.25 * hf(seed));
    let side = (b - a).normalize_or_zero().perp();
    let m = tiles.at((a + b) / 2.0, Layer::Leaf);
    let first = m.pos.len() as u32;
    let n = SHAPE.len() as u32;
    for i in 0..=steps {
        let p = a.lerp(b, i as f32 / steps as f32);
        for (k, (x, y)) in SHAPE.iter().enumerate() {
            // Lumps follow the position, so neighbouring panels meet.
            let h = seed_at(p, 40 + k as u64);
            let lump = 0.86 + 0.28 * hf(h);
            let at = v3(p + side * (x * 0.36 * lump), y * tall * (0.93 + 0.14 * hf(h ^ 1)));
            m.v(at, Vec3::new(side.x * x, y - 0.35, side.y * x).normalize_or_zero(), shade(col, 0.74 + 0.34 * y));
            *m.uv.last_mut().unwrap() = [(at.x + at.z * 0.57) / 0.9, (at.y + at.z * 0.42) / 0.9];
        }
    }
    for i in 0..steps {
        for k in 0..n - 1 {
            let q = first + i * n + k;
            m.idx.extend_from_slice(&[q, q + n, q + n + 1, q, q + n + 1, q + 1]);
        }
    }
    // Close both ends.
    for ring in [first, first + steps * n] {
        for k in 1..n - 1 {
            m.idx.extend_from_slice(&[ring, ring + k, ring + k + 1]);
        }
    }
}

/// A wooden garden shed with a tin gable roof.
fn shed(tiles: &mut Tiles, p: Vec2, axis: Vec2, seed: u64) {
    let half = Vec2::new(1.15 + 0.35 * hf(seed), 0.95 + 0.2 * hf(seed ^ 1));
    let h = 1.95 + 0.25 * hf(seed ^ 2);
    let boards = [srgb(146, 108, 72), srgb(116, 86, 62), srgb(150, 140, 124), srgb(128, 58, 42), srgb(98, 112, 92)][(hash(seed ^ 3) % 5) as usize];
    let tin = [srgb(128, 122, 116), srgb(150, 80, 56), srgb(96, 102, 108), srgb(78, 96, 78)][(hash(seed ^ 4) % 4) as usize];
    let (u, v) = (axis, axis.perp());
    let m = tiles.at(p, Layer::Solid);
    m.block(v3(p, h / 2.0), v3(u, 0.0), Vec3::new(half.x, h / 2.0, half.y), boards);
    // Batten lines on the long walls, a door and a little window.
    for side in [-1.0f32, 1.0].into_iter().filter(|_| !lite()) {
        let n = v * side;
        let mut x = -half.x + 0.2;
        while x < half.x {
            m.rect(v3(p + u * x + n * (half.y + PROUD * 0.5), h / 2.0), v3(n, 0.0), 0.015, h / 2.0, shade(boards, 0.7));
            x += 0.28;
        }
    }
    let front = v * (half.y + PROUD);
    m.rect(v3(p + front - u * half.x * 0.35, 0.86), v3(v, 0.0), 0.42, 0.86, shade(boards, 0.55));
    m.rect(v3(p + front + u * half.x * 0.5, 1.3), v3(v, 0.0), 0.24, 0.2, srgb(54, 66, 78));
    // Gable roof with a short overhang.
    let (ex, ez, rise) = (half.x + 0.18, half.y + 0.22, 0.55);
    let corner = |x: f32, z: f32, y: f32| v3(p + u * x + v * z, y);
    for side in [-1.0f32, 1.0] {
        let q = [corner(-ex, ez * side, h - 0.04), corner(ex, ez * side, h - 0.04), corner(ex, 0.0, h + rise), corner(-ex, 0.0, h + rise)];
        m.face(q, v3(v * side, 1.5), shade(tin, if side > 0.0 { 1.0 } else { 0.88 }));
        m.tri(
            corner(half.x * side, -half.y, h),
            corner(half.x * side, half.y, h),
            corner(half.x * side, 0.0, h + rise - 0.1),
            v3(u * side, 0.0),
            shade(boards, 0.9),
        );
    }
}

/// A grape arbour: posts, wires, a roof of vine leaves and hanging bunches.
fn pergola(tiles: &mut Tiles, balls: &Balls, p: Vec2, axis: Vec2, seed: u64) {
    let (u, v) = (axis, axis.perp());
    let iron = srgb(96, 92, 86);
    let b = tiles.at(p, Layer::Solid);
    for x in [-1.7, 0.0, 1.7] {
        for z in [-1.1, 1.1] {
            b.post(p + u * x + v * z, 2.2, 0.035, 0.035, 4, iron);
        }
        b.beam(v3(p + u * x - v * 1.1, 2.2), v3(p + u * x + v * 1.1, 2.2), 0.025, iron);
    }
    for z in [-1.1, 0.0, 1.1] {
        b.beam(v3(p - u * 1.7 + v * z, 2.2), v3(p + u * 1.7 + v * z, 2.2), 0.025, iron);
    }
    for k in 0..11u64 {
        let s = hash(seed ^ (k << 9));
        let at = p + u * (hf(s) * 3.2 - 1.6) + v * (hf(s ^ 1) * 2.0 - 1.0);
        let leaf = shade(srgb(112, 148, 52), 0.85 + 0.3 * hf(s ^ 2));
        foliage(tiles.at(at, Layer::Leaf), &balls.coarse, v3(at, 2.3), Vec3::new(0.62, 0.16, 0.62), 0.0, leaf, s);
        if hf(s ^ 3) < 0.6 {
            let grape = if hash(seed) % 2 == 0 { srgb(72, 42, 96) } else { srgb(176, 188, 84) };
            dots(tiles.at(at, Layer::Small), v3(at, 2.02), Vec3::new(0.07, 0.13, 0.07), 9, 0.045, grape, s ^ 4);
        }
    }
}

/// Split firewood stacked against the winter.
fn woodpile(tiles: &mut Tiles, p: Vec2, axis: Vec2, seed: u64) {
    let m = tiles.at(p, Layer::Small);
    // Phones: one stack (the 15 logs were 480 vertices).
    if lite() {
        m.block(v3(p, 0.31), v3(axis, 0.0), Vec3::new(0.66, 0.31, 0.32), shade(srgb(150, 112, 72), 0.85 + 0.2 * hf(seed)));
        return;
    }
    for row in 0..3 {
        let n = 6 - row;
        for k in 0..n {
            let s = hash(seed ^ ((row * 16 + k) as u64));
            let x = (k as f32 - (n - 1) as f32 / 2.0) * 0.23;
            let c = v3(p + axis * x, 0.12 + row as f32 * 0.2);
            let side = v3(axis.perp(), 0.0) * (0.3 + 0.05 * hf(s));
            m.beam(c - side, c + side, 0.1 + 0.02 * hf(s ^ 1), shade(srgb(150, 112, 72), 0.75 + 0.4 * hf(s ^ 2)));
        }
    }
}

/// Fruit trees, bushes, flowers, sheds, arbours and woodpiles round the houses.
fn yards(site: &mut Site, tiles: &mut Tiles, balls: &Balls) -> [usize; 3] {
    let map = site.map;
    let mut taken = Capsules::default();
    let (mut trees, mut sheds, mut arbours) = (0, 0, 0);
    for bl in &map.buildings {
        if use_of(bl) != Use::House {
            continue;
        }
        let c = (bl.min + bl.max) / 2.0;
        let reach = (bl.max - bl.min).max_element() / 2.0;
        let Some((near, _, _)) = map.nearest_road(c, 45.0) else { continue };
        let back = (c - near).normalize_or_zero();
        let edge = longest_edge(&bl.ring);
        let (mut has_shed, mut has_arbour) = (false, false);
        for k in 0..5u64 {
            let s = hash((bl.id << 12) ^ k ^ 0x9A2D);
            let at = c + Vec2::from_angle(hf(s ^ 1) * TAU) * (reach + 1.4 + 9.0 * hf(s ^ 2));
            let pick = hf(s ^ 3);
            // What goes here, and how much room it needs.
            let (what, r) = match pick {
                _ if pick < 0.1 && !has_shed => (0, 1.7),
                _ if pick < 0.15 && !has_arbour => (1, 2.1),
                _ if pick < 0.33 => (2, 1.35),
                _ if pick < 0.55 => (3, 0.7),
                _ if pick < 0.63 => (4, 0.8),
                _ if pick < 0.68 => (5, 1.1),
                _ => continue,
            };
            // world.rs lays vegetable beds straight behind many houses: leave that strip.
            let rel = at - c;
            if rel.dot(back) > 0.0 && rel.perp_dot(back).abs() < 5.5 && what != 2 {
                continue;
            }
            let ring = (0..6).map(|j| at + Vec2::from_angle(j as f32 * TAU / 6.0) * r);
            let clear = std::iter::once(at).chain(ring).all(|q| !in_building(map, q))
                && !building_close(map, at, r * 0.8)
                && site.streets.clear(at, SEG_PAD)
                && !site.paths.hits(at, r.min(KEEP_PAD) + 0.2)
                && !site.keep.hits(at, r)
                && !site.trees.hits(at, r)
                && !taken.hits(at, r)
                && !near_water(map, at);
            if !clear || !off_home_plot(site.home, at, 3.0) {
                continue;
            }
            taken.spot(at, r);
            match what {
                0 => {
                    has_shed = true;
                    sheds += 1;
                    shed(tiles, at, edge, s);
                }
                1 => {
                    has_arbour = true;
                    arbours += 1;
                    pergola(tiles, balls, at, edge, s);
                }
                2 => {
                    trees += 1;
                    fruit_tree(tiles, balls, at, s);
                }
                3 => bush(tiles, balls, at, 0.4 + 0.45 * hf(s ^ 5), s),
                4 => flowers(tiles, balls, at, s),
                _ => woodpile(tiles, at, edge, s),
            }
        }
    }
    [trees, sheds, arbours]
}

fn longest_edge(ring: &[Vec2]) -> Vec2 {
    (0..ring.len())
        .map(|i| ring[(i + 1) % ring.len()] - ring[i])
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .unwrap_or(Vec2::X)
        .normalize_or_zero()
}

// ---------------------------------------------------------------- fences and gates

#[derive(Clone, Copy, PartialEq)]
enum FenceStyle {
    Mesh,
    Concrete,
    Iron,
    Sheet,
    Wood,
    Hedge,
}

/// The colours one household chose.
#[derive(Clone, Copy)]
struct Plot {
    style: FenceStyle,
    tint: u64,
}

impl Plot {
    fn new(seed: u64) -> Plot {
        use FenceStyle::*;
        let style = match (hf(seed ^ 2) * 100.0) as u32 {
            0..20 => Mesh,
            20..36 => Concrete,
            36..56 => Iron,
            56..71 => Sheet,
            71..89 => Wood,
            _ => Hedge,
        };
        Plot { style, tint: hash(seed ^ 3) }
    }

    fn pick(&self, list: &[(u8, u8, u8)], salt: u64) -> [f32; 4] {
        let (r, g, b) = list[(hash(self.tint ^ salt) % list.len() as u64) as usize];
        srgb(r, g, b)
    }

    /// The fence's own colour.
    fn colour(&self) -> [f32; 4] {
        use FenceStyle::*;
        match self.style {
            Mesh => self.pick(&[(150, 156, 156), (86, 122, 90), (72, 76, 80)], 1),
            // Shows both the low wall (light) and the ironwork (dark) of the picture.
            Iron => self.pick(&[(214, 200, 176), (176, 110, 84), (182, 178, 170), (226, 218, 200)], 1),
            Concrete => self.pick(&[(186, 182, 172), (200, 190, 170), (164, 162, 156), (214, 208, 192)], 1),
            Sheet => self.pick(&[(108, 74, 58), (92, 98, 106), (136, 56, 46), (66, 92, 72), (72, 66, 62)], 1),
            Wood => self.pick(&[(172, 126, 80), (130, 92, 62), (190, 160, 118), (232, 228, 214), (112, 74, 48)], 1),
            Hedge => srgb(70, 112, 48),
        }
    }

    /// Pillar (or gate post) colour and half-width.
    fn pillar(&self) -> ([f32; 4], f32) {
        use FenceStyle::*;
        match self.style {
            Mesh => (srgb(110, 114, 112), 0.07),
            Wood | Hedge => (srgb(104, 74, 52), 0.09),
            Iron => (self.colour(), 0.19),
            Concrete => (shade(self.colour(), 0.9), 0.17),
            Sheet => (self.pick(&[(180, 110, 84), (190, 184, 170), (150, 140, 128)], 2), 0.18),
        }
    }
}

/// One fence panel from `a` to `b`, with its post at `a`.
fn fence_panel(tiles: &mut Tiles, a: Vec2, b: Vec2, plot: Plot) {
    use FenceStyle::*;
    let mid = (a + b) / 2.0;
    if plot.style == Hedge {
        hedge(tiles, a, b, 1.2 + 0.35 * hf(plot.tint), plot.tint);
        return;
    }
    let along = v3((b - a).normalize_or_zero(), 0.0);
    // The picture is 2.5 m long: shorter panels show part of it, not a squeezed copy.
    let u = (a.distance(b) / 2.5).min(1.08);
    let colour = plot.colour();
    let m = tiles.at(mid, Layer::Fence);
    if lite() {
        // Phones: two faces of the post (8 vertices; the box was 20 of a panel's 24).
        let (row, y, post) = match plot.style {
            Mesh => (0, (0.1, 1.5), (0.045, 1.56, 0.85)),
            Iron => (1, (0.0, 1.62), (0.15, 1.72, 1.0)),
            Concrete => (2, (0.06, 1.58), (0.09, 1.64, 0.85)),
            Sheet => (3, (0.12, 1.56), (0.065, 1.64, 0.65)),
            _ => (4, (0.06, 1.42), (0.06, 1.44, 0.7)),
        };
        post_faces(m, a, (b - a).normalize_or_zero(), post.0, post.1, shade(colour, post.2));
        m.panel(a, b, y.0, y.1, row, u, colour);
        return;
    }
    match plot.style {
        Mesh => {
            m.block(v3(a, 0.78), along, Vec3::new(0.045, 0.78, 0.045), shade(colour, 0.85));
            m.panel(a, b, 0.1, 1.5, 0, u, colour);
        }
        Iron => {
            m.block(v3(a, 0.86), along, Vec3::new(0.15, 0.86, 0.15), colour);
            m.panel(a, b, 0.0, 1.62, 1, u, colour);
        }
        Concrete => {
            m.block(v3(a, 0.82), along, Vec3::new(0.09, 0.82, 0.09), shade(colour, 0.85));
            m.panel(a, b, 0.06, 1.58, 2, u, colour);
        }
        Sheet => {
            m.block(v3(a, 0.82), along, Vec3::new(0.065, 0.82, 0.065), shade(colour, 0.65));
            m.panel(a, b, 0.12, 1.56, 3, u, colour);
        }
        Wood => {
            m.block(v3(a, 0.72), along, Vec3::new(0.06, 0.72, 0.06), shade(colour, 0.7));
            m.panel(a, b, 0.06, 1.42, 4, u, colour);
        }
        Hedge => {}
    }
}

/// Phones: a square post `half` wide at `p` on a fence line running along `along`, as just the
/// two faces that look along the line: driving down a street, those are the ones in view (its
/// faces towards the street and the yard are seen edge-on, and lie in the panel's own plane).
fn post_faces(m: &mut Mb, p: Vec2, along: Vec2, half: f32, h: f32, col: [f32; 4]) {
    let (u, n) = (along * half, along.perp() * half);
    for side in [-1.0f32, 1.0] {
        let q = p + u * side;
        m.face([v3(q - n, 0.0), v3(q + n, 0.0), v3(q + n, h), v3(q - n, h)], v3(u * side, 0.0), col);
    }
}

/// A post or pillar that ends a run of fence or flanks a gate.
fn pillar(tiles: &mut Tiles, p: Vec2, along: Vec2, plot: Plot, tall: f32) {
    let (colour, half) = plot.pillar();
    let m = tiles.at(p, Layer::Solid);
    let f = v3(along, 0.0);
    let masonry = half > 0.15;
    let h = if masonry { tall } else { tall - 0.15 };
    // Phones: a thin post is two faces, like the panel posts.
    if lite() && !masonry {
        post_faces(m, p, along, half, h, colour);
        return;
    }
    m.block(v3(p, h / 2.0), f, Vec3::new(half, h / 2.0, half), colour);
    if masonry && !lite() {
        m.block(v3(p, h + 0.04), f, Vec3::new(half + 0.05, 0.04, half + 0.05), shade(colour, 0.72));
    }
}

/// A closed gate across a path (one leaf) or a drive (two), between pillars.
fn gate(tiles: &mut Tiles, a: Vec2, b: Vec2, plot: Plot) {
    use FenceStyle::*;
    let along = (b - a).normalize_or_zero();
    let wooden = matches!(plot.style, Wood | Hedge);
    let (row, colour) = if wooden {
        (6, plot.pick(&[(166, 116, 70), (118, 80, 52), (186, 148, 100), (92, 60, 40)], 4))
    } else {
        (5, plot.pick(&[(96, 66, 52), (74, 80, 88), (128, 50, 42), (58, 84, 66), (48, 48, 52), (150, 146, 138)], 4))
    };
    let leaves = if a.distance(b) > 2.2 { 2 } else { 1 };
    for k in 0..leaves {
        let (t0, t1) = (k as f32 / leaves as f32, (k + 1) as f32 / leaves as f32);
        let (p, q) = (a.lerp(b, t0) + along * 0.04, a.lerp(b, t1) - along * 0.04);
        let m = tiles.at((p + q) / 2.0, Layer::Fence);
        m.panel(p, q, 0.08, 1.72, row, 1.0, colour);
    }
    for p in [a, b] {
        pillar(tiles, p, along, plot, 1.95);
    }
}

/// Is there a house a front garden's depth behind this bit of fence line?
fn house_behind(map: &Map, p: Vec2, out: Vec2) -> bool {
    [1.5, 5.0, 9.0, 13.0, 17.0].iter().any(|&k| {
        let q = p + out * k;
        map.buildings_near(q)
            .any(|b| matches!(b.kind, BuildingKind::House | BuildingKind::Other | BuildingKind::Shed) && q.cmpge(b.min - 3.0).all() && q.cmple(b.max + 3.0).all())
    })
}

/// A shrub, flowers, a clipped conifer or a small fruit tree just inside the fence.
fn front_garden(site: &Site, tiles: &mut Tiles, balls: &Balls, p: Vec2, seed: u64) {
    let map = site.map;
    let pick = hf(seed ^ 1);
    let r = if pick < 0.08 { 1.1 } else { 0.5 };
    // Porches reach 1.9 m out from the walls.
    if !off_home_plot(site.home, p, 2.6) || building_close(map, p, r + 1.2) || site.paths.hits(p, r) || !site.streets.clear(p, 3.0) || site.keep.hits(p, r) || site.trees.hits(p, r * 0.5) {
        return;
    }
    match pick {
        _ if pick < 0.08 => fruit_tree(tiles, balls, p, seed),
        _ if pick < 0.42 => bush(tiles, balls, p, 0.32 + 0.26 * hf(seed ^ 2), seed),
        _ if pick < 0.62 => thuja(tiles, balls, p, 1.2 + 1.5 * hf(seed ^ 2), seed),
        _ => flowers(tiles, balls, p, seed),
    }
}

/// A plain fence running back from the street between two plots.
fn side_fence(site: &Site, tiles: &mut Tiles, from: Vec2, back: Vec2, seed: u64) -> usize {
    let style = match seed % 10 {
        0..5 => FenceStyle::Mesh,
        5..7 => FenceStyle::Wood,
        7..8 => FenceStyle::Concrete,
        _ => return 0,
    };
    let plot = Plot { style, tint: hash(seed ^ 8) };
    let want = 3 + (hash(seed ^ 9) % 6) as usize;
    let mut built = 0;
    for k in 0..want {
        let (a, b) = (from + back * (k as f32 * 2.5), from + back * ((k + 1) as f32 * 2.5));
        let free = [a.lerp(b, 0.15), (a + b) / 2.0, b]
            .iter()
            .all(|&p| site.streets.clear(p, 1.3) && !building_close(site.map, p, 0.4) && !near_water(site.map, p));
        if !free || !span_off_home_plot(site.home, a, b, 0.45) || site.paths.crosses(a, b, 0.7) || site.keep.crosses(a, b, 0.3) {
            break;
        }
        fence_panel(tiles, a, b, plot);
        built += 1;
    }
    if built > 0 && plot.style != FenceStyle::Hedge {
        pillar(tiles, from + back * (built as f32 * 2.5), back, Plot { style: FenceStyle::Mesh, ..plot }, 1.65);
    }
    built
}

/// Fences along the plot fronts, with a gate wherever a path or drive comes through.
/// Every panel and gate built also goes into `walls`, so the car can't drive through them.
fn fences(site: &mut Site, tiles: &mut Tiles, balls: &Balls, walls: &mut Vec<(Vec2, Vec2)>) -> (usize, usize) {
    let map = site.map;
    // Fences already built, so two streets don't fence the same strip twice.
    let mut fenced = Capsules::default();
    let (mut panels, mut gates) = (0, 0);
    let mut drive_grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, d) in site.drives.iter().enumerate() {
        let (lo, hi) = (cell(d.at.min(d.end) - 4.0, 32.0), cell(d.at.max(d.end) + 4.0, 32.0));
        for y in lo.1..=hi.1 {
            for x in lo.0..=hi.0 {
                drive_grid.entry((x, y)).or_default().push(i);
            }
        }
    }
    for c in chains(map, |r| matches!(r.kind, RoadKind::Residential | RoadKind::Tertiary | RoadKind::Secondary | RoadKind::Primary)) {
        for side in [-1.0f32, 1.0] {
            // Outside the ditch where there is one.
            let off = c.width / 2.0 + if ditched(c.kind, &c.name) { 3.35 } else { 3.0 };
            let line = |s: f32| {
                let (q, d) = c.at(s);
                (q + d.perp() * side * off, d.perp() * side)
            };
            // Where paths and drives cross the fence line: (from, to) in metres along it.
            let mut openings: Vec<(f32, f32)> = Vec::new();
            let mut s = 0.0;
            while s < c.len() {
                let t = (s + 2.0).min(c.len());
                let (a, b) = (line(s).0, line(t).0);
                for &i in drive_grid.get(&cell((a + b) / 2.0, 32.0)).into_iter().flatten() {
                    let d = site.drives[i];
                    if let Some(k) = crossing(a, b, d.at, d.end) {
                        let at = s + (t - s) * k;
                        let half = if d.garage { 1.7 } else { 0.75 };
                        openings.push((at - half, at + half));
                    }
                }
                s = t;
            }
            openings.sort_by(|a, b| a.0.total_cmp(&b.0));
            openings.dedup_by(|next, last| {
                let overlap = next.0 < last.1 + 0.35;
                if overlap {
                    last.1 = last.1.max(next.1);
                }
                overlap
            });
            let mut mine = Vec::new();
            let free = |a: Vec2, b: Vec2, site: &Site, fenced: &Capsules| {
                let mid = (a + b) / 2.0;
                let chord = a.distance(b);
                // Sharp bends stretch or fold the offset line.
                (0.2..4.2).contains(&chord)
                    && [a, mid, b].iter().all(|&p| site.streets.clear(p, 1.3) && !in_building(map, p))
                    && ![a, mid, b].iter().any(|&p| building_close(map, p, PORCH))
                    && !site.keep.crosses(a, b, 0.15)
                    && !fenced.hits(mid, 0.9)
                    && !near_water(map, mid)
                    && span_off_home_plot(site.home, a, b, 0.45)
            };
            let mut start = 0.0;
            let mut last_built = false;
            while start + 2.0 <= c.len() {
                let (here, back) = line(start);
                let seed = seed_at(here, 10);
                let end = (start + 12.0 + 13.0 * hf(seed ^ 6)).min(c.len());
                let plot = Plot::new(seed);
                let bare = hf(seed ^ 1) < 0.07;
                if last_built && house_behind(map, here, back) && !openings.iter().any(|o| start > o.0 - 0.6 && start < o.1 + 0.6) {
                    panels += side_fence(site, tiles, here, back, hash(seed ^ 11));
                }
                last_built = false;
                // Walk the plot front: fence up to each opening, then the gate.
                let mut s = start;
                let mut o = openings.partition_point(|o| o.1 <= start);
                while s < end - 0.3 {
                    let opening = openings.get(o).copied().filter(|g| g.0 < end);
                    let stop = opening.map_or(end, |g| g.0.max(s));
                    if stop - s > 0.3 && !bare {
                        let n = ((stop - s) / 2.6).ceil().max(1.0);
                        let step = (stop - s) / n;
                        let mut open_run: Option<(Vec2, Vec2)> = None;
                        for k in 0..n as usize {
                            let ((a, na), (b, _)) = (line(s + k as f32 * step), line(s + (k + 1) as f32 * step));
                            let mid = (a + b) / 2.0;
                            if free(a, b, site, &fenced) && house_behind(map, mid, na) {
                                fence_panel(tiles, a, b, plot);
                                panels += 1;
                                last_built = true;
                                mine.push((a, b));
                                open_run = Some((b, (b - a).normalize_or_zero()));
                                let g = seed_at(mid, 12);
                                if hf(g) < 0.2 {
                                    front_garden(site, tiles, balls, mid + na * (0.85 + 0.9 * hf(g ^ 3)) + (b - a) * (hf(g ^ 4) - 0.5), g);
                                }
                            } else if let Some((p, d)) = open_run.take() {
                                if plot.style != FenceStyle::Hedge {
                                    pillar(tiles, p, d, plot, 1.7);
                                }
                            }
                        }
                        if let Some((p, d)) = open_run {
                            if plot.style != FenceStyle::Hedge {
                                pillar(tiles, p, d, plot, 1.7);
                            }
                        }
                    }
                    let Some(g) = opening else { break };
                    let (a, b) = (line(g.0).0, line(g.1).0);
                    if free(a, b, site, &fenced) {
                        gate(tiles, a, b, plot);
                        gates += 1;
                        last_built = true;
                        mine.push((a, b));
                    }
                    s = g.1;
                    o += 1;
                }
                // A gate that overran the plot belongs to this one: start the next after it.
                start = s.max(end);
            }
            for (a, b) in mine {
                fenced.add(a, b, 0.5);
                walls.push((a, b));
            }
        }
    }
    (panels, gates)
}

// ---------------------------------------------------------------- lettering

/// A road-sign alphabet drawn with straight strokes on a grid 4 wide and 6 tall. Strokes
/// are polylines of "xy" digit pairs, separated by `|`.
fn glyph(c: char) -> (&'static str, f32) {
    let s = match c {
        'A' => "00 04 26 44 40|02 42",
        'B' => "00 06 36 45 44 33 03|33 42 41 30 00",
        'C' => "45 36 16 05 01 10 30 41",
        'D' => "00 06 26 44 42 20 00",
        'E' => "46 06 00 40|03 33",
        'F' => "46 06 00|03 33",
        'G' => "45 36 16 05 01 10 30 41 43 23",
        'H' => "00 06|40 46|03 43",
        'I' => return ("00 06", 0.0),
        'J' => "46 41 30 10 01",
        'K' => "00 06|46 02|13 40",
        'L' => "06 00 40",
        'M' => "00 06 23 46 40",
        'N' => "00 06 40 46",
        'O' => "10 01 05 16 36 45 41 30 10",
        'P' => "00 06 36 45 44 33 03",
        'Q' => "10 01 05 16 36 45 41 30 10|22 40",
        'R' => "00 06 36 45 44 33 03|23 40",
        'S' => "45 36 16 05 04 13 33 42 41 30 10 01",
        'T' => "06 46|26 20",
        'U' => "06 01 10 30 41 46",
        'V' => "06 20 46",
        'W' => "06 10 23 30 46",
        'X' => "00 46|06 40",
        'Y' => "06 23 46|23 20",
        'Z' => "06 46 00 40",
        '0' => "10 01 05 16 36 45 41 30 10",
        '1' => "15 26 20|10 30",
        '2' => "05 16 36 45 44 00 40",
        '3' => "05 16 36 45 44 33 13|33 42 41 30 10 01",
        '4' => "30 36 02 42",
        '5' => "46 06 03 33 42 41 30 10 01",
        '6' => "45 36 16 05 01 10 30 41 42 33 03",
        '7' => "06 46 20",
        '8' => "13 04 05 16 36 45 44 33 13 02 01 10 30 41 42 33",
        '9' => "01 10 30 41 45 36 16 05 04 13 43",
        '-' => return ("03 23", 2.0),
        '.' => return ("00 01", 0.0),
        _ => return ("", 2.0),
    };
    (s, 4.0)
}

/// A letter, and the accent it carries: breve, circumflex or comma below.
fn split_accent(c: char) -> (char, Option<&'static [(f32, f32)]>) {
    const BREVE: &[(f32, f32)] = &[(1.0, 8.0), (1.5, 7.2), (2.5, 7.2), (3.0, 8.0)];
    const HAT: &[(f32, f32)] = &[(1.0, 7.1), (2.0, 8.0), (3.0, 7.1)];
    const HAT_I: &[(f32, f32)] = &[(-0.9, 7.1), (0.0, 8.0), (0.9, 7.1)];
    const COMMA: &[(f32, f32)] = &[(2.3, -0.8), (1.5, -2.0)];
    match c {
        'Ă' | 'Ã' => ('A', Some(BREVE)),
        'Â' => ('A', Some(HAT)),
        'Î' => ('I', Some(HAT_I)),
        'Ș' | 'Ş' => ('S', Some(COMMA)),
        'Ț' | 'Ţ' => ('T', Some(COMMA)),
        'É' => ('E', None),
        c => (c, None),
    }
}

/// How wide `text` is when set `height` tall.
fn text_width(text: &str, height: f32) -> f32 {
    let units: f32 = text.to_uppercase().chars().map(|c| glyph(split_accent(c).0).1 + 1.7).sum();
    (units - 1.7).max(0.0) * height / 6.0
}

/// Writes `text` in capitals, centred on `centre`, on a face looking along `out`.
fn lettering(m: &mut Mb, centre: Vec3, out: Vec3, text: &str, height: f32, col: [f32; 4]) {
    let unit = height / 6.0;
    // To the reader's right.
    let right = (-out).cross(Vec3::Y).normalize_or_zero();
    let origin = centre - right * (text_width(text, height) / 2.0) - Vec3::Y * (height / 2.0);
    let mut x = 0.0;
    for c in text.to_uppercase().chars() {
        let (base, accent) = split_accent(c);
        let (strokes, wide) = glyph(base);
        let at = |gx: f32, gy: f32| origin + right * ((x + gx) * unit) + Vec3::Y * (gy * unit);
        for line in strokes.split('|').filter(|l| !l.is_empty()) {
            let pts: Vec<Vec3> = line.split(' ').map(|p| at((p.as_bytes()[0] - b'0') as f32, (p.as_bytes()[1] - b'0') as f32)).collect();
            for s in pts.windows(2) {
                m.stroke(s[0], s[1], out, unit * 0.95, col);
            }
        }
        if let Some(a) = accent {
            for s in a.windows(2) {
                m.stroke(at(s[0].0, s[0].1), at(s[1].0, s[1].1), out, unit * 0.85, col);
            }
        }
        x += wide + 1.7;
    }
}

// ---------------------------------------------------------------- road signs

const SIGN_RED: (u8, u8, u8) = (204, 28, 32);
const SIGN_BLUE: (u8, u8, u8) = (22, 78, 168);

fn rgb(c: (u8, u8, u8)) -> [f32; 4] {
    srgb(c.0, c.1, c.2)
}

/// The face of a sign: a point `x` to the reader's right and `y` up from `c`, `layer` steps
/// proud of the plate.
#[derive(Clone, Copy)]
struct Face {
    c: Vec3,
    out: Vec3,
}

impl Face {
    fn at(&self, x: f32, y: f32, layer: f32) -> Vec3 {
        self.c + (-self.out).cross(Vec3::Y) * x + Vec3::Y * y + self.out * (PROUD * 0.6 * layer)
    }

    fn shape(&self, m: &mut Mb, pts: &[(f32, f32)], layer: f32, col: [f32; 4]) {
        let ring: Vec<Vec3> = pts.iter().map(|&(x, y)| self.at(x, y, layer)).collect();
        let centre = ring.iter().copied().sum::<Vec3>() / ring.len() as f32;
        m.fan(centre, &ring, self.out, col);
    }

    fn rect(&self, m: &mut Mb, x: f32, y: f32, hw: f32, hh: f32, layer: f32, col: [f32; 4]) {
        self.shape(m, &[(x - hw, y - hh), (x + hw, y - hh), (x + hw, y + hh), (x - hw, y + hh)], layer, col);
    }

    fn disc(&self, m: &mut Mb, x: f32, y: f32, r: f32, layer: f32, col: [f32; 4]) {
        let ring: Vec<(f32, f32)> = (0..20).map(|i| (x + (i as f32 / 20.0 * TAU).cos() * r, y + (i as f32 / 20.0 * TAU).sin() * r)).collect();
        self.shape(m, &ring, layer, col);
    }

    fn line(&self, m: &mut Mb, a: (f32, f32), b: (f32, f32), width: f32, layer: f32, col: [f32; 4]) {
        m.stroke(self.at(a.0, a.1, layer), self.at(b.0, b.1, layer), self.out, width, col);
    }

    /// A triangle sign of side `s`, point up or down, red-bordered white with a grey back.
    fn triangle(&self, m: &mut Mb, s: f32, point_up: bool) {
        let k = if point_up { 1.0 } else { -1.0 };
        let tri = |r: f32| [(0.0, k * r), (-r * 0.866, -k * r * 0.5), (r * 0.866, -k * r * 0.5)];
        let r = s / 3f32.sqrt();
        self.shape(m, &tri(r), 1.0, rgb(SIGN_RED));
        self.shape(m, &tri(r * 0.7), 2.0, srgb(240, 240, 236));
        Face { c: self.c, out: -self.out }.shape(m, &tri(r), 0.2, srgb(130, 132, 134));
    }
}

/// A galvanised post for a sign.
fn sign_post(m: &mut Mb, p: Vec2, height: f32) {
    m.post(p, height, 0.038, 0.038, 6, srgb(150, 154, 158));
}

/// A sign goes here if there is room beside the road for it.
fn sign_spot(site: &mut Site, p: Vec2) -> bool {
    let ok = site.streets.clear(p, 0.35) && !building_close(site.map, p, 0.4) && !site.keep.hits(p, 0.4) && !site.paths.hits(p, 0.3) && !site.map.in_water(p) && off_home_plot(site.home, p, 0.6);
    if ok {
        site.keep.spot(p, 0.3);
    }
    ok
}

fn rank(r: &Road) -> u8 {
    match r.kind {
        RoadKind::Motorway | RoadKind::Primary => 5,
        RoadKind::Secondary => 4,
        RoadKind::Tertiary => 3,
        RoadKind::Residential => 2,
        RoadKind::Service => 1,
        _ => 0,
    }
}

fn point_key(p: Vec2) -> (i32, i32) {
    ((p.x * 10.0).round() as i32, (p.y * 10.0).round() as i32)
}

/// The point `s` metres from the start of a polyline, and the direction there.
fn along_pts(pts: &[Vec2], mut s: f32) -> (Vec2, Vec2) {
    for w in pts.windows(2) {
        let len = w[0].distance(w[1]);
        let d = (w[1] - w[0]).normalize_or_zero();
        if s <= len {
            return (w[0] + d * s, d);
        }
        s -= len;
    }
    (pts[pts.len() - 1], (pts[pts.len() - 1] - pts[pts.len() - 2]).normalize_or_zero())
}

/// Give-way triangles where a side street meets a county road.
fn give_way_signs(site: &mut Site, tiles: &mut Tiles) -> usize {
    let map = site.map;
    let mut major: HashMap<(i32, i32), (u8, &str)> = HashMap::new();
    for r in map.roads.iter().filter(|r| !r.dirt && (rank(r) >= 3 || r.name == "Strada Mare")) {
        for p in &r.pts {
            let e = major.entry(point_key(*p)).or_insert((0, ""));
            if rank(r).max(3) > e.0 {
                *e = (rank(r).max(3), &r.name);
            }
        }
    }
    let mut taken = Taken::default();
    let mut count = 0;
    for r in map.roads.iter().filter(|r| !r.dirt && !r.bridge && (1..=3).contains(&rank(r)) && r.name != "Strada Mare") {
        let length: f32 = r.pts.windows(2).map(|s| s[0].distance(s[1])).sum();
        if length < 16.0 {
            continue;
        }
        for at_start in [true, false] {
            // Traffic on a one-way street only reaches its last point.
            if at_start && r.oneway {
                continue;
            }
            let end = if at_start { r.pts[0] } else { r.pts[r.pts.len() - 1] };
            let Some(&(big, name)) = major.get(&point_key(end)) else { continue };
            if big <= rank(r) || (!r.name.is_empty() && name == r.name) {
                continue;
            }
            let mut pts = r.pts.clone();
            if !at_start {
                pts.reverse();
            }
            // Far enough back to clear the big road's ditch and fence line.
            for back in [9.0, 11.0, 13.5] {
                let (q, d) = along_pts(&pts, back);
                let toward = -d;
                let p = q + toward.perp() * (r.width / 2.0 + 1.25);
                if sign_spot(site, p) && taken.claim(p, 12.0) {
                    count += 1;
                    let b = tiles.at(p, Layer::Solid);
                    sign_post(b, p, 2.3);
                    Face {
                        c: v3(p - toward * 0.05, 2.3),
                        out: v3(-toward, 0.0),
                    }
                    .triangle(b, 0.85, false);
                    break;
                }
            }
        }
    }
    count
}

/// Warnings before each speed hump, with a 30 limit, and crossing signs at the tables.
fn hump_signs(site: &mut Site, tiles: &mut Tiles) -> usize {
    let map = site.map;
    let mut count = 0;
    for bump in &map.bumps {
        // Both ways: `going` is the direction of the traffic being warned.
        for going in [bump.dir, -bump.dir] {
            // The farther ones are for humps next to the home plot.
            for back in [30.0, 26.0, 36.0, 22.0, 44.0, 54.0, 66.0] {
                let Some((q, d, road)) = map.nearest_road(bump.pos - going * back, 12.0) else { continue };
                let d = if d.dot(going) < 0.0 { -d } else { d };
                let p = q + d.perp() * (road.width / 2.0 + 1.2);
                if !sign_spot(site, p) {
                    continue;
                }
                count += 1;
                let b = tiles.at(p, Layer::Solid);
                sign_post(b, p, 3.0);
                let out = v3(-d, 0.0);
                let warn = Face { c: v3(p - d * 0.05, 2.75), out };
                warn.triangle(b, 0.95, true);
                // The two humps.
                let black = srgb(24, 24, 26);
                let hump = [
                    (-0.25, -0.17),
                    (-0.2, -0.1),
                    (-0.13, -0.075),
                    (-0.06, -0.1),
                    (0.0, -0.15),
                    (0.06, -0.1),
                    (0.13, -0.075),
                    (0.2, -0.1),
                    (0.25, -0.17),
                ];
                warn.shape(b, &hump, 3.0, black);
                let limit = Face { c: v3(p - d * 0.05, 1.9), out };
                limit.disc(b, 0.0, 0.0, 0.32, 1.0, rgb(SIGN_RED));
                limit.disc(b, 0.0, 0.0, 0.25, 2.0, srgb(240, 240, 236));
                lettering(b, limit.at(0.0, 0.0, 3.0), out, "30", 0.24, black);
                Face { c: limit.c, out: -out }.disc(b, 0.0, 0.0, 0.32, 0.2, srgb(130, 132, 134));
                break;
            }
            if bump.table {
                let side = going.perp();
                let p = bump.pos - going * 2.6 + side * (bump.width / 2.0 + 1.15);
                if sign_spot(site, p) {
                    count += 1;
                    let b = tiles.at(p, Layer::Solid);
                    sign_post(b, p, 2.5);
                    let out = v3(-going, 0.0);
                    let f = Face { c: v3(p - going * 0.05, 2.45), out };
                    f.rect(b, 0.0, 0.0, 0.34, 0.34, 1.0, rgb(SIGN_BLUE));
                    f.shape(b, &[(-0.28, -0.22), (0.28, -0.22), (0.0, 0.28)], 2.0, srgb(240, 240, 236));
                    // Someone stepping out.
                    let black = srgb(24, 24, 26);
                    f.disc(b, 0.015, 0.09, 0.035, 3.0, black);
                    for (a, c) in [
                        ((0.0, 0.05), (-0.02, -0.06)),
                        ((-0.02, -0.06), (-0.09, -0.18)),
                        ((-0.02, -0.06), (0.06, -0.17)),
                        ((-0.005, 0.02), (-0.08, -0.04)),
                        ((-0.005, 0.02), (0.07, -0.01)),
                    ] {
                        f.line(b, a, c, 0.032, 3.0, black);
                    }
                    for x in [-0.12, -0.02, 0.08, 0.18] {
                        f.line(b, (x - 0.025, -0.2), (x + 0.025, -0.2), 0.022, 3.0, black);
                    }
                    Face { c: f.c, out: -out }.rect(b, 0.0, 0.0, 0.34, 0.34, 0.2, srgb(130, 132, 134));
                }
            }
        }
    }
    count
}

/// A blue street-name plate, lettered on both faces, running along `along`.
fn name_plate(m: &mut Mb, c: Vec3, along: Vec2, name: &str) {
    let h = 0.13;
    let half = text_width(name, h) / 2.0 + 0.11;
    let across = along.perp();
    for side in [-1.0f32, 1.0] {
        let f = Face { c, out: v3(across * side, 0.0) };
        f.rect(m, 0.0, 0.0, half, 0.135, 0.5, srgb(236, 236, 232));
        f.rect(m, 0.0, 0.0, half - 0.025, 0.11, 1.5, rgb(SIGN_BLUE));
        lettering(m, f.at(0.0, 0.0, 2.5), f.out, name, h, srgb(244, 244, 240));
    }
}

/// Street names on posts at the corners where named streets meet.
fn street_name_signs(site: &mut Site, tiles: &mut Tiles) -> usize {
    let map = site.map;
    // At each shared point: each named street there, with a direction leading away along it.
    let mut corners: HashMap<(i32, i32), (Vec2, Vec<(&str, Vec2, f32)>)> = HashMap::new();
    for r in map
        .roads
        .iter()
        .filter(|r| r.kind.drivable() && r.kind != RoadKind::Track && r.name.starts_with("Strada") | r.name.starts_with("Calea") | r.name.starts_with("Drumul") | r.name.starts_with("Aleea"))
    {
        for i in 0..r.pts.len() {
            let to = if i + 1 < r.pts.len() { r.pts[i + 1] } else { r.pts[i - 1] };
            let e = corners.entry(point_key(r.pts[i])).or_insert((r.pts[i], Vec::new()));
            if !e.1.iter().any(|s| s.0 == r.name) {
                e.1.push((&r.name, (to - r.pts[i]).normalize_or_zero(), r.width));
            }
        }
    }
    let mut keys: Vec<_> = corners.keys().copied().collect();
    keys.sort();
    let mut taken = Taken::default();
    let mut seen = HashSet::new();
    let mut count = 0;
    for key in keys {
        let (at, streets) = &corners[&key];
        if streets.len() < 2 {
            continue;
        }
        let (a, b) = (streets[0], streets[1]);
        let (lo, hi) = if a.0 < b.0 { (a.0, b.0) } else { (b.0, a.0) };
        if a.1.perp_dot(b.1).abs() < 0.35 || seen.contains(&(lo, hi)) {
            continue;
        }
        // Try the four corners.
        'corner: for (sa, sb) in [(1.0f32, 1.0f32), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
            for extra in [1.1, 2.0] {
                let sin = a.1.perp_dot(b.1).abs();
                let p = *at + a.1 * sa * ((b.2 / 2.0 + extra) / sin) + b.1 * sb * ((a.2 / 2.0 + extra) / sin);
                // The plates stick out about 3 m from the post.
                if off_home_plot(site.home, p, 3.5) && sign_spot(site, p) && taken.claim(p, 30.0) {
                    seen.insert((lo, hi));
                    count += 1;
                    let m = tiles.at(p, Layer::Solid);
                    sign_post(m, p, 2.72);
                    for (i, s) in [a, b].iter().enumerate() {
                        let reach = text_width(s.0, 0.13) / 2.0 + 0.15;
                        let toward = s.1 * if i == 0 { sa } else { sb };
                        name_plate(m, v3(p + toward * reach, 2.62 - i as f32 * 0.31), s.1, s.0);
                    }
                    break 'corner;
                }
            }
        }
    }
    count
}

/// The white village sign: the name coming in, struck through on the way out.
fn locality_sign(site: &mut Site, tiles: &mut Tiles, near: Vec2, village: Vec2, name: &str) -> usize {
    let map = site.map;
    let Some((q, d, road)) = map.nearest_road(near, 120.0) else { return 0 };
    // `inward` leads into the village.
    let inward = if d.dot(village - q) < 0.0 { -d } else { d };
    let mut count = 0;
    for (going, leaving) in [(inward, false), (-inward, true)] {
        for slide in [0.0, 4.0, -4.0, 9.0, -9.0, 15.0] {
            let at = q + d * slide;
            let h = 0.3;
            let half = text_width(name, h) / 2.0 + 0.2;
            let p = at + going.perp() * (road.width / 2.0 + 1.0 + half);
            let posts = [p - going.perp() * half * 0.7, p + going.perp() * half * 0.7];
            if !posts.iter().all(|&s| off_home_plot(site.home, s, 2.5) && site.streets.clear(s, 0.3) && !building_close(map, s, 0.4)) {
                continue;
            }
            for s in posts {
                site.keep.spot(s, 0.5);
                sign_post(tiles.at(s, Layer::Solid), s, 2.1);
            }
            site.keep.add(posts[0], posts[1], 0.5);
            let m = tiles.at(p, Layer::Solid);
            let out = v3(-going, 0.0);
            let f = Face { c: v3(p - going * 0.06, 1.75), out };
            let black = srgb(22, 22, 24);
            f.rect(m, 0.0, 0.0, half + 0.07, 0.4, 0.5, black);
            f.rect(m, 0.0, 0.0, half + 0.02, 0.35, 1.5, srgb(244, 244, 240));
            lettering(m, f.at(0.0, 0.0, 2.5), out, name, h, black);
            if leaving {
                f.line(m, (-half * 0.92, -0.29), (half * 0.92, 0.29), 0.085, 3.5, rgb(SIGN_RED));
            }
            Face { c: f.c, out: -out }.rect(m, 0.0, 0.0, half + 0.07, 0.4, 0.3, srgb(130, 132, 134));
            count += 1;
            break;
        }
    }
    count
}

/// Where the roads cross into the village (read off the map: where the houses begin).
fn locality_signs(site: &mut Site, tiles: &mut Tiles) -> usize {
    let place = |name: &str| site.map.places.iter().find(|p| p.name == name).map(|p| p.pos);
    let (Some(veche), Some(noua)) = (place("Moșnița Veche"), place("Moșnița Nouă")) else {
        return 0;
    };
    let mut count = 0;
    // East on DJ595D, west on Drumul Boilor, south on Calea Moșnița Veche.
    for at in [Vec2::new(6085.0, 909.0), Vec2::new(3360.0, 1975.0), Vec2::new(5340.0, 2310.0)] {
        count += locality_sign(site, tiles, at, veche, "Moșnița Veche");
    }
    count += locality_sign(site, tiles, Vec2::new(5262.0, 2396.0), noua, "Moșnița Nouă");
    count
}

// ---------------------------------------------------------------- the bus stop

/// A shelter facing the road; `d` runs along the road, `toward` points at it.
fn shelter(tiles: &mut Tiles, p: Vec2, d: Vec2, toward: Vec2) {
    let frame = srgb(60, 66, 74);
    let wood = srgb(150, 106, 66);
    let f = v3(d, 0.0);
    let back = -toward;
    let b = tiles.at(p, Layer::Solid);
    for x in [-1.75, 0.0, 1.75] {
        b.post(p + d * x + back * 0.65, 2.45, 0.045, 0.045, 6, frame);
    }
    for x in [-1.75, 1.75] {
        b.post(p + d * x - back * 0.5, 2.45, 0.045, 0.045, 6, frame);
    }
    // A shallow curved roof with a coloured fascia.
    let roof = srgb(34, 96, 74);
    for (z0, y0, z1, y1) in [(-0.82, 2.46, -0.35, 2.62), (-0.35, 2.62, 0.35, 2.66), (0.35, 2.66, 0.95, 2.52)] {
        let at = |x: f32, z: f32, y: f32| v3(p + d * x + back * z, y);
        let q = [at(-2.0, z0, y0), at(2.0, z0, y0), at(2.0, z1, y1), at(-2.0, z1, y1)];
        b.face(q, Vec3::Y, roof);
        b.face(q.map(|v| v - Vec3::Y * 0.04), -Vec3::Y, shade(roof, 0.6));
    }
    b.block(v3(p - back * 0.82, 2.4), f, Vec3::new(2.02, 0.07, 0.03), srgb(226, 188, 44));
    b.block(v3(p + back * 0.95, 2.47), f, Vec3::new(2.02, 0.06, 0.03), shade(roof, 0.8));
    // Bench slats.
    for z in [0.22, 0.36, 0.5] {
        b.block(v3(p + d * -0.35 + back * z, 0.5), f, Vec3::new(1.2, 0.025, 0.055), wood);
    }
    b.block(v3(p + d * -0.35 + back * 0.6, 0.82), f, Vec3::new(1.2, 0.09, 0.022), wood);
    for x in [-1.4, 0.7] {
        b.block(v3(p + d * x + back * 0.36, 0.25), f, Vec3::new(0.04, 0.23, 0.18), frame);
    }
    // The name over the front and a timetable on the back wall.
    let out = v3(toward, 0.0);
    lettering(b, v3(p - back * (0.85 + PROUD), 2.4), out, "Moșnița Veche", 0.095, srgb(30, 30, 32));
    let board = Face {
        c: v3(p + d * 1.15 + back * 0.6, 1.55),
        out,
    };
    board.rect(b, 0.0, 0.0, 0.34, 0.42, 1.0, srgb(236, 236, 230));
    board.rect(b, 0.0, 0.31, 0.34, 0.09, 2.0, rgb(SIGN_BLUE));
    lettering(b, board.at(0.0, 0.31, 3.0), out, "Orar", 0.1, srgb(244, 244, 240));
    for row in 0..7 {
        let y = 0.14 - row as f32 * 0.075;
        board.rect(b, -0.13, y, 0.15, 0.012, 2.0, srgb(70, 70, 74));
        board.rect(b, 0.17, y, 0.1, 0.012, 2.0, srgb(110, 110, 114));
    }
    // Litter bin.
    b.post(p + d * 2.15 + back * 0.4, 0.85, 0.2, 0.23, 10, srgb(58, 84, 66));
    // Glass back and ends.
    let glass = srgb(116, 150, 158);
    let g = tiles.at(p, Layer::Car);
    g.block(v3(p + back * 0.67, 1.38), f, Vec3::new(1.72, 0.8, 0.012), glass);
    g.block(v3(p - d * 1.76 + back * 0.12, 1.38), f, Vec3::new(0.012, 0.8, 0.45), glass);
}

/// The bus sign on its post.
fn stop_sign(m: &mut Mb, p: Vec2, going: Vec2) {
    sign_post(m, p, 2.75);
    let out = v3(-going, 0.0);
    let f = Face { c: v3(p - going * 0.05, 2.7), out };
    let white = srgb(242, 242, 238);
    f.rect(m, 0.0, 0.0, 0.33, 0.33, 1.0, rgb(SIGN_BLUE));
    f.rect(m, 0.0, 0.0, 0.26, 0.26, 2.0, white);
    // A bus seen from the side.
    let black = srgb(24, 26, 30);
    f.rect(m, 0.0, 0.015, 0.21, 0.1, 3.0, black);
    for x in [-0.14, -0.047, 0.047, 0.14] {
        f.rect(m, x, 0.055, 0.036, 0.035, 4.0, white);
    }
    for x in [-0.12, 0.12] {
        f.disc(m, x, -0.095, 0.045, 4.0, black);
    }
    Face { c: f.c, out: -out }.rect(m, 0.0, 0.0, 0.33, 0.33, 0.2, srgb(130, 132, 134));
}

/// Bus stops on Strada Mare: two near the pin, one each way, and one in the middle of the
/// village. Each has paving across the ditch from the road.
fn bus_stops(site: &mut Site, tiles: &mut Tiles) -> usize {
    let map = site.map;
    let street = home_street_point(map, site.home);
    let Some((_, east, _)) = map.nearest_road(street, 20.0) else { return 0 };
    let east = if east.x < 0.0 { -east } else { east };
    let mut count = 0;
    // (where, which way the buses go there)
    for (target, going) in [(street + east * 75.0, east), (street - east * 95.0, -east), (Vec2::new(4990.0, 1347.0), -east)] {
        'search: for slide in [0.0, 8.0, -8.0, 16.0, -16.0, 26.0, -26.0, 38.0, -38.0] {
            let Some((q, d, road)) = map.nearest_road(target + going * slide, 30.0) else { continue };
            if road.name != "Strada Mare" {
                continue;
            }
            let d = if d.dot(going) < 0.0 { -d } else { d };
            let right = d.perp();
            let off = road.width / 2.0 + 4.2;
            let p = q + right * off;
            let fits = [-2.4, -1.2, 0.0, 1.2, 2.4, 3.3].iter().all(|&x| {
                [-0.8, 0.9].iter().all(|&z| {
                    let s = p + d * x + right * z;
                    !in_building(map, s) && site.streets.clear(s, 0.9) && !map.in_water(s)
                })
            });
            if !fits || !off_home_plot(site.home, p, 6.0) {
                continue;
            }
            shelter(tiles, p, d, -right);
            let post = q + right * (road.width / 2.0 + 1.35) + d * 3.4;
            stop_sign(tiles.at(post, Layer::Solid), post, d);
            // Paving from the asphalt, over the ditch, to under the roof.
            let slab = |m: &mut Mb, a: f32, b: f32, z0: f32, z1: f32, y: f32, col: [f32; 4]| {
                let at = |x: f32, z: f32| v3(q + d * x + right * z, y);
                m.face([at(a, z0), at(b, z0), at(b, z1), at(a, z1)], Vec3::Y, col);
            };
            let half = road.width / 2.0;
            let m = tiles.at(p, Layer::Solid);
            slab(m, -2.6, 3.8, half + 0.12, off + 1.1, VERGE_Y + 0.012, srgb(158, 152, 142));
            // A pale kerb line along the road.
            slab(m, -2.6, 3.8, half + 0.12, half + 0.34, VERGE_Y + 0.02, srgb(206, 202, 190));
            site.keep.add(p - d * 2.4, p + d * 3.4, 1.5);
            site.keep.add(q + right * (half + 1.6) - d * 2.3, q + right * (half + 1.6) + d * 3.4, 2.0);
            count += 1;
            break 'search;
        }
    }
    count
}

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
const WHEEL_SIDES: usize = 12;

/// A standalone low-poly car mesh at the origin, nose along +X, wheels on y=0, for moving
/// traffic. The paint and glass are baked in as vertex colours, as on the parked cars.
pub fn traffic_car_mesh(hatch: bool, paint: [f32; 4]) -> Mesh {
    let mut m = Mb::default();
    car_model(&mut m, Vec2::ZERO, Vec2::X, 0.0, if hatch { Shape::Hatch } else { Shape::Sedan }, paint);
    m.mesh(false).expect("car mesh")
}

/// The glossy vertex-coloured material the cars use.
pub fn car_material() -> StandardMaterial {
    StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.28, reflectance: 0.55, ..default() }
}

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

    // Wheels: tyres with silver five-spoke hubs, under dark arches.
    let (radius, tyre, hub) = (0.31, srgb(16, 16, 17), srgb(162, 166, 172));
    for x in [-l + 0.78, l - 0.80] {
        for side in [-1.0f32, 1.0] {
            let (zo, zi) = ((CAR_HALF_W + 0.015) * side, (CAR_HALF_W - 0.22) * side);
            let ring = |i: usize, rad: f32, z: f32| {
                let a = (i as f32 + 0.5) / WHEEL_SIDES as f32 * TAU;
                w(x + a.cos() * rad, radius + a.sin() * rad, z)
            };
            for i in 0..WHEEL_SIDES {
                let q = [ring(i, radius, zi), ring(i + 1, radius, zi), ring(i + 1, radius, zo), ring(i, radius, zo)];
                let c = (q[0] + q[1] + q[2] + q[3]) / 4.0;
                m.face(q, c - w(x, radius, (zi + zo) / 2.0), tyre);
            }
            let proud = zo + PROUD * side;
            for (rad, z, col) in [(radius, zo, tyre), (radius * 0.64, proud, hub)] {
                let disc: [Vec3; WHEEL_SIDES] = std::array::from_fn(|i| ring(i, rad, z));
                m.fan(w(x, radius, z), &disc, r * side, col);
            }
            for k in 0..5 {
                let a = k as f32 / 5.0 * TAU + 0.3;
                let spoke = |rad: f32, turn: f32| w(x + (a + turn).cos() * rad, radius + (a + turn).sin() * rad, proud + 0.006 * side);
                m.face(
                    [spoke(0.05, -0.9), spoke(radius * 0.58, -0.28), spoke(radius * 0.58, 0.28), spoke(0.05, 0.9)],
                    r * side,
                    srgb(70, 72, 78),
                );
            }
            // The arch: a dark half ring round the top of the wheel.
            for i in 0..8 {
                let at = |k: usize, rad: f32| {
                    let a = k as f32 / 8.0 * PI;
                    w(x + a.cos() * rad, radius + a.sin() * rad, zo + 0.004 * side)
                };
                m.face([at(i, radius + 0.015), at(i + 1, radius + 0.015), at(i + 1, radius + 0.085), at(i, radius + 0.085)], r * side, dark);
            }
        }
    }
    // Door mirrors on short stalks.
    for side in [-1.0f32, 1.0] {
        m.block(w(belt_f - 0.2, 1.01, (CAR_HALF_W + 0.07) * side), f, Vec3::new(0.055, 0.065, 0.1), paint);
    }
    // Grille across the nose.
    let q = |z: f32, y: f32| w(l + PROUD * 0.8, y, z);
    m.face([q(-0.36, 0.5), q(0.36, 0.5), q(0.36, 0.585), q(-0.36, 0.585)], f, dark);
}

/// Everything parked so far.
#[derive(Default)]
struct CarPark {
    cars: Vec<ParkedCar>,
    taken: Taken,
}

impl CarPark {
    /// Parks a car if its footprint stays at least `road_gap` outside every road, off the
    /// things in `site.keep` and clear of buildings, water and other cars.
    fn try_park(&mut self, site: &Site, tiles: &mut Tiles, at: Vec2, way: Vec2, ground: f32, road_gap: f32) -> bool {
        if !off_home_plot(site.home, at, 2.6) {
            return false;
        }
        let seed = seed_at(at, 30);
        let shape = if hf(seed ^ 1) < 0.62 { Shape::Hatch } else { Shape::Sedan };
        let half = Vec2::new(shape.length() / 2.0, CAR_HALF_W);
        let right = way.perp();
        for x in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            for z in [-1.0, 1.0] {
                let c = at + way * half.x * x + right * half.y * z;
                if !site.streets.clear(c, road_gap) || in_building(site.map, c) || site.map.in_water(c) || site.keep.hits(c, 0.2) {
                    return false;
                }
            }
        }
        if !self.taken.claim(at, 4.4) {
            return false;
        }
        // Silver, white, grey and black are the common ones.
        let paint = match (hf(seed ^ 2) * 100.0) as u32 {
            0..23 => srgb(176, 180, 186),
            23..44 => srgb(226, 228, 228),
            44..61 => srgb(104, 108, 114),
            61..76 => srgb(28, 29, 32),
            76..87 => srgb(32, 52, 100),
            87..97 => srgb(150, 28, 26),
            _ => srgb(52, 92, 70),
        };
        car_model(tiles.at(at, Layer::Car), at, way, ground, shape, paint);
        self.cars.push(ParkedCar {
            pos: at,
            heading: way.y.atan2(way.x),
            half,
        });
        true
    }
}

/// Cars on the drives in front of garages, between the gate and the door.
fn driveway_parking(site: &Site, tiles: &mut Tiles, cars: &mut CarPark) {
    for d in site.drives.iter().filter(|d| d.garage) {
        let seed = seed_at(d.at, 31);
        // Room for a car between the garage and the gate, 3 m in from the asphalt.
        if d.at.distance(d.end) < 7.9 || hf(seed) > 0.45 {
            continue;
        }
        let out = (d.end - d.at).normalize_or_zero();
        let way = if hf(seed ^ 1) < 0.65 { -out } else { out };
        cars.try_park(site, tiles, d.at + out * 2.65, way, GARDEN_Y + 0.04, 2.9);
    }
}

/// A few cars left half on the verge along the side streets.
fn verge_parking(site: &Site, tiles: &mut Tiles, cars: &mut CarPark) {
    for c in chains(site.map, |r| r.kind == RoadKind::Residential && !r.dirt && r.name != "Strada Mare") {
        let off = c.width / 2.0 + 1.15;
        for side in [-1.0f32, 1.0] {
            let mut s = 14.0 + 6.0 * hf(seed_at(c.pts[0], 32 + (side > 0.0) as u64));
            while s < c.len() - 14.0 {
                let (q, d) = c.at(s);
                let seed = seed_at(q, 34 + (side > 0.0) as u64);
                s += 8.0 + 3.0 * hf(seed ^ 1);
                if hf(seed) > 0.028 || site.streets.near_junction(q, 12.0) {
                    continue;
                }
                // Skip bends, where a straight car can't follow the road.
                if c.at(s - 14.0).1.dot(c.at(s - 7.0).1) < 0.97 {
                    continue;
                }
                let at = q + d.perp() * side * off;
                // Never across someone's way in.
                if site.paths.crosses(at - d * 2.4, at + d * 2.4, 0.5) {
                    continue;
                }
                cars.try_park(site, tiles, at, d * side, VERGE_Y, 0.15);
            }
        }
    }
}

// ---------------------------------------------------------------- build

/// Inserted once the props exist (they are built a few frames after the world).
#[derive(Resource)]
pub struct PropsBuilt;

pub fn build(mut commands: Commands, trunks: Option<Res<crate::world::TreeTrunks>>, map: ResMut<crate::MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    let started = bevy::platform::time::Instant::now();
    // Phone tier 0: no props.
    if crate::touch::tier() == 0 {
        commands.insert_resource(ParkedCars(Vec::new()));
        commands.insert_resource(PropsBuilt);
        return;
    }
    let mut map_res = map;
    // Props (poles, fences, yards, signs, parked cars) are for the villages only: the city and
    // the open country between would cost far more geometry and draws than the web can carry.
    let crop = map_res.0.crop(crate::map::in_detail_zone);
    let map = &crop;
    let home = crate::proj(HOME_PLOT_LATLON.0, HOME_PLOT_LATLON.1);
    info!("props build: start at {:.2?}", started.elapsed());
    let drives = house_drives(map);
    let mut paths = Capsules::default();
    for d in &drives {
        paths.add(d.at, d.end, d.width / 2.0);
    }
    info!("props build: drives at {:.2?}", started.elapsed());
    let mut site = Site {
        map,
        streets: Streets::new(map),
        home,
        keep: Capsules::default(),
        paths,
        drives,
        trees: garden_trees(map),
    };

    let mut tiles = Tiles::default();
    let balls = Balls {
        coarse: ball(false),
        // Browser: the subdivided (80-face) foliage ball is the biggest slice of scene
        // geometry (leaves ~2.2M tris). Drop to the 20-face ball on wasm to fit WebGL2 VRAM;
        // at driving speed the chunkier crowns read the same.
        #[cfg(target_arch = "wasm32")]
        fine: ball(false),
        #[cfg(not(target_arch = "wasm32"))]
        fine: ball(true),
    };
    // Things with a fixed place go first; the rest fits round them.
    info!("props build: site at {:.2?}", started.elapsed());
    let stops = bus_stops(&mut site, &mut tiles);
    let villages = locality_signs(&mut site, &mut tiles);
    let humps = hump_signs(&mut site, &mut tiles);
    let names = street_name_signs(&mut site, &mut tiles);
    let give_way = give_way_signs(&mut site, &mut tiles);
    info!("props build: signs at {:.2?}", started.elapsed());
    let (poles, lamps, pole_spots) = utility_poles(&mut site, &mut tiles);
    info!("props build: poles at {:.2?}", started.elapsed());
    let mut walls = Vec::new();
    let (panels, gates) = fences(&mut site, &mut tiles, &balls, &mut walls);
    info!("props build: fences at {:.2?}", started.elapsed());
    let [fruit, sheds, arbours] = yards(&mut site, &mut tiles, &balls);
    info!("props build: yards at {:.2?}", started.elapsed());
    let mut cars = CarPark::default();
    driveway_parking(&site, &mut tiles, &mut cars);
    let on_drives = cars.cars.len();
    verge_parking(&site, &mut tiles, &mut cars);

    info!("props build: parking at {:.2?}", started.elapsed());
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
    let leaf = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(images.add(leaf_texture())),
        perceptual_roughness: 0.95,
        reflectance: 0.18,
        cull_mode: None,
        ..default()
    });
    let gloss = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.28,
        reflectance: 0.55,
        ..default()
    });

    let mut triangles = [0usize; 6];
    let finished = tiles.finish();
    let draws = finished.len();
    let mut feed = crate::world::MeshFeed::default();
    let mut vertices = 0;
    for (layer, mesh) in finished {
        triangles[layer as usize] += mesh.indices().map_or(0, |i| i.len() / 3);
        vertices += mesh.count_vertices();
        // Small things drop out sooner. Distances are to the middle of each tile's mesh.
        let (mat, far) = match layer {
            Layer::Solid => (matte.clone(), 1500.0),
            Layer::Small => (thin.clone(), 380.0),
            Layer::Wire => (thin.clone(), 600.0),
            Layer::Fence => (fence.clone(), 700.0),
            Layer::Leaf => (leaf.clone(), 800.0),
            Layer::Car => (gloss.clone(), 900.0),
        };
        let mut e = commands.spawn((Mesh3d(feed.add(&mut meshes, mesh)), MeshMaterial3d(mat)));
        // VisibilityRange (LOD culling) drives Bevy's broken binding-14 layout on WebGL2, which
        // quits the renderer. On native use it; on the web do the same distance cull on the CPU
        // (WebCull) so far tiles stop drawing and the frame rate holds.
        #[cfg(not(target_arch = "wasm32"))]
        e.insert(VisibilityRange { start_margin: 0.0..0.0, end_margin: far..far, use_aabb: true });
        #[cfg(target_arch = "wasm32")]
        e.insert(crate::WebCull(far));
        if matches!(layer, Layer::Wire | Layer::Small | Layer::Fence | Layer::Leaf) {
            e.insert(NotShadowCaster);
        }
    }
    feed.start(&mut commands);
    info!(
        "props: {poles} poles ({lamps} lamps), {panels} fence panels, {gates} gates, {fruit} fruit trees, {sheds} sheds, {arbours} arbours, {} parked cars ({on_drives} on drives), {stops} bus stops, signs: {villages} village, {humps} hump/crossing, {names} street-name posts, {give_way} give way; {draws} meshes, {vertices} vertices, triangles solid/small/wire/fence/leaf/car {triangles:?}, built in {:.2?}",
        cars.cars.len(),
        started.elapsed()
    );
    // Parked cars are solid.
    let map = &mut map_res.0;
    for c in &cars.cars {
        let (f, r) = (Vec2::from_angle(c.heading), Vec2::from_angle(c.heading).perp());
        let ring = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].iter().map(|&(a, b)| c.pos + f * c.half.x * a + r * c.half.y * b).collect();
        map.add_obstacle(ring, 1.5);
    }
    // Front fences and gates are solid: a thin wall along each panel.
    info!("props: {} fence walls made solid", walls.len());
    for (a, b) in walls {
        let side = (b - a).normalize_or_zero().perp() * 0.12;
        map.add_obstacle(vec![a + side, b + side, b - side, a - side], 1.5);
    }
    // Tree trunks and utility poles are solid too: a small square each.
    let square = |p: Vec2, h: f32| vec![p + Vec2::new(h, h), p + Vec2::new(-h, h), p + Vec2::new(-h, -h), p + Vec2::new(h, -h)];
    let trunk_count = trunks.as_ref().map_or(0, |t| t.0.len());
    for &(p, half) in trunks.iter().flat_map(|t| t.0.iter()) {
        map.add_plant_obstacle(square(p, half), 3.0);
    }
    // Not on the home plot: its own scene stands there (and hides what props drew).
    let pole_spots: Vec<Vec2> = pole_spots.into_iter().filter(|p| !crate::home::in_home_zone(*p)).collect();
    for &p in &pole_spots {
        map.add_plant_obstacle(square(p, 0.14), POLE_H);
    }
    info!("props: {trunk_count} tree trunks and {} poles made solid", pole_spots.len());
    commands.insert_resource(ParkedCars(cars.cars));
    commands.insert_resource(PropsBuilt);
}
// ---------------------------------------------------------------- pictures

const ROWS: u32 = 8;
/// A white texel in the last row, used by everything that isn't a fence panel.
const PLAIN_UV: [f32; 2] = [0.5, 7.5 / 8.0];

/// The fence picture, one panel per row: welded mesh, wall with ironwork, concrete slabs,
/// sheet metal, pickets, a metal gate, a plank gate and plain white. See-through parts have no alpha. Mip levels are built here, so thin bars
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
                3 => Some(match x % 20 {
                    _ if py < 5 => 150,
                    0..10 => 255,
                    10..13 => 205,
                    13..18 => 182,
                    _ => 120,
                }),
                4 => {
                    // Wooden pickets with pointed tops, two rails behind.
                    let k = x / 21;
                    let across = x % 21;
                    let top = 3 + (across as i32 - 7).unsigned_abs();
                    let picket = across < 15 && py >= top;
                    let rail = (30..40).contains(&py) || (96..106).contains(&py);
                    let tone = [240u8, 214, 228, 200, 250, 220][(hash(k as u64 + 91) % 6) as usize];
                    if picket {
                        Some(if across == 0 || across == 14 { tone - 60 } else { tone - grain * 2 })
                    } else {
                        rail.then_some(130)
                    }
                }
                5 => {
                    // A metal gate leaf: spear bars above, framed ribbed sheet below.
                    let frame = x < 7 || x >= 249 || (40..48).contains(&py) || py >= 121 || (86..90).contains(&py);
                    if frame && py >= 14 {
                        Some(150)
                    } else if py < 40 {
                        // The tops rise to the middle in a shallow arch.
                        let rise = ((x as f32 / w as f32 * PI).sin() * 16.0) as u32;
                        let bar = (x % 16) >= 6 && (x % 16) < 10 && py + rise >= 20;
                        (bar || py >= 34).then_some(165)
                    } else {
                        Some(if x % 18 < 3 {
                            150
                        } else if x % 18 < 6 {
                            255
                        } else {
                            224 - grain
                        })
                    }
                }
                6 => {
                    // A plank gate with a brace.
                    let edge = x < 9 || x >= 247 || (14..24).contains(&py) || (108..118).contains(&py);
                    let brace = (py as f32 - (108.0 - (x as f32 / w as f32) * 86.0)).abs() < 5.0;
                    let plank = x / 28;
                    let tone = [236u8, 214, 226, 202, 244][(hash(plank as u64 + 7) % 5) as usize];
                    (py >= 6).then_some(if edge || brace {
                        168
                    } else if x % 28 < 2 {
                        96
                    } else {
                        tone - grain * 2
                    })
                }
                _ => Some(255),
            };
            let i = ((y * w + x) * 4) as usize;
            let v8 = v.unwrap_or(120);
            data[i..i + 4].copy_from_slice(&[v8, v8, v8, if v.is_some() { 255 } else { 0 }]);
        }
    }
    with_mips(w, h, data, 6, ImageAddressMode::ClampToEdge)
}

/// Overlapping leaves, light and dark, repeating in both directions.
fn leaf_texture() -> Image {
    let n = 128u32;
    let mut value = vec![150u8; (n * n) as usize];
    for k in 0..950u64 {
        let s = hash(k ^ 0x1EAF);
        let c = Vec2::new(hf(s), hf(s ^ 1)) * n as f32;
        let axis = Vec2::from_angle(hf(s ^ 2) * TAU);
        let tone = (120.0 + 135.0 * hf(s ^ 3)) as u8;
        for dy in -5i32..=5 {
            for dx in -5i32..=5 {
                let o = Vec2::new(dx as f32, dy as f32);
                let (a, b) = (o.dot(axis) / 5.0, o.dot(axis.perp()) / 2.6);
                if a * a + b * b <= 1.0 {
                    let (x, y) = ((c.x as i32 + dx).rem_euclid(n as i32), (c.y as i32 + dy).rem_euclid(n as i32));
                    // A darker midrib.
                    value[(y as u32 * n + x as u32) as usize] = if b.abs() < 0.18 { (tone as f32 * 0.8) as u8 } else { tone };
                }
            }
        }
    }
    let data = value.iter().flat_map(|&v| [v, v, v, 255]).collect();
    with_mips(n, n, data, 6, ImageAddressMode::Repeat)
}

/// A picture with its own smaller copies for the distance.
fn with_mips(w: u32, h: u32, data: Vec<u8>, count: u32, address: ImageAddressMode) -> Image {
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
    while levels < count {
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
        address_mode_u: address,
        address_mode_v: address,
        ..default()
    });
    img
}

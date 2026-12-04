//! Turns the map of Moșnița Veche into 3D: tiles of merged meshes for fields, water, village
//! streets with their shoulders, verges and ditches, houses in their yards, and trees.
//! Built once at start-up.

use crate::home::in_home_zone;
use crate::map::*;
use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::{AttributeQuantization, Indices, MeshAttributeCompressionFlags, MeshCompressionArgs, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::collections::{HashMap, HashSet};

/// Tile edge in metres. Measured: 220/600 m tiles gave 5400/1000 meshes and 17/~48 fps on the web (every mesh costs CPU per frame), so keep tiles big.
const TILE: f32 = 1600.0;

/// Heights of the flat layers, bottom to top, so they never fight for the same pixels.
pub mod layer {
    pub const BASE: f32 = -0.06;
    pub const WATER: f32 = 0.10;
    pub const ROAD: f32 = 0.16;
    pub const MARK: f32 = 0.24;
}

fn land_y(k: LandKind) -> f32 {
    match k {
        LandKind::Residential => 0.0,
        LandKind::Farmland => 0.01,
        LandKind::Industrial => 0.02,
        LandKind::Meadow => 0.03,
        LandKind::Grass | LandKind::Cemetery | LandKind::Orchard => 0.04,
        LandKind::Forest => 0.05,
        LandKind::Parking | LandKind::Pitch => 0.06,
    }
}

/// The phone world (see touch::lite): the same streets and houses, with less of the small
/// detail a phone screen can't show. The whole lite world was 26M vertices and 2.2 GB of wasm
/// heap; a phone's browser tab gets about 1-1.5 GB in all.
fn lite() -> bool {
    crate::touch::lite()
}

/// The wasm heap's size in MB (0 off the web), for the build logs.
pub fn heap_mb() -> usize {
    #[cfg(target_arch = "wasm32")]
    return core::arch::wasm32::memory_size(0) * 64 / 1024;
    #[cfg(not(target_arch = "wasm32"))]
    0
}

fn srgb(r: u8, g: u8, b: u8) -> [f32; 4] {
    let l = crate::srgb_u8_to_linear;
    [l(r), l(g), l(b), 1.0]
}

fn shade(c: [f32; 4], k: f32) -> [f32; 4] {
    [c[0] * k, c[1] * k, c[2] * k, c[3]]
}

fn hash(a: u64) -> u64 {
    let mut z = a.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn hf(a: u64) -> f32 {
    (hash(a) >> 40) as f32 / (1u64 << 24) as f32
}

#[derive(Default)]
pub struct Builder {
    pos: Vec<[f32; 3]>,
    nrm: Vec<[f32; 3]>,
    col: Vec<[f32; 4]>,
    uv: Vec<[f32; 2]>,
    idx: Vec<u32>,
    /// Metres per texture repeat for flat surfaces, which are textured straight from above.
    scale: f32,
}

impl Builder {
    fn v(&mut self, p: Vec3, n: Vec3, c: [f32; 4], uv: [f32; 2]) -> u32 {
        self.pos.push(p.into());
        self.nrm.push(n.into());
        self.col.push(c);
        self.uv.push(uv);
        (self.pos.len() - 1) as u32
    }

    fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, n: Vec3, col: [f32; 4], uvs: [[f32; 2]; 4]) {
        let i = [self.v(a, n, col, uvs[0]), self.v(b, n, col, uvs[1]), self.v(c, n, col, uvs[2]), self.v(d, n, col, uvs[3])];
        self.idx.extend_from_slice(&[i[0], i[2], i[1], i[0], i[3], i[2]]);
    }

    /// Texture coordinates of a ground point.
    fn planar(&self, p: Vec2) -> [f32; 2] {
        if self.scale > 0.0 { [p.x / self.scale, p.y / self.scale] } else { [0.0; 2] }
    }

    /// A flat vertex facing up.
    fn up(&mut self, p: Vec2, y: f32, col: [f32; 4]) -> u32 {
        let uv = self.planar(p);
        self.v(Vec3::new(p.x, y, p.y), Vec3::Y, col, uv)
    }

    /// A flat four-cornered patch at height y.
    fn patch(&mut self, q: [Vec2; 4], y: f32, col: [f32; 4]) {
        let uvs = q.map(|v| self.planar(v));
        let p = |v: Vec2| Vec3::new(v.x, y, v.y);
        self.quad(p(q[0]), p(q[1]), p(q[2]), p(q[3]), Vec3::Y, col, uvs);
    }

    /// A flat polygon at height y, facing up, textured by `uv`.
    fn flat_uv(&mut self, ring: &[Vec2], y: f32, col: [f32; 4], uv: impl Fn(Vec2) -> [f32; 2]) {
        if ring.len() < 3 {
            return;
        }
        let flat: Vec<f64> = ring.iter().flat_map(|p| [p.x as f64, p.y as f64]).collect();
        let Ok(tris) = earcutr::earcut(&flat, &[], 2) else { return };
        let base = self.pos.len() as u32;
        for p in ring {
            self.v(Vec3::new(p.x, y, p.y), Vec3::Y, col, uv(*p));
        }
        for t in tris.chunks(3) {
            // Wind so the face points up whatever the ring's direction.
            let (a, b, c) = (ring[t[0]], ring[t[1]], ring[t[2]]);
            let cross = (b - a).perp_dot(c - a);
            if cross > 0.0 {
                self.idx.extend_from_slice(&[base + t[0] as u32, base + t[2] as u32, base + t[1] as u32]);
            } else {
                self.idx.extend_from_slice(&[base + t[0] as u32, base + t[1] as u32, base + t[2] as u32]);
            }
        }
    }

    fn flat(&mut self, ring: &[Vec2], y: f32, col: [f32; 4]) {
        let s = self.scale;
        self.flat_uv(ring, y, col, |p| if s > 0.0 { [p.x / s, p.y / s] } else { [0.0; 2] });
    }

    /// A strip of width `w` along a polyline at height y, with round joins.
    fn strip(&mut self, pts: &[Vec2], w: f32, y: f32, col: [f32; 4]) {
        let h = w / 2.0;
        for s in pts.windows(2) {
            let d = (s[1] - s[0]).normalize_or_zero();
            if d == Vec2::ZERO {
                continue;
            }
            let n = d.perp() * h;
            self.patch([s[0] + n, s[1] + n, s[1] - n, s[0] - n], y, col);
        }
        if w > 1.5 {
            for p in pts.iter() {
                self.disc(*p, h, y, col);
            }
        }
    }

    /// Like `strip`, but with edges that wander by up to `rough` metres: crumbling asphalt,
    /// gravel and dirt. The wander depends only on where the edge is, so pieces meet.
    /// `mottle` varies the brightness from place to place by up to that fraction.
    fn ragged(&mut self, pts: &[Vec2], w: f32, rough: f32, y: f32, col: [f32; 4], mottle: f32) {
        let h = w / 2.0;
        let wander = |p: Vec2| (hf(((p.x * 2.0) as i64 as u64) << 32 ^ (p.y * 2.0) as i64 as u64) - 0.5) * 2.0 * rough;
        for s in pts.windows(2) {
            let len = s[0].distance(s[1]);
            if len < 0.01 {
                continue;
            }
            let n = ((s[1] - s[0]) / len).perp();
            let steps = (len / if lite() { 6.0 } else { 2.8 }).ceil().max(1.0) as usize;
            for i in 0..=steps {
                let c = s[0].lerp(s[1], i as f32 / steps as f32);
                let (l, r) = (c + n * h, c - n * h);
                let tone = |p: Vec2| shade(col, 1.0 + 2.0 * mottle * (hf(((p.x * 0.4) as i64 as u64) << 32 ^ (p.y * 0.4) as i64 as u64 ^ 0x70) - 0.5));
                let (a, b) = (self.up(c + n * (h + wander(l)), y, tone(l)), self.up(c - n * (h + wander(r)), y, tone(r)));
                if i > 0 {
                    // The two vertices before these are shared with the last step.
                    self.idx.extend_from_slice(&[a - 2, b, a, a - 2, b - 2, b]);
                }
            }
        }
        // Round off the ends, and fill the notch on the outside of real bends.
        for (i, p) in pts.iter().enumerate() {
            let bend = i > 0 && i + 1 < pts.len() && (*p - pts[i - 1]).angle_to(pts[i + 1] - *p).abs() * h > 0.25;
            if i == 0 || i + 1 == pts.len() || bend {
                self.disc(*p, h - rough * 0.5, y, col);
            }
        }
    }

    fn disc(&mut self, c: Vec2, r: f32, y: f32, col: [f32; 4]) {
        let n = 10;
        let center = self.up(c, y, col);
        let first = self.pos.len() as u32;
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            self.up(c + Vec2::from_angle(a) * r, y, col);
        }
        for i in 0..n {
            let (a, b) = (first + i, first + (i + 1) % n);
            self.idx.extend_from_slice(&[center, b, a]);
        }
    }

    /// One upward triangle on the ground.
    fn tri(&mut self, q: [Vec2; 3], y: f32, col: [f32; 4]) {
        let i = q.map(|p| self.up(p, y, col));
        if (q[1] - q[0]).perp_dot(q[2] - q[0]) > 0.0 {
            self.idx.extend_from_slice(&[i[0], i[2], i[1]]);
        } else {
            self.idx.extend_from_slice(&i);
        }
    }

    /// Dashes along a polyline: `dash` long, every `period`.
    fn dashes(&mut self, pts: &[Vec2], offset: f32, w: f32, dash: f32, period: f32, y: f32, col: [f32; 4]) {
        let mut dist = 0.0;
        for s in pts.windows(2) {
            let len = s[0].distance(s[1]);
            if len < 0.01 {
                continue;
            }
            let d = (s[1] - s[0]) / len;
            let n = d.perp();
            // Dash k covers [k * period, k * period + dash] of distance along the whole line.
            let mut k = (dist / period).floor();
            loop {
                let start = k * period - dist;
                if start >= len {
                    break;
                }
                let a = start.max(0.0);
                let b = (start + dash).min(len);
                if b > a {
                    let p0 = s[0] + d * a + n * offset;
                    let p1 = s[0] + d * b + n * offset;
                    self.patch([p0 + n * w / 2.0, p1 + n * w / 2.0, p1 - n * w / 2.0, p0 - n * w / 2.0], y, col);
                }
                k += 1.0;
            }
            dist += len;
        }
    }

    fn mesh(self) -> Option<Mesh> {
        if self.idx.is_empty() {
            return None;
        }
        // The builders grew by doubling: hand over exact-size buffers, or the slack (up to as
        // much again) stays allocated until the GPU upload, and the big map runs out of memory.
        let mut s = self;
        for v in [&mut s.pos, &mut s.nrm] {
            v.shrink_to_fit();
        }
        s.col.shrink_to_fit();
        s.uv.shrink_to_fit();
        s.idx.shrink_to_fit();
        let me = s;
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, me.pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, me.nrm);
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, me.col);
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, me.uv);
        m.insert_indices(Indices::U32(me.idx));
        if !lite() {
            return Some(m);
        }
        // Phones: normals, colours and texture coordinates packed, as props.rs does (48 bytes a
        // vertex down to 28, in the wasm heap, the upload and on the GPU). UVs become 16-bit
        // over each tile's own range: about 2 cm on 3 m gravel, finer elsewhere.
        let packing = MeshCompressionArgs {
            compress_indices: false,
            quantize_attributes: vec![(Mesh::ATTRIBUTE_COLOR.id, AttributeQuantization::Unorm16)].into(),
            compress_attributes: MeshAttributeCompressionFlags::COMPRESS_NORMAL | MeshAttributeCompressionFlags::COMPRESS_UV0,
        };
        Some(m.compressed_mesh(&packing).unwrap_or_else(|(m, errors)| {
            warn_once!("world: mesh not packed: {errors:?}");
            m
        }))
    }
}

/// One merged mesh per tile for each of these; each has its own texture and surface.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Layer {
    /// Grass: parks, yards, verges.
    Ground,
    /// Ploughed and planted fields, with rows.
    Field,
    Water,
    /// Paths, aprons and pavings.
    Paving,
    /// Gravel shoulders, driveways and dirt tracks.
    Gravel,
    /// Asphalt.
    Road,
    Mark,
    /// Grass tufts, reeds and flowers.
    Tuft,
    /// Rendered walls and other solid parts of buildings.
    Wall,
    /// City walls: render with a window every 3 m painted on (one texture, no window geometry).
    Facade,
    Brick,
    /// Wooden or corrugated sheet walls.
    Boards,
    /// Window frames, doors, boards, rails and other thin trim.
    Trim,
    Glass,
    /// Windows from the window atlas.
    Window,
    Roof,
    /// Old beaver-tail tiles, weathered and mossy.
    RoofOld,
    /// Leaves.
    Tree,
    /// Trunks.
    Wood,
}

impl Layer {
    /// Metres per texture repeat for ground surfaces (0: textured some other way).
    fn scale(self) -> f32 {
        match self {
            Layer::Ground => 24.0,
            Layer::Field => 12.0,
            Layer::Road => 6.0,
            Layer::Gravel => 3.0,
            Layer::Paving => 4.0,
            _ => 0.0,
        }
    }

    fn casts_shadow(self) -> bool {
        matches!(self, Layer::Wall | Layer::Facade | Layer::Brick | Layer::Boards | Layer::Roof | Layer::RoofOld | Layer::Tree | Layer::Wood)
    }
}

#[derive(Default)]
struct Tiles {
    map: HashMap<((i32, i32), Layer), Builder>,
    /// Phones: tile meshes finished early (see `flush`).
    done: Vec<(Layer, Mesh)>,
    /// Phone tiers 0 and 1: what is drawn into a layer they leave out (`dropped`) lands here and
    /// is thrown away.
    sink: Builder,
}

/// Phone tiers 0 and 1 leave out grass tufts, reeds and flowers: ~0.2M vertices of small stuff.
fn dropped(l: Layer) -> bool {
    l == Layer::Tuft && crate::touch::tier() <= 1
}

/// Everything a house, hall or shed is drawn into.
const BUILDING_LAYERS: [Layer; 9] = [Layer::Wall, Layer::Facade, Layer::Brick, Layer::Boards, Layer::Trim, Layer::Glass, Layer::Window, Layer::Roof, Layer::RoofOld];

fn tile_of(p: Vec2) -> (i32, i32) {
    ((p.x / TILE).floor() as i32, (p.y / TILE).floor() as i32)
}

impl Tiles {
    fn at(&mut self, p: Vec2, l: Layer) -> &mut Builder {
        if dropped(l) {
            self.sink = Builder::default();
            return &mut self.sink;
        }
        self.map.entry((tile_of(p), l)).or_insert_with(|| Builder { scale: l.scale(), ..default() })
    }

    /// Phones: turn these layers of one tile into (packed) meshes now and free their builders,
    /// so only one tile's houses or trees are ever held as loose vertices. Anything drawn into
    /// the tile and layer later starts a new builder and becomes a mesh of its own.
    fn flush(&mut self, tile: (i32, i32), layers: &[Layer]) {
        for &l in layers {
            if let Some(m) = self.map.remove(&(tile, l)).and_then(Builder::mesh) {
                self.done.push((l, m));
            }
        }
    }
}

fn centroid(r: &[Vec2]) -> Vec2 {
    r.iter().copied().sum::<Vec2>() / r.len() as f32
}

// ---------------------------------------------------------------- the ground

fn land_color(k: LandKind, seed: u64) -> [f32; 4] {
    let c = match k {
        LandKind::Grass => srgb(112, 148, 68),
        LandKind::Forest => srgb(70, 100, 50),
        LandKind::Farmland => srgb(132, 140, 84),
        LandKind::Residential => srgb(126, 142, 84),
        LandKind::Industrial => srgb(150, 144, 126),
        LandKind::Parking => srgb(110, 108, 104),
        LandKind::Meadow => srgb(134, 154, 76),
        LandKind::Cemetery => srgb(104, 130, 78),
        LandKind::Pitch => srgb(96, 142, 70),
        LandKind::Orchard => srgb(114, 142, 66),
    };
    shade(c, 0.95 + 0.1 * hf(seed ^ 3))
}

/// The meadow under everything: a grid whose colour drifts between greens and dry grass, so
/// open ground is never one flat tone.
fn base_ground(lo: Vec2, hi: Vec2) -> Builder {
    const STEP: f32 = 32.0;
    let tones = [[120.0, 142.0, 76.0], [140.0, 150.0, 84.0], [158.0, 148.0, 94.0], [108.0, 136.0, 68.0], [132.0, 134.0, 82.0]];
    let tone = |p: Vec2| {
        // Two octaves of smooth noise pick a tone between neighbours in the list.
        let q = (p - lo) / 2900.0;
        let n = noise(q.x.fract(), q.y.fract(), 17, 907) * 0.7 + noise((q.x * 3.1).fract(), (q.y * 3.1).fract(), 23, 911) * 0.3;
        let x = ((n - 0.2) / 0.6).clamp(0.0, 0.999) * (tones.len() - 1) as f32;
        let (i, t) = (x as usize, x.fract());
        let c: [f32; 3] = std::array::from_fn(|k| tones[i][k] + (tones[i + 1][k] - tones[i][k]) * t);
        srgb(c[0] as u8, c[1] as u8, c[2] as u8)
    };
    let mut b = Builder { scale: Layer::Ground.scale(), ..default() };
    let (nx, ny) = (((hi.x - lo.x) / STEP).ceil() as u32 + 1, ((hi.y - lo.y) / STEP).ceil() as u32 + 1);
    for j in 0..ny {
        for i in 0..nx {
            let p = lo + Vec2::new(i as f32, j as f32) * STEP;
            let k = 0.95 + 0.1 * hf((i as u64) << 32 | j as u64);
            b.up(p, layer::BASE, shade(tone(p), k));
        }
    }
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let a = j * nx + i;
            b.idx.extend_from_slice(&[a, a + nx, a + 1, a + 1, a + nx, a + nx + 1]);
        }
    }
    b
}

/// What grows on a strip of farmland.
#[derive(Clone, Copy)]
struct Crop {
    colour: (u8, u8, u8),
    /// Metres across the 8 furrows of one texture repeat: wide for maize, fine for stubble.
    rows: f32,
    /// Standing plants: their height (0 for none).
    stalks: f32,
}

const CROPS: [Crop; 7] = [
    Crop { colour: (132, 100, 72), rows: 12.0, stalks: 0.0 }, // ploughed
    Crop { colour: (112, 84, 62), rows: 14.0, stalks: 0.0 },  // freshly turned
    Crop { colour: (204, 178, 112), rows: 5.0, stalks: 0.0 }, // stubble
    Crop { colour: (206, 172, 90), rows: 4.0, stalks: 0.38 }, // ripe wheat
    Crop { colour: (110, 142, 62), rows: 6.0, stalks: 1.5 },  // maize
    Crop { colour: (104, 148, 66), rows: 4.0, stalks: 0.0 },  // lucerne
    Crop { colour: (150, 138, 96), rows: 8.0, stalks: 0.0 },  // harrowed
];

/// Which 12 m squares are taken by buildings, so fields and tracks keep out of the village.
struct Taken(HashSet<(i32, i32)>);

impl Taken {
    const CELL: f32 = 12.0;

    fn new(map: &Map) -> Taken {
        let mut set = HashSet::new();
        for b in map.buildings.iter().filter(|b| in_country_zone(b.min)) {
            let (lo, hi) = ((b.min - 22.0) / Self::CELL, (b.max + 22.0) / Self::CELL);
            for y in lo.y.floor() as i32..=hi.y.floor() as i32 {
                for x in lo.x.floor() as i32..=hi.x.floor() as i32 {
                    set.insert((x, y));
                }
            }
        }
        Taken(set)
    }

    fn has(&self, p: Vec2) -> bool {
        self.0.contains(&((p.x / Self::CELL).floor() as i32, (p.y / Self::CELL).floor() as i32))
    }
}

/// Banat farmland is cut into long strips. Wherever the map shows nothing else, lay them out,
/// with grass margins between, standing wheat and maize, and a tree or bush line here and there.
/// Mapped farmland polygons get the same treatment. Returns the trees of the hedge lines.
fn countryside(tiles: &mut Tiles, map: &Map, taken: &Taken) -> Vec<Planting> {
    let mut hedges = Vec::new();
    let lands: Vec<(Vec2, Vec2, &Land)> = map
        .land
        .iter()
        .filter(|l| l.kind != LandKind::Farmland)
        .map(|l| {
            let (lo, hi) = l.ring.iter().fold((Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)), |m, p| (m.0.min(*p), m.1.max(*p)));
            (lo, hi, l)
        })
        .collect();
    // Land polygons by 100 m cell, so "is anything mapped here" doesn't scan all of them.
    const LC: f32 = 100.0;
    let lcell = |p: Vec2| ((p.x / LC).floor() as i32, (p.y / LC).floor() as i32);
    let mut land_grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, (lo, hi, _)) in lands.iter().enumerate() {
        let (a, b) = (lcell(*lo), lcell(*hi));
        for y in a.1..=b.1 {
            for x in a.0..=b.0 {
                land_grid.entry((x, y)).or_default().push(i);
            }
        }
    }
    let free = |p: Vec2| {
        in_country_zone(p)
            && !taken.has(p)
            && !map.in_water(p)
            && !land_grid.get(&lcell(p)).is_some_and(|ids| ids.iter().any(|&i| {
                let (lo, hi, l) = &lands[i];
                p.cmpge(*lo).all() && p.cmple(*hi).all() && point_in_polygon(p, &l.ring)
            }))
    };
    // The strips run with the lie of the village streets, roughly east-north-east.
    let u = Vec2::new(0.92, -0.39).normalize();
    let v = u.perp();
    let corners = [map.min, Vec2::new(map.max.x, map.min.y), map.max, Vec2::new(map.min.x, map.max.y)];
    let span = |axis: Vec2| corners.iter().fold((f32::MAX, f32::MIN), |m, p| (m.0.min(p.dot(axis)), m.1.max(p.dot(axis))));
    let ((u0, u1), (v0, v1)) = (span(u), span(v));
    const PIECE: f32 = 24.0;
    let mut y = v0;
    let mut strip = 0u64;
    while y < v1 {
        strip += 1;
        let width = 22.0 + 46.0 * hf(strip * 13);
        // Each strip is divided into fields a few hundred metres long.
        let mut x = u0 - 300.0 * hf(strip * 29);
        let mut plot = 0u64;
        while x < u1 {
            plot += 1;
            let seed = hash(strip << 20 | plot);
            let length = 150.0 + 330.0 * hf(seed);
            let kind = (seed % 11) as usize;
            if kind < CROPS.len() {
                let crop = CROPS[kind];
                let colour = shade(srgb(crop.colour.0, crop.colour.1, crop.colour.2), 0.92 + 0.16 * hf(seed ^ 9));
                let mut s = x + 2.0;
                while s < x + length - 2.0 {
                    let e = (s + PIECE).min(x + length - 2.0);
                    let at = |a: f32, b: f32| u * a + v * b;
                    let (a, b) = (y + 1.3, y + width - 1.3);
                    let rows = (width / 8.0).ceil() as i32;
                    let open = (0..=rows).all(|j| {
                        let across = a + (b - a) * j as f32 / rows as f32;
                        [s, (s + e) / 2.0, e].iter().all(|&along| {
                            let p = at(along, across);
                            p.cmpge(map.min).all() && p.cmple(map.max).all() && free(p)
                        })
                    });
                    if open {
                        let q = [at(s, a), at(e, a), at(e, b), at(s, b)];
                        let mid = at((s + e) / 2.0, (a + b) / 2.0);
                        let rows_m = crop.rows;
                        tiles.at(mid, Layer::Field).flat_uv(&q, -0.025, colour, |p| [p.dot(u) / rows_m, p.dot(v) / rows_m]);
                        if kind == 2 && hf(seed ^ s.to_bits() as u64 ^ 0xBA1E) < 0.4 && map.nearest_road(mid, 90.0).is_some() {
                            let a = mid + u * (hf(s.to_bits() as u64) - 0.5) * 12.0;
                            if map.road_at(a).is_none() {
                                bale(tiles, a, u);
                            }
                        }
                        if crop.stalks > 0.0 {
                            stalks(tiles, map, &q, u, colour, crop.stalks, hash(seed ^ s.to_bits() as u64));
                        }
                    }
                    s = e;
                }
            }
            x += length;
        }
        // A line of trees or bushes along some field boundaries.
        if hf(strip * 71) < 0.16 {
            let mut s = u0;
            while s < u1 {
                let p = u * s + v * y;
                let seed = hash(strip << 32 ^ s.to_bits() as u64);
                if hf(seed) < 0.6 && p.cmpge(map.min).all() && p.cmple(map.max).all() && free(p) && map.road_at(p).is_none() {
                    hedges.push(Planting { at: p, kind: if hf(seed ^ 3) < 0.55 { Plant::Bush } else { Plant::Round } });
                }
                s += (4.0 + 9.0 * hf(seed ^ 7)) * if lite() { 2.0 } else { 1.0 };
            }
        }
        y += width;
    }
    hedges
}

/// A round straw bale lying on its side.
fn bale(tiles: &mut Tiles, p: Vec2, axis: Vec2) {
    let b = tiles.at(p, Layer::Boards);
    let (r, half, sides) = (0.7, 0.62, 10);
    let side = axis.perp();
    let straw = srgb(214, 184, 112);
    let rim = |i: i32, end: f32| {
        let a = i as f32 / sides as f32 * std::f32::consts::TAU;
        let q = p + side * a.cos() * r + axis * end * half;
        v3(q, r + a.sin() * r - 0.05)
    };
    for i in 0..sides {
        let a = (i as f32 + 0.5) / sides as f32 * std::f32::consts::TAU;
        let n = v3(side * a.cos(), a.sin());
        b.quad(rim(i, -1.0), rim(i + 1, -1.0), rim(i + 1, 1.0), rim(i, 1.0), n, shade(straw, 0.9 + 0.1 * a.sin()), [[0.0, i as f32 / 5.0], [0.0, (i + 1) as f32 / 5.0], [1.0, (i + 1) as f32 / 5.0], [1.0, i as f32 / 5.0]]);
        for end in [-1.0f32, 1.0] {
            let centre = v3(p + axis * end * half, r - 0.05);
            face3(b, [rim(i, end), rim(i + 1, end), centre], shade(straw, 0.78), [[0.02, 0.02]; 3], v3(axis * end, 0.0));
        }
    }
}

/// Three-sided clumps standing on a field: ears of wheat or maize plants, near enough to
/// roads to be seen.
fn stalks(tiles: &mut Tiles, map: &Map, q: &[Vec2; 4], u: Vec2, colour: [f32; 4], height: f32, seed: u64) {
    let mid = (q[0] + q[2]) / 2.0;
    // Phones: only the fields right beside a road, a fifth as dense (2.5M of the 26M vertices).
    let reach = if lite() { 14.0 } else { 34.0 };
    let near = [q[0], q[1], q[2], q[3], mid].iter().any(|p| map.nearest_road(*p, reach).is_some() || (!lite() && near_track(map, *p)));
    if !near {
        return;
    }
    let maize = height > 1.0;
    let (step_u, step_v) = if maize { (1.4, 1.8) } else { (1.8, 1.8) };
    let (step_u, step_v) = if lite() { (step_u * 2.2, step_v * 2.2) } else { (step_u, step_v) };
    let across = q[3] - q[0];
    let along = q[1] - q[0];
    let (na, nv) = ((along.length() / step_u) as i32, (across.length() / step_v) as i32);
    let b = tiles.at(mid, Layer::Tuft);
    let mut k = seed;
    for j in 0..nv {
        for i in 0..na {
            k = k.wrapping_add(0x9E37_79B9);
            let p = q[0] + u * ((i as f32 + 0.5 + (hf(k) - 0.5) * 0.5) * step_u) + across.normalize_or_zero() * ((j as f32 + 0.5) * step_v);
            if map.road_at(p).is_some() {
                continue;
            }
            let h = height * (0.75 + 0.5 * hf(k ^ 5));
            let c = shade(colour, 0.9 + 0.35 * hf(k ^ 11));
            clump(b, p, h, if maize { 0.45 } else { 0.55 }, c, k);
        }
    }
}

fn near_track(map: &Map, p: Vec2) -> bool {
    [Vec2::ZERO, Vec2::new(30.0, 0.0), Vec2::new(-30.0, 0.0), Vec2::new(0.0, 30.0), Vec2::new(0.0, -30.0)].iter().any(|o| map.road_at(p + *o).is_some())
}

/// A tuft of three blades (or leaves) fanning out from one point.
fn clump(b: &mut Builder, p: Vec2, h: f32, spread: f32, c: [f32; 4], seed: u64) {
    let turn = hf(seed ^ 21) * std::f32::consts::TAU;
    for k in 0..3 {
        let a = turn + k as f32 * 2.1;
        let d = Vec2::from_angle(a);
        let lean = d * spread * (0.25 + 0.3 * hf(seed ^ (k as u64 * 7 + 1)));
        let w = d.perp() * (spread * 0.22).min(0.16);
        let tip = v3(p + lean, h * (0.7 + 0.3 * hf(seed ^ (k as u64 + 40))));
        let q = [v3(p - w, 0.05), v3(p + w, 0.05), tip];
        // Lit like the ground, so blades don't flash dark and light as they turn.
        let i = [b.v(q[0], Vec3::Y, shade(c, 0.82), [0.0; 2]), b.v(q[1], Vec3::Y, shade(c, 0.82), [0.0; 2]), b.v(q[2], Vec3::Y, shade(c, 1.18), [0.0; 2])];
        b.idx.extend_from_slice(&[i[0], i[2], i[1]]);
    }
}

// ---------------------------------------------------------------- roads

fn road_color(r: &Road) -> [f32; 4] {
    if r.dirt {
        return srgb(150, 124, 92);
    }
    match r.kind {
        RoadKind::Path => srgb(166, 158, 142),
        RoadKind::Rail => srgb(112, 102, 92),
        // Sun-bleached village asphalt, no two streets quite alike.
        _ => shade(srgb(112, 111, 111), 0.9 + 0.17 * hf(r.pts.len() as u64 ^ r.pts.first().map_or(0, |p| p.x.to_bits() as u64))),
    }
}

fn road_y(r: &Road) -> f32 {
    layer::ROAD
        + match r.kind {
            RoadKind::Path => 0.0,
            RoadKind::Track => 0.005,
            RoadKind::Service => 0.01,
            RoadKind::Residential => 0.02,
            RoadKind::Tertiary => 0.025,
            RoadKind::Secondary => 0.03,
            RoadKind::Primary => 0.035,
            RoadKind::Motorway => 0.04,
            RoadKind::Rail => 0.045,
            RoadKind::Tram => 0.05,
        }
}

/// Is there a road other than `own` within `margin` of its edge at `p`?
fn crossed(map: &Map, own: &Road, p: Vec2, margin: f32) -> bool {
    let near = |q: Vec2| map.road_at(q).is_some_and(|r| !std::ptr::eq(r, own) && dist_to_line(q, &own.pts) > 0.3);
    near(p) || [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y].iter().any(|d| near(p + *d * margin))
}

/// Points every `step` metres along a polyline, with the direction there.
fn along_line(pts: &[Vec2], step: f32, mut f: impl FnMut(Vec2, Vec2, u64)) {
    let mut t = step * 0.5;
    let mut n = 0;
    for s in pts.windows(2) {
        let len = s[0].distance(s[1]);
        let d = (s[1] - s[0]).normalize_or_zero();
        while t < len {
            n += 1;
            f(s[0] + d * t, d, hash((s[0].x.to_bits() as u64) << 24 ^ s[0].y.to_bits() as u64 ^ n));
            t += step;
        }
        t -= len;
    }
}

/// One stretch of road. Village streets: grass verge, gravel shoulder, narrow asphalt with
/// crumbling, patched surface and mostly no paint. Farm tracks: two ruts and a grassy crown.
fn street(tiles: &mut Tiles, c: Vec2, r: &Road, piece: &[Vec2]) {
    use RoadKind::*;
    let col = road_color(r);
    let y = road_y(r);
    let verge = srgb(112, 144, 64);
    // Out of the villages (the city): plain strips, no ragged verges, shoulders, sleepers or
    // patches. Those cost ~300 vertices a street, and the city has 22k of them.
    if !in_country_zone(c) {
        match r.kind {
            Tram => {}
            Rail => {
                tiles.at(c, Layer::Gravel).strip(piece, r.width + 0.8, y, col);
                let m = tiles.at(c, Layer::Mark);
                for off in [-0.72, 0.72] {
                    m.dashes(piece, off, 0.09, 1000.0, 1000.0, y + 0.07, srgb(150, 140, 132));
                }
            }
            Path => tiles.at(c, Layer::Paving).strip(piece, r.width.min(2.2), y, col),
            _ if r.dirt => tiles.at(c, Layer::Gravel).strip(piece, r.width, y, col),
            _ => {
                tiles.at(c, Layer::Road).strip(piece, r.width, y, col);
                if matches!(r.kind, Motorway | Primary) {
                    tiles.at(c, Layer::Mark).dashes(piece, 0.0, 0.13, 3.0, 9.0, layer::MARK, srgb(206, 206, 200));
                }
            }
        }
        return;
    }
    match r.kind {
        Rail => {
            tiles.at(c, Layer::Gravel).ragged(piece, r.width + 0.8, 0.2, y, col, 0.1);
            let m = tiles.at(c, Layer::Mark);
            for off in [-0.72, 0.72] {
                m.dashes(piece, off, 0.09, 1000.0, 1000.0, y + 0.07, srgb(150, 140, 132));
            }
            along_line(piece, 0.7, |p, d, _| m.patch([p - d.perp() * 1.25 - d * 0.12, p + d.perp() * 1.25 - d * 0.12, p + d.perp() * 1.25 + d * 0.12, p - d.perp() * 1.25 + d * 0.12], y + 0.03, srgb(94, 74, 58)));
            return;
        }
        Tram => return,
        Path => {
            tiles.at(c, Layer::Paving).strip(piece, r.width.min(2.2), y, col);
            return;
        }
        _ => {}
    }
    if r.dirt {
        if !r.bridge {
            tiles.at(c, Layer::Ground).ragged(piece, r.width + 2.2, 0.35, layer::ROAD - 0.045, verge, 0.13);
        }
        tiles.at(c, Layer::Gravel).ragged(piece, r.width, 0.3, y, col, 0.07);
        if r.kind == Track {
            tiles.at(c, Layer::Ground).ragged(piece, 0.75, 0.3, y + 0.004, srgb(122, 138, 70), 0.14);
        }
        return;
    }
    let paved_street = matches!(r.kind, Motorway | Primary | Secondary | Tertiary | Residential);
    if paved_street && !r.bridge {
        tiles.at(c, Layer::Ground).ragged(piece, r.width + 5.2, 0.45, layer::ROAD - 0.045, verge, 0.13);
    }
    if !r.bridge {
        let shoulder = if paved_street { 2.0 } else { 1.0 };
        tiles.at(c, Layer::Gravel).ragged(piece, r.width + shoulder, 0.27, layer::ROAD - 0.025, srgb(176, 164, 142), 0.08);
    }
    tiles.at(c, Layer::Road).ragged(piece, r.width, 0.13, y, col, 0.025);
    // Mended patches, darker or paler than the rest.
    let road = tiles.at(c, Layer::Road);
    along_line(piece, 17.0, |p, d, seed| {
        if hf(seed) < 0.5 {
            let (long, wide) = (0.5 + 2.2 * hf(seed ^ 1), 0.35 + 0.9 * hf(seed ^ 2));
            let m = p + d.perp() * (hf(seed ^ 3) - 0.5) * (r.width - wide - 0.4);
            let tone = shade(col, if hf(seed ^ 4) < 0.7 { 0.74 } else { 1.18 });
            road.patch([m - d * long / 2.0 - d.perp() * wide / 2.0, m + d * long / 2.0 - d.perp() * wide * 0.4, m + d * long * 0.45 + d.perp() * wide / 2.0, m - d * long / 2.0 + d.perp() * wide * 0.42], y + 0.002, tone);
        }
    });
    let m = tiles.at(c, Layer::Mark);
    match r.kind {
        Motorway => {
            for off in [-r.width / 2.0 + 0.4, r.width / 2.0 - 0.4] {
                m.dashes(piece, off, 0.15, 1000.0, 1000.0, layer::MARK, srgb(222, 222, 216));
            }
            m.dashes(piece, 0.0, 0.15, 4.0, 12.0, layer::MARK, srgb(222, 222, 216));
        }
        Primary => m.dashes(piece, 0.0, 0.13, 3.0, 9.0, layer::MARK, srgb(206, 206, 200)),
        // No centre line on village streets; Strada Mare and its like have none either.
        _ => {}
    }
}

/// Grass tufts and the odd flower along verges, and the drainage ditches beside Strada Mare
/// and the other county roads, interrupted where streets join.
fn roadside(tiles: &mut Tiles, map: &Map, r: &Road) {
    use RoadKind::*;
    if r.bridge || matches!(r.kind, Rail | Tram | Path | Motorway) {
        return;
    }
    let paved_street = !r.dirt && matches!(r.kind, Primary | Secondary | Tertiary | Residential);
    let ditched = !r.dirt && matches!(r.kind, Secondary | Tertiary) || r.name == "Strada Mare";
    let half = r.width / 2.0;
    let (inner, outer) = if paved_street { (half + 1.15, half + 3.0) } else { (half + 0.5, half + 1.5) };
    // Phones: one tuft in ten (they were 2.1M vertices).
    let sparse = if lite() { 0.9 } else { 0.3 };
    along_line(&r.pts, 1.8, |p, d, seed| {
        for side in [-1.0f32, 1.0] {
            let s = seed ^ if side > 0.0 { 0x5555 } else { 0 };
            if hf(s) < sparse {
                continue;
            }
            let q = p + d.perp() * side * (inner + (outer - inner) * hf(s ^ 1)) + d * (hf(s ^ 2) - 0.5);
            if in_home_zone(q) || map.road_at(q).is_some() || map.buildings_near(q).any(|b| point_in_polygon(q, &b.ring)) {
                continue;
            }
            let b = tiles.at(q, Layer::Tuft);
            let tall = hf(s ^ 3);
            let green = [srgb(112, 142, 60), srgb(132, 150, 68), srgb(162, 152, 88), srgb(96, 130, 54)][(s >> 9) as usize % 4];
            clump(b, q, 0.12 + 0.24 * tall * tall, 0.3, green, s);
            if hf(s ^ 4) < 0.05 {
                // Daisies, dandelions, chicory.
                let petal = [srgb(240, 238, 226), srgb(238, 204, 60), srgb(140, 150, 220)][(s >> 17) as usize % 3];
                for k in 0..3 {
                    let f = q + Vec2::from_angle(k as f32 * 2.3) * (0.12 + 0.2 * hf(s ^ (60 + k)));
                    b.tri([f + Vec2::new(-0.05, -0.03), f + Vec2::new(0.05, -0.03), f + Vec2::new(0.0, 0.06)], 0.19 + 0.05 * hf(s ^ k), petal);
                }
            }
        }
    });
    if !ditched {
        return;
    }
    // Phones: the ditch in 4 m pieces instead of 2 m, and a third of the reeds.
    let (step, piece, reeds) = if lite() { (4.0, 2.06, 0.13) } else { (2.0, 1.06, 0.38) };
    along_line(&r.pts, step, |p, d, seed| {
        for side in [-1.0f32, 1.0] {
            let off = d.perp() * side * (half + 2.35);
            let m = p + off;
            if in_home_zone(m) || crossed(map, r, m, 1.6) || map.buildings_near(m).any(|b| point_in_polygon(m, &b.ring)) {
                continue;
            }
            let quad = |a: f32, b: f32| {
                let (oa, ob) = (d.perp() * side * (half + a), d.perp() * side * (half + b));
                [p - d * piece + oa, p + d * piece + oa, p + d * piece + ob, p - d * piece + ob]
            };
            // Banks, then the damp bottom, painted just under the shoulder.
            let g = tiles.at(m, Layer::Ground);
            g.patch(quad(1.65, 2.0), layer::ROAD - 0.036, srgb(104, 118, 56));
            g.patch(quad(2.0, 2.75), layer::ROAD - 0.035, srgb(60, 66, 36));
            g.patch(quad(2.75, 3.05), layer::ROAD - 0.036, srgb(132, 140, 74));
            let wet = tiles.at(m, Layer::Gravel);
            wet.patch(quad(2.2, 2.55), layer::ROAD - 0.033, srgb(70, 60, 42));
            // Reeds in clumps.
            let b = tiles.at(m, Layer::Tuft);
            for k in 0..3 {
                let s = seed ^ (k * 131 + if side > 0.0 { 7 } else { 0 });
                if hf(s) < reeds {
                    let q = p + d * (hf(s ^ 1) * 2.0 - 1.0) + d.perp() * side * (half + 2.0 + 0.8 * hf(s ^ 2));
                    clump(b, q, 0.22 + 0.26 * hf(s ^ 3), 0.32, if hf(s ^ 4) < 0.5 { srgb(120, 134, 62) } else { srgb(176, 158, 100) }, s);
                }
            }
        }
    });
}

/// Is the straight way from `a` to `b` clear of buildings?
fn clear_way(map: &Map, a: Vec2, b: Vec2) -> bool {
    let n = (a.distance(b) / 1.5).ceil().max(1.0) as i32;
    (1..=n).all(|i| {
        let p = a.lerp(b, i as f32 / n as f32);
        !map.buildings_near(p).any(|bl| point_in_polygon(p, &bl.ring))
    })
}

/// Paths from front doors and driveways from garages out to the street.
fn driveway(tiles: &mut Tiles, map: &Map, d: &Doorway, seed: u64) {
    let Some((near, _, road)) = map.nearest_road(d.at + d.out * 4.0, 26.0) else { return };
    let to = near - d.at;
    let dist = to.length();
    if to.normalize_or_zero().dot(d.out) < 0.55 || dist > 24.0 {
        return;
    }
    let ahead = to.dot(d.out);
    // Straight out of the door, then to the edge of the asphalt.
    let end = d.at + d.out * (ahead - road.width / 2.0 + 0.1).max(0.0) + (to - d.out * ahead) * (1.0 - road.width / 2.0 / ahead.max(0.1)).clamp(0.0, 1.0);
    if end.distance(d.at) < 0.8 || !clear_way(map, d.at + d.out * 0.3, end) || (0..=8).any(|i| in_home_zone(d.at.lerp(end, i as f32 / 8.0))) {
        return;
    }
    let garage = d.width > 2.0;
    let paved = hf(seed) < if garage { 0.35 } else { 0.75 };
    let (layer_to, col) = if paved {
        (Layer::Paving, [srgb(180, 172, 158), srgb(166, 120, 98), srgb(150, 148, 144)][(seed >> 8) as usize % 3])
    } else {
        (Layer::Gravel, srgb(170, 156, 130))
    };
    // Above the shoulder and ditch (a culvert), below the asphalt.
    tiles.at(d.at, layer_to).strip(&[d.at, end], d.width, layer::ROAD - 0.019 + 0.002 * hf(seed ^ 3), col);
}

/// A narrow apron of slabs or gravel round a house, and often a vegetable patch behind it.
fn yard(tiles: &mut Tiles, map: &Map, bl: &Building, seed: u64) {
    let c = centroid(&bl.ring);
    if hf(seed) < 0.55 {
        if let Some(ring) = offset_ring(&bl.ring, -(0.7 + 0.8 * hf(seed ^ 1))) {
            let (l, col) = if hf(seed ^ 2) < 0.6 { (Layer::Paving, srgb(176, 168, 154)) } else { (Layer::Gravel, srgb(168, 154, 128)) };
            tiles.at(c, l).flat(&ring, 0.068 + 0.004 * hf(seed ^ 9), col);
        }
    }
    if hf(seed ^ 3) > 0.42 {
        return;
    }
    let Some((near, _, _)) = map.nearest_road(c, 45.0) else { return };
    let back = (c - near).normalize_or_zero();
    let f = frame_of(&bl.ring);
    let size = Vec2::new(2.5 + 3.5 * hf(seed ^ 4), 2.0 + 3.0 * hf(seed ^ 5));
    let mid = c + back * (f.half.y + size.y + 2.5 + 5.0 * hf(seed ^ 6));
    let (u, v) = (back.perp(), back);
    let q = [mid - u * size.x - v * size.y, mid + u * size.x - v * size.y, mid + u * size.x + v * size.y, mid - u * size.x + v * size.y];
    if q.iter().chain([&mid]).any(|p| in_home_zone(*p) || map.road_at(*p).is_some() || map.buildings_near(*p).any(|b| p.cmpge(b.min - 1.0).all() && p.cmple(b.max + 1.0).all())) {
        return;
    }
    tiles.at(mid, Layer::Field).flat_uv(&q, 0.074, srgb(122, 94, 68), |p| [p.dot(u) / 6.0, p.dot(v) / 6.0]);
    // Rows of vegetables.
    let b = tiles.at(mid, Layer::Tuft);
    let mut y = -size.y + 0.5;
    let mut row = 0u64;
    // Phones: every other row, plants twice as far apart.
    let (row_step, plant_step) = if lite() { (1.9, 1.5) } else { (0.95, 0.75) };
    while y < size.y - 0.3 {
        row += 1;
        if hf(seed ^ row << 4) < 0.7 {
            let green = [srgb(86, 138, 58), srgb(120, 160, 70), srgb(70, 112, 70)][(row % 3) as usize];
            let tall = 0.15 + 0.35 * hf(seed ^ row << 6);
            let mut x = -size.x + 0.35;
            while x < size.x - 0.2 {
                clump(b, mid + u * x + v * y, tall, 0.4, green, seed ^ (row << 20) ^ x.to_bits() as u64);
                x += plant_step;
            }
        }
        y += row_step;
    }
}

/// Rows of headstones and crosses in cemeteries.
fn graves(tiles: &mut Tiles, map: &Map) {
    for l in map.land.iter().filter(|l| l.kind == LandKind::Cemetery && l.ring.iter().any(|p| in_country_zone(*p))) {
        let f = frame_of(&l.ring);
        let (u, v) = (f.u, f.u.perp());
        let mut y = -f.half.y;
        let mut n = 0u64;
        while y < f.half.y {
            let mut x = -f.half.x;
            while x < f.half.x {
                n += 1;
                let p = f.mid + u * x + v * y;
                x += 2.1;
                if hf(n) < 0.3 || !point_in_polygon(p, &l.ring) || map.road_at(p).is_some() {
                    continue;
                }
                let stone = [srgb(176, 174, 168), srgb(120, 118, 116), srgb(214, 210, 200), srgb(70, 68, 70)][(hash(n) % 4) as usize];
                let b = tiles.at(p, Layer::Wall);
                if !lite() {
                    obox(b, p + u * 0.1, u, Vec2::new(0.45, 0.9), (0.0, 0.22), shade(stone, 0.85));
                }
                if hf(n ^ 5) < 0.45 {
                    obox(b, p - u * 0.4, u, Vec2::new(0.06, 0.06), (0.0, 1.3), stone);
                    obox(b, p - u * 0.4, u, Vec2::new(0.05, 0.32), (0.85, 0.97), stone);
                } else {
                    obox(b, p - u * 0.4, u, Vec2::new(0.09, 0.36), (0.0, 0.7 + 0.35 * hf(n ^ 9)), stone);
                }
            }
            y += 2.9;
        }
    }
}

// ---------------------------------------------------------------- trees

#[derive(Clone, Copy, PartialEq)]
enum Plant {
    /// Walnut, lime, ash: a rounded crown of several masses of leaves.
    Round,
    /// The tall, narrow Lombardy poplar that lines Banat fields.
    Poplar,
    Spruce,
    /// A small fruit tree.
    Fruit,
    Bush,
    /// A distant tree: one rough mass.
    Far,
}

struct Planting {
    at: Vec2,
    kind: Plant,
}

/// Points and faces of an icosahedron, optionally with each face split in four.
fn ball(split: bool) -> (Vec<Vec3>, Vec<[usize; 3]>) {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let mut verts: Vec<Vec3> = [
        (-1.0, t, 0.0), (1.0, t, 0.0), (-1.0, -t, 0.0), (1.0, -t, 0.0), (0.0, -1.0, t), (0.0, 1.0, t),
        (0.0, -1.0, -t), (0.0, 1.0, -t), (t, 0.0, -1.0), (t, 0.0, 1.0), (-t, 0.0, -1.0), (-t, 0.0, 1.0),
    ]
    .iter()
    .map(|&(x, y, z)| Vec3::new(x, y, z).normalize())
    .collect();
    let faces: Vec<[usize; 3]> = vec![
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    if !split {
        return (verts, faces);
    }
    let mut middles: HashMap<(usize, usize), usize> = HashMap::new();
    let mut fine = Vec::with_capacity(80);
    for f in faces {
        let m: [usize; 3] = std::array::from_fn(|i| {
            let (a, b) = (f[i], f[(i + 1) % 3]);
            *middles.entry((a.min(b), a.max(b))).or_insert_with(|| {
                verts.push((verts[a] + verts[b]).normalize());
                verts.len() - 1
            })
        });
        fine.extend_from_slice(&[[f[0], m[0], m[2]], [f[1], m[1], m[0]], [f[2], m[2], m[1]], [m[0], m[1], m[2]]]);
    }
    (verts, fine)
}

/// A lumpy mass of leaves: smoothly shaded, darker underneath, speckled by the leaf texture.
fn foliage(b: &mut Builder, mesh: &(Vec<Vec3>, Vec<[usize; 3]>), c: Vec3, radius: Vec3, col: [f32; 4], seed: u64) {
    let base = b.pos.len() as u32;
    for (i, v) in mesh.0.iter().enumerate() {
        let bump = 0.66 + 0.5 * hf(seed ^ (i as u64 * 131 + 17));
        let p = c + *v * radius * bump;
        let light = 0.62 + 0.5 * (v.y * 0.5 + 0.5) + 0.16 * (hf(seed ^ (i as u64 * 977)) - 0.5);
        let n = (*v / radius.max(Vec3::splat(0.1))).normalize_or(Vec3::Y);
        b.v(p, (n + Vec3::Y * 0.35).normalize(), shade(col, light), [(p.x + p.z * 0.7) / 2.2, (p.y + (p.x - p.z) * 0.45) / 2.2]);
    }
    for f in &mesh.1 {
        b.idx.extend_from_slice(&[base + f[0] as u32, base + f[1] as u32, base + f[2] as u32]);
    }
    // Sprigs of leaves poking out all over break up the outline.
    // Phones: a few sprigs (they were two thirds of a tree's vertices).
    let sprigs: usize = match (mesh.0.len() > 12, lite()) {
        (_, true) => 4,
        (true, false) => 24,
        (false, false) => 10,
    };
    let size = radius.x.max(radius.z) * if mesh.0.len() > 12 { 0.19 } else { 0.27 };
    for i in 0..sprigs {
        let k = seed ^ (i as u64 * 7919 + 3);
        // Each grows from a point of the lumpy surface, so none floats free.
        let at = (i * mesh.0.len() / sprigs + (k % 3) as usize) % mesh.0.len();
        let dir = mesh.0[at];
        let p = c + (Vec3::from(b.pos[base as usize + at]) - c) * 0.93;
        let side = dir.cross(Vec3::new(hf(k ^ 2) - 0.5, 1.0, hf(k ^ 3) - 0.5)).normalize_or(Vec3::X) * size * 0.7;
        let tip = p + (dir + Vec3::new(hf(k ^ 4) - 0.5, hf(k ^ 5) - 0.7, hf(k ^ 6) - 0.5)).normalize_or(dir) * size;
        let light = 0.66 + 0.48 * (dir.y * 0.5 + 0.5) + 0.2 * (hf(k ^ 7) - 0.5);
        let n = (dir + Vec3::Y * 0.5).normalize_or(Vec3::Y);
        let uv = [hf(k ^ 8), hf(k ^ 9)];
        let q = [b.v(p - side, n, shade(col, light), uv), b.v(p + side, n, shade(col, light), [uv[0] + 0.15, uv[1]]), b.v(tip, n, shade(col, light * 1.08), [uv[0], uv[1] + 0.2])];
        b.idx.extend_from_slice(&q);
    }
}

fn trunk(b: &mut Builder, p: Vec2, r: f32, h: f32, col: [f32; 4]) {
    let sides = if lite() { 4 } else { 6 };
    for i in 0..sides {
        let a0 = i as f32 / sides as f32 * std::f32::consts::TAU;
        let a1 = (i + 1) as f32 / sides as f32 * std::f32::consts::TAU;
        let q = [p + Vec2::from_angle(a1) * r, p + Vec2::from_angle(a0) * r, p + Vec2::from_angle(a0) * r * 0.65, p + Vec2::from_angle(a1) * r * 0.65];
        let n = Vec2::from_angle((a0 + a1) / 2.0);
        b.quad(v3(q[0], 0.0), v3(q[1], 0.0), v3(q[2], h), v3(q[3], h), v3(n, 0.0), col, [[0.0, 0.0], [0.3, 0.0], [0.3, h], [0.0, h]]);
    }
}

struct Balls {
    coarse: (Vec<Vec3>, Vec<[usize; 3]>),
    fine: (Vec<Vec3>, Vec<[usize; 3]>),
}

fn plant(tiles: &mut Tiles, balls: &Balls, t: &Planting, seed: u64) {
    let p = t.at;
    let mut dice = Dice::new(seed);
    let bark = srgb(104, 84, 64);
    let greens = [srgb(78, 118, 50), srgb(96, 134, 56), srgb(68, 104, 48), srgb(112, 140, 58), srgb(86, 124, 62), srgb(126, 138, 54)];
    let mut leaf = greens[dice.index(greens.len())];
    match t.kind {
        Plant::Round => {
            let s = dice.range(0.75, 1.35);
            let th = 2.3 * s;
            trunk(tiles.at(p, Layer::Wood), p, 0.24 * s, th + 1.4 * s, bark);
            let b = tiles.at(p, Layer::Tree);
            let crown = v3(p, th + 2.2 * s);
            foliage(b, &balls.fine, crown, Vec3::new(2.3, 2.0, 2.3) * s, leaf, seed);
            let first = dice.range(0.0, 6.3);
            for k in 0..if lite() { 2 } else { 3 } {
                let a = Vec2::from_angle(first + k as f32 * 2.1 + dice.range(-0.4, 0.4)) * dice.range(1.2, 2.0) * s;
                let at = crown + Vec3::new(a.x, dice.range(-0.7, 1.1) * s, a.y);
                foliage(b, &balls.fine, at, Vec3::splat(dice.range(1.2, 1.7) * s), shade(leaf, dice.range(0.9, 1.14)), seed ^ (k + 5));
            }
        }
        Plant::Poplar => {
            let s = dice.range(0.8, 1.25);
            trunk(tiles.at(p, Layer::Wood), p, 0.25 * s, 2.5 * s, bark);
            let b = tiles.at(p, Layer::Tree);
            for (k, (y, r, tall)) in [(3.9, 1.15, 2.1), (6.0, 1.3, 2.4), (8.3, 1.1, 2.3), (10.5, 0.7, 1.9)].into_iter().enumerate() {
                foliage(b, &balls.fine, v3(p, y * s), Vec3::new(r, tall, r) * s, shade(leaf, 0.88 + 0.05 * k as f32), seed ^ (k as u64 * 9));
            }
        }
        Plant::Spruce => {
            let s = dice.range(0.7, 1.2);
            trunk(tiles.at(p, Layer::Wood), p, 0.2 * s, 1.6 * s, bark);
            leaf = srgb(52, 88, 56);
            let b = tiles.at(p, Layer::Tree);
            for tier in 0..4 {
                let (y, r) = ((1.0 + tier as f32 * 1.35) * s, (2.1 - tier as f32 * 0.42) * s);
                let sides = if lite() { 6 } else { 9 };
                let apex = v3(p, y + 2.1 * s);
                for i in 0..sides {
                    let ring = |k: i32| {
                        let a = k as f32 / sides as f32 * std::f32::consts::TAU + tier as f32;
                        let jag = 0.8 + 0.4 * hf(seed ^ ((tier * 20 + k % sides) as u64));
                        v3(p + Vec2::from_angle(a) * r * jag, y - 0.15 * jag)
                    };
                    let (q0, q1) = (ring(i), ring(i + 1));
                    let n = (q1 - q0).cross(apex - q0).normalize_or_zero();
                    let n = if n.y < 0.0 { -n } else { n };
                    let uv = |q: Vec3| [(q.x + q.z) / 1.4, q.y / 1.4];
                    let k = [b.v(q0, n, shade(leaf, 0.82), uv(q0)), b.v(q1, n, shade(leaf, 0.82), uv(q1)), b.v(apex, n, shade(leaf, 1.25), uv(apex))];
                    b.idx.extend_from_slice(&[k[0], k[2], k[1]]);
                    if lite() {
                        continue;
                    }
                    for (a, c) in [(q0, q0.lerp(q1, 0.5)), (q0.lerp(q1, 0.5), q1)] {
                        let mid = (a + c) / 2.0;
                        let out = Vec3::new(mid.x - p.x, 0.0, mid.z - p.y);
                        let tip = mid + out * 0.2 - Vec3::Y * 0.4 * s;
                        let t = [b.v(a, n, shade(leaf, 0.86), uv(a)), b.v(c, n, shade(leaf, 0.86), uv(c)), b.v(tip, n, shade(leaf, 0.7), uv(tip))];
                        b.idx.extend_from_slice(&t);
                    }
                }
            }
        }
        Plant::Fruit => {
            let s = dice.range(0.75, 1.15);
            trunk(tiles.at(p, Layer::Wood), p, 0.13 * s, 1.6 * s, bark);
            let b = tiles.at(p, Layer::Tree);
            foliage(b, &balls.fine, v3(p, 2.4 * s), Vec3::new(1.5, 1.15, 1.5) * s, leaf, seed);
            foliage(b, &balls.coarse, v3(p + Vec2::from_angle(dice.range(0.0, 6.3)) * 0.8 * s, 2.7 * s), Vec3::splat(0.85 * s), shade(leaf, 1.1), seed ^ 3);
        }
        Plant::Bush => {
            let s = dice.range(0.5, 1.2);
            let b = tiles.at(p, Layer::Tree);
            let tint = if dice.chance(0.06) { srgb(136, 118, 50) } else { leaf };
            foliage(b, &balls.fine, v3(p, 0.55 * s), Vec3::new(1.0, 0.8, 1.0) * s, tint, seed);
            foliage(b, &balls.coarse, v3(p + Vec2::from_angle(dice.range(0.0, 6.3)) * 0.7 * s, 0.4 * s), Vec3::splat(0.65 * s), shade(tint, 1.1), seed ^ 3);
        }
        Plant::Far => {
            let s = dice.range(0.8, 1.7);
            let b = tiles.at(p, Layer::Tree);
            foliage(b, &balls.coarse, v3(p, 3.4 * s), Vec3::new(4.2, 3.8, 4.2) * s, shade(leaf, 0.85), seed);
        }
    }
}

/// OSM maps almost no trees here: fill woods and parks, scatter some along streets, plant
/// gardens, and close the horizon with tree belts beyond the edge of the map.
fn planted_trees(map: &Map) -> Vec<Planting> {
    let mut out: Vec<Planting> = map.trees.iter().map(|&at| Planting { at, kind: Plant::Round }).collect();
    let blocked = |p: Vec2, margin: f32| {
        map.road_at(p).is_some()
            || [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y].iter().any(|d| map.road_at(p + *d * margin).is_some())
            || map.buildings_near(p).any(|b| p.cmpge(b.min - margin).all() && p.cmple(b.max + margin).all())
    };
    let mut seed = 1u64;
    for l in &map.land {
        let (spacing, fill) = match l.kind {
            LandKind::Forest => (7.5, 0.95),
            LandKind::Grass => (16.0, 0.45),
            LandKind::Cemetery => (14.0, 0.5),
            LandKind::Orchard => (6.0, 0.9),
            LandKind::Meadow => (26.0, 0.4),
            _ => continue,
        };
        let (mut min, mut max) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for p in &l.ring {
            min = min.min(*p);
            max = max.max(*p);
        }
        // Big woods: full density near their edges would be wasted triangles further in.
        let spacing = if (max - min).x * (max - min).y > 6.0e5 { spacing * 1.5 } else { spacing };
        // Woods and parks not touching a village (the city's, the Green Forest, Bazos forest) stand sparse
        // and plain, to keep the geometry the web can hold.
        let near = l.ring.iter().any(|p| in_country_zone(*p));
        let spacing = if near { spacing } else { spacing * 8.0 };
        let mut y = min.y;
        while y < max.y {
            let mut x = min.x;
            while x < max.x {
                seed += 1;
                let p = Vec2::new(x + (hf(seed) - 0.5) * spacing * 0.9, y + (hf(seed ^ 77) - 0.5) * spacing * 0.9);
                // Out of the villages, only one tree in six of a wood that reaches them.
                let thin = near && !in_village(p) && hf(seed ^ 6) > 0.17;
                if !thin && hf(seed ^ 5) < fill && point_in_polygon(p, &l.ring) && !blocked(p, 1.8) {
                    let deep = l.kind == LandKind::Forest && map.nearest_road(p, 36.0).is_none() && !near_track(map, p);
                    let kind = match l.kind {
                        _ if deep || !in_country_zone(p) => Plant::Far,
                        LandKind::Orchard => Plant::Fruit,
                        LandKind::Forest if hf(seed ^ 8) < 0.2 => Plant::Bush,
                        _ if hf(seed ^ 9) < 0.08 => Plant::Poplar,
                        _ if hf(seed ^ 10) < 0.1 => Plant::Spruce,
                        _ => Plant::Round,
                    };
                    out.push(Planting { at: p, kind });
                }
                x += spacing;
            }
            y += spacing;
        }
    }
    let from_land = out.len();
    let far_land = out.iter().filter(|t| !in_country_zone(t.at)).count();
    // A few trees along the streets, back behind the fence line (w/2 + 3).
    for r in &map.roads {
        if r.dirt && r.kind != RoadKind::Track || matches!(r.kind, RoadKind::Path | RoadKind::Rail | RoadKind::Tram) || !r.pts.iter().any(|p| in_detail_zone(*p)) {
            continue;
        }
        let track = r.kind == RoadKind::Track;
        along_line(&r.pts, 11.0, |p, d, s| {
            for side in [-1.0f32, 1.0] {
                let s = s ^ if side > 0.0 { 0x77 } else { 0 };
                if hf(s) > if track { 0.1 } else { 0.2 } {
                    continue;
                }
                let at = p + d.perp() * side * (r.width / 2.0 + 4.6 + 2.6 * hf(s ^ 1));
                if !blocked(at, 2.0) {
                    let pick = hf(s ^ 2);
                    out.push(Planting { at, kind: if pick < 0.5 { Plant::Round } else if pick < 0.72 { Plant::Fruit } else if pick < 0.84 { Plant::Spruce } else if track { Plant::Bush } else { Plant::Poplar } });
                }
            }
        });
    }
    // Gardens: fruit trees and bushes in the yards, the odd spruce by the door.
    for b in &map.buildings {
        if footprint_of(b) < 48.0 || !in_detail_zone(b.min) {
            continue;
        }
        let c = (b.min + b.max) / 2.0;
        let reach = (b.max - b.min).max_element() / 2.0;
        // Phones: half the garden trees (props.rs plants yards and front gardens too).
        for k in 0..if lite() { 2u64 } else { 4 } {
            let s = hash(b.id << 8 | k);
            if hf(s) > 0.36 {
                continue;
            }
            let at = c + Vec2::from_angle(hf(s ^ 1) * std::f32::consts::TAU) * (reach + 2.2 + 8.0 * hf(s ^ 2));
            let street = map.nearest_road(at, 14.0).is_some_and(|r| r.0.distance(at) < r.2.width / 2.0 + 4.0);
            if street || blocked(at, 1.4) {
                continue;
            }
            let pick = hf(s ^ 3);
            let kind = if pick < 0.38 { Plant::Fruit } else if pick < 0.74 { Plant::Bush } else if pick < 0.83 { Plant::Spruce } else if pick < 0.96 { Plant::Round } else { Plant::Poplar };
            out.push(Planting { at, kind });
        }
    }
    let in_villages = out.len() - from_land;
    // Tree belts out beyond the map, so the plain ends in a wooded horizon. (Two thin ones: the
    // map is 70 km round now, and the fog hides all but the nearest.)
    let centre = (map.min + map.max) / 2.0;
    let half = (map.max - map.min) / 2.0;
    let before_belts = out.len();
    for belt in 0..1u64 {
        let grow = 120.0 + belt as f32 * 330.0;
        let (w, h) = (half.x + grow, half.y + grow);
        let corners = [centre + Vec2::new(-w, -h), centre + Vec2::new(w, -h), centre + Vec2::new(w, h), centre + Vec2::new(-w, h), centre + Vec2::new(-w, -h)];
        along_line(&corners, 13.0, |p, d, s| {
            // Gaps and clumps: whole stretches are missing.
            let stretch = noise((p.x / 5000.0).fract().abs(), (p.y / 5000.0).fract().abs(), 19, 400 + belt);
            if stretch > 0.4 {
                out.push(Planting { at: p + d.perp() * (hf(s) - 0.5) * 70.0, kind: Plant::Far });
            }
        });
    }
    info!("trees: {from_land} in woods and parks ({far_land} out of the country zone), {in_villages} by streets and in gardens, {} in the belts", out.len() - before_belts);
    out
}

// ---------------------------------------------------------------- houses

/// Render on village houses. Greys and beiges are the commonest, as along Strada Mare.
const RENDER: [(u8, u8, u8); 16] = [
    (196, 194, 188), (178, 178, 174), (210, 206, 196), (214, 200, 174), (200, 184, 156), (224, 212, 186), (240, 238, 232), (242, 238, 226),
    (236, 224, 194), (186, 172, 150), (232, 208, 146), (228, 192, 166), (194, 208, 186), (196, 208, 218), (160, 162, 162), (216, 214, 208),
];
/// Roof tiles: terracotta, brown and dark grey.
const TILES: [(u8, u8, u8); 10] =
    [(150, 84, 62), (136, 74, 56), (158, 96, 72), (110, 74, 60), (92, 64, 54), (84, 84, 90), (66, 68, 76), (120, 64, 52), (104, 104, 106), (78, 54, 44)];
/// Old village houses: limewash in ochre, yellow, green, blue, pink, white and grey.
const OLD_RENDER: [(u8, u8, u8); 9] =
    [(226, 196, 120), (236, 214, 150), (190, 208, 170), (182, 200, 214), (222, 180, 160), (240, 238, 230), (200, 198, 192), (232, 224, 206), (214, 190, 140)];
const OLD_TILES: [(u8, u8, u8); 4] = [(126, 78, 60), (104, 70, 58), (140, 86, 64), (116, 90, 78)];
/// Upper floors in another colour: anthracite, terracotta, sand, light grey.
const ACCENT: [(u8, u8, u8); 4] = [(84, 88, 94), (196, 120, 84), (214, 196, 160), (176, 172, 166)];
const SHUTTERS: [(u8, u8, u8); 5] = [(104, 72, 48), (70, 96, 76), (234, 232, 226), (74, 80, 90), (128, 54, 46)];
const DOORS: [(u8, u8, u8); 6] = [(106, 68, 44), (72, 50, 38), (230, 228, 222), (62, 68, 76), (134, 86, 50), (112, 40, 34)];

fn pick(list: &[(u8, u8, u8)], seed: u64) -> [f32; 4] {
    let (r, g, b) = list[(seed % list.len() as u64) as usize];
    srgb(r, g, b)
}

fn signed_area(r: &[Vec2]) -> f32 {
    (0..r.len()).map(|i| r[i].perp_dot(r[(i + 1) % r.len()])).sum::<f32>() / 2.0
}

fn v3(p: Vec2, y: f32) -> Vec3 {
    Vec3::new(p.x, y, p.y)
}

/// Small repeatable random numbers for one building.
struct Dice {
    seed: u64,
    n: u64,
}

impl Dice {
    fn new(seed: u64) -> Dice {
        Dice { seed, n: 0 }
    }
    fn f(&mut self) -> f32 {
        self.n += 1;
        hf(self.seed ^ self.n.wrapping_mul(0x2545_F491_4F6C_DD1D))
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
    fn chance(&mut self, p: f32) -> bool {
        self.f() < p
    }
    fn index(&mut self, n: usize) -> usize {
        ((self.f() * n as f32) as usize).min(n - 1)
    }
}

/// One side of a building: points are given as metres along it, height, and metres out.
#[derive(Clone, Copy)]
struct Wall {
    a: Vec2,
    along: Vec2,
    out: Vec2,
    len: f32,
}

impl Wall {
    fn at(&self, t: f32, y: f32, depth: f32) -> Vec3 {
        v3(self.a + self.along * t + self.out * depth, y)
    }

    /// A flat rectangle on the wall, `depth` metres proud of it.
    fn panel(&self, b: &mut Builder, t: (f32, f32), y: (f32, f32), depth: f32, col: [f32; 4]) {
        let q = [self.at(t.0, y.0, depth), self.at(t.1, y.0, depth), self.at(t.1, y.1, depth), self.at(t.0, y.1, depth)];
        b.quad(q[0], q[1], q[2], q[3], v3(self.out, 0.0), col, [[t.0 / 3.0, y.0 / 3.0], [t.1 / 3.0, y.0 / 3.0], [t.1 / 3.0, y.1 / 3.0], [t.0 / 3.0, y.1 / 3.0]]);
    }

    /// A shallow ledge seen from above and in front: sills.
    fn ledge(&self, b: &mut Builder, t: (f32, f32), y: (f32, f32), depth: f32, col: [f32; 4]) {
        self.panel(b, t, y, depth, shade(col, 0.82));
        b.quad(self.at(t.0, y.1, 0.0), self.at(t.1, y.1, 0.0), self.at(t.1, y.1, depth), self.at(t.0, y.1, depth), Vec3::Y, col, [[0.0; 2]; 4]);
    }

    /// A block standing out from the wall: sills, slabs, steps, boxes.
    fn slab(&self, b: &mut Builder, t: (f32, f32), y: (f32, f32), d: (f32, f32), col: [f32; 4]) {
        let mid = self.a + self.along * (t.0 + t.1) / 2.0 + self.out * (d.0 + d.1) / 2.0;
        obox(b, mid, self.along, Vec2::new((t.1 - t.0) / 2.0, (d.1 - d.0) / 2.0), y, col);
    }
}

/// An upright box: `axis` is its first horizontal direction, `half` its half sizes along and
/// across it, `y` its bottom and top. The underside is included only when it is off the ground.
fn obox(b: &mut Builder, c: Vec2, axis: Vec2, half: Vec2, y: (f32, f32), col: [f32; 4]) {
    let (u, v) = (axis * half.x, axis.perp() * half.y);
    let q = [c - u - v, c + u - v, c + u + v, c - u + v];
    let normals = [-axis.perp(), axis, axis.perp(), -axis];
    for i in 0..4 {
        let (p, r) = (q[i], q[(i + 1) % 4]);
        let w = p.distance(r) / 2.0;
        let k = 0.86 + 0.14 * normals[i].dot(Vec2::new(-0.7, 0.72)).max(0.0);
        b.quad(v3(p, y.0), v3(r, y.0), v3(r, y.1), v3(p, y.1), v3(normals[i], 0.0), shade(col, k), [[0.0, y.0 / 2.0], [w, y.0 / 2.0], [w, y.1 / 2.0], [0.0, y.1 / 2.0]]);
    }
    let uv = [[0.0, 0.0], [half.x, 0.0], [half.x, half.y], [0.0, half.y]];
    b.quad(v3(q[0], y.1), v3(q[1], y.1), v3(q[2], y.1), v3(q[3], y.1), Vec3::Y, col, uv);
    if y.0 > 0.5 {
        b.quad(v3(q[3], y.0), v3(q[2], y.0), v3(q[1], y.0), v3(q[0], y.0), -Vec3::Y, shade(col, 0.7), uv);
    }
}

/// A beam from `a` to `b` in any direction (its two upper faces): ridge caps, rails, rafters.
fn beam(b: &mut Builder, a: Vec3, c: Vec3, r: f32, col: [f32; 4]) {
    let d = (c - a).normalize_or_zero();
    if d == Vec3::ZERO {
        return;
    }
    let side = d.cross(Vec3::Y).normalize_or(Vec3::X) * r;
    let up = side.cross(d).normalize_or(Vec3::Y) * r;
    let up = if up.y < 0.0 { -up } else { up };
    for (p, q, n) in [(side, up, side + up), (up, -side, up - side)] {
        b.quad(a + p, c + p, c + q, a + q, n.normalize_or_zero(), col, [[0.02; 2]; 4]);
    }
}

/// A triangle with its normal worked out to face up or outward.
fn face3(b: &mut Builder, q: [Vec3; 3], col: [f32; 4], uv: [[f32; 2]; 3], facing: Vec3) {
    let n = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or(Vec3::Y);
    let n = if n.dot(facing) < 0.0 { -n } else { n };
    let i: [u32; 3] = std::array::from_fn(|j| b.v(q[j], n, col, uv[j]));
    b.idx.extend_from_slice(&[i[0], i[2], i[1]]);
}

/// One sloping roof face: the eave from `a` to `b`, then up to `c` and `d` (`d == c` for a
/// triangular end). Tile courses follow the eave.
fn roof_face(b: &mut Builder, q: [Vec3; 4], col: [f32; 4]) {
    let n = (q[1] - q[0]).cross(q[3] - q[0]).normalize_or(Vec3::Y);
    let n = if n.y < 0.0 { -n } else { n };
    let along = (q[1] - q[0]).normalize_or_zero();
    let uv = q.map(|p| {
        let r = p - q[0];
        let u = r.dot(along);
        [u / ROOF_U, -(r - along * u).length() / ROOF_V]
    });
    let i: [u32; 4] = std::array::from_fn(|j| b.v(q[j], n, col, uv[j]));
    b.idx.extend_from_slice(&[i[0], i[2], i[1]]);
    if q[2] != q[3] {
        b.idx.extend_from_slice(&[i[0], i[3], i[2]]);
    }
}

/// The smallest box around an outline that is lined up with its longest side. `u` is the long axis.
struct Frame {
    mid: Vec2,
    u: Vec2,
    /// Half length and half width.
    half: Vec2,
    /// How much of the box the outline fills.
    fill: f32,
}

fn frame_of(ring: &[Vec2]) -> Frame {
    let n = ring.len();
    let side = (0..n).map(|i| ring[(i + 1) % n] - ring[i]).max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
    let mut u = side.unwrap_or(Vec2::X).normalize_or(Vec2::X);
    let extent = |axis: Vec2| ring.iter().fold((f32::MAX, f32::MIN), |m, p| (m.0.min(p.dot(axis)), m.1.max(p.dot(axis))));
    let (mut eu, mut ev) = (extent(u), extent(u.perp()));
    if eu.1 - eu.0 < ev.1 - ev.0 {
        u = u.perp();
        (eu, ev) = (extent(u), extent(u.perp()));
    }
    let size = Vec2::new(eu.1 - eu.0, ev.1 - ev.0);
    Frame { mid: u * (eu.0 + eu.1) / 2.0 + u.perp() * (ev.0 + ev.1) / 2.0, u, half: size / 2.0, fill: signed_area(ring).abs() / (size.x * size.y).max(0.01) }
}

/// Moves every wall line of an outline sideways by `by` metres (positive is inward). None if
/// the outline would fold over itself.
fn offset_ring(ring: &[Vec2], by: f32) -> Option<Vec<Vec2>> {
    let n = ring.len();
    let turn = signed_area(ring).signum();
    let moved: Vec<Vec2> = (0..n)
        .map(|i| {
            let (prev, p, next) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
            let n0 = (p - prev).normalize_or_zero().perp() * turn;
            let n1 = (next - p).normalize_or_zero().perp() * turn;
            p + (n0 + n1) / (1.0 + n0.dot(n1)).max(0.35) * by
        })
        .collect();
    let kept = (0..n).all(|i| (moved[(i + 1) % n] - moved[i]).dot(ring[(i + 1) % n] - ring[i]) >= 0.0);
    (kept && signed_area(&moved) * turn > 0.0 && (by < 0.0 || moved.iter().all(|p| point_in_polygon(*p, ring)))).then_some(moved)
}

/// How a roof is finished.
#[derive(Clone, Copy)]
struct RoofStyle {
    tiles: [f32; 4],
    trim: [f32; 4],
    wall: [f32; 4],
    /// Metres of rise per metre toward the ridge.
    pitch: f32,
    max_rise: f32,
    overhang: f32,
    gable: bool,
    /// Roof for tiles, Boards for ribbed sheet (sheds, halls).
    layer: Layer,
}

/// What a pitched roof covered: enough to stand chimneys and panels on it.
struct RoofShape {
    frame: Frame,
    /// Half length and width including the overhang, eave and ridge heights, ridge half length.
    a: f32,
    b: f32,
    eave: f32,
    top: f32,
    ridge: f32,
}

impl RoofShape {
    /// The roof's surface point at `x` along the ridge and `z` across it.
    fn at(&self, x: f32, z: f32, lift: f32) -> Vec3 {
        let k = 1.0 - (z.abs() / self.b).min(1.0);
        v3(self.frame.mid + self.frame.u * x + self.frame.u.perp() * z, self.eave + (self.top - self.eave) * k + lift)
    }
}

/// A hipped or gabled roof with overhanging eaves over a rectangle: tiles, soffit, fascia
/// boards, gutters and ridge caps.
fn rect_roof(tiles: &mut Tiles, frame: Frame, h: f32, s: &RoofStyle) -> RoofShape {
    // A gable end needs a whole wall under it; on notched outlines the roof is hipped.
    let s = &RoofStyle { gable: s.gable && frame.fill > 0.9, ..*s };
    let (a, b) = (frame.half.x + s.overhang, frame.half.y + s.overhang);
    let rise = (b * s.pitch).clamp(0.5, s.max_rise);
    let (mid, u, v) = (frame.mid, frame.u, frame.u.perp());
    let (e, top) = (h - 0.05, h + rise);
    let ridge = if s.gable { a } else { (a - b).max(0.0) };
    let at = |x: f32, z: f32, y: f32| v3(mid + u * x + v * z, y);
    let (r0, r1) = (at(-ridge, 0.0, top), at(ridge, 0.0, top));
    let c = [at(-a, -b, e), at(a, -b, e), at(a, b, e), at(-a, b, e)];
    let roof = tiles.at(mid, s.layer);
    roof_face(roof, [c[0], c[1], r1, r0], s.tiles);
    roof_face(roof, [c[2], c[3], r0, r1], s.tiles);
    if !s.gable {
        roof_face(roof, [c[1], c[2], r1, r1], s.tiles);
        roof_face(roof, [c[3], c[0], r0, r0], s.tiles);
    }
    let cap = shade(s.tiles, 0.72);
    beam(roof, r0 + Vec3::Y * 0.03, r1 + Vec3::Y * 0.03, 0.09, cap);
    if !s.gable && !lite() {
        for (end, i) in [(r0, 0), (r0, 3), (r1, 1), (r1, 2)] {
            beam(roof, c[i] + Vec3::Y * 0.03, end + Vec3::Y * 0.03, 0.07, cap);
        }
    }
    if s.gable {
        // The triangles of wall under each end of the ridge, and boards up the slopes.
        let wall = tiles.at(mid, Layer::Wall);
        for x in [-1.0f32, 1.0] {
            let wx = x * frame.half.x;
            let inner = rise * (1.0 - frame.half.y / b);
            let q = [at(wx, -frame.half.y, h), at(wx, frame.half.y, h), at(wx, 0.0, top - 0.08)];
            let (l, r) = (at(wx, -frame.half.y, h + inner - 0.06), at(wx, frame.half.y, h + inner - 0.06));
            // Plaster at the same scale as the wall below, running on upward.
            let uv = |z: f32, y: f32| [(z + frame.half.y) / PLASTER_M, -y / PLASTER_M];
            let (hy, top_y) = (frame.half.y, top - 0.08);
            let (inn, side) = (h + inner - 0.06, -hy);
            face3(wall, [q[0], q[1], r], s.wall, [uv(side, h), uv(hy, h), uv(hy, inn)], v3(u * x, 0.0));
            face3(wall, [q[0], r, l], s.wall, [uv(side, h), uv(hy, inn), uv(side, inn)], v3(u * x, 0.0));
            face3(wall, [l, r, q[2]], shade(s.wall, 0.9), [uv(side, inn), uv(hy, inn), uv(0.0, top_y)], v3(u * x, 0.0));
        }
        let trim = tiles.at(mid, Layer::Trim);
        for x in [-a, a] {
            for z in [-b, b] {
                beam(trim, at(x, z, e - 0.04), at(x, 0.0, top - 0.04), 0.07, s.trim);
            }
        }
    }
    // Soffit boards under the eaves, a fascia round their edge and a gutter on it.
    let trim = tiles.at(mid, Layer::Trim);
    let w = [(-frame.half.x, -frame.half.y), (frame.half.x, -frame.half.y), (frame.half.x, frame.half.y), (-frame.half.x, frame.half.y)];
    for i in 0..4 {
        let j = (i + 1) % 4;
        let sloped = s.gable && i % 2 == 1;
        if sloped {
            continue;
        }
        let outward = (c[i] + c[j]) / 2.0 - v3(mid, e);
        let n = Vec3::new(outward.x, 0.0, outward.z).normalize_or(Vec3::X);
        trim.quad(c[i] - Vec3::Y * 0.16, c[j] - Vec3::Y * 0.16, c[j] + Vec3::Y * 0.01, c[i] + Vec3::Y * 0.01, n, s.trim, [[0.0; 2]; 4]);
        // Phones: the fascia only.
        if lite() {
            continue;
        }
        trim.quad(c[i] - Vec3::Y * 0.02, c[j] - Vec3::Y * 0.02, at(w[j].0, w[j].1, e - 0.02), at(w[i].0, w[i].1, e - 0.02), -Vec3::Y, shade(s.trim, 0.8), [[0.0; 2]; 4]);
        // The gutter, a grey lip below the fascia.
        trim.quad(c[i] - Vec3::Y * 0.17 + n * 0.07, c[j] - Vec3::Y * 0.17 + n * 0.07, c[j] - Vec3::Y * 0.07 + n * 0.07, c[i] - Vec3::Y * 0.07 + n * 0.07, n, srgb(96, 98, 102), [[0.0; 2]; 4]);
    }
    RoofShape { frame, a, b, eave: e, top, ridge }
}

/// An L-shaped outline as two rectangles: the bigger one and the wing. None unless the
/// outline is six square corners round one notch, each part at least 2.5 m across. The wing
/// reaches into the main part by half its width, so under one pitch its ridge runs into the
/// main slope and the two roofs meet in valleys.
fn l_parts(ring: &[Vec2]) -> Option<([Vec2; 4], [Vec2; 4])> {
    // Drop doubled and in-line points.
    let mut pts: Vec<Vec2> = Vec::new();
    for &p in ring {
        if pts.last().is_none_or(|q| q.distance(p) > 0.3) {
            pts.push(p);
        }
    }
    if pts.len() > 2 && pts[0].distance(pts[pts.len() - 1]) <= 0.3 {
        pts.pop();
    }
    let mut changed = true;
    while changed && pts.len() > 6 {
        changed = false;
        for i in 0..pts.len() {
            let n = pts.len();
            let (a, b, c) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            if (b - a).normalize_or_zero().perp_dot((c - b).normalize_or_zero()).abs() < 0.2 {
                pts.remove(i);
                changed = true;
                break;
            }
        }
    }
    if pts.len() != 6 {
        return None;
    }
    let f = frame_of(&pts);
    let (u, v) = (f.u, f.u.perp());
    let local: Vec<Vec2> = pts.iter().map(|p| Vec2::new((*p - f.mid).dot(u), (*p - f.mid).dot(v))).collect();
    // Square corners only.
    for i in 0..6 {
        let (a, b, c) = (local[(i + 5) % 6], local[i], local[(i + 1) % 6]);
        if (b - a).normalize_or_zero().dot((c - b).normalize_or_zero()).abs() > 0.2 {
            return None;
        }
    }
    let (x0, x1) = (-f.half.x, f.half.x);
    let (y0, y1) = (-f.half.y, f.half.y);
    let edge = 0.4;
    let r = *local.iter().find(|p| p.x > x0 + edge && p.x < x1 - edge && p.y > y0 + edge && p.y < y1 - edge)?;
    let m = Vec2::new(if r.x - x0 < x1 - r.x { x0 } else { x1 }, if r.y - y0 < y1 - r.y { y0 } else { y1 });
    let o = Vec2::new(x0 + x1 - m.x, y0 + y1 - m.y);
    let span = |a: f32, b: f32| (a.min(b), a.max(b));
    // Cut across y at the notch (a full-length main part) or across x (a full-width one).
    let cut_y = ((x1 - x0) * (o.y - r.y).abs(), ([span(x0, x1), span(r.y, o.y)], [span(r.x, o.x), span(m.y, r.y)]));
    let cut_x = ((y1 - y0) * (o.x - r.x).abs(), ([span(r.x, o.x), span(y0, y1)], [span(m.x, r.x), span(r.y, o.y)]));
    let (main, mut wing, along_y) = if cut_y.0 >= cut_x.0 { (cut_y.1 .0, cut_y.1 .1, true) } else { (cut_x.1 .0, cut_x.1 .1, false) };
    let size = |q: [(f32, f32); 2]| Vec2::new(q[0].1 - q[0].0, q[1].1 - q[1].0);
    let (ms, ws) = (size(main), size(wing));
    if ms.min_element() < 2.5 || ws.min_element() < 2.5 {
        return None;
    }
    // Into the main part, by half the wing's width across the join.
    if along_y {
        let e = (ws.x / 2.0).min(ms.y / 2.0);
        if o.y > r.y { wing[1].1 += e } else { wing[1].0 -= e }
    } else {
        let e = (ws.y / 2.0).min(ms.x / 2.0);
        if o.x > r.x { wing[0].1 += e } else { wing[0].0 -= e }
    }
    let world = |q: [(f32, f32); 2]| [(q[0].0, q[1].0), (q[0].1, q[1].0), (q[0].1, q[1].1), (q[0].0, q[1].1)].map(|(x, y)| f.mid + u * x + v * y);
    Some((world(main), world(wing)))
}

/// Hipped roofs on both parts of an L-shaped house (see `l_parts`). Returns the main roof.
fn l_roof(tiles: &mut Tiles, ring: &[Vec2], h: f32, s: &RoofStyle) -> Option<RoofShape> {
    let (main, wing) = l_parts(ring)?;
    let s = RoofStyle { gable: false, ..*s };
    let shape = rect_roof(tiles, frame_of(&main), h, &s);
    // Never higher than the main roof, so the wing's ridge meets its slope.
    rect_roof(tiles, frame_of(&wing), h, &RoofStyle { max_rise: (shape.top - h).max(0.5), ..s });
    Some(shape)
}

/// For outlines that are not rectangles (L-shaped houses): slopes up from the eaves all round
/// to a flat middle. False if the outline suits that badly.
fn rim_roof(tiles: &mut Tiles, ring: &[Vec2], h: f32, s: &RoofStyle) -> bool {
    let n = ring.len();
    let f = frame_of(ring);
    let inset = (f.half.y * 0.55).clamp(1.0, 2.6);
    let (Some(inner), Some(outer)) = (offset_ring(ring, inset), offset_ring(ring, -s.overhang)) else { return false };
    let top = h + ((inset + s.overhang) * s.pitch).min(s.max_rise);
    let c = centroid(ring);
    let roof = tiles.at(c, s.layer);
    for i in 0..n {
        let j = (i + 1) % n;
        roof_face(roof, [v3(outer[i], h - 0.05), v3(outer[j], h - 0.05), v3(inner[j], top), v3(inner[i], top)], s.tiles);
        if !lite() {
            beam(roof, v3(outer[i], h - 0.02), v3(inner[i], top + 0.03), 0.07, shade(s.tiles, 0.72));
        }
        beam(roof, v3(inner[i], top + 0.03), v3(inner[j], top + 0.03), 0.08, shade(s.tiles, 0.72));
    }
    roof.flat_uv(&inner, top, shade(s.tiles, 0.93), |p| [p.x / ROOF_U, p.y / ROOF_V]);
    let trim = tiles.at(c, Layer::Trim);
    let turn = signed_area(ring).signum();
    for i in 0..n {
        let j = (i + 1) % n;
        if !lite() {
            trim.quad(v3(outer[i], h - 0.07), v3(outer[j], h - 0.07), v3(ring[j], h - 0.07), v3(ring[i], h - 0.07), -Vec3::Y, shade(s.trim, 0.8), [[0.0; 2]; 4]);
        }
        let nrm = v3(-(outer[j] - outer[i]).normalize_or_zero().perp() * turn, 0.0);
        trim.quad(v3(outer[i], h - 0.21), v3(outer[j], h - 0.21), v3(outer[j], h - 0.04), v3(outer[i], h - 0.04), nrm, s.trim, [[0.0; 2]; 4]);
    }
    true
}

/// A flat roof with a low parapet.
fn flat_roof(tiles: &mut Tiles, ring: &[Vec2], h: f32, wall: [f32; 4]) {
    let c = centroid(ring);
    tiles.at(c, Layer::Wall).flat_uv(ring, h, srgb(112, 108, 102), |p| [p.x / 4.0, p.y / 4.0]);
    let trim = tiles.at(c, Layer::Trim);
    for i in 0..ring.len() {
        beam(trim, v3(ring[i], h + 0.08), v3(ring[(i + 1) % ring.len()], h + 0.08), 0.13, shade(wall, 0.85));
    }
}

/// The walls of an outline, each running so that its outside is to the viewer.
fn walls_of(ring: &[Vec2], skin: f32) -> Vec<Wall> {
    let n = ring.len();
    let turn = signed_area(ring).signum();
    (0..n)
        .filter_map(|i| {
            let (a, c) = if turn > 0.0 { (ring[(i + 1) % n], ring[i]) } else { (ring[i], ring[(i + 1) % n]) };
            let len = a.distance(c);
            if len < 0.05 {
                return None;
            }
            let along = (c - a) / len;
            // The winding says which side is outside, even on L-shaped houses.
            let edge = (ring[(i + 1) % n] - ring[i]).normalize_or_zero();
            let out = -edge.perp() * turn;
            Some(Wall { a: a + out * skin, along, out, len })
        })
        .collect()
}

/// Plain render from `y.0` to `y.1`. Rendered walls are darkened at the foot (splashed dirt)
/// and, when `eave` says the roof is above, under the eaves: baked shade, as no light is
/// occluded on the web.
fn raise_walls(tiles: &mut Tiles, c: Vec2, walls: &[Wall], y: (f32, f32), col: [f32; 4], layer: Layer, eave: bool) {
    // The plaster runs on round the corners from a place of its own on each house.
    let mut u0 = hf(hash((c.x.to_bits() as u64) << 32 | c.y.to_bits() as u64)) * PLASTER_M;
    for w in walls {
        // Light falls a little differently on each wall.
        let k = 0.9 + 0.1 * w.out.dot(Vec2::new(-0.74, 0.67)).max(0.0);
        let b = tiles.at(c, layer);
        if layer != Layer::Wall {
            w.panel(b, (0.0, w.len), y, 0.0, shade(col, k));
            continue;
        }
        let col = shade(col, k);
        let dirt = |f: f32| [col[0] * f, col[1] * f * 0.97, col[2] * f * 0.9, col[3]];
        let mut rows = vec![(y.0, if y.0 < 0.01 { dirt(0.8) } else { col })];
        if lite() {
            // Phones: one quad a wall, grimy at the foot.
            rows.push((y.1, if eave { shade(col, 0.9) } else { col }));
        } else {
            if y.0 < 0.01 && y.1 > 1.4 {
                rows.push((0.7, col));
            }
            if eave && y.1 - y.0 > 1.4 {
                rows.push((y.1 - 0.75, col));
                rows.push((y.1, shade(col, 0.72)));
            } else {
                rows.push((y.1, col));
            }
        }
        let n = v3(w.out, 0.0);
        let uv = |t: f32, h: f32| [(u0 + t) / PLASTER_M, -h / PLASTER_M];
        for r in rows.windows(2) {
            let ((y0, c0), (y1, c1)) = (r[0], r[1]);
            let i = [b.v(w.at(0.0, y0, 0.0), n, c0, uv(0.0, y0)), b.v(w.at(w.len, y0, 0.0), n, c0, uv(w.len, y0)), b.v(w.at(w.len, y1, 0.0), n, c1, uv(w.len, y1)), b.v(w.at(0.0, y1, 0.0), n, c1, uv(0.0, y1))];
            b.idx.extend_from_slice(&[i[0], i[2], i[1], i[0], i[3], i[2]]);
        }
        u0 += w.len;
    }
}

/// The size of one repeat of the plaster texture, metres.
const PLASTER_M: f32 = 4.0;

#[derive(Clone, Copy, PartialEq)]
enum Shutters {
    None,
    /// Hinged wooden shutters folded back beside the window.
    Hinged,
    /// A roller shutter in a box above it, sometimes part way down.
    Roller,
}

#[derive(Clone, Copy)]
struct Joinery {
    frame: [f32; 4],
    shutter: [f32; 4],
    shutters: Shutters,
    /// The window atlas column for the frame colour (WIN_FRAMES).
    col: u32,
    /// Old village windows: wooden, with a transom, in a white stucco surround.
    old: bool,
}

/// One window, drawn as one picture from the window atlas (frame, glass, reveal shadow,
/// curtain, roller box are painted in), with a sill and, if it has them, shutters folded back.
fn window(tiles: &mut Tiles, c: Vec2, w: &Wall, t: f32, y: f32, size: Vec2, j: &Joinery, dice: &mut Dice) {
    let (hw, top) = (size.x / 2.0, y + size.y);
    let french = size.y > 1.8;
    let row = if j.old {
        WIN_OLD
    } else if french {
        WIN_FRENCH
    } else if j.shutters == Shutters::Roller {
        WIN_ROLLER
    } else {
        WIN_PLAIN
    };
    // Net curtains in about a third; the French-door row has none (its last cell is the louvre).
    let col = j.col + if !french && dice.chance(0.35) { 4 } else { 0 };
    let (side, below, above) = match row {
        WIN_OLD => (0.17, 0.1, 0.3),
        WIN_ROLLER => (0.07, 0.04, 0.27),
        _ => (0.07, 0.04, 0.07),
    };
    let tone = 0.9 + 0.1 * dice.f();
    let span = (t - hw - side, t + hw + side);
    atlas_quad(tiles.at(c, Layer::Window), w, span, (y - below, top + above), 0.012, row, col, [tone, tone, tone, 1.0]);
    if !french && !lite() {
        w.ledge(tiles.at(c, Layer::Trim), (span.0 - 0.05, span.1 + 0.05), (y - below - 0.07, y - below), 0.14, if j.old { srgb(214, 208, 196) } else { srgb(178, 174, 166) });
    }
    if j.shutters == Shutters::Hinged && !french {
        for side_k in [-1.0f32, 1.0] {
            let (a, b) = (t + side_k * (hw + side + 0.02), t + side_k * (hw + side + 0.02 + hw * 0.95));
            let (a, b) = (a.min(b), a.max(b));
            if a < 0.1 || b > w.len - 0.1 {
                continue;
            }
            atlas_quad(tiles.at(c, Layer::Window), w, (a, b), (y - 0.02, top + 0.02), 0.03, WIN_FRENCH, WIN_LOUVRE, j.shutter);
        }
    }
}

/// Window atlas rows.
const WIN_PLAIN: u32 = 0;
const WIN_ROLLER: u32 = 1;
const WIN_OLD: u32 = 2;
const WIN_FRENCH: u32 = 3;
/// The louvred shutter: grey, tinted by its vertex colour. In the French-door row.
const WIN_LOUVRE: u32 = 7;
const WIN_CELL: u32 = 128;
const WIN_GUTTER: u32 = 6;
/// Frame colours, one atlas column each (and again with net curtains, four columns on).
const WIN_FRAMES: [[f32; 3]; 4] = [[238.0, 236.0, 230.0], [156.0, 102.0, 58.0], [70.0, 74.0, 82.0], [84.0, 100.0, 74.0]];

/// One cell of the window atlas on a wall: `t` along, `y` up, `depth` proud of it.
fn atlas_quad(b: &mut Builder, w: &Wall, t: (f32, f32), y: (f32, f32), depth: f32, row: u32, col: u32, tint: [f32; 4]) {
    let (aw, ah) = ((WIN_CELL * 8) as f32, (WIN_CELL * 4) as f32);
    let u0 = (col * WIN_CELL + WIN_GUTTER) as f32 / aw;
    let u1 = ((col + 1) * WIN_CELL - WIN_GUTTER) as f32 / aw;
    let v0 = (row * WIN_CELL + WIN_GUTTER) as f32 / ah;
    let v1 = ((row + 1) * WIN_CELL - WIN_GUTTER) as f32 / ah;
    let q = [w.at(t.0, y.0, depth), w.at(t.1, y.0, depth), w.at(t.1, y.1, depth), w.at(t.0, y.1, depth)];
    b.quad(q[0], q[1], q[2], q[3], v3(w.out, 0.0), tint, [[u0, v1], [u1, v1], [u1, v0], [u0, v0]]);
}

/// A front door: surround, panelled leaf with a light and a handle, and a step.
fn door(tiles: &mut Tiles, c: Vec2, w: &Wall, t: f32, frame: [f32; 4], leaf: [f32; 4], dice: &mut Dice) {
    let trim = tiles.at(c, Layer::Trim);
    w.panel(trim, (t - 0.64, t + 0.64), (0.3, 2.62), 0.05, frame);
    w.panel(trim, (t - 0.52, t + 0.52), (0.3, 2.5), 0.065, leaf);
    for y in [(0.45, 1.15), (1.3, 1.62)].into_iter().filter(|_| !lite()) {
        w.panel(trim, (t - 0.38, t + 0.38), y, 0.072, shade(leaf, 0.82));
    }
    if !lite() {
        w.panel(trim, (t + 0.32, t + 0.40), (1.28, 1.34), 0.095, srgb(205, 200, 180));
    }
    if dice.chance(0.6) {
        w.panel(tiles.at(c, Layer::Glass), (t - 0.3, t + 0.3), (1.75, 2.32), 0.075, srgb(110, 130, 148));
    }
    let wall = tiles.at(c, Layer::Wall);
    w.slab(wall, (t - 0.9, t + 0.9), (0.0, 0.3), (0.0, 0.55), srgb(164, 158, 148));
    if !lite() {
        w.slab(wall, (t - 0.9, t + 0.9), (0.0, 0.15), (0.55, 0.9), srgb(152, 146, 138));
    }
}

/// Is there room outside this wall for something `depth` metres deep: no road, no neighbour?
fn room_before(map: &Map, own: &Building, w: &Wall, t: (f32, f32), depth: f32) -> bool {
    [t.0, (t.0 + t.1) / 2.0, t.1].iter().all(|&t| {
        [depth * 0.6, depth + 0.4].iter().all(|&d| {
            let p = w.a + w.along * t + w.out * d;
            map.road_at(p).is_none() && !map.buildings_near(p).any(|b| !std::ptr::eq(b, own) && point_in_polygon(p, &b.ring))
        })
    })
}

/// A covered porch along part of the front: floor, posts, beam and a lean-to tiled roof.
fn porch(tiles: &mut Tiles, c: Vec2, w: &Wall, t: (f32, f32), depth: f32, s: &RoofStyle) {
    let wall = tiles.at(c, Layer::Wall);
    w.slab(wall, t, (0.0, 0.28), (0.0, depth), srgb(158, 150, 138));
    let posts = ((t.1 - t.0) / 2.6).ceil() as i32;
    for i in 0..=posts {
        let x = t.0 + 0.12 + (t.1 - t.0 - 0.24) * i as f32 / posts as f32;
        w.slab(wall, (x - 0.08, x + 0.08), (0.28, 2.58), (depth - 0.2, depth - 0.04), s.trim);
    }
    w.slab(wall, t, (2.56, 2.74), (depth - 0.22, depth - 0.02), s.trim);
    let roof = tiles.at(c, s.layer);
    let q = [w.at(t.0 - 0.25, 2.74, depth + 0.3), w.at(t.1 + 0.25, 2.74, depth + 0.3), w.at(t.1 + 0.25, 3.05, 0.02), w.at(t.0 - 0.25, 3.05, 0.02)];
    roof_face(roof, q, s.tiles);
    let trim = tiles.at(c, Layer::Trim);
    for i in 0..4 {
        beam(trim, q[i] - Vec3::Y * 0.06, q[(i + 1) % 4] - Vec3::Y * 0.06, 0.06, s.trim);
    }
}

/// A balcony: concrete slab, then railings of thin bars or a rendered parapet.
fn balcony(tiles: &mut Tiles, c: Vec2, w: &Wall, t: (f32, f32), y: f32, solid: Option<[f32; 4]>, rail: [f32; 4]) {
    let depth = 1.05;
    w.slab(tiles.at(c, Layer::Wall), t, (y - 0.18, y), (0.0, depth), srgb(184, 180, 172));
    let (a, b, ya) = (t.0 + 0.06, t.1 - 0.06, y + 1.0);
    if let Some(col) = solid {
        let wall = tiles.at(c, Layer::Wall);
        w.slab(wall, (a, b), (y, y + 0.85), (depth - 0.14, depth - 0.04), col);
        w.slab(wall, (a, a + 0.1), (y, y + 0.85), (0.0, depth - 0.14), col);
        w.slab(wall, (b - 0.1, b), (y, y + 0.85), (0.0, depth - 0.14), col);
    }
    let corners = [w.at(a, ya, 0.0), w.at(a, ya, depth - 0.07), w.at(b, ya, depth - 0.07), w.at(b, ya, 0.0)];
    // Open balconies: glass panels in a top rail, or three rails between posts.
    let glass = solid.is_none() && hf(hash((corners[1].x.to_bits() as u64) << 32 | corners[1].z.to_bits() as u64)) < 0.4;
    for s in corners.windows(2) {
        beam(tiles.at(c, Layer::Trim), s[0], s[1], 0.035, rail);
        if solid.is_some() {
            continue;
        }
        let down = Vec3::Y * 0.9;
        if glass {
            let n = v3((Vec2::new(s[1].x - s[0].x, s[1].z - s[0].z)).perp().normalize_or(w.out), 0.0);
            tiles.at(c, Layer::Glass).quad(s[0] - down, s[1] - down, s[1] - Vec3::Y * 0.04, s[0] - Vec3::Y * 0.04, n, srgb(120, 140, 150), [[0.0; 2]; 4]);
        } else {
            for k in [0.3, 0.6] {
                beam(tiles.at(c, Layer::Trim), s[0] - Vec3::Y * k, s[1] - Vec3::Y * k, 0.02, rail);
            }
        }
        beam(tiles.at(c, Layer::Trim), s[1] - down, s[1], 0.03, rail);
    }
}

/// A rendered or brick chimney with a capping slab, standing on the roof at (x, z).
fn chimney(tiles: &mut Tiles, r: &RoofShape, x: f32, z: f32, brick: bool) {
    let foot = r.at(x, z, 0.0);
    let p = Vec2::new(foot.x, foot.z);
    let top = (foot.y + 0.9).max(r.top + 0.35);
    let (layer, col) = if brick { (Layer::Brick, srgb(176, 106, 82)) } else { (Layer::Wall, srgb(206, 200, 188)) };
    obox(tiles.at(p, layer), p, r.frame.u, Vec2::new(0.28, 0.23), (foot.y - 0.35, top), col);
    // Phones: no capping slab or pots (64 vertices a chimney).
    if lite() {
        return;
    }
    let wall = tiles.at(p, Layer::Wall);
    obox(wall, p, r.frame.u, Vec2::new(0.37, 0.32), (top, top + 0.09), srgb(120, 114, 106));
    for s in [-0.12, 0.12] {
        obox(wall, p + r.frame.u * s, r.frame.u, Vec2::new(0.07, 0.07), (top + 0.09, top + 0.34), srgb(96, 62, 48));
    }
}

/// Dark solar panels lying on one slope.
fn solar_panels(tiles: &mut Tiles, r: &RoofShape, dice: &mut Dice) {
    // The slope that faces more to the south (+z).
    let side = if r.frame.u.perp().y >= 0.0 { 1.0 } else { -1.0 };
    let reach = if r.ridge > 1.5 { r.ridge } else { r.a * 0.4 };
    let count = ((reach * 1.6) / 1.1).floor() as i32;
    let start = -(count as f32) * 0.55 + dice.range(-0.2, 0.2);
    for i in 0..count {
        let x = start + i as f32 * 1.1;
        let q = [r.at(x, side * r.b * 0.72, 0.1), r.at(x + 1.02, side * r.b * 0.72, 0.1), r.at(x + 1.02, side * r.b * 0.25, 0.1), r.at(x, side * r.b * 0.25, 0.1)];
        let n = (q[1] - q[0]).cross(q[3] - q[0]).normalize_or(Vec3::Y);
        tiles.at(r.frame.mid, Layer::Glass).quad(q[0], q[1], q[2], q[3], if n.y < 0.0 { -n } else { n }, srgb(46, 62, 96), [[0.0; 2]; 4]);
    }
}

/// Where a house's front door and garage are, for the paths and driveways to the street.
struct Doorway {
    at: Vec2,
    out: Vec2,
    width: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Use {
    House,
    Outbuilding,
    Hall,
    Church,
}

fn use_of(bl: &Building, footprint: f32) -> Use {
    use BuildingKind as K;
    match bl.kind {
        K::Church => Use::Church,
        K::Shed => Use::Outbuilding,
        K::Industrial if footprint < 90.0 => Use::Outbuilding,
        K::Industrial => Use::Hall,
        _ if footprint < 48.0 || bl.height < 3.0 => Use::Outbuilding,
        _ if footprint > 420.0 => Use::Hall,
        _ => Use::House,
    }
}

/// A building outside the villages (Timisoara): plain walls to its mapped height with painted
/// windows, a hipped tiled roof on small simple ones and a flat roof on the rest. No doors,
/// yards or details, so the whole city stays cheap enough to build and draw on the web.
fn city_building(tiles: &mut Tiles, bl: &Building, seed: u64) {
    let ring = &bl.ring;
    let c = centroid(ring);
    let mut dice = Dice::new(seed);
    let footprint = signed_area(ring).abs();
    // Garden sheds and garages are lost in a city view; leaving them out saves a fifth.
    if footprint < 20.0 {
        return;
    }
    let industrial = bl.kind == BuildingKind::Industrial;
    let h = bl.height.clamp(2.6, 120.0) + dice.f() * 0.1;
    let walls = walls_of(ring, dice.f() * 0.04);
    let colour = if industrial { [srgb(188, 188, 182), srgb(166, 174, 180), srgb(196, 188, 170)][dice.index(3)] } else { pick(&RENDER, dice.seed >> 8) };
    let windows = !industrial && bl.kind != BuildingKind::Shed && footprint >= 30.0 && h >= 2.8;
    raise_walls(tiles, c, &walls, (0.0, h), colour, if industrial { Layer::Boards } else if windows { Layer::Facade } else { Layer::Wall }, true);
    let f = frame_of(ring);
    if h < 9.0 && f.fill > 0.82 && ring.len() <= 10 && f.half.x < 20.0 && !industrial {
        // A plain hipped roof: four faces, no ridge caps, fascias or gutters.
        let (a, b) = (f.half.x + 0.3, f.half.y + 0.3);
        let rise = (b * 0.55).clamp(0.5, 3.2);
        let (mid, u, v) = (f.mid, f.u, f.u.perp());
        let at = |x: f32, z: f32, y: f32| v3(mid + u * x + v * z, y);
        let ridge = (a - b).max(0.0);
        let (r0, r1) = (at(-ridge, 0.0, h + rise), at(ridge, 0.0, h + rise));
        let e = h - 0.05;
        let c = [at(-a, -b, e), at(a, -b, e), at(a, b, e), at(-a, b, e)];
        let col = pick(&TILES, dice.seed >> 40);
        let roof = tiles.at(mid, Layer::Roof);
        roof_face(roof, [c[0], c[1], r1, r0], col);
        roof_face(roof, [c[2], c[3], r0, r1], col);
        roof_face(roof, [c[1], c[2], r1, r1], col);
        roof_face(roof, [c[3], c[0], r0, r0], col);
    } else {
        tiles.at(c, Layer::Wall).flat_uv(ring, h, srgb(112, 108, 102), |p| [p.x / 4.0, p.y / 4.0]);
    }
}

fn building(tiles: &mut Tiles, map: &Map, bl: &Building, seed: u64, doors: &mut Vec<Doorway>) {
    let footprint = signed_area(&bl.ring).abs();
    let mut dice = Dice::new(seed);
    match use_of(bl, footprint) {
        Use::House => house(tiles, map, bl, &mut dice, doors),
        Use::Outbuilding => outbuilding(tiles, map, bl, &mut dice, doors),
        Use::Hall => hall(tiles, map, bl, &mut dice),
        Use::Church => church(tiles, bl, &mut dice),
    }
}

/// The wall that looks at the street: long, and facing the nearest road.
fn front_wall(map: &Map, walls: &[Wall], mid: Vec2) -> Option<usize> {
    let street = map.nearest_road(mid, 45.0).map(|r| (r.0 - mid).normalize_or_zero()).unwrap_or(Vec2::Y);
    (0..walls.len()).filter(|&i| walls[i].len > 2.2).max_by(|&a, &b| {
        let score = |i: usize| walls[i].out.dot(street) * walls[i].len.min(7.0);
        score(a).total_cmp(&score(b))
    })
}

fn house(tiles: &mut Tiles, map: &Map, bl: &Building, dice: &mut Dice, doors: &mut Vec<Doorway>) {
    if let Some((kind, street)) = old_kind(map, bl) {
        old_house(tiles, map, bl, dice, kind, street);
        return;
    }
    let ring = &bl.ring;
    let c = centroid(ring);
    // OSM often has outlines on top of each other: a few centimetres keep them apart.
    let skin = dice.f() * 0.04;
    let two = bl.height >= 4.8;
    let floors = if two { 2 } else { 1 };
    let h = if two { bl.height.clamp(5.7, 7.2) } else { bl.height.clamp(3.2, 3.9) } + skin * 2.0;
    let storey = (h - 0.25) / floors as f32;
    let walls = walls_of(ring, skin);
    let colour = pick(&RENDER, dice.seed >> 8);
    // Some two-storey houses have the upper floor in another shade.
    let upper = if two && dice.chance(0.22) { pick(&ACCENT, dice.seed >> 20) } else { colour };
    if two && upper != colour {
        raise_walls(tiles, c, &walls, (0.0, storey + 0.12), colour, Layer::Wall, false);
        raise_walls(tiles, c, &walls, (storey + 0.12, h), upper, Layer::Wall, true);
    } else {
        raise_walls(tiles, c, &walls, (0.0, h), colour, Layer::Wall, true);
    }
    let white = srgb(236, 234, 228);
    let brown = srgb(112, 78, 54);
    let anthracite = srgb(66, 70, 78);
    let frame = match dice.index(10) {
        0..=5 => white,
        6..=7 => brown,
        _ => anthracite,
    };
    let shutters = match dice.index(20) {
        0..=10 => Shutters::None,
        11..=14 => Shutters::Hinged,
        _ => Shutters::Roller,
    };
    let shutter = match shutters {
        Shutters::Hinged => pick(&SHUTTERS, dice.seed >> 30),
        _ => [white, brown, anthracite, srgb(206, 200, 186)][dice.index(4)],
    };
    let joinery = Joinery { frame, shutter, shutters, col: if frame == white { 0 } else if frame == brown { 1 } else { 2 }, old: false };
    // A plinth, and on some houses a band between the floors.
    let plinth = [srgb(128, 120, 108), srgb(150, 140, 124), srgb(110, 84, 68), srgb(96, 96, 98)][dice.index(4)];
    let banded = two && dice.chance(0.4);
    for w in &walls {
        let trim = tiles.at(c, Layer::Wall);
        // Proud of the render with a lit top, so its edge throws a line.
        w.panel(trim, (-0.06, w.len + 0.06), (0.0, 0.42), 0.06, plinth);
        if lite() {
            continue;
        }
        trim.quad(w.at(-0.06, 0.42, 0.0), w.at(w.len + 0.06, 0.42, 0.0), w.at(w.len + 0.06, 0.42, 0.06), w.at(-0.06, 0.42, 0.06), Vec3::Y, shade(plinth, 1.15), [[0.0; 2]; 4]);
        if banded {
            w.slab(trim, (-0.04, w.len + 0.04), (storey + 0.06, storey + 0.2), (0.0, 0.07), shade(white, 0.95));
        }
    }

    let front = front_wall(map, &walls, c);
    let door_t = front.map(|i| {
        let len = walls[i].len;
        if len < 4.4 { len / 2.0 } else { len * dice.range(0.3, 0.7) }
    });
    let trim_colour = if frame == white && dice.chance(0.6) { white } else { [brown, white, srgb(150, 106, 70)][dice.index(3)] };
    let pitch = dice.range(0.45, 0.62);
    let roof = RoofStyle { tiles: pick(&TILES, dice.seed >> 40), trim: trim_colour, wall: upper, pitch, max_rise: 3.8, overhang: dice.range(0.55, 0.85), gable: dice.chance(0.18), layer: Layer::Roof };

    // A porch over the door, or a balcony above it.
    let mut porch_span = None;
    let mut balcony_span = None;
    if let (Some(i), Some(t)) = (front, door_t) {
        let w = &walls[i];
        let half = (dice.range(3.0, 6.5) / 2.0).min(w.len / 2.0 - 0.15);
        let mid = t.clamp(half + 0.1, (w.len - half - 0.1).max(half + 0.1));
        if half > 1.2 && dice.chance(0.34) && room_before(map, bl, w, (mid - half, mid + half), 1.9) {
            porch_span = Some((i, (mid - half, mid + half)));
        }
        if two && storey > 2.7 && half > 1.2 && dice.chance(if porch_span.is_some() { 0.2 } else { 0.4 }) && porch_span.is_none() && room_before(map, bl, w, (mid - half, mid + half), 1.1) {
            balcony_span = Some((i, (mid - half, mid + half)));
        }
    }

    // A garage door at the far end of a wide front, away from the house door.
    let garage = match (front, door_t) {
        (Some(i), Some(d)) if walls[i].len > 9.0 && hf(dice.seed ^ 0x6A6) < 0.35 => {
            let len = walls[i].len;
            let t = if d < len / 2.0 { len - 1.9 } else { 1.9 };
            ((t - d).abs() > 3.4 && balcony_span.is_none_or(|(j, _)| j != i) && porch_span.is_none_or(|(j, sp)| j != i || t < sp.0 - 1.6 || t > sp.1 + 1.6)).then_some((i, t))
        }
        _ => None,
    };
    if let Some((i, t)) = garage {
        let w = &walls[i];
        let trim = tiles.at(c, Layer::Trim);
        let paint = [srgb(214, 212, 206), srgb(84, 88, 94), srgb(140, 96, 60)][(dice.seed >> 33) as usize % 3];
        w.panel(trim, (t - 1.35, t + 1.35), (0.0, 2.35), 0.03, shade(paint, 0.62));
        w.panel(trim, (t - 1.25, t + 1.25), (0.02, 2.25), 0.045, paint);
        let mut y = if lite() { 9.0 } else { 0.5 };
        while y < 2.2 {
            w.panel(trim, (t - 1.25, t + 1.25), (y, y + 0.025), 0.05, shade(paint, 0.75));
            y += 0.45;
        }
    }
    let small = footprint_of(bl) < 110.0;
    for (i, w) in walls.iter().enumerate() {
        let mut bays = ((w.len - 0.7) / 3.0).floor().max(0.0) as i32;
        // Side walls often have fewer windows, small houses sometimes none.
        if Some(i) != front && dice.chance(if small { 0.45 } else { 0.18 }) {
            bays = if small { 0 } else { bays / 2 };
        }
        if bays == 0 && w.len > 2.6 && Some(i) == front {
            bays = 1;
        }
        for floor in 0..floors {
            let y = floor as f32 * storey + 1.05;
            for k in 0..bays {
                let t = w.len * (k as f32 + 0.5) / bays as f32;
                let mut size = Vec2::new(if w.len / bays as f32 > 3.4 && dice.chance(0.4) { 1.7 } else { 1.15 }, 1.35f32.min(storey - 1.45));
                let mut sill = y;
                if floor == 0 && Some(i) == front && door_t.is_some_and(|d| (d - t).abs() < size.x / 2.0 + 0.85) {
                    continue;
                }
                if floor == 0 && garage.is_some_and(|(j, g)| j == i && (g - t).abs() < size.x / 2.0 + 1.5) {
                    continue;
                }
                // A French window onto the balcony.
                if floor == 1 && balcony_span.is_some_and(|(j, s)| j == i && t > s.0 + 0.3 && t < s.1 - 0.3) {
                    sill = storey + 0.18;
                    size = Vec2::new(1.25, (storey - 0.5).min(2.2));
                }
                // Shutters need wall beside the window.
                let tight = w.len / (bays as f32) < size.x * 2.0 + 0.5 || sill != y;
                let j = if tight && joinery.shutters == Shutters::Hinged { Joinery { shutters: Shutters::None, ..joinery } } else { joinery };
                window(tiles, c, w, t, sill, size, &j, dice);
            }
        }
    }
    if let (Some(i), Some(t)) = (front, door_t) {
        let w = &walls[i];
        let leaf = pick(&DOORS, dice.seed >> 50);
        door(tiles, c, w, t, shade(frame, 0.95), leaf, dice);
        if porch_span.is_none() && balcony_span.is_none() {
            // A little canopy over the step.
            let roof_b = tiles.at(c, Layer::Roof);
            roof_face(roof_b, [w.at(t - 0.95, 2.74, 0.95), w.at(t + 0.95, 2.74, 0.95), w.at(t + 0.95, 3.0, 0.02), w.at(t - 0.95, 3.0, 0.02)], roof.tiles);
            for s in [-0.85, 0.85] {
                beam(tiles.at(c, Layer::Trim), w.at(t + s, 2.3, 0.04), w.at(t + s, 2.72, 0.85), 0.04, roof.trim);
            }
        }
        doors.push(Doorway { at: w.a + w.along * t + w.out * 0.9, out: w.out, width: 1.2 });
    }
    if let Some((i, span)) = porch_span {
        porch(tiles, c, &walls[i], span, 1.9, &roof);
    }
    if let Some((i, span)) = balcony_span {
        let solid = dice.chance(0.35).then(|| shade(colour, 0.95));
        let rail = [srgb(52, 54, 58), srgb(210, 210, 206), brown][dice.index(3)];
        balcony(tiles, c, &walls[i], span, storey + 0.12, solid, rail);
    }
    // Downpipes at two corners.
    for w in walls.iter().step_by(2).take(if lite() { 0 } else { 2 }) {
        w.panel(tiles.at(c, Layer::Trim), (0.1, 0.19), (0.2, h - 0.05), 0.09, srgb(104, 106, 110));
    }

    let f = frame_of(ring);
    let ell = if f.fill < 0.97 && f.half.x < 16.0 { l_roof(tiles, ring, h, &roof) } else { None };
    let rect = ell.is_none() && f.fill > 0.82 && ring.len() <= 10 && f.half.x < 16.0;
    if ell.is_some() || rect {
        let shape = ell.unwrap_or_else(|| rect_roof(tiles, f, h, &roof));
        let n = if dice.chance(0.72) { 1 + dice.chance(0.3) as i32 } else { 0 };
        for k in 0..n {
            let along = shape.ridge.max(shape.a * 0.35) * 0.7;
            let x = if k == 0 { dice.range(-along, 0.0) } else { dice.range(0.2, along.max(0.3)) };
            let z = dice.range(0.15, 0.45) * shape.b * if dice.chance(0.5) { 1.0 } else { -1.0 };
            let brick = dice.chance(0.55);
            chimney(tiles, &shape, x, z, brick);
        }
        if dice.chance(0.09) {
            solar_panels(tiles, &shape, dice);
        }
    } else if f.half.x < 22.0 && rim_roof(tiles, ring, h, &roof) {
        // L-shaped houses get a chimney too.
        let p = c + (ring[0] - c) * 0.3;
        if point_in_polygon(p, ring) {
            obox(tiles.at(c, Layer::Brick), p, f.u, Vec2::new(0.28, 0.23), (h, h + 2.4), srgb(176, 106, 82));
        }
    } else {
        flat_roof(tiles, ring, h, colour);
    }
}

/// How an old village house stands to its street.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum OldKind {
    /// Long and narrow, one gable end on the street (the Banat village house).
    Gable,
    /// Its long side along the street.
    Eave,
}

/// Is this house one of the old village kind, and which way does it stand? `Vec2` points from
/// it to its street. One storey, a plain rectangle, close to the road.
pub(crate) fn old_kind(map: &Map, bl: &Building) -> Option<(OldKind, Vec2)> {
    if bl.height >= 4.8 || bl.ring.len() > 8 {
        return None;
    }
    let f = frame_of(&bl.ring);
    if f.fill < 0.9 {
        return None;
    }
    let (len, wid) = (f.half.x * 2.0, f.half.y * 2.0);
    let (near, _, _) = map.nearest_road(f.mid, 30.0)?;
    let to = near - f.mid;
    let street = to.normalize_or_zero();
    let lined = f.u.dot(street).abs();
    let luck = hf(hash(bl.id ^ 0x01D));
    if lined > 0.75 && len / wid >= 1.4 && (4.5..=10.0).contains(&wid) && to.length() - f.half.x < 13.0 && luck < 0.85 {
        Some((OldKind::Gable, street))
    } else if lined < 0.3 && len < 18.0 && (5.0..=10.0).contains(&wid) && to.length() - f.half.y < 8.0 && luck < 0.4 {
        Some((OldKind::Eave, street))
    } else {
        None
    }
}

/// An old Banat village house: one storey on a high plinth, limewashed, a steep gabled roof of
/// beaver-tail tiles with a cornice under each gable, wooden windows in white stucco surrounds
/// looking at the street, and the door under a long porch on the yard side. No path or gate:
/// the yard is entered beside the house.
fn old_house(tiles: &mut Tiles, map: &Map, bl: &Building, dice: &mut Dice, kind: OldKind, street: Vec2) {
    let ring = &bl.ring;
    let c = centroid(ring);
    let f = frame_of(ring);
    let skin = dice.f() * 0.04;
    let h = dice.range(3.5, 4.0) + skin * 2.0;
    let walls = walls_of(ring, skin);
    let colour = pick(&OLD_RENDER, dice.seed >> 8);
    let white = srgb(242, 238, 228);
    raise_walls(tiles, c, &walls, (0.0, h), colour, Layer::Wall, true);
    let plinth_h = dice.range(0.6, 0.9);
    let plinth = [srgb(110, 100, 90), srgb(120, 70, 58), srgb(150, 144, 134), srgb(96, 92, 90)][dice.index(4)];
    let (frame, col) = [(srgb(156, 102, 58), 1), (srgb(84, 100, 74), 3), (srgb(238, 236, 230), 0), (srgb(110, 72, 46), 1)][dice.index(4)];
    let joinery = Joinery { frame, shutter: frame, shutters: Shutters::None, col, old: true };
    let roof = RoofStyle {
        tiles: pick(&OLD_TILES, dice.seed >> 40),
        trim: white,
        wall: colour,
        pitch: dice.range(0.84, 1.0),
        max_rise: 4.6,
        overhang: dice.range(0.25, 0.35),
        gable: true,
        layer: Layer::RoofOld,
    };
    // Which wall is which: the street front, the yard side (with room for the porch), the rest.
    let front = (0..walls.len()).max_by(|&a, &b| walls[a].out.dot(street).total_cmp(&walls[b].out.dot(street)));
    let long = |i: usize| walls[i].out.dot(f.u).abs() < 0.3;
    let yard = match kind {
        OldKind::Gable => {
            let sides: Vec<usize> = (0..walls.len()).filter(|&i| long(i) && walls[i].len > 4.0).collect();
            let roomy: Vec<usize> = sides.iter().copied().filter(|&i| room_before(map, bl, &walls[i], (0.8, walls[i].len - 0.8), 1.9)).collect();
            if roomy.is_empty() { sides.first().copied() } else { Some(roomy[dice.index(roomy.len())]) }
        }
        OldKind::Eave => (0..walls.len()).filter(|&i| long(i)).min_by(|&a, &b| walls[a].out.dot(street).total_cmp(&walls[b].out.dot(street))),
    };
    // The door: on the yard side, a few metres in from the street end of a gable house.
    let door_t = yard.map(|i| {
        let w = &walls[i];
        let len = w.len;
        match kind {
            OldKind::Gable => {
                let end = (f.mid + f.u * f.half.x * f.u.dot(street).signum() - w.a).dot(w.along);
                (if end < len / 2.0 { end + 3.2 } else { end - 3.2 }).clamp(0.9, len - 0.9)
            }
            OldKind::Eave => len * dice.range(0.35, 0.65),
        }
    });
    for (i, w) in walls.iter().enumerate() {
        let trim = tiles.at(c, Layer::Wall);
        // The plinth stops at the door.
        let gap = if Some(i) == yard { door_t.map(|t| (t - 0.7, t + 0.7)) } else { None };
        let spans: Vec<(f32, f32)> = match gap {
            Some((a, b)) => vec![(-0.06, a), (b, w.len + 0.06)],
            None => vec![(-0.06, w.len + 0.06)],
        };
        for (a, b) in spans {
            w.panel(trim, (a, b), (0.0, plinth_h), 0.06, plinth);
            if lite() {
                continue;
            }
            trim.quad(w.at(a, plinth_h, 0.0), w.at(b, plinth_h, 0.0), w.at(b, plinth_h, 0.06), w.at(a, plinth_h, 0.06), Vec3::Y, shade(plinth, 1.15), [[0.0; 2]; 4]);
        }
        let gable_end = w.out.dot(f.u).abs() > 0.9;
        let sill = plinth_h + 0.45;
        let size = Vec2::new(0.95, 1.55f32.min(h - sill - 0.45));
        let n = if Some(i) == front {
            if kind == OldKind::Gable { if w.len > 9.0 { 3 } else { 2 } } else { ((w.len - 1.0) / 3.2).floor().max(1.0) as i32 }
        } else if Some(i) == yard {
            ((w.len - 1.0) / 3.4).floor().max(1.0) as i32
        } else if gable_end {
            dice.chance(0.6) as i32
        } else {
            // The side on the neighbour's line: blind, or a small high window.
            0
        };
        for k in 0..n {
            let t = w.len * (k as f32 + 0.5) / n as f32;
            if Some(i) == yard && door_t.is_some_and(|d| (d - t).abs() < 1.5) {
                continue;
            }
            window(tiles, c, w, t, sill, size, &joinery, dice);
        }
        if gable_end {
            // A cornice under the gable, and on the street end pilasters at the corners.
            let trim = tiles.at(c, Layer::Wall);
            w.slab(trim, (-0.1, w.len + 0.1), (h - 0.12, h + 0.06), (0.0, 0.13), white);
            if Some(i) == front {
                for (a, b) in [(0.0, 0.38), (w.len - 0.38, w.len)] {
                    w.panel(trim, (a, b), (plinth_h, h - 0.12), 0.035, shade(white, 0.97));
                }
            }
        }
    }
    let u = f.u;
    let shape = rect_roof(tiles, f, h, &roof);
    // Two little louvred vents high in each gable.
    let rise = shape.top - h;
    if rise > 1.8 {
        for w in walls.iter().filter(|w| w.out.dot(u).abs() > 0.9) {
            for dt in [-0.45, 0.45] {
                let t = w.len / 2.0 + dt;
                atlas_quad(tiles.at(c, Layer::Window), w, (t - 0.16, t + 0.16), (h + rise * 0.3, h + rise * 0.3 + 0.5), 0.02, WIN_FRENCH, WIN_LOUVRE, srgb(120, 92, 66));
            }
        }
    }
    let x = dice.range(-0.3, 0.3) * shape.ridge;
    chimney(tiles, &shape, x, dice.range(0.1, 0.3) * shape.b, true);
    if let (Some(i), Some(t)) = (yard, door_t) {
        let w = &walls[i];
        door(tiles, c, w, t, white, pick(&DOORS, dice.seed >> 50), dice);
        // The porch (târnaț) runs along the yard side.
        let span = match kind {
            OldKind::Gable => ((t - 4.5).max(0.4), (t + 4.5).min(w.len - 0.4)),
            OldKind::Eave => ((t - 2.5).max(0.4), (t + 2.5).min(w.len - 0.4)),
        };
        if span.1 - span.0 > 2.5 && room_before(map, bl, w, span, 1.9) {
            porch(tiles, c, w, span, 1.9, &roof);
        }
    }
}

fn footprint_of(bl: &Building) -> f32 {
    signed_area(&bl.ring).abs()
}

/// Garages, sheds and summer kitchens: brick, render or boards under a shallow tin or tile roof.
fn outbuilding(tiles: &mut Tiles, map: &Map, bl: &Building, dice: &mut Dice, doors: &mut Vec<Doorway>) {
    let ring = &bl.ring;
    let c = centroid(ring);
    let h = bl.height.clamp(2.2, 3.4) + dice.f() * 0.12;
    let walls = walls_of(ring, dice.f() * 0.03);
    let (layer, colour) = match dice.index(6) {
        0 => (Layer::Brick, srgb(178, 116, 90)),
        1 => (Layer::Boards, srgb(140, 108, 76)),
        2 => (Layer::Boards, srgb(150, 146, 138)),
        _ => (Layer::Wall, pick(&RENDER, dice.seed >> 12)),
    };
    raise_walls(tiles, c, &walls, (0.0, h), colour, layer, true);
    // The garage door looks at the street when the street is close.
    let road = map.nearest_road(c, 26.0);
    if let Some(i) = front_wall(map, &walls, c) {
        let w = &walls[i];
        let garage = road.is_some() && w.len > 2.9 && dice.chance(0.7);
        let trim = tiles.at(c, Layer::Trim);
        if garage {
            let half = (w.len / 2.0 - 0.3).min(1.45);
            let (t, top) = (w.len / 2.0, (h - 0.3).min(2.35));
            let paint = [srgb(214, 212, 206), srgb(112, 80, 56), srgb(86, 90, 96), srgb(150, 60, 48)][dice.index(4)];
            w.panel(trim, (t - half - 0.1, t + half + 0.1), (0.0, top + 0.1), 0.03, shade(paint, 0.65));
            w.panel(trim, (t - half, t + half), (0.03, top), 0.045, paint);
            let mut y = 0.45;
            while y < top - 0.1 {
                w.panel(trim, (t - half, t + half), (y, y + 0.03), 0.052, shade(paint, 0.7));
                y += 0.46;
            }
            doors.push(Doorway { at: w.a + w.along * t, out: w.out, width: 2.8 });
        } else {
            let t = w.len * dice.range(0.3, 0.7);
            let paint = pick(&DOORS, dice.seed >> 22);
            w.panel(trim, (t - 0.48, t + 0.48), (0.0, 2.05f32.min(h - 0.15)), 0.04, paint);
            if w.len > 4.2 {
                let joinery = Joinery { frame: srgb(190, 186, 176), shutter: paint, shutters: Shutters::None, col: 0, old: false };
                let t2 = if t > w.len / 2.0 { t - 1.6 } else { t + 1.6 };
                window(tiles, c, w, t2, 1.15, Vec2::new(0.8, 0.7), &joinery, dice);
            }
        }
    }
    let tin = [srgb(128, 120, 112), srgb(150, 92, 66), srgb(164, 80, 54), srgb(104, 108, 112), srgb(114, 72, 56)][dice.index(5)];
    let f = frame_of(ring);
    let style = RoofStyle { tiles: tin, trim: srgb(120, 100, 82), wall: colour, pitch: dice.range(0.25, 0.5), max_rise: 1.6, overhang: 0.25, gable: dice.chance(0.75), layer: if tin == srgb(150, 92, 66) || tin == srgb(114, 72, 56) { Layer::Roof } else { Layer::Boards } };
    if f.fill > 0.82 && ring.len() <= 8 {
        rect_roof(tiles, f, h, &style);
    } else if !rim_roof(tiles, ring, h, &style) {
        flat_roof(tiles, ring, h, colour);
    }
}

/// Shops, the school, farm halls and other big buildings: rows of windows, wide doors and a
/// low roof.
fn hall(tiles: &mut Tiles, map: &Map, bl: &Building, dice: &mut Dice) {
    let ring = &bl.ring;
    let c = centroid(ring);
    let industrial = bl.kind == BuildingKind::Industrial;
    let h = bl.height.clamp(3.6, 9.0) + dice.f() * 0.1;
    let walls = walls_of(ring, dice.f() * 0.04);
    let colour = if industrial { [srgb(188, 188, 182), srgb(166, 174, 180), srgb(196, 188, 170)][dice.index(3)] } else { pick(&RENDER, dice.seed >> 8) };
    raise_walls(tiles, c, &walls, (0.0, h), colour, if industrial { Layer::Boards } else { Layer::Wall }, true);
    let joinery = Joinery { frame: srgb(228, 226, 220), shutter: colour, shutters: Shutters::None, col: 0, old: false };
    let floors = ((h - 0.3) / 3.0).floor().max(1.0) as i32;
    let front = front_wall(map, &walls, c);
    for (i, w) in walls.iter().enumerate() {
        w.panel(tiles.at(c, Layer::Wall), (-0.02, w.len + 0.02), (0.0, 0.5), 0.025, srgb(112, 108, 100));
        if industrial {
            if Some(i) == front && w.len > 6.0 {
                let trim = tiles.at(c, Layer::Trim);
                w.panel(trim, (w.len / 2.0 - 2.0, w.len / 2.0 + 2.0), (0.0, (h - 0.6).min(3.6)), 0.04, srgb(98, 106, 116));
            }
            continue;
        }
        let bays = ((w.len - 1.0) / 3.2).floor().max(0.0) as i32;
        for floor in 0..floors {
            for k in 0..bays {
                let t = w.len * (k as f32 + 0.5) / bays as f32;
                if floor == 0 && Some(i) == front && (t - w.len / 2.0).abs() < 1.8 {
                    continue;
                }
                window(tiles, c, w, t, floor as f32 * 3.0 + 1.1, Vec2::new(1.5, 1.5f32.min(h - 1.5)), &joinery, dice);
            }
        }
        if Some(i) == front && w.len > 3.0 {
            door(tiles, c, w, w.len / 2.0, joinery.frame, srgb(74, 80, 90), dice);
        }
    }
    let f = frame_of(ring);
    let style = RoofStyle { tiles: if industrial { srgb(120, 124, 130) } else { pick(&TILES, dice.seed >> 40) }, trim: srgb(214, 210, 200), wall: colour, pitch: 0.4, max_rise: 2.6, overhang: 0.4, gable: industrial, layer: if industrial { Layer::Boards } else { Layer::Roof } };
    if h < 7.5 && f.fill > 0.82 && ring.len() <= 10 && f.half.x < 30.0 {
        rect_roof(tiles, f, h, &style);
    } else if h >= 7.5 || !rim_roof(tiles, ring, h, &style) {
        flat_roof(tiles, ring, h, colour);
    }
}

/// A village church: white nave with tall arched windows under a steep roof, and a tower with
/// a pointed spire and a cross at one end.
fn church(tiles: &mut Tiles, bl: &Building, dice: &mut Dice) {
    let ring = &bl.ring;
    let c = centroid(ring);
    let h = bl.height.clamp(6.0, 10.0);
    let walls = walls_of(ring, 0.03);
    let colour = [srgb(240, 232, 214), srgb(238, 238, 232), srgb(232, 214, 168)][dice.index(3)];
    let stone = srgb(208, 202, 190);
    raise_walls(tiles, c, &walls, (0.0, h), colour, Layer::Wall, true);
    let arched = |tiles: &mut Tiles, w: &Wall, t: f32, y: (f32, f32), half: f32| {
        let trim = tiles.at(c, Layer::Trim);
        w.panel(trim, (t - half - 0.14, t + half + 0.14), (y.0 - 0.14, y.1), 0.04, stone);
        face3(trim, [w.at(t - half - 0.14, y.1, 0.04), w.at(t + half + 0.14, y.1, 0.04), w.at(t, y.1 + half * 1.5, 0.04)], stone, [[0.0; 2]; 3], v3(w.out, 0.0));
        let glass = tiles.at(c, Layer::Glass);
        w.panel(glass, (t - half, t + half), y, 0.06, srgb(72, 80, 104));
        face3(glass, [w.at(t - half, y.1, 0.06), w.at(t + half, y.1, 0.06), w.at(t, y.1 + half * 1.15, 0.06)], srgb(72, 80, 104), [[0.0; 2]; 3], v3(w.out, 0.0));
    };
    for w in &walls {
        w.panel(tiles.at(c, Layer::Wall), (-0.02, w.len + 0.02), (0.0, 0.7), 0.03, srgb(150, 142, 128));
        let bays = ((w.len - 1.0) / 3.4).floor().max(0.0) as i32;
        for k in 0..bays {
            arched(tiles, w, w.len * (k as f32 + 0.5) / bays as f32, (2.1, h - 2.0), 0.55);
        }
    }
    let f = frame_of(ring);
    let tiled = [srgb(150, 70, 46), srgb(92, 92, 98), srgb(112, 70, 54)][dice.index(3)];
    let style = RoofStyle { tiles: tiled, trim: stone, wall: colour, pitch: 0.95, max_rise: 5.5, overhang: 0.35, gable: true, layer: Layer::Roof };
    let (u, half) = (f.u, f.half);
    let side = (half.y * 0.75).clamp(1.6, 2.6);
    let tower = f.mid + u * (half.x - side * 0.7);
    let mut ridge = h + 2.5;
    if f.fill > 0.9 && half.x < 30.0 {
        ridge = rect_roof(tiles, f, h, &style).top;
    } else if !rim_roof(tiles, ring, h, &style) {
        flat_roof(tiles, ring, h, colour);
    }
    let top = ridge + 4.5;
    obox(tiles.at(c, Layer::Wall), tower, u, Vec2::splat(side), (0.0, top), colour);
    obox(tiles.at(c, Layer::Wall), tower, u, Vec2::splat(side + 0.2), (top, top + 0.3), stone);
    let corners = [tower - u * side - u.perp() * side, tower + u * side - u.perp() * side, tower + u * side + u.perp() * side, tower - u * side + u.perp() * side];
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let along = (b - a).normalize_or_zero();
        let out = ((a + b) / 2.0 - tower).normalize_or_zero();
        let w = Wall { a, along, out, len: a.distance(b) };
        arched(tiles, &w, w.len / 2.0, (top - 2.6, top - 1.3), 0.45);
    }
    let spire = tiles.at(c, Layer::Roof);
    let apex = v3(tower, top + 6.5);
    for i in 0..4 {
        let (a, b) = (v3(corners[i], top + 0.3), v3(corners[(i + 1) % 4], top + 0.3));
        let out = (a + b) / 2.0 - v3(tower, top);
        face3(spire, [a, b, apex], shade(tiled, 0.9), [[0.0, 0.0], [side, 0.0], [side / 2.0, -2.8]], out);
    }
    let gold = srgb(222, 184, 80);
    let trim = tiles.at(c, Layer::Trim);
    beam(trim, apex - Vec3::Y * 0.1, apex + Vec3::Y * 1.3, 0.06, gold);
    beam(trim, apex + Vec3::new(u.y, 0.0, -u.x) * 0.38 + Vec3::Y * 0.9, apex - Vec3::new(u.y, 0.0, -u.x) * 0.38 + Vec3::Y * 0.9, 0.05, gold);
}

// ---------------------------------------------------------------- odds and ends

fn traffic_light(tiles: &mut Tiles, p: Vec2) {
    let b = tiles.at(p, Layer::Trim);
    obox(b, p, Vec2::X, Vec2::splat(0.07), (0.0, 4.2), srgb(60, 62, 64));
    obox(b, p, Vec2::X, Vec2::splat(0.18), (3.5, 4.5), srgb(30, 30, 30));
}

/// A speed table (red, with a zebra crossing and white triangles on its ramps) or a plain
/// hump (black with yellow stripes), painted just above the road markings.
fn speed_bump(m: &mut Builder, b: &Bump) {
    let (d, side) = (b.dir, b.dir.perp());
    let at = |along: f32, across: f32| b.pos + d * along + side * across;
    let half = b.width / 2.0 - 0.1;
    let rect = |m: &mut Builder, a0: f32, a1: f32, c0: f32, c1: f32, y: f32, col: [f32; 4]| m.patch([at(a0, c0), at(a1, c0), at(a1, c1), at(a0, c1)], y, col);
    let white = srgb(238, 238, 234);
    if !b.table {
        rect(m, -0.35, 0.35, -half, half, layer::MARK + 0.012, srgb(40, 40, 42));
        let mut x = -half + 0.2;
        while x + 0.5 <= half {
            rect(m, -0.35, 0.35, x, x + 0.5, layer::MARK + 0.018, srgb(232, 190, 40));
            x += 1.2;
        }
        return;
    }
    let red = srgb(168, 62, 50);
    rect(m, -2.1, 2.1, -half, half, layer::MARK + 0.014, red);
    // Ramps, a shade darker.
    for s in [-1.0, 1.0] {
        rect(m, s * 2.1, s * 3.4, -half, half, layer::MARK + 0.012, shade(red, 0.82));
    }
    // Zebra bars run the way the traffic goes.
    let bars = ((2.0 * half + 0.5) / 1.0).floor().max(1.0);
    let start = -(bars - 0.5) / 2.0;
    for i in 0..bars as usize {
        let x = start + i as f32;
        rect(m, -1.5, 1.5, x, x + 0.5, layer::MARK + 0.02, white);
    }
    // Triangles pointing at the traffic coming up each ramp.
    let teeth = (2.0 * half / 0.95).floor().max(1.0);
    for i in 0..teeth as usize {
        let x = (i as f32 - (teeth - 1.0) / 2.0) * 0.95;
        for s in [-1.0, 1.0] {
            m.tri([at(s * 2.25, x - 0.3), at(s * 2.25, x + 0.3), at(s * 3.2, x)], layer::MARK + 0.02, white);
        }
    }
}

/// A repeating RGB texture of `w` x `h` pixels (powers of two) with its own mipmaps, so fine
/// detail fades out in the distance instead of shimmering.
fn tiled_texture(w: u32, h: u32, pixel: impl Fn(u32, u32) -> [f32; 3]) -> Image {
    capped_texture(w, h, u32::MAX, pixel)
}

/// As `tiled_texture`, with at most `max_levels` mip levels (an atlas stops before its cells
/// blur into each other).
fn capped_texture(w: u32, h: u32, max_levels: u32, pixel: impl Fn(u32, u32) -> [f32; 3]) -> Image {
    let mut level: Vec<[f32; 3]> = (0..w * h).map(|i| pixel(i % w, i / w)).collect();
    let (mut lw, mut lh, mut levels) = (w, h, 1);
    let mut data = Vec::new();
    loop {
        data.extend(level.iter().flat_map(|c| [c[0].clamp(0.0, 255.0) as u8, c[1].clamp(0.0, 255.0) as u8, c[2].clamp(0.0, 255.0) as u8, 255]));
        if (lw == 1 && lh == 1) || levels >= max_levels {
            break;
        }
        let (nw, nh) = ((lw / 2).max(1), (lh / 2).max(1));
        level = (0..nw * nh)
            .map(|i| {
                let (x, y) = (i % nw, i / nw);
                let get = |dx: u32, dy: u32| level[((y * lh / nh + dy).min(lh - 1) * lw + (x * lw / nw + dx).min(lw - 1)) as usize];
                let q = [get(0, 0), get(1, 0), get(0, 1), get(1, 1)];
                std::array::from_fn(|k| q.iter().map(|c| c[k]).sum::<f32>() / 4.0)
            })
            .collect();
        (lw, lh, levels) = (nw, nh, levels + 1);
    }
    let mut img = Image::new_uninit(Extent3d { width: w, height: h, depth_or_array_layers: 1 }, TextureDimension::D2, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    img.texture_descriptor.mip_level_count = levels;
    img.data = Some(data);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    });
    img
}

/// Smooth noise in 0..1 that repeats every `cells` lattice steps, at (x, y) in 0..1.
fn noise(x: f32, y: f32, cells: u32, seed: u64) -> f32 {
    let (fx, fy) = (x * cells as f32, y * cells as f32);
    let (ix, iy) = (fx as u32, fy as u32);
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (tx, ty) = (ease(fx.fract()), ease(fy.fract()));
    let v = |dx: u32, dy: u32| hf(seed ^ (((ix + dx) % cells) as u64) << 20 ^ ((iy + dy) % cells) as u64);
    let top = v(0, 0) + (v(1, 0) - v(0, 0)) * tx;
    let bottom = v(0, 1) + (v(1, 1) - v(0, 1)) * tx;
    top + (bottom - top) * ty
}

/// White noise per pixel, in -0.5..0.5.
fn grain(x: u32, y: u32, seed: u64) -> f32 {
    hf(seed ^ (x as u64) << 20 ^ y as u64) - 0.5
}

fn grey(v: f32) -> [f32; 3] {
    [v; 3]
}

/// Mottled grass: broad patches, some yellower and drier, with blade-sized speckle. 24 m.
fn grass_texture() -> Image {
    tiled_texture(256, 256, |x, y| {
        let (fx, fy) = (x as f32 / 256.0, y as f32 / 256.0);
        let broad = noise(fx, fy, 5, 11) - 0.5;
        let mid = noise(fx, fy, 19, 12) - 0.5;
        let dry = (noise(fx, fy, 7, 13) - 0.55).max(0.0);
        let v = 226.0 + broad * 36.0 + mid * 30.0 + grain(x, y, 14) * 46.0;
        [v + dry * 70.0, v + dry * 22.0, v - dry * 20.0]
    })
}

/// Crop rows along u: four furrows in 12 m, a bit broken up.
fn field_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let (fx, fy) = (x as f32 / 128.0, y as f32 / 128.0);
        let row = (fy * 8.0 * std::f32::consts::TAU).sin();
        let v = 222.0 + row * 24.0 + (noise(fx, fy, 6, 21) - 0.5) * 34.0 + grain(x, y, 22) * 30.0;
        grey(v)
    })
}

/// Asphalt grain with faint patches where it has been mended. 6 m.
fn asphalt_texture() -> Image {
    tiled_texture(256, 256, |x, y| {
        let (fx, fy) = (x as f32 / 256.0, y as f32 / 256.0);
        let mend = if noise(fx, fy, 6, 31) > 0.74 { -14.0 } else { 0.0 };
        grey(232.0 + (noise(fx, fy, 24, 32) - 0.5) * 20.0 + grain(x, y, 33) * 40.0 + mend)
    })
}

/// Loose stones. 3 m.
fn gravel_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let (fx, fy) = (x as f32 / 128.0, y as f32 / 128.0);
        let stone = noise(fx, fy, 48, 41) - 0.5;
        let v = 222.0 + stone * 80.0 + grain(x, y, 42) * 44.0 + (noise(fx, fy, 5, 43) - 0.5) * 30.0;
        [v + 4.0, v, v - 5.0]
    })
}

/// Paving slabs, half a metre square. 4 m.
fn paving_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let joint = x % 16 == 0 || y % 16 == 0;
        let slab = hf(((x / 16) as u64) << 8 | (y / 16) as u64) - 0.5;
        grey(if joint { 196.0 } else { 236.0 + slab * 18.0 + grain(x, y, 51) * 20.0 })
    })
}

/// A city wall: render with one window per 3 m x 3 m repeat (the window atlas's plain PVC
/// window with its sill shadow), so blocks of flats read as storeys of windows without window
/// geometry.
fn facade_texture() -> Image {
    tiled_texture(256, 256, |x, y| {
        // Image rows run down; one repeat is one storey and one bay.
        let (fx, fy) = (x as f32 / 256.0, y as f32 / 256.0);
        let (wx, wy) = ((0.3, 0.7), (0.2, 0.66));
        if fx > wx.0 && fx < wx.1 && fy > wy.0 && fy < wy.1 {
            let (u, v) = ((fx - wx.0) / (wx.1 - wx.0), (fy - wy.0) / (wy.1 - wy.0));
            return window_cell(WIN_PLAIN, if (x / 7 + y / 5) % 3 == 0 { 4 } else { 0 }, u, v, x, y);
        }
        let sill = fx > wx.0 - 0.03 && fx < wx.1 + 0.03 && fy >= wy.1 && fy < wy.1 + 0.03;
        let blotch = (noise(fx, fy, 2, 671) - 0.5) * 0.1 + grain(x, y, 672) * 0.05;
        let mut v = 242.0 * (1.0 + blotch);
        if sill {
            v = 196.0;
        } else if fx > wx.0 - 0.03 && fx < wx.1 + 0.03 && fy >= wy.1 + 0.03 && fy < wy.1 + 0.06 {
            v *= 0.8;
        }
        grey(v)
    })
}

/// The window atlas: 8 x 4 cells of WIN_CELL px. Rows: WIN_PLAIN (two-leaf PVC), WIN_ROLLER
/// (roller box, shutter part way down), WIN_OLD (wooden, transom, white stucco surround),
/// WIN_FRENCH (glazed door; its last cell is the louvred shutter). Columns: the four
/// WIN_FRAMES, then the same with net curtains. Each cell has the reveal's shadow painted in.
fn window_atlas() -> Image {
    let cells = (WIN_CELL - 2 * WIN_GUTTER) as f32;
    capped_texture(WIN_CELL * 8, WIN_CELL * 4, 5, |x, y| {
        let (col, row) = (x / WIN_CELL, y / WIN_CELL);
        // The gutter repeats the cell's edge.
        let local = |p: u32| ((p % WIN_CELL) as f32 - WIN_GUTTER as f32 + 0.5).clamp(0.0, cells) / cells;
        window_cell(row, col, local(x), local(y), x, y)
    })
}

/// One pixel of a window atlas cell at (`u`, `v`) in 0..1, `v` down the picture.
fn window_cell(row: u32, col: u32, u: f32, v: f32, px: u32, py: u32) -> [f32; 3] {
    let lerp = |a: [f32; 3], b: [f32; 3], k: f32| -> [f32; 3] { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k) };
    let mul = |a: [f32; 3], k: f32| a.map(|c| c * k);
    if row == WIN_FRENCH && col == WIN_LOUVRE {
        // Slats with a light top edge and a dark shadow under each, in a frame.
        let edge = u < 0.08 || u > 0.92 || v < 0.05 || v > 0.95;
        let s = (v * 16.0).fract();
        return grey(if edge { 200.0 } else { 150.0 + 100.0 * s.powf(0.6) - if s < 0.12 { 50.0 } else { 0.0 } });
    }
    let frame = WIN_FRAMES[(col % 4) as usize];
    let curtain = col >= 4;
    let glass = |gu: f32, gv: f32| -> [f32; 3] {
        let sky = lerp([128.0, 150.0, 174.0], [36.0, 44.0, 56.0], gv.powf(0.7));
        let glint = (-((gu * 0.7 + gv - 0.5) / 0.09).powi(2)).exp() * 26.0;
        let pane = sky.map(|c| c + glint);
        if curtain && gv > 0.04 {
            let folds = 0.86 + 0.14 * (gu * std::f32::consts::TAU * 7.0).cos() + grain(px, py, 811) * 0.05;
            lerp(pane, mul([226.0, 224.0, 216.0], folds), 0.68)
        } else {
            pane
        }
    };
    // In a rectangle (l, t, r, b) of the cell: frame band `f`, the frame bevel shaded.
    let framed = |u: f32, v: f32, r: (f32, f32, f32, f32), f: f32| -> Option<[f32; 3]> {
        let d = (u - r.0).min(r.2 - u).min((v - r.1) * 1.2).min((r.3 - v) * 1.2);
        (d < f).then(|| mul(frame, if (u - r.0) < f * 0.3 || (v - r.1) < f * 0.3 { 0.86 } else { 1.0 }))
    };
    let leaves = |u: f32, v: f32, r: (f32, f32, f32, f32), sash: f32, bars: bool| -> [f32; 3] {
        let mid = (r.0 + r.2) / 2.0;
        if (u - mid).abs() < sash * 1.2 {
            return mul(frame, 0.95);
        }
        let leaf = if u < mid { (r.0, r.1, mid, r.3) } else { (mid, r.1, r.2, r.3) };
        if let Some(c) = framed(u, v, leaf, sash) {
            return mul(c, 0.96);
        }
        if bars && ((v - (leaf.1 + leaf.3) / 2.0).abs() < sash * 0.5) {
            return frame;
        }
        glass((u - r.0) / (r.2 - r.0), (v - r.1) / (r.3 - r.1))
    };
    let mut c = match row {
        WIN_ROLLER => {
            let boxed = 0.18;
            if v < boxed {
                mul(frame, if v > boxed - 0.025 { 0.72 } else { 0.93 + 0.07 * (v / boxed) })
            } else {
                let w = (v - boxed) / (1.0 - boxed);
                if let Some(f) = framed(u, w, (0.0, 0.0, 1.0, 1.0), 0.08) {
                    f
                } else if w < 0.42 {
                    // The shutter, slat by slat, its foot rail darker.
                    let s = (w * 22.0).fract();
                    mul(frame, if w > 0.39 { 0.7 } else { 0.84 + 0.16 * s })
                } else {
                    leaves(u, w, (0.08, 0.06, 0.92, 0.94), 0.035, false)
                }
            }
        }
        WIN_OLD => {
            // White stucco surround, deeper over the top (a little cornice), then the window.
            let r = (0.15, 0.24, 0.85, 0.91);
            if u < r.0 || u > r.2 || v < r.1 || v > r.3 {
                let stucco = [242.0, 238.0, 228.0];
                let k = if v < 0.07 { 0.93 } else if v < 0.1 { 0.78 } else if v < r.1 && v > r.1 - 0.035 { 0.84 } else { 1.0 };
                let k = k * if (u - r.0).abs() < 0.02 || (u - r.2).abs() < 0.02 { 0.86 } else { 1.0 };
                mul(stucco, k)
            } else {
                let (wu, wv) = ((u - r.0) / (r.2 - r.0), (v - r.1) / (r.3 - r.1));
                if let Some(f) = framed(wu, wv, (0.0, 0.0, 1.0, 1.0), 0.07) {
                    f
                } else if (wv - 0.3).abs() < 0.03 {
                    frame
                } else if wv < 0.3 {
                    glass(wu, wv)
                } else {
                    leaves(wu, wv, (0.07, 0.33, 0.93, 0.94), 0.04, true)
                }
            }
        }
        WIN_FRENCH => {
            if let Some(f) = framed(u, v, (0.0, 0.0, 1.0, 1.0), 0.07) {
                f
            } else if v > 0.82 && (u - 0.5).abs() > 0.05 {
                // Kick panels.
                mul(frame, if (v - 0.84).abs() < 0.01 || (v - 0.95).abs() < 0.01 { 0.8 } else { 0.94 })
            } else {
                leaves(u, v, (0.07, 0.05, 0.93, 0.84), 0.03, false)
            }
        }
        _ => framed(u, v, (0.0, 0.0, 1.0, 1.0), 0.08).unwrap_or_else(|| leaves(u, v, (0.08, 0.06, 0.92, 0.94), 0.035, false)),
    };
    // The reveal: the top and one side of the opening lie in the wall's shadow.
    let top = if row == WIN_OLD { 0.24 } else if row == WIN_ROLLER { 0.18 } else { 0.0 };
    if v >= top {
        let k = 1.0 - 0.38 * (1.0 - ((v - top) / 0.1).min(1.0)) - 0.18 * (1.0 - (u / 0.07).min(1.0));
        let inside = row != WIN_OLD || (u > 0.15 && u < 0.85 && v < 0.91);
        if inside {
            c = mul(c, k.max(0.5));
        }
    }
    c
}

/// Weathered render, PLASTER_M square: broad blotches, faint rain runs down from the top,
/// stipple. Grey, so each house's colour tints it.
fn plaster_texture() -> Image {
    tiled_texture(256, 256, |x, y| {
        let (fx, fy) = (x as f32 / 256.0, y as f32 / 256.0);
        let blotch = (noise(fx, fy, 3, 611) - 0.5) * 0.12 + (noise(fx, fy, 8, 612) - 0.5) * 0.09;
        let runs = (noise(fx, 0.0, 40, 613) - 0.5) * 0.07 * noise(fx, fy, 4, 614);
        let stipple = grain(x, y, 615) * 0.06 + (noise(fx, fy, 64, 616) - 0.5) * 0.05;
        grey(240.0 * (1.0 + blotch + runs + stipple))
    })
}

/// One repeat of the roof texture, metres across and up the slope: 16 x 16 tiles.
const ROOF_U: f32 = 4.8;
const ROOF_V: f32 = 5.4;

/// Interlocking clay tiles in courses (rows run down the picture toward the eave), each tile a
/// raised roll that throws a shadow line under its lower lip, tile by tile a little different,
/// with weathered patches and the odd replaced tile. Shade is baked in: no normal map.
fn roof_texture() -> Image {
    let px = 32.0;
    tiled_texture(512, 512, |x, y| {
        let (tx, ty) = (x / 32, y / 32);
        let (fx, fy) = ((x % 32) as f32 / px, (y % 32) as f32 / px);
        let id = hash((tx as u64) << 8 | ty as u64 | 0x7100);
        let wave = 0.5 - 0.5 * (fx * std::f32::consts::TAU).cos();
        let joint = ((fx.min(1.0 - fx)) / 0.06).min(1.0);
        // Dark just below the tile above (its lip's shadow), lighter toward this tile's own lip.
        let lip = (fy / 0.11).min(1.0);
        let mut k = (0.8 + 0.2 * joint) * (0.42 + 0.58 * lip) * (0.82 + 0.18 * wave) * (0.86 + 0.14 * fy) * (0.9 + 0.18 * hf(id));
        if hf(id ^ 0x55) < 0.02 {
            k *= if hf(id ^ 0x56) < 0.5 { 1.18 } else { 0.8 };
        }
        let (gx, gy) = (x as f32 / 512.0, y as f32 / 512.0);
        k *= 1.0 + (noise(gx, gy, 3, 711) - 0.5) * 0.16 + (noise(gx, gy, 9, 712) - 0.5) * 0.08;
        grey(300.0 * k + grain(x, y, 713) * 10.0)
    })
}

/// Old beaver-tail tiles at the roof texture's scale: 32 x 32 tiles with rounded tails,
/// courses half a tile apart, each tile a different tone, dark where the course below shows
/// through, patches of moss.
fn beaver_texture() -> Image {
    tiled_texture(512, 512, |x, y| {
        let ty = y / 16;
        let shift = if ty % 2 == 1 { 8 } else { 0 };
        let tx = ((x + shift) / 16) % 32;
        let (fx, fy) = (((x + shift) % 16) as f32 / 16.0, (y % 16) as f32 / 16.0);
        let id = hash((tx as u64) << 8 | ty as u64 | 0x8100);
        let r = (fx - 0.5) * 2.0;
        let under = fy > 1.0 - 0.38 * r * r;
        let mut k = if under {
            0.48
        } else {
            (0.72 + 0.28 * (fy / 0.2).min(1.0)) * (0.88 + 0.12 * (1.0 - r.abs())) * (0.8 + 0.34 * hf(id))
        };
        if !under && (fx < 0.06 || fx > 0.94) {
            k *= 0.72;
        }
        let (gx, gy) = (x as f32 / 512.0, y as f32 / 512.0);
        k *= 1.0 + (noise(gx, gy, 3, 821) - 0.5) * 0.2 + (noise(gx, gy, 10, 822) - 0.5) * 0.1;
        let moss = ((noise(gx, gy, 5, 823) - 0.6) / 0.25).clamp(0.0, 1.0) * (0.5 + 0.5 * noise(gx, gy, 40, 824));
        let v = 290.0 * k + grain(x, y, 825) * 12.0;
        [v * (1.0 - moss * 0.4), v * (1.0 - moss * 0.12), v * (1.0 - moss * 0.6)]
    })
}

/// Brickwork: courses with mortar joints, brick by brick a little different. 1.2 m square.
fn brick_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let course = y / 8;
        let shift = (course % 2) * 10;
        let brick = (x + shift) / 21;
        let mortar = y % 8 == 0 || (x + shift) % 21 == 0;
        if mortar {
            [250.0, 244.0, 232.0]
        } else {
            grey(210.0 + (hf((brick as u64) << 8 | course as u64) - 0.5) * 64.0 + grain(x, y, 111) * 26.0)
        }
    })
}

/// Upright boards or ribbed sheet.
fn boards_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let board = x / 16;
        let v = 228.0 + (hf(board as u64 + 90) - 0.5) * 40.0 + grain(x, y, 121) * 18.0;
        grey(if x % 16 == 0 { 150.0 } else if x % 16 == 1 { 252.0 } else { v })
    })
}

/// Leaves: clusters of light and shadow.
fn leaf_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let (fx, fy) = (x as f32 / 128.0, y as f32 / 128.0);
        let clumps = noise(fx, fy, 9, 131) - 0.5;
        let leaves = noise(fx, fy, 34, 132) - 0.5;
        let v = 224.0 + clumps * 56.0 + leaves * 70.0 + grain(x, y, 133) * 30.0;
        [v + (noise(fx, fy, 6, 134) - 0.5) * 30.0, v, v - 8.0]
    })
}

/// Phones: meshes handed to the GPU a few at a time. Added all in one frame, every mesh's
/// vertex data sat in the wasm heap twice over (the mesh, and wgpu's upload copy until the
/// frame was submitted): ~110 MB more heap for the world, which never shrinks again.
#[derive(Resource, Default)]
pub struct MeshFeed(Vec<(AssetId<Mesh>, Mesh)>);

impl MeshFeed {
    /// Meshes still waiting to be uploaded.
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// Upload at most this many bytes of mesh data a frame (one mesh always goes, however big).
/// wgpu's WebGL staging copies of an upload are freed two or three frames later, so a frame's
/// budget is in the heap about three times over: 12 MB a frame put ~60 MB more in the phone's
/// heap than 4 MB does (~20 frames for the tier 1 world, a third of a second).
pub const FEED_BYTES: usize = 4 << 20;

impl MeshFeed {
    /// A handle for `mesh`: on phones the mesh arrives in a later frame, elsewhere now.
    pub fn add(&mut self, meshes: &mut Assets<Mesh>, mesh: Mesh) -> Handle<Mesh> {
        if !lite() {
            return meshes.add(mesh);
        }
        let h = meshes.reserve_handle();
        self.0.push((h.id(), mesh));
        h
    }

    /// Hands the queued meshes to `feed_meshes` (phones only: main.rs adds it there).
    pub fn start(self, commands: &mut Commands) {
        if self.0.is_empty() {
            return;
        }
        commands.queue(move |world: &mut World| world.get_resource_or_init::<MeshFeed>().0.extend(self.0));
    }
}

fn mesh_bytes(mesh: &Mesh) -> usize {
    mesh.get_vertex_buffer_size() + mesh.get_index_buffer_bytes().map_or(0, <[u8]>::len)
}

/// Phones: hands queued meshes to the assets, `FEED_BYTES` a frame.
pub fn feed_meshes(mut feed: ResMut<MeshFeed>, mut meshes: ResMut<Assets<Mesh>>) {
    let mut bytes = 0;
    while bytes < FEED_BYTES {
        let Some((id, mesh)) = feed.0.pop() else { break };
        bytes += mesh_bytes(&mesh);
        let _ = meshes.insert(id, mesh);
    }
}

/// Phones: meshes added anywhere else (the car, garage, sky, shops) keep to the same budget.
/// Bevy's mesh allocator uploads every mesh extracted in a frame at once (its byte limit is
/// only for other assets): in tier 1 the first frame sent ~23 MB of them, ~50 MB more heap
/// with the copies. Past `FEED_BYTES` a new render-only mesh is taken back out of the assets
/// (its handles wait, as for a fed mesh) and queued in the feed. Meshes the main world keeps
/// using (any with `MAIN_WORLD`) are left alone. Runs before extraction, which skips meshes
/// that are gone.
pub fn hold_meshes(mut events: MessageReader<AssetEvent<Mesh>>, mut meshes: ResMut<Assets<Mesh>>, mut feed: ResMut<MeshFeed>) {
    let mut bytes = 0;
    let mut held = Vec::new();
    for ev in events.read() {
        let AssetEvent::Added { id } = *ev else { continue };
        let Some(mesh) = meshes.get(id) else { continue };
        if bytes < FEED_BYTES || mesh.asset_usage != RenderAssetUsages::RENDER_WORLD {
            bytes += mesh_bytes(mesh);
        } else {
            held.push(id);
        }
    }
    for id in held {
        if let Some(mesh) = meshes.remove_untracked(id) {
            feed.0.push((id, mesh));
        }
    }
}

/// Logs, once everything is built and handed to the GPU, how many vertices went up and how big
/// the wasm heap got (it never shrinks, so this is the load's peak): the numbers the phone
/// tiers are sized by. Counts every mesh added until then (world, props, home, shops, car).
pub fn report_load(mut events: MessageReader<AssetEvent<Mesh>>, meshes: Res<Assets<Mesh>>, feed: Option<Res<MeshFeed>>, props: Option<Res<crate::props::PropsBuilt>>, mut seen: Local<(usize, usize, u32, bool)>) {
    if seen.3 {
        events.clear();
        return;
    }
    for ev in events.read() {
        if let AssetEvent::Added { id } = *ev {
            if let Some(m) = meshes.get(id) {
                seen.0 += m.count_vertices();
                seen.1 += 1;
            }
        }
    }
    if props.is_none() || feed.is_some_and(|f| f.len() > 0) {
        return;
    }
    // A few frames after the last upload, so wgpu's copies have been submitted.
    seen.2 += 1;
    if seen.2 == 5 {
        seen.3 = true;
        info!("world build done: tier {}, {:.2}M vertices in {} meshes on the GPU, heap {} MB", crate::touch::tier(), seen.0 as f64 / 1e6, seen.1, heap_mb());
        crate::touch::crumb("world build done");
    }
}

/// Where the planted trees stand and how thick their trunks are (half width, m).
#[derive(Resource)]
pub struct TreeTrunks(pub Vec<(Vec2, f32)>);

#[derive(Resource)]
pub struct WorldInfo {
    pub tiles: usize,
    pub trees: usize,
}

pub fn build(mut commands: Commands, map: Res<crate::MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    let map = &map.0;
    let mut tiles = Tiles::default();
    let clock = bevy::platform::time::Instant::now();
    let lap = |what: &str, verts: usize| {
        info!("world build: {what} at {:.2?}, {:.1}M vertices, heap {} MB", clock.elapsed(), verts as f64 / 1e6, heap_mb());
        crate::touch::crumb(&format!("world build: {what}"));
    };

    // A wide meadow under everything.
    let pad = 2200.0;
    let base = base_ground(map.min - pad, map.max + pad);
    let taken = Taken::new(map);
    // Phone tier 0: flat ground and roads only.
    let bare = crate::touch::tier() == 0;
    let hedges = if bare { Vec::new() } else { countryside(&mut tiles, map, &taken) };
    lap("countryside", tiles.map.values().map(|b| b.pos.len()).sum::<usize>());

    for (i, l) in map.land.iter().enumerate() {
        // Mapped farmland is laid out in strips like the rest of the countryside.
        if l.kind == LandKind::Farmland {
            continue;
        }
        tiles.at(centroid(&l.ring), Layer::Ground).flat(&l.ring, land_y(l.kind), land_color(l.kind, hash(i as u64)));
    }
    let water_col = srgb(62, 88, 92);
    for ring in &map.water {
        tiles.at(centroid(ring), Layer::Water).flat(ring, layer::WATER, water_col);
    }
    for (w, pts) in &map.rivers {
        let c = pts[pts.len() / 2];
        if !crate::map::dist_to_line(c, pts).is_finite() {
            continue;
        }
        // Grassy banks, then water; narrow ditches are dry and weedy.
        tiles.at(c, Layer::Ground).ragged(pts, *w + 2.4, 0.4, 0.075, srgb(100, 126, 54), 0.14);
        if *w >= 4.0 {
            tiles.at(c, Layer::Water).strip(pts, *w, layer::WATER - 0.01, water_col);
        } else {
            tiles.at(c, Layer::Ground).ragged(pts, *w, 0.25, 0.082, srgb(70, 76, 42), 0.1);
        }
        if !pts.iter().any(|p| in_country_zone(*p)) {
            continue;
        }
        let b = tiles.at(c, Layer::Tuft);
        along_line(pts, if lite() { 5.0 } else { 1.7 }, |p, d, s| {
            for side in [-1.0f32, 1.0] {
                let s = s ^ if side > 0.0 { 0x3333 } else { 0 };
                if hf(s) < 0.4 {
                    let q = p + d.perp() * side * (*w / 2.0 + 0.2 + 0.8 * hf(s ^ 1));
                    if map.road_at(q).is_none() {
                        clump(b, q, 0.35 + 0.5 * hf(s ^ 2), 0.35, if hf(s ^ 3) < 0.6 { srgb(112, 132, 60) } else { srgb(170, 154, 96) }, s);
                    }
                }
            }
        });
    }

    lap("land+water", tiles.map.values().map(|b| b.pos.len()).sum::<usize>());
    for r in &map.roads {
        // Long roads are split so each piece lands in the tile it crosses.
        for (i, chunk) in r.pts.chunks(8).enumerate() {
            let start = i * 8;
            let piece = &r.pts[start..(start + chunk.len() + 1).min(r.pts.len())];
            if piece.len() >= 2 {
                street(&mut tiles, piece[piece.len() / 2], r, piece);
            }
        }
        if bare {
            continue;
        }
        if let (Some(i0), Some(i1)) = (r.pts.iter().position(|p| in_village(*p)), r.pts.iter().rposition(|p| in_village(*p))) {
            // Verges, ditches and kerbs only along the stretch in the village.
            if i0 == 0 && i1 + 1 == r.pts.len() {
                roadside(&mut tiles, map, r);
            } else if i1 > i0 {
                roadside(&mut tiles, map, &Road { pts: r.pts[i0..=i1].to_vec(), ..r.clone() });
            }
        }
    }
    for b in &map.bumps {
        speed_bump(tiles.at(b.pos, Layer::Mark), b);
    }

    lap("roads", tiles.map.values().map(|b| b.pos.len()).sum::<usize>());
    // Phones go tile by tile, packing each tile's houses as soon as it is done (the loose
    // vertices of all houses at once were most of the 490 MB peak). Doors keep map order.
    let mut order: Vec<usize> = (0..map.buildings.len()).collect();
    if lite() {
        order.sort_by_key(|&i| tile_of(centroid(&map.buildings[i].ring)));
    }
    let mut doors: Vec<(usize, Doorway)> = Vec::new();
    for (n, &i) in order.iter().enumerate() {
        let bl = &map.buildings[i];
        // The home plot's houses are built in home.rs.
        if !in_home_zone(centroid(&bl.ring)) {
            let seed = hash(bl.id ^ 0xB1D);
            if !in_detail_zone((bl.min + bl.max) * 0.5) {
                city_building(&mut tiles, bl, seed);
            } else {
                let mut mine = Vec::new();
                building(&mut tiles, map, bl, seed, &mut mine);
                doors.extend(mine.into_iter().map(|d| (i, d)));
                if use_of(bl, footprint_of(bl)) == Use::House {
                    yard(&mut tiles, map, bl, hash(seed ^ 0x9A6D));
                }
            }
        }
        if lite() {
            let tile = tile_of(centroid(&bl.ring));
            if order.get(n + 1).is_none_or(|&j| tile_of(centroid(&map.buildings[j].ring)) != tile) {
                tiles.flush(tile, &BUILDING_LAYERS);
            }
        }
    }
    doors.sort_by_key(|d| d.0);
    let doors: Vec<Doorway> = doors.into_iter().map(|d| d.1).collect();
    // For test scripts: how many old village houses, and where a few stand (with the way to
    // their street).
    let old: Vec<(Vec2, Vec2)> = map
        .buildings
        .iter()
        .filter(|bl| !in_home_zone(centroid(&bl.ring)) && in_detail_zone((bl.min + bl.max) * 0.5) && use_of(bl, footprint_of(bl)) == Use::House)
        .filter_map(|bl| old_kind(map, bl).filter(|k| k.0 == OldKind::Gable).map(|k| (centroid(&bl.ring), k.1)))
        .collect();
    let houses = map.buildings.iter().filter(|bl| in_detail_zone((bl.min + bl.max) * 0.5) && use_of(bl, footprint_of(bl)) == Use::House).count();
    let eave = map.buildings.iter().filter(|bl| in_detail_zone((bl.min + bl.max) * 0.5) && use_of(bl, footprint_of(bl)) == Use::House && old_kind(map, bl).is_some_and(|k| k.0 == OldKind::Eave)).count();
    info!("world: {houses} houses, {eave} old eave-to-street, {} old gable-to-street houses; first {:?}", old.len(), old.iter().take(6).map(|(c, s)| (c.x.round(), c.y.round(), s.x, s.y)).collect::<Vec<_>>());
    for (i, d) in doors.iter().enumerate() {
        driveway(&mut tiles, map, d, hash(i as u64 ^ 0xD81));
    }
    lap("buildings+drives", tiles.map.values().map(|b| b.pos.len()).sum::<usize>());
    graves(&mut tiles, map);
    // Phones: every crown from the plain 12-point ball (the split one has 42).
    let balls = Balls { coarse: ball(false), fine: ball(!lite()) };
    lap("graves", tiles.map.values().map(|b| b.pos.len()).sum::<usize>());
    let mut trees = if bare { Vec::new() } else { planted_trees(map) };
    // Phone tier 1: past the near zone (see map::in_detail_zone) every tree is one plain mass.
    if crate::touch::tier() <= 1 {
        for t in trees.iter_mut().filter(|t| !in_detail_zone(t.at)) {
            t.kind = Plant::Far;
        }
    }
    info!("world build: {} planted trees, {} hedge plants", trees.len(), hedges.len());
    trees.extend(hedges);
    // Phones: tile by tile, as the houses.
    let mut order: Vec<usize> = (0..trees.len()).collect();
    if lite() {
        order.sort_by_key(|&i| tile_of(trees[i].at));
    }
    for (n, &i) in order.iter().enumerate() {
        let t = &trees[i];
        if !in_home_zone(t.at) {
            plant(&mut tiles, &balls, t, hash(i as u64 ^ 0x7EE));
        }
        if lite() && order.get(n + 1).is_none_or(|&j| tile_of(trees[j].at) != tile_of(t.at)) {
            tiles.flush(tile_of(t.at), &[Layer::Tree, Layer::Wood]);
        }
    }
    // Trunks are solid; props::build adds them to the map (obstacles must come after the
    // buildings are drawn). Bushes and the far, one-mass trees stay soft.
    let trunks = trees
        .iter()
        .filter(|t| !in_home_zone(t.at))
        .filter_map(|t| match t.kind {
            Plant::Round | Plant::Spruce => Some((t.at, 0.28)),
            Plant::Poplar => Some((t.at, 0.24)),
            Plant::Fruit => Some((t.at, 0.14)),
            Plant::Bush | Plant::Far => None,
        })
        .collect();
    commands.insert_resource(TreeTrunks(trunks));
    for p in &map.signals {
        traffic_light(&mut tiles, *p);
    }

    lap("trees+signals", tiles.map.values().map(|b| b.pos.len()).sum::<usize>());
    let mut surface = |tex: Option<Image>, rough: f32, reflectance: f32| {
        let base_color_texture = tex.map(|t| images.add(t));
        mats.add(StandardMaterial { base_color: Color::WHITE, base_color_texture, perceptual_roughness: rough, reflectance, cull_mode: None, ..default() })
    };
    let ground_mat = surface(Some(grass_texture()), 0.95, 0.2);
    let plain = surface(None, 0.85, 0.3);
    let materials: HashMap<Layer, Handle<StandardMaterial>> = HashMap::from([
        (Layer::Ground, ground_mat.clone()),
        (Layer::Field, surface(Some(field_texture()), 0.95, 0.2)),
        (Layer::Water, surface(None, 0.06, 0.7)),
        (Layer::Paving, surface(Some(paving_texture()), 0.9, 0.25)),
        (Layer::Gravel, surface(Some(gravel_texture()), 0.95, 0.2)),
        (Layer::Road, surface(Some(asphalt_texture()), 0.85, 0.3)),
        (Layer::Mark, surface(None, 0.7, 0.5)),
        (Layer::Tuft, surface(None, 0.95, 0.15)),
        (Layer::Wall, surface(Some(plaster_texture()), 0.9, 0.3)),
        (Layer::Facade, surface(Some(facade_texture()), 0.85, 0.35)),
        (Layer::Brick, surface(Some(brick_texture()), 0.9, 0.25)),
        (Layer::Boards, surface(Some(boards_texture()), 0.85, 0.3)),
        (Layer::Trim, plain.clone()),
        (Layer::Glass, surface(None, 0.08, 0.85)),
        (Layer::Window, surface(Some(window_atlas()), 0.35, 0.45)),
        (Layer::Roof, surface(Some(roof_texture()), 0.72, 0.3)),
        (Layer::RoofOld, surface(Some(beaver_texture()), 0.88, 0.22)),
        (Layer::Tree, surface(Some(leaf_texture()), 0.95, 0.18)),
        (Layer::Wood, plain),
    ]);

    if let Some(m) = base.mesh() {
        commands.spawn((Mesh3d(meshes.add(m)), MeshMaterial3d(ground_mat), NotShadowCaster));
    }
    let finished = tiles.done.into_iter().chain(tiles.map.into_iter().filter_map(|((_, layer), b)| b.mesh().map(|m| (layer, m))));
    let (mut count, mut vertices) = (0, 0);
    let mut stats: std::collections::BTreeMap<String, (usize, usize)> = default();
    let mut feed = MeshFeed::default();
    for (layer, mesh) in finished {
        count += 1;
        vertices += mesh.count_vertices();
        let tris = mesh.indices().map_or(0, |i| i.len() / 3);
        let mut e = commands.spawn((Mesh3d(feed.add(&mut meshes, mesh)), MeshMaterial3d(materials[&layer].clone())));
        if !layer.casts_shadow() {
            e.insert(NotShadowCaster);
        }
        // The map is 23 x 12 km: tiles past the fog (3.8 km) stop drawing on the web, where every
        // mesh drawn costs CPU. Small things go sooner. (Reach is measured from the tile middle.)
        #[cfg(target_arch = "wasm32")]
        e.insert(crate::WebCull(match layer {
            Layer::Tuft | Layer::Mark | Layer::Trim | Layer::Glass | Layer::Window => 2200.0,
            Layer::Tree | Layer::Wood => 5000.0,
            _ => 7000.0,
        }));
        let t = stats.entry(format!("{layer:?}")).or_insert((0usize, 0usize));
        t.0 += 1;
        t.1 += tris;
    }
    feed.start(&mut commands);
    info!("world: heap {} MB after meshes", heap_mb());
    info!("world: {count} tile meshes, {:.2}M vertices, (draws, triangles) per layer {stats:?}", vertices as f64 / 1e6);
    commands.insert_resource(WorldInfo { tiles: count, trees: trees.len() });
}

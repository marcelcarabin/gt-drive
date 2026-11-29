//! Turns the map into 3D: tiles of merged meshes for ground, water, roads, markings,
//! buildings and trees. Built once at start-up. Village streets (see `Map::is_village`) get
//! gravel shoulders and grass verges; city streets get pavements, kerbs and markings.

use crate::map::*;
use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::collections::HashMap;

const TILE: f32 = 400.0;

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

fn srgb(r: u8, g: u8, b: u8) -> [f32; 4] {
    let c = Color::srgb_u8(r, g, b).to_linear();
    [c.red, c.green, c.blue, 1.0]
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
    fn ragged(&mut self, pts: &[Vec2], w: f32, rough: f32, y: f32, col: [f32; 4]) {
        let h = w / 2.0;
        let wander = |p: Vec2| (hf(((p.x * 2.0) as i64 as u64) << 32 ^ (p.y * 2.0) as i64 as u64) - 0.5) * 2.0 * rough;
        for s in pts.windows(2) {
            let len = s[0].distance(s[1]);
            if len < 0.01 {
                continue;
            }
            let n = ((s[1] - s[0]) / len).perp();
            let steps = (len / 2.8).ceil().max(1.0) as usize;
            for i in 0..=steps {
                let c = s[0].lerp(s[1], i as f32 / steps as f32);
                let (l, r) = (c + n * h, c - n * h);
                let (a, b) = (self.up(c + n * (h + wander(l)), y, col), self.up(c - n * (h + wander(r)), y, col));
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
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.nrm);
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.col);
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv);
        m.insert_indices(Indices::U32(self.idx));
        Some(m)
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
    /// Pavements and kerbs.
    Paving,
    /// Gravel shoulders and dirt tracks.
    Gravel,
    /// Asphalt.
    Road,
    Mark,
    /// Walls without windows, doors.
    Plain,
    /// Walls with one house window per bay and floor.
    House,
    /// Prefab blocks: windows and balconies.
    Block,
    /// Old-town facades: tall windows and cornices.
    Old,
    /// Office curtain walls.
    Glass,
    /// Pitched roofs.
    Roof,
    Tree,
}

impl Layer {
    /// Metres per texture repeat for ground surfaces (0: textured some other way).
    fn scale(self) -> f32 {
        match self {
            Layer::Ground => 32.0,
            Layer::Field => 12.0,
            Layer::Road => 6.0,
            Layer::Gravel => 3.0,
            Layer::Paving => 4.0,
            _ => 0.0,
        }
    }
}

#[derive(Default)]
struct Tiles {
    map: HashMap<((i32, i32), Layer), Builder>,
}

impl Tiles {
    fn at(&mut self, p: Vec2, l: Layer) -> &mut Builder {
        let k = ((p.x / TILE).floor() as i32, (p.y / TILE).floor() as i32);
        self.map.entry((k, l)).or_insert_with(|| Builder { scale: l.scale(), ..default() })
    }
}

fn centroid(r: &[Vec2]) -> Vec2 {
    r.iter().copied().sum::<Vec2>() / r.len() as f32
}

fn land_color(k: LandKind, seed: u64) -> [f32; 4] {
    let c = match k {
        LandKind::Grass => srgb(112, 146, 70),
        LandKind::Forest => srgb(68, 100, 50),
        LandKind::Farmland => match seed % 6 {
            0 => srgb(146, 118, 84),  // ploughed
            1 => srgb(188, 170, 106), // ripe wheat
            2 => srgb(120, 150, 70),  // young maize
            3 => srgb(166, 150, 102), // stubble
            4 => srgb(104, 138, 66),  // lucerne
            _ => srgb(140, 140, 86),
        },
        LandKind::Residential => srgb(128, 138, 90),
        LandKind::Industrial => srgb(146, 142, 130),
        LandKind::Parking => srgb(96, 96, 98),
        LandKind::Meadow => srgb(138, 152, 82),
        LandKind::Cemetery => srgb(100, 128, 78),
        LandKind::Pitch => srgb(94, 138, 70),
        LandKind::Orchard => srgb(112, 140, 66),
    };
    shade(c, 0.94 + 0.12 * hf(seed ^ 3))
}

/// The countryside under everything: a coarse grid whose colour drifts between greens and
/// dry grass, so open ground is never one flat tone.
fn base_ground(lo: Vec2, hi: Vec2) -> Builder {
    const STEP: f32 = 90.0;
    let tones = [srgb(116, 136, 76), srgb(134, 144, 84), srgb(150, 140, 92), srgb(108, 134, 70), srgb(140, 128, 90)];
    let mut b = Builder { scale: Layer::Ground.scale(), ..default() };
    let (nx, ny) = (((hi.x - lo.x) / STEP).ceil() as u32 + 1, ((hi.y - lo.y) / STEP).ceil() as u32 + 1);
    for j in 0..ny {
        for i in 0..nx {
            let p = lo + Vec2::new(i as f32, j as f32) * STEP;
            // Broad patches (3 x 3 points share a tone) with a little grain on top.
            let patch = hash(((i + j / 3) / 3) as u64 * 7919 + (j / 3) as u64);
            let k = 0.93 + 0.14 * hf((i as u64) << 32 | j as u64);
            b.up(p, layer::BASE, shade(tones[(patch % tones.len() as u64) as usize], k));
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

fn road_color(r: &Road) -> [f32; 4] {
    if r.dirt {
        return srgb(142, 120, 90);
    }
    if r.village && matches!(r.kind, RoadKind::Primary | RoadKind::Secondary | RoadKind::Tertiary | RoadKind::Residential) {
        // Sun-bleached village asphalt, no two streets quite alike.
        return shade(srgb(114, 113, 112), 0.92 + 0.14 * hf(r.pts.len() as u64 ^ r.pts.first().map_or(0, |p| p.x.to_bits() as u64)));
    }
    match r.kind {
        RoadKind::Motorway => srgb(104, 104, 108),
        RoadKind::Primary | RoadKind::Secondary => srgb(110, 110, 114),
        RoadKind::Tertiary | RoadKind::Residential => srgb(118, 118, 120),
        RoadKind::Service => srgb(126, 126, 126),
        RoadKind::Track => srgb(128, 108, 80),
        RoadKind::Path => srgb(158, 150, 132),
        RoadKind::Rail => srgb(104, 98, 92),
        RoadKind::Tram => srgb(120, 120, 122),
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

/// How one building looks.
struct Look {
    facade: Layer,
    wall: [f32; 4],
    roof: [f32; 4],
    /// Metres per window bay along a wall, and per floor.
    bay: f32,
    floor: f32,
    pitched: bool,
    door: bool,
}

fn pick(list: &[(u8, u8, u8)], seed: u64) -> [f32; 4] {
    let (r, g, b) = list[(seed % list.len() as u64) as usize];
    srgb(r, g, b)
}

/// Render on village houses: white, cream, beige, light grey and pale pastels.
const RENDER: [(u8, u8, u8); 12] = [
    (240, 238, 232), (242, 240, 236), (238, 228, 200), (232, 220, 190), (216, 200, 172), (206, 190, 166),
    (208, 208, 204), (188, 188, 186), (232, 210, 150), (230, 196, 172), (196, 212, 188), (194, 208, 220),
];
/// Roof tiles: terracotta and brown mostly, some dark grey.
const TILES: [(u8, u8, u8); 8] = [(176, 86, 52), (162, 74, 46), (184, 100, 62), (122, 76, 56), (104, 68, 54), (88, 88, 92), (72, 74, 80), (134, 62, 48)];
/// Old-town plaster: ochre, cream and faded pastels.
const OLD_TOWN: [(u8, u8, u8); 9] =
    [(222, 176, 98), (206, 156, 88), (236, 220, 178), (240, 228, 196), (226, 182, 156), (182, 200, 168), (168, 190, 200), (232, 200, 130), (214, 206, 190)];
/// Prefab blocks: greys and beiges, a few repainted ones.
const BLOCKS: [(u8, u8, u8); 7] = [(196, 194, 188), (180, 180, 176), (206, 196, 176), (192, 180, 160), (214, 208, 196), (200, 184, 164), (186, 190, 192)];

/// Is `p` in the old quarters: Cetate around Piața Unirii, Fabric or Iosefin?
fn old_town(map: &Map, p: Vec2) -> bool {
    p.distance(CITY_CENTRE) < 850.0 || map.places.iter().any(|q| matches!(q.name.as_str(), "Fabric" | "Iosefin") && q.kind == "suburb" && q.pos.distance(p) < 650.0)
}

fn look(map: &Map, bl: &Building, c: Vec2, footprint: f32, seed: u64) -> Look {
    use BuildingKind as K;
    let (a, b) = (seed >> 8, seed >> 24);
    let flat_roof = pick(&[(118, 116, 112), (136, 132, 126), (100, 100, 102)], b);
    let house = Look { facade: Layer::House, wall: pick(&RENDER, a), roof: pick(&TILES, b), bay: 4.0, floor: 3.0, pitched: true, door: true };
    let plain = |wall, roof, pitched| Look { facade: Layer::Plain, wall, roof, bay: 4.0, floor: 3.0, pitched, door: false };
    let village = map.is_village(c);
    match bl.kind {
        K::Church => Look { facade: Layer::Old, wall: srgb(240, 232, 214), roof: pick(&[(70, 104, 90), (150, 70, 46), (92, 92, 96)], b), bay: 4.5, floor: 5.5, pitched: true, door: true },
        K::Industrial => plain(pick(&[(190, 190, 182), (168, 174, 178), (198, 192, 176)], a), pick(&[(146, 146, 146), (114, 128, 142), (150, 108, 90)], b), bl.height <= 4.0),
        // Sheds, garages and summer kitchens.
        K::Other if footprint < 45.0 || bl.height < 3.0 => plain(pick(&RENDER, a), pick(&TILES, b), true),
        K::Commercial if bl.height >= 12.0 && !(old_town(map, c)) => {
            Look { facade: Layer::Glass, wall: pick(&[(150, 190, 222), (130, 176, 206), (168, 196, 214), (140, 184, 190)], a), roof: flat_roof, bay: 3.0, floor: 3.3, pitched: false, door: false }
        }
        K::House | K::Other if village && footprint < 420.0 && bl.height <= 9.5 => Look { pitched: seed % 12 != 0, ..house },
        K::Apartments if village && bl.height <= 10.0 => house,
        _ if village => {
            // Village shops, schools and other big buildings.
            Look { door: false, pitched: bl.height <= 10.0 && a % 3 != 0, wall: pick(&RENDER, a), ..house }
        }
        // Tower and slab blocks, wherever they stand.
        K::Apartments if bl.height >= 14.0 && !(old_town(map, c) && footprint < 900.0) => {
            Look { facade: Layer::Block, wall: pick(&BLOCKS, a), roof: flat_roof, bay: 3.2, floor: 2.9, pitched: false, door: false }
        }
        _ if old_town(map, c) && bl.height >= 6.0 => {
            Look { facade: Layer::Old, wall: pick(&OLD_TOWN, a), roof: pick(&TILES, b), bay: 3.0, floor: 3.6, pitched: a % 3 != 0, door: false }
        }
        K::House => house,
        K::Other if bl.height <= 7.5 && footprint < 300.0 => house,
        K::Commercial if footprint > 1500.0 => plain(pick(&[(214, 216, 218), (196, 204, 210), (226, 220, 208)], a), flat_roof, false),
        _ if bl.height >= 12.0 => Look { facade: Layer::Block, wall: pick(&BLOCKS, a), roof: flat_roof, bay: 3.2, floor: 2.9, pitched: false, door: false },
        _ => Look { facade: Layer::Old, wall: pick(&OLD_TOWN, a), roof: pick(&TILES, b), bay: 3.4, floor: 3.4, pitched: a % 2 == 0, door: false },
    }
}

fn signed_area(r: &[Vec2]) -> f32 {
    (0..r.len()).map(|i| r[i].perp_dot(r[(i + 1) % r.len()])).sum::<f32>() / 2.0
}

fn building(tiles: &mut Tiles, map: &Map, bl: &Building, seed: u64) {
    let ring = &bl.ring;
    let n = ring.len();
    let mid_all = centroid(ring);
    let area = signed_area(ring);
    let footprint = area.abs();
    let l = look(map, bl, mid_all, footprint, seed);
    // Counter-clockwise (seen from above with z south) so walls face out.
    let ccw = area > 0.0;
    // OSM often has outlines on top of each other: a few centimetres keep their roofs apart.
    let h = bl.height + hf(seed ^ 0x2F) * 0.12;
    let floors = (h / l.floor).round().max(1.0);
    let small = l.facade == Layer::House && footprint < 130.0;
    // The street the front door looks at.
    let street = if l.door { map.nearest_road(mid_all, 40.0).map(|r| (r.0 - mid_all).normalize_or_zero()) } else { None };
    let mut front: Option<(f32, Vec2, Vec2, Vec3, f32)> = None;
    for i in 0..n {
        let (a, c) = if ccw { (ring[(i + 1) % n], ring[i]) } else { (ring[i], ring[(i + 1) % n]) };
        let len = a.distance(c);
        if len < 0.01 {
            continue;
        }
        let d = (c - a) / len;
        // The outline's winding says which side is outside, even on L-shaped houses.
        let out = if ccw { (ring[(i + 1) % n] - ring[i]).perp() } else { -(ring[(i + 1) % n] - ring[i]).perp() };
        let out = -out.normalize_or_zero();
        let nrm = Vec3::new(out.x, 0.0, out.y);
        // The same few centimetres of difference for walls that two outlines share.
        let skin = out * (hf(seed ^ 0x51D) * 0.05);
        let (wa, wc) = (a + skin, c + skin);
        // Light falls a little differently on each wall.
        let col = shade(l.wall, 0.9 + 0.1 * nrm.dot(Vec3::new(0.3, 0.0, -0.95).normalize()).abs());
        // Whole bays only, so no window is cut off at a corner.
        let mut bays = (len / l.bay).round();
        if l.facade == Layer::House {
            bays = (len / l.bay).floor();
            // Small houses often have a blank side.
            if small && hf(seed ^ (i as u64 * 131)) < 0.3 {
                bays = 0.0;
            }
        }
        if l.facade == Layer::Block {
            // The block texture holds two bays: one with a balcony, one with a window.
            bays = (len / (l.bay * 2.0)).round().max(if len > 2.6 { 0.5 } else { 0.0 });
        }
        let windows = l.facade != Layer::Plain && bays > 0.0;
        let layer = if windows { l.facade } else { Layer::Plain };
        let uv = if windows { [[0.0, floors], [bays, floors], [bays, 0.0], [0.0, 0.0]] } else { [[0.0, h / 4.0], [len / 4.0, h / 4.0], [len / 4.0, 0.0], [0.0, 0.0]] };
        tiles.at(mid_all, layer).quad(Vec3::new(wa.x, 0.0, wa.y), Vec3::new(wc.x, 0.0, wc.y), Vec3::new(wc.x, h, wc.y), Vec3::new(wa.x, h, wa.y), nrm, col, uv);
        if let Some(s) = street {
            let score = out.dot(s) * len.min(7.0);
            if len > 2.4 && front.is_none_or(|f| score > f.0) {
                // Between two windows, or off to one side of a single one.
                let t = if bays >= 2.0 { 1.0 / bays } else { 0.17f32.max(0.75 / len) };
                front = Some((score, wa + d * len * t, d, nrm, h));
            }
        }
    }
    if let Some((_, p, d, nrm, h)) = front {
        let b = tiles.at(mid_all, Layer::Plain);
        let leaf = pick(&[(106, 68, 46), (74, 52, 40), (228, 226, 220), (70, 78, 86), (130, 84, 50)], seed >> 40);
        let top = 2.2f32.min(h - 0.25);
        let out = Vec2::new(nrm.x, nrm.z);
        for (half, y0, y1, off, col) in [(0.62, 0.0, top + 0.12, 0.04, srgb(226, 222, 212)), (0.5, 0.0, top, 0.07, leaf), (0.75, 0.0, 0.18, 0.10, srgb(150, 146, 138))] {
            let (a, c) = (p - d * half + out * off, p + d * half + out * off);
            b.quad(Vec3::new(a.x, y0, a.y), Vec3::new(c.x, y0, c.y), Vec3::new(c.x, y1, c.y), Vec3::new(a.x, y1, a.y), nrm, col, [[0.02; 2]; 4]);
        }
    }
    // Roofs: pitched where the outline allows, otherwise flat.
    let size = (bl.max - bl.min).max_element();
    if l.pitched && n <= 14 && size < 45.0 && pitched_roof(tiles, ring, h, bl.kind == BuildingKind::Church, &l) {
        return;
    }
    let roof = if l.pitched { shade(l.roof, 0.85) } else { l.roof };
    tiles.at(mid_all, Layer::Plain).flat_uv(ring, h, roof, |p| [p.x / 4.0, p.y / 4.0]);
    // A parapet edge, lighter.
    if !l.pitched && footprint > 120.0 {
        let closed = ring.iter().copied().chain(std::iter::once(ring[0])).collect::<Vec<_>>();
        tiles.at(mid_all, Layer::Plain).strip(&closed, 0.4, h + 0.05, shade(l.wall, 0.95));
    }
}

/// One sloping roof face: the eave from `a` to `b`, then up to `c` and `d` (`d == c` for a
/// triangular end). Tile courses follow the eave.
fn roof_face(b: &mut Builder, q: [Vec3; 4], col: [f32; 4]) {
    let n = (q[1] - q[0]).cross(q[3] - q[0]).normalize_or(Vec3::Y);
    let n = if n.y < 0.0 { -n } else { n };
    let k = 0.82 + 0.18 * n.dot(Vec3::new(-0.55, 0.62, 0.5).normalize()).max(0.0);
    let along = (q[1] - q[0]).normalize_or_zero();
    let uv = q.map(|p| {
        let r = p - q[0];
        let u = r.dot(along);
        [u / 2.0, -(r - along * u).length() / 2.0]
    });
    let i: [u32; 4] = std::array::from_fn(|j| b.v(q[j], n, shade(col, k), uv[j]));
    b.idx.extend_from_slice(&[i[0], i[2], i[1]]);
    if q[2] != q[3] {
        b.idx.extend_from_slice(&[i[0], i[3], i[2]]);
    }
}

/// A hipped roof over a roughly rectangular outline, or a sloped rim around a flat top over
/// other shapes (L-shaped houses). Returns false if the outline suits neither.
fn pitched_roof(tiles: &mut Tiles, ring: &[Vec2], h: f32, church: bool, l: &Look) -> bool {
    let n = ring.len();
    let c = centroid(ring);
    let max_rise = if church { 9.0 } else { 3.6 };
    // The box around the outline, lined up with its longest side.
    let Some(side) = (0..n).map(|i| ring[(i + 1) % n] - ring[i]).max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())) else { return false };
    let mut u = side.normalize_or(Vec2::X);
    let extent = |axis: Vec2| ring.iter().fold((f32::MAX, f32::MIN), |m, p| (m.0.min(p.dot(axis)), m.1.max(p.dot(axis))));
    let (mut eu, mut ev) = (extent(u), extent(u.perp()));
    if eu.1 - eu.0 < ev.1 - ev.0 {
        u = u.perp();
        (eu, ev) = (extent(u), extent(u.perp()));
    }
    let v = u.perp();
    let (lu, lv) = (eu.1 - eu.0, ev.1 - ev.0);
    let area = signed_area(ring);
    if area.abs() > 0.8 * lu * lv {
        let mid = u * (eu.0 + eu.1) / 2.0 + v * (ev.0 + ev.1) / 2.0;
        // Eaves hang a little over the walls.
        let (a, b) = (lu / 2.0 + 0.4, lv / 2.0 + 0.4);
        let rise = (b * if church { 1.1 } else { 0.62 }).clamp(0.8, max_rise);
        let at = |x: f32, z: f32, y: f32| {
            let p = mid + u * x + v * z;
            Vec3::new(p.x, y, p.y)
        };
        let (e, top) = (h - 0.08, h + rise);
        let ridge = (a - b).max(0.0);
        let (r0, r1) = (at(-ridge, 0.0, top), at(ridge, 0.0, top));
        let corners = [at(-a, -b, e), at(a, -b, e), at(a, b, e), at(-a, b, e)];
        let roof = tiles.at(c, Layer::Roof);
        roof_face(roof, [corners[0], corners[1], r1, r0], l.roof);
        roof_face(roof, [corners[2], corners[3], r0, r1], l.roof);
        roof_face(roof, [corners[1], corners[2], r1, r1], l.roof);
        roof_face(roof, [corners[3], corners[0], r0, r0], l.roof);
        return true;
    }
    // Pull every wall line inward and slope up to it.
    let inset = (lv * 0.26).clamp(0.9, 2.4);
    let turn = area.signum();
    let inner: Vec<Vec2> = (0..n)
        .map(|i| {
            let (prev, p, next) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
            let n0 = (p - prev).normalize_or_zero().perp() * turn;
            let n1 = (next - p).normalize_or_zero().perp() * turn;
            p + (n0 + n1) / (1.0 + n0.dot(n1)).max(0.35) * inset
        })
        .collect();
    let inner_area = signed_area(&inner);
    let edges_kept = (0..n).all(|i| (inner[(i + 1) % n] - inner[i]).dot(ring[(i + 1) % n] - ring[i]) >= 0.0);
    if !edges_kept || inner_area * turn <= 0.0 || !inner.iter().all(|p| point_in_polygon(*p, ring)) {
        return false;
    }
    let top = h + (inset * 0.62).min(max_rise);
    let at = |p: Vec2, y: f32| Vec3::new(p.x, y, p.y);
    let roof = tiles.at(c, Layer::Roof);
    for i in 0..n {
        let j = (i + 1) % n;
        roof_face(roof, [at(ring[i], h), at(ring[j], h), at(inner[j], top), at(inner[i], top)], l.roof);
    }
    roof.flat_uv(&inner, top, shade(l.roof, 0.95), |p| [p.x / 2.0, p.y / 2.0]);
    true
}

fn tree(b: &mut Builder, p: Vec2, seed: u64) {
    let s = 0.75 + 0.6 * hf(seed);
    let conifer = seed % 7 == 0;
    let trunk = srgb(92, 70, 50);
    let leaf = [srgb(70, 110, 52), srgb(84, 124, 58), srgb(60, 98, 50), srgb(98, 130, 62)][(seed >> 8) as usize % 4];
    let th = 2.2 * s;
    // Trunk: a five-sided prism.
    let r = 0.22 * s;
    for i in 0..5 {
        let a0 = i as f32 / 5.0 * std::f32::consts::TAU;
        let a1 = (i + 1) as f32 / 5.0 * std::f32::consts::TAU;
        let q0 = Vec3::new(p.x + a0.cos() * r, 0.0, p.y + a0.sin() * r);
        let q1 = Vec3::new(p.x + a1.cos() * r, 0.0, p.y + a1.sin() * r);
        let n = Vec3::new((a0 + a1).cos() * 0.5, 0.0, (a0 + a1).sin() * 0.5).normalize();
        b.quad(q1, q0, q0 + Vec3::Y * th, q1 + Vec3::Y * th, n, trunk, [[0.02; 2]; 4]);
    }
    if conifer {
        let base = Vec3::new(p.x, th * 0.6, p.y);
        let top = base + Vec3::Y * 7.0 * s;
        let rr = 2.2 * s;
        for i in 0..7 {
            let a0 = i as f32 / 7.0 * std::f32::consts::TAU;
            let a1 = (i + 1) as f32 / 7.0 * std::f32::consts::TAU;
            let q0 = base + Vec3::new(a0.cos() * rr, 0.0, a0.sin() * rr);
            let q1 = base + Vec3::new(a1.cos() * rr, 0.0, a1.sin() * rr);
            let n = (q1 - q0).cross(top - q0).normalize_or_zero();
            let n = if n.y < 0.0 { -n } else { n };
            let c = shade(leaf, 0.8);
            let i0 = b.v(q0, n, c, [0.02; 2]);
            let i1 = b.v(q1, n, c, [0.02; 2]);
            let i2 = b.v(top, n, c, [0.02; 2]);
            b.idx.extend_from_slice(&[i0, i2, i1, i0, i1, i2]);
        }
        return;
    }
    // Crown: an icosahedron, squashed and jittered.
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let verts = [
        Vec3::new(-1.0, t, 0.0), Vec3::new(1.0, t, 0.0), Vec3::new(-1.0, -t, 0.0), Vec3::new(1.0, -t, 0.0),
        Vec3::new(0.0, -1.0, t), Vec3::new(0.0, 1.0, t), Vec3::new(0.0, -1.0, -t), Vec3::new(0.0, 1.0, -t),
        Vec3::new(t, 0.0, -1.0), Vec3::new(t, 0.0, 1.0), Vec3::new(-t, 0.0, -1.0), Vec3::new(-t, 0.0, 1.0),
    ];
    let faces = [
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    let rad = (2.2 + 1.6 * hf(seed ^ 5)) * s;
    let center = Vec3::new(p.x, th + rad * 0.75, p.y);
    let scale = Vec3::new(rad, rad * 0.85, rad) / (1.0 + t * t).sqrt();
    let vs: Vec<Vec3> = verts
        .iter()
        .enumerate()
        .map(|(i, v)| center + *v * scale * (0.88 + 0.24 * hf(seed ^ (i as u64 * 31))))
        .collect();
    for f in faces {
        let (a, bb, c) = (vs[f[0]], vs[f[1]], vs[f[2]]);
        let n = (bb - a).cross(c - a).normalize_or_zero();
        let k = 0.75 + 0.35 * n.dot(Vec3::new(0.3, 0.9, -0.3).normalize()).max(0.0);
        let col = shade(leaf, k);
        let i0 = b.v(a, n, col, [0.02; 2]);
        let i1 = b.v(bb, n, col, [0.02; 2]);
        let i2 = b.v(c, n, col, [0.02; 2]);
        b.idx.extend_from_slice(&[i0, i1, i2]);
    }
}

fn traffic_light(b: &mut Builder, p: Vec2) {
    let pole = srgb(60, 62, 64);
    let r = 0.09;
    let top = 4.6;
    for i in 0..4 {
        let a0 = i as f32 * std::f32::consts::FRAC_PI_2;
        let a1 = a0 + std::f32::consts::FRAC_PI_2;
        let q0 = Vec3::new(p.x + a0.cos() * r, 0.0, p.y + a0.sin() * r);
        let q1 = Vec3::new(p.x + a1.cos() * r, 0.0, p.y + a1.sin() * r);
        let n = Vec3::new((a0 + 0.785).cos(), 0.0, (a0 + 0.785).sin());
        b.quad(q1, q0, q0 + Vec3::Y * top, q1 + Vec3::Y * top, n, pole, [[0.02; 2]; 4]);
    }
    boxy(b, Vec3::new(p.x, top - 0.5, p.y), Vec3::new(0.18, 0.5, 0.18), srgb(30, 30, 30));
}

fn boxy(b: &mut Builder, c: Vec3, h: Vec3, col: [f32; 4]) {
    let corners = |sx: f32, sy: f32, sz: f32| c + Vec3::new(sx * h.x, sy * h.y, sz * h.z);
    let faces: [(Vec3, [Vec3; 4]); 5] = [
        (Vec3::X, [corners(1., -1., -1.), corners(1., -1., 1.), corners(1., 1., 1.), corners(1., 1., -1.)]),
        (-Vec3::X, [corners(-1., -1., 1.), corners(-1., -1., -1.), corners(-1., 1., -1.), corners(-1., 1., 1.)]),
        (Vec3::Z, [corners(1., -1., 1.), corners(-1., -1., 1.), corners(-1., 1., 1.), corners(1., 1., 1.)]),
        (-Vec3::Z, [corners(-1., -1., -1.), corners(1., -1., -1.), corners(1., 1., -1.), corners(-1., 1., -1.)]),
        (Vec3::Y, [corners(-1., 1., -1.), corners(1., 1., -1.), corners(1., 1., 1.), corners(-1., 1., 1.)]),
    ];
    for (n, q) in faces {
        b.quad(q[0], q[1], q[2], q[3], n, col, [[0.02; 2]; 4]);
    }
}

/// One stretch of drivable road. Village streets: grass verge, gravel shoulder, narrow asphalt
/// with crumbling edges and mostly no paint. City streets: pavement, kerb and full markings.
fn street(tiles: &mut Tiles, c: Vec2, r: &Road, piece: &[Vec2], col: [f32; 4], y: f32) {
    use RoadKind::*;
    let paved_street = matches!(r.kind, Primary | Secondary | Tertiary | Residential) && !r.dirt;
    let white = srgb(236, 236, 232);
    let yellow = srgb(228, 190, 70);

    if r.dirt {
        if r.village && r.kind != Path && !r.bridge {
            tiles.at(c, Layer::Ground).strip(piece, r.width + 2.4, layer::ROAD - 0.045, srgb(112, 140, 68));
        }
        tiles.at(c, Layer::Gravel).ragged(piece, r.width, 0.3, y, col);
        return;
    }
    if r.village && paved_street {
        if !r.bridge {
            tiles.at(c, Layer::Ground).strip(piece, r.width + 5.2, layer::ROAD - 0.045, srgb(114, 142, 68));
        }
        tiles.at(c, Layer::Gravel).ragged(piece, r.width + 2.0, 0.25, layer::ROAD - 0.025, srgb(170, 160, 140));
        tiles.at(c, Layer::Road).ragged(piece, r.width, 0.13, y, col);
    } else {
        if paved_street {
            // Pavements, then a pale kerb stone at the edge of the asphalt.
            let pave = tiles.at(c, Layer::Paving);
            pave.strip(piece, r.width + 4.4, layer::ROAD - 0.02, srgb(174, 170, 162));
            pave.strip(piece, r.width + 0.36, layer::ROAD - 0.008, srgb(188, 186, 178));
        }
        let asphalt = if r.kind == Path { Layer::Paving } else { Layer::Road };
        tiles.at(c, asphalt).strip(piece, r.width, y, col);
    }

    let m = tiles.at(c, Layer::Mark);
    match r.kind {
        Motorway => {
            m.dashes(piece, 0.0, 0.2, 1000.0, 1000.0, layer::MARK, yellow);
            for off in [-r.width / 4.0, r.width / 4.0] {
                m.dashes(piece, off, 0.15, 4.0, 12.0, layer::MARK, white);
            }
            for off in [-r.width / 2.0 + 0.4, r.width / 2.0 - 0.4] {
                m.dashes(piece, off, 0.15, 1000.0, 1000.0, layer::MARK, white);
            }
        }
        // Through villages the county roads keep only a worn centre line.
        Secondary | Tertiary if r.village => m.dashes(piece, 0.0, 0.1, 2.0, 8.0, layer::MARK, srgb(156, 156, 150)),
        Primary | Secondary => {
            if r.oneway {
                m.dashes(piece, 0.0, 0.15, 3.0, 9.0, layer::MARK, white);
            } else {
                m.dashes(piece, 0.0, 0.15, 1000.0, 1000.0, layer::MARK, white);
            }
            for off in [-r.width / 2.0 + 0.35, r.width / 2.0 - 0.35] {
                m.dashes(piece, off, 0.13, 1000.0, 1000.0, layer::MARK, white);
            }
        }
        Tertiary => m.dashes(piece, 0.0, 0.13, 3.0, 9.0, layer::MARK, white),
        _ => {}
    }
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
    let mut level: Vec<[f32; 3]> = (0..w * h).map(|i| pixel(i % w, i / w)).collect();
    let (mut lw, mut lh, mut levels) = (w, h, 1);
    let mut data = Vec::new();
    loop {
        data.extend(level.iter().flat_map(|c| [c[0].clamp(0.0, 255.0) as u8, c[1].clamp(0.0, 255.0) as u8, c[2].clamp(0.0, 255.0) as u8, 255]));
        if lw == 1 && lh == 1 {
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

/// Mottled grass: broad patches, some yellower and drier, with blade-sized speckle. 32 m.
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

/// Plain render. Its corner texel is what doors and trims use.
fn plaster_texture() -> Image {
    tiled_texture(64, 64, |x, y| grey(250.0 + grain(x, y, 61) * 10.0))
}

/// Roof tiles: courses along u with staggered joints. 2 m.
fn roof_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let course = y / 16;
        let low = (y % 16) as f32 / 16.0;
        let tile = (x + course * 5) / 10;
        let joint = (x + course * 5) % 10 == 0;
        let v = 205.0 + low * 55.0 + (hf((tile as u64) << 8 | course as u64) - 0.5) * 28.0 - if joint { 30.0 } else { 0.0 } - if y % 16 == 15 { 55.0 } else { 0.0 };
        grey(v + grain(x, y, 71) * 12.0)
    })
}

/// Dark glass with a soft reflection, brighter toward one corner.
fn pane(fx: f32, fy: f32) -> [f32; 3] {
    let glint = ((0.9 - fx - fy * 0.7) * 60.0).clamp(0.0, 34.0);
    [62.0 + glint, 76.0 + glint, 94.0 + glint]
}

/// Is (fx, fy) inside the box `x0..x1`, `y0..y1`?
fn inside(fx: f32, fy: f32, x0: f32, x1: f32, y0: f32, y1: f32) -> bool {
    fx >= x0 && fx < x1 && fy >= y0 && fy < y1
}

/// A village house bay: one window with a white frame, a cross bar and a sill.
fn house_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let (fx, fy) = (x as f32 / 128.0, y as f32 / 128.0);
        if inside(fx, fy, 0.34, 0.66, 0.28, 0.68) {
            if (fx - 0.5).abs() < 0.012 || (fy - 0.40).abs() < 0.012 { grey(232.0) } else { pane(fx * 2.0 - 0.5, fy) }
        } else if inside(fx, fy, 0.31, 0.69, 0.25, 0.71) {
            grey(236.0)
        } else if inside(fx, fy, 0.30, 0.70, 0.71, 0.745) {
            grey(176.0)
        } else {
            grey(250.0 + grain(x, y, 81) * 10.0)
        }
    })
}

/// Two bays of a prefab block: a balcony with its door and parapet, then a window, between
/// the joints of the concrete panels.
fn block_texture() -> Image {
    tiled_texture(256, 128, |x, y| {
        let (fx, fy) = (x as f32 / 128.0, y as f32 / 128.0);
        let wall = grey(244.0 + grain(x, y, 91) * 16.0);
        if fy < 0.035 || !(0.012..1.988).contains(&fx) || (fx - 1.0).abs() < 0.012 {
            return grey(178.0);
        }
        if fx < 1.0 {
            if inside(fx, fy, 0.08, 0.92, 0.58, 0.97) {
                // Parapet: painted sheet with a rail on top, a slab underneath.
                let rib = if (x % 12) < 2 { -22.0 } else { 0.0 };
                if fy < 0.62 || fy > 0.93 { grey(150.0) } else { grey(206.0 + rib) }
            } else if inside(fx, fy, 0.12, 0.88, 0.16, 0.58) {
                if (fx - 0.40).abs() < 0.012 || (fx - 0.64).abs() < 0.012 { grey(214.0) } else { pane(fx, fy) }
            } else if inside(fx, fy, 0.08, 0.92, 0.10, 0.58) {
                // The shade inside the loggia.
                grey(128.0)
            } else {
                wall
            }
        } else {
            let fx = fx - 1.0;
            if inside(fx, fy, 0.24, 0.76, 0.28, 0.72) {
                if (fx - 0.5).abs() < 0.015 { grey(220.0) } else { pane(fx, fy) }
            } else if inside(fx, fy, 0.22, 0.78, 0.25, 0.76) {
                grey(222.0)
            } else {
                wall
            }
        }
    })
}

/// An old-town bay: a tall window in a pale stone surround with a lintel, and a cornice at
/// each floor.
fn old_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let (fx, fy) = (x as f32 / 128.0, y as f32 / 128.0);
        if fy < 0.045 {
            grey(255.0)
        } else if fy < 0.075 {
            grey(186.0)
        } else if inside(fx, fy, 0.34, 0.66, 0.26, 0.80) {
            if (fx - 0.5).abs() < 0.014 || (fy - 0.42).abs() < 0.012 { grey(214.0) } else { pane(fx * 2.0 - 0.5, fy) }
        } else if inside(fx, fy, 0.28, 0.72, 0.17, 0.215) || inside(fx, fy, 0.28, 0.72, 0.81, 0.85) {
            grey(255.0)
        } else if inside(fx, fy, 0.29, 0.71, 0.215, 0.81) {
            grey(250.0)
        } else {
            grey(226.0 + grain(x, y, 101) * 14.0)
        }
    })
}

/// A curtain wall: panes in thin mullions with a darker band at each floor.
fn glass_texture() -> Image {
    tiled_texture(128, 128, |x, y| {
        let (fx, fy) = (x as f32 / 128.0, y as f32 / 128.0);
        if x % 43 < 2 {
            grey(238.0)
        } else if fy < 0.2 {
            grey(if fy < 0.025 { 238.0 } else { 118.0 })
        } else {
            let sky = 150.0 + 70.0 * (1.0 - fy) + 24.0 * hf((x / 43) as u64 + 3) + if (fx + fy * 0.6) % 0.9 < 0.18 { 26.0 } else { 0.0 };
            grey(sky)
        }
    })
}

/// Extra trees: OSM maps only a few. Parks and forests get filled; streets get lined.
fn planted_trees(map: &Map) -> Vec<Vec2> {
    let mut out = map.trees.clone();
    let blocked = |p: Vec2| map.road_at(p).is_some() || map.buildings_near(p).any(|b| p.cmpge(b.min - 1.5).all() && p.cmple(b.max + 1.5).all() && point_in_polygon(p, &b.ring));
    let mut seed = 1u64;
    for l in &map.land {
        let spacing = match l.kind {
            LandKind::Forest => 9.0,
            LandKind::Grass | LandKind::Cemetery => 22.0,
            LandKind::Orchard => 8.0,
            _ => continue,
        };
        let (mut min, mut max) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for p in &l.ring {
            min = min.min(*p);
            max = max.max(*p);
        }
        let area = (max - min).x * (max - min).y;
        if area > 4.0e6 {
            continue; // huge forests are only drawn as ground; trees there would be too many
        }
        let mut y = min.y;
        while y < max.y {
            let mut x = min.x;
            while x < max.x {
                seed += 1;
                let p = Vec2::new(x + (hf(seed) - 0.5) * spacing * 0.8, y + (hf(seed ^ 77) - 0.5) * spacing * 0.8);
                if point_in_polygon(p, &l.ring) && !blocked(p) {
                    out.push(p);
                }
                x += spacing;
            }
            y += spacing;
        }
    }
    // Street trees along the city's main and side streets.
    for r in &map.roads {
        if !matches!(r.kind, RoadKind::Primary | RoadKind::Secondary | RoadKind::Tertiary | RoadKind::Residential) || r.dirt {
            continue;
        }
        let mut t = 0.0;
        for s in r.pts.windows(2) {
            let len = s[0].distance(s[1]);
            let d = (s[1] - s[0]).normalize_or_zero();
            while t < len {
                seed += 1;
                for side in [-1.0, 1.0] {
                    if hf(seed ^ side as u64) < 0.45 {
                        continue;
                    }
                    // Village trees are fewer and stand back in the yards, behind the fences.
                    if r.village && hf(seed ^ side as u64 ^ 0x51) < 0.6 {
                        continue;
                    }
                    let back = if r.village { 4.4 + 3.0 * hf(seed ^ side as u64 ^ 0x9A) } else { 2.6 };
                    let p = s[0] + d * t + d.perp() * side * (r.width / 2.0 + back);
                    if !blocked(p) {
                        out.push(p);
                    }
                }
                t += 13.0 + 6.0 * hf(seed);
            }
            t -= len;
        }
    }
    out
}

#[derive(Resource)]
pub struct WorldInfo {
    pub tiles: usize,
    pub trees: usize,
}

pub fn build(mut commands: Commands, map: Res<crate::MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    let map = &map.0;
    let mut tiles = Tiles::default();

    // A wide field under everything.
    let pad = 3000.0;
    let base = base_ground(map.min - pad, map.max + pad);

    for (i, l) in map.land.iter().enumerate() {
        let c = centroid(&l.ring);
        let col = land_color(l.kind, hash(i as u64));
        if l.kind == LandKind::Farmland {
            // Crop rows run along the field's longest side.
            let n = l.ring.len();
            let side = (0..n).map(|i| l.ring[(i + 1) % n] - l.ring[i]).max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
            let u = side.unwrap_or(Vec2::X).normalize_or(Vec2::X);
            let s = Layer::Field.scale();
            tiles.at(c, Layer::Field).flat_uv(&l.ring, land_y(l.kind), col, |p| [p.dot(u) / s, p.dot(u.perp()) / s]);
        } else {
            tiles.at(c, Layer::Ground).flat(&l.ring, land_y(l.kind), col);
        }
    }
    let water_col = srgb(58, 92, 112);
    for ring in &map.water {
        tiles.at(centroid(ring), Layer::Water).flat(ring, layer::WATER, water_col);
    }
    for (w, pts) in &map.rivers {
        if *w >= 2.0 {
            let c = pts[pts.len() / 2];
            // Banks first, then water: ditches read as dark lines.
            tiles.at(c, Layer::Water).strip(pts, *w, layer::WATER - 0.01, water_col);
        }
    }

    for r in &map.roads {
        let col = road_color(r);
        let y = road_y(r);
        // Long roads are split so each piece lands in the tile it crosses.
        for piece in r.pts.chunks(8).enumerate().map(|(i, c)| {
            let start = i * 8;
            let end = (start + c.len() + 1).min(r.pts.len());
            &r.pts[start..end]
        }) {
            if piece.len() < 2 {
                continue;
            }
            let c = piece[piece.len() / 2];
            match r.kind {
                RoadKind::Rail => {
                    let b = tiles.at(c, Layer::Road);
                    b.strip(piece, r.width, y, col);
                    let m = tiles.at(c, Layer::Mark);
                    for off in [-0.72, 0.72] {
                        m.dashes(piece, off, 0.1, 1000.0, 1000.0, y + 0.06, srgb(150, 150, 155));
                    }
                }
                RoadKind::Tram => {
                    let m = tiles.at(c, Layer::Mark);
                    for off in [-0.72, 0.72] {
                        m.dashes(piece, off, 0.1, 1000.0, 1000.0, layer::MARK + 0.01, srgb(140, 140, 146));
                    }
                }
                _ => street(&mut tiles, c, r, piece, col, y),
            }
        }
    }
    for b in &map.bumps {
        speed_bump(tiles.at(b.pos, Layer::Mark), b);
    }

    for (i, bl) in map.buildings.iter().enumerate() {
        building(&mut tiles, map, bl, hash(i as u64 ^ 0xB1D));
    }
    let trees = planted_trees(map);
    for (i, p) in trees.iter().enumerate() {
        tree(tiles.at(*p, Layer::Tree), *p, hash(i as u64 ^ 0x7EE));
    }
    for p in &map.signals {
        traffic_light(tiles.at(*p, Layer::Tree), *p);
    }

    let mut surface = |tex: Option<Image>, rough: f32, reflectance: f32| {
        let base_color_texture = tex.map(|t| images.add(t));
        mats.add(StandardMaterial { base_color: Color::WHITE, base_color_texture, perceptual_roughness: rough, reflectance, cull_mode: None, ..default() })
    };
    let ground_mat = surface(Some(grass_texture()), 0.95, 0.2);
    let materials: HashMap<Layer, Handle<StandardMaterial>> = HashMap::from([
        (Layer::Ground, ground_mat.clone()),
        (Layer::Field, surface(Some(field_texture()), 0.95, 0.2)),
        (Layer::Water, surface(None, 0.06, 0.7)),
        (Layer::Paving, surface(Some(paving_texture()), 0.9, 0.25)),
        (Layer::Gravel, surface(Some(gravel_texture()), 0.95, 0.2)),
        (Layer::Road, surface(Some(asphalt_texture()), 0.85, 0.3)),
        (Layer::Mark, surface(None, 0.7, 0.5)),
        (Layer::Plain, surface(Some(plaster_texture()), 0.9, 0.3)),
        (Layer::House, surface(Some(house_texture()), 0.9, 0.3)),
        (Layer::Block, surface(Some(block_texture()), 0.9, 0.3)),
        (Layer::Old, surface(Some(old_texture()), 0.9, 0.3)),
        (Layer::Glass, surface(Some(glass_texture()), 0.25, 0.6)),
        (Layer::Roof, surface(Some(roof_texture()), 0.8, 0.25)),
        (Layer::Tree, surface(None, 0.9, 0.5)),
    ]);

    if let Some(m) = base.mesh() {
        commands.spawn((Mesh3d(meshes.add(m)), MeshMaterial3d(ground_mat.clone()), NotShadowCaster));
    }
    let count = tiles.map.len();
    for ((_, layer), b) in tiles.map {
        let Some(mesh) = b.mesh() else { continue };
        let mut e = commands.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(materials[&layer].clone())));
        if matches!(layer, Layer::Ground | Layer::Field | Layer::Water | Layer::Paving | Layer::Gravel | Layer::Road | Layer::Mark) {
            e.insert(NotShadowCaster);
        }
    }
    commands.insert_resource(WorldInfo { tiles: count, trees: trees.len() });
}

//! Turns the map into 3D: tiles of merged meshes for ground, water, roads, markings,
//! buildings and trees. Built once at start-up.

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

    /// A flat polygon at height y, facing up.
    fn flat(&mut self, ring: &[Vec2], y: f32, col: [f32; 4], uv: [f32; 2]) {
        if ring.len() < 3 {
            return;
        }
        let flat: Vec<f64> = ring.iter().flat_map(|p| [p.x as f64, p.y as f64]).collect();
        let Ok(tris) = earcutr::earcut(&flat, &[], 2) else { return };
        let base = self.pos.len() as u32;
        for p in ring {
            self.v(Vec3::new(p.x, y, p.y), Vec3::Y, col, uv);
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

    /// A strip of width `w` along a polyline at height y, with round joins.
    fn strip(&mut self, pts: &[Vec2], w: f32, y: f32, col: [f32; 4]) {
        let h = w / 2.0;
        for s in pts.windows(2) {
            let d = (s[1] - s[0]).normalize_or_zero();
            if d == Vec2::ZERO {
                continue;
            }
            let n = d.perp() * h;
            let p = |v: Vec2| Vec3::new(v.x, y, v.y);
            self.quad(p(s[0] + n), p(s[1] + n), p(s[1] - n), p(s[0] - n), Vec3::Y, col, [[0.0; 2]; 4]);
        }
        if w > 1.5 {
            for p in pts.iter() {
                self.disc(*p, h, y, col);
            }
        }
    }

    fn disc(&mut self, c: Vec2, r: f32, y: f32, col: [f32; 4]) {
        let n = 10;
        let center = self.v(Vec3::new(c.x, y, c.y), Vec3::Y, col, [0.0; 2]);
        let first = self.pos.len() as u32;
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            self.v(Vec3::new(c.x + a.cos() * r, y, c.y + a.sin() * r), Vec3::Y, col, [0.0; 2]);
        }
        for i in 0..n {
            let (a, b) = (first + i, first + (i + 1) % n);
            self.idx.extend_from_slice(&[center, b, a]);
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
                    let p = |v: Vec2| Vec3::new(v.x, y, v.y);
                    self.quad(p(p0 + n * w / 2.0), p(p1 + n * w / 2.0), p(p1 - n * w / 2.0), p(p0 - n * w / 2.0), Vec3::Y, col, [[0.0; 2]; 4]);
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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Layer {
    Ground,
    Water,
    Road,
    Mark,
    Building,
    Tree,
}

#[derive(Default)]
struct Tiles {
    map: HashMap<((i32, i32), Layer), Builder>,
}

impl Tiles {
    fn at(&mut self, p: Vec2, l: Layer) -> &mut Builder {
        let k = ((p.x / TILE).floor() as i32, (p.y / TILE).floor() as i32);
        self.map.entry((k, l)).or_default()
    }
}

fn centroid(r: &[Vec2]) -> Vec2 {
    r.iter().copied().sum::<Vec2>() / r.len() as f32
}

fn land_color(k: LandKind, seed: u64) -> [f32; 4] {
    match k {
        LandKind::Grass => srgb(104, 140, 70),
        LandKind::Forest => srgb(66, 98, 50),
        LandKind::Farmland => match seed % 4 {
            0 => srgb(132, 112, 78),
            1 => srgb(170, 158, 98),
            2 => srgb(118, 146, 74),
            _ => srgb(146, 136, 90),
        },
        LandKind::Residential => srgb(122, 134, 96),
        LandKind::Industrial => srgb(140, 137, 128),
        LandKind::Parking => srgb(92, 92, 94),
        LandKind::Meadow => srgb(128, 148, 84),
        LandKind::Cemetery => srgb(96, 124, 78),
        LandKind::Pitch => srgb(78, 140, 66),
        LandKind::Orchard => srgb(106, 134, 66),
    }
}

fn road_color(r: &Road) -> [f32; 4] {
    if r.dirt {
        return srgb(128, 108, 80);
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

fn convex(r: &[Vec2]) -> bool {
    let n = r.len();
    let mut sign = 0.0f32;
    for i in 0..n {
        let a = r[i];
        let b = r[(i + 1) % n];
        let c = r[(i + 2) % n];
        let cr = (b - a).perp_dot(c - b);
        if cr.abs() < 1e-3 {
            continue;
        }
        if sign == 0.0 {
            sign = cr.signum();
        } else if cr.signum() != sign {
            return false;
        }
    }
    true
}

fn building(b: &mut Builder, bl: &Building, seed: u64) {
    let pick = |list: &[(u8, u8, u8)]| {
        let (r, g, bb) = list[(seed % list.len() as u64) as usize];
        srgb(r, g, bb)
    };
    let (wall, roof, windows) = match bl.kind {
        BuildingKind::House => (
            pick(&[(236, 224, 196), (232, 214, 160), (230, 196, 166), (236, 236, 232), (214, 208, 196), (226, 206, 186), (196, 214, 200)]),
            pick(&[(156, 72, 44), (140, 64, 40), (112, 70, 52), (96, 96, 100), (168, 86, 52)]),
            true,
        ),
        BuildingKind::Apartments => (
            pick(&[(214, 208, 194), (200, 196, 184), (226, 198, 120), (166, 186, 200), (222, 214, 196), (210, 170, 140)]),
            srgb(120, 120, 120),
            true,
        ),
        BuildingKind::Industrial => (pick(&[(184, 184, 176), (166, 170, 172), (196, 190, 176)]), pick(&[(140, 140, 140), (112, 124, 136)]), false),
        BuildingKind::Church => (srgb(240, 232, 214), srgb(70, 104, 90), true),
        BuildingKind::Commercial => (pick(&[(206, 210, 214), (190, 200, 206), (224, 220, 210)]), srgb(130, 130, 132), true),
        BuildingKind::Other => (
            pick(&[(226, 214, 190), (218, 202, 170), (206, 200, 190), (232, 222, 200), (200, 180, 150)]),
            pick(&[(150, 72, 46), (120, 120, 120), (110, 74, 56)]),
            true,
        ),
    };
    let ring = &bl.ring;
    let n = ring.len();
    // Counter-clockwise (seen from above with z south) so walls face out.
    let area: f32 = (0..n).map(|i| ring[i].perp_dot(ring[(i + 1) % n])).sum::<f32>() / 2.0;
    let ccw = area > 0.0;
    let h = bl.height;
    let floor = 3.1;
    let mut along = 0.0;
    for i in 0..n {
        let (a, c) = if ccw { (ring[(i + 1) % n], ring[i]) } else { (ring[i], ring[(i + 1) % n]) };
        let len = a.distance(c);
        if len < 0.01 {
            continue;
        }
        let d = (c - a) / len;
        let mut nrm = Vec3::new(d.y, 0.0, -d.x);
        // Face away from the middle of the building, whichever way the outline runs.
        let mid = (a + c) / 2.0 - centroid(ring);
        if nrm.x * mid.x + nrm.z * mid.y < 0.0 {
            nrm = -nrm;
        }
        // Light falls a little differently on each wall.
        let k = 0.9 + 0.1 * nrm.dot(Vec3::new(0.3, 0.0, -0.95).normalize()).abs();
        let col = shade(wall, k);
        let (u0, u1, v1) = if windows { (along / 3.4, (along + len) / 3.4, h / floor) } else { (0.02, 0.02, 0.02) };
        b.quad(
            Vec3::new(a.x, 0.0, a.y),
            Vec3::new(c.x, 0.0, c.y),
            Vec3::new(c.x, h, c.y),
            Vec3::new(a.x, h, a.y),
            nrm,
            col,
            [[u0, v1], [u1, v1], [u1, 0.0], [u0, 0.0]],
        );
        along += len;
    }
    // Roofs: small convex houses get a hipped roof, the rest are flat.
    let pitched = matches!(bl.kind, BuildingKind::House | BuildingKind::Other | BuildingKind::Church) && n <= 12 && convex(ring) && (bl.max - bl.min).max_element() < 40.0;
    if pitched {
        let c = centroid(ring);
        let rise = ((bl.max - bl.min).min_element() * 0.35).clamp(1.5, if bl.kind == BuildingKind::Church { 9.0 } else { 3.5 });
        let apex = Vec3::new(c.x, h + rise, c.y);
        for i in 0..n {
            let (a, cc) = if ccw { (ring[(i + 1) % n], ring[i]) } else { (ring[i], ring[(i + 1) % n]) };
            let pa = Vec3::new(a.x, h, a.y);
            let pc = Vec3::new(cc.x, h, cc.y);
            let nrm = (pc - pa).cross(apex - pa).normalize_or_zero();
            let nrm = if nrm.y < 0.0 { -nrm } else { nrm };
            let k = 0.85 + 0.15 * nrm.dot(Vec3::new(0.3, 0.8, -0.5).normalize()).max(0.0);
            let i0 = b.v(pa, nrm, shade(roof, k), [0.02, 0.02]);
            let i1 = b.v(pc, nrm, shade(roof, k), [0.02, 0.02]);
            let i2 = b.v(apex, nrm, shade(roof, k), [0.02, 0.02]);
            b.idx.extend_from_slice(&[i0, i2, i1]);
        }
    } else {
        b.flat(ring, h, roof, [0.02, 0.02]);
        // A parapet edge, lighter.
        if bl.kind == BuildingKind::Apartments || bl.kind == BuildingKind::Commercial {
            b.strip(&ring.iter().copied().chain(std::iter::once(ring[0])).collect::<Vec<_>>(), 0.4, h + 0.05, shade(wall, 0.95));
        }
    }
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

/// Window texture: plaster with one window per tile; the corner texel is plain plaster.
fn wall_texture() -> Image {
    let n = 64u32;
    let mut data = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 / n as f32, y as f32 / n as f32);
            let window = (0.28..0.72).contains(&fx) && (0.25..0.72).contains(&fy);
            let frame = (0.24..0.76).contains(&fx) && (0.21..0.76).contains(&fy) && !window;
            let sill = (0.22..0.78).contains(&fx) && (0.72..0.8).contains(&fy);
            let c: [u8; 3] = if window {
                let glint = if fx + fy * 0.5 < 0.62 { 18 } else { 0 };
                [52 + glint, 64 + glint, 78 + glint]
            } else if frame {
                [235, 235, 232]
            } else if sill {
                [200, 200, 196]
            } else {
                [255, 255, 255]
            };
            let i = ((y * n + x) * 4) as usize;
            data[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let mut img = Image::new(Extent3d { width: n, height: n, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..default()
    });
    img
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
                    let p = s[0] + d * t + d.perp() * side * (r.width / 2.0 + 2.6);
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
    let mut base = Builder::default();
    let pad = 3000.0;
    let (lo, hi) = (map.min - pad, map.max + pad);
    base.quad(
        Vec3::new(lo.x, layer::BASE, lo.y),
        Vec3::new(hi.x, layer::BASE, lo.y),
        Vec3::new(hi.x, layer::BASE, hi.y),
        Vec3::new(lo.x, layer::BASE, hi.y),
        Vec3::Y,
        srgb(132, 140, 88),
        [[0.0; 2]; 4],
    );

    for (i, l) in map.land.iter().enumerate() {
        let c = centroid(&l.ring);
        let col = land_color(l.kind, hash(i as u64));
        tiles.at(c, Layer::Ground).flat(&l.ring, land_y(l.kind), col, [0.0; 2]);
    }
    let water_col = srgb(58, 92, 112);
    for ring in &map.water {
        tiles.at(centroid(ring), Layer::Water).flat(ring, layer::WATER, water_col, [0.0; 2]);
    }
    for (w, pts) in &map.rivers {
        if *w >= 2.0 {
            let c = pts[pts.len() / 2];
            // Banks first, then water: ditches read as dark lines.
            tiles.at(c, Layer::Water).strip(pts, *w, layer::WATER - 0.01, water_col);
        }
    }

    let white = srgb(236, 236, 232);
    let yellow = srgb(228, 190, 70);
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
                _ => {
                    // Sidewalks with a kerb along city streets.
                    if matches!(r.kind, RoadKind::Primary | RoadKind::Secondary | RoadKind::Tertiary | RoadKind::Residential) && !r.dirt {
                        tiles.at(c, Layer::Road).strip(piece, r.width + 4.2, layer::ROAD - 0.02, srgb(168, 164, 156));
                    }
                    tiles.at(c, Layer::Road).strip(piece, r.width, y, col);
                    if r.dirt {
                        continue;
                    }
                    let m = tiles.at(c, Layer::Mark);
                    match r.kind {
                        RoadKind::Motorway => {
                            m.dashes(piece, 0.0, 0.2, 1000.0, 1000.0, layer::MARK, yellow);
                            for off in [-r.width / 4.0, r.width / 4.0] {
                                m.dashes(piece, off, 0.15, 4.0, 12.0, layer::MARK, white);
                            }
                            for off in [-r.width / 2.0 + 0.4, r.width / 2.0 - 0.4] {
                                m.dashes(piece, off, 0.15, 1000.0, 1000.0, layer::MARK, white);
                            }
                        }
                        RoadKind::Primary | RoadKind::Secondary => {
                            if r.oneway {
                                m.dashes(piece, 0.0, 0.15, 3.0, 9.0, layer::MARK, white);
                            } else {
                                m.dashes(piece, 0.0, 0.15, 1000.0, 1000.0, layer::MARK, white);
                            }
                            for off in [-r.width / 2.0 + 0.35, r.width / 2.0 - 0.35] {
                                m.dashes(piece, off, 0.13, 1000.0, 1000.0, layer::MARK, white);
                            }
                        }
                        RoadKind::Tertiary => m.dashes(piece, 0.0, 0.13, 3.0, 9.0, layer::MARK, white),
                        _ => {}
                    }
                }
            }
        }
    }

    for (i, bl) in map.buildings.iter().enumerate() {
        building(tiles.at(centroid(&bl.ring), Layer::Building), bl, hash(i as u64 ^ 0xB1D));
    }
    let trees = planted_trees(map);
    for (i, p) in trees.iter().enumerate() {
        tree(tiles.at(*p, Layer::Tree), *p, hash(i as u64 ^ 0x7EE));
    }
    for p in &map.signals {
        traffic_light(tiles.at(*p, Layer::Tree), *p);
    }

    let wall_tex = images.add(wall_texture());
    let ground_mat = mats.add(StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.95, reflectance: 0.2, cull_mode: None, ..default() });
    let water_mat = mats.add(StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.06, reflectance: 0.7, cull_mode: None, ..default() });
    let road_mat = mats.add(StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.85, reflectance: 0.3, cull_mode: None, ..default() });
    let mark_mat = mats.add(StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.7, cull_mode: None, ..default() });
    let building_mat = mats.add(StandardMaterial { base_color: Color::WHITE, base_color_texture: Some(wall_tex), perceptual_roughness: 0.9, cull_mode: None, ..default() });
    let tree_mat = mats.add(StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.9, cull_mode: None, ..default() });

    if let Some(m) = base.mesh() {
        commands.spawn((Mesh3d(meshes.add(m)), MeshMaterial3d(ground_mat.clone()), NotShadowCaster));
    }
    let count = tiles.map.len();
    for ((_, layer), b) in tiles.map {
        let Some(mesh) = b.mesh() else { continue };
        let mat = match layer {
            Layer::Ground => ground_mat.clone(),
            Layer::Water => water_mat.clone(),
            Layer::Road => road_mat.clone(),
            Layer::Mark => mark_mat.clone(),
            Layer::Building => building_mat.clone(),
            Layer::Tree => tree_mat.clone(),
        };
        let mut e = commands.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(mat)));
        if !matches!(layer, Layer::Building | Layer::Tree) {
            e.insert(NotShadowCaster);
        }
    }
    commands.insert_resource(WorldInfo { tiles: count, trees: trees.len() });
}

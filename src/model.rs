//! The car's 3D model, built from code: a black five-door Golf 6 GTI, plus the sky reflections
//! its paint needs. The body is one smooth shell; openings (arches, windows, lamps, grilles) are
//! cut out of it, so every edge follows the bodywork. Fine lines are projected onto the shell.
//! Car frame: +x forward, +y up, +z right, origin on the road under the centre of gravity.

use super::{Car, PrimitiveTopology, RenderAssetUsages, WHEEL_R};
use bevy::asset::uuid_handle;
use bevy::gltf::GltfMaterialName;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::{EnvironmentMapLight, GeneratedEnvironmentMapLight, NotShadowCaster, NotShadowReceiver};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};
use bevy::world_serialization::{WorldAssetRoot, WorldInstanceReady};
use std::f32::consts::{FRAC_PI_2, TAU};

#[derive(Component)]
pub struct Wheel {
    pub front: bool,
}

/// Brake parts: they steer with the wheel but don't spin.
#[derive(Component)]
pub struct Hub {
    front: bool,
}

#[derive(Component)]
pub struct Body;

/// The code-built body and wheel parts, hidden when the local test model takes over.
#[derive(Component)]
struct Procedural;

/// The front lip fitted to the local model's bumper, shown when that model takes over.
#[derive(Component)]
struct ModelLip;

/// The local test model's scene root.
#[derive(Component)]
struct LocalModel;

const AXLE_F: f32 = 1.02;
const AXLE_R: f32 = -1.56;
const TRACK: f32 = 0.77;
const ARCH_R: f32 = 0.338;
/// How far the body sits down over its wheels; the arches are cut this much higher to stay centred.
const DROP: f32 = 0.018;
/// Wheel rim size, 1 = a rim edge of 0.23 m radius.
const RIM: f32 = 1.15;
/// The garage alloys on the model's wheels: shrunk to sit inside its tyre, and moved along the axle
/// (outwards) to line up with its rim's face.
const MODEL_RIM_SCALE: f32 = 0.92;
const MODEL_RIM_Z: f32 = 0.0;
/// Exhaust tips across the car: one round tip at each end of the diffuser, as on the
/// user's car (and every standard Mk6 GTI).
const EXHAUSTS: [f32; 2] = [-0.56, 0.56];
const SHADOW: Handle<Image> = uuid_handle!("0f3a8f5e-6d1c-4b0e-8a6e-52c7c1a9be02");
const HONEYCOMB: Handle<Image> = uuid_handle!("6b1d5a52-2f0e-4a49-9a3e-7c50a4f3d601");
/// Strength of the sky's light and reflections, in cd/m2. At the camera's exposure (ev100 12.7)
/// this makes the reflected sky as bright as the one drawn behind the car.
const SKY_LIGHT: f32 = 8000.0;

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, (add_honeycomb, add_shadow)).add_systems(Update, (add_reflections, load_local_model, splash_ready)).add_systems(PostUpdate, (orbit_camera.before(TransformSystems::Propagate), probe_car));
}

// ---------------------------------------------------------------- surfaces

#[derive(Clone, Copy)]
struct Vtx {
    p: Vec3,
    n: Vec3,
}

impl Vtx {
    fn mix(self, o: Vtx, t: f32) -> Vtx {
        Vtx { p: self.p.lerp(o.p, t), n: self.n.lerp(o.n, t).normalize_or(self.n) }
    }
}

type Tri = [Vtx; 3];

/// A bag of triangles with their own normals.
#[derive(Default, Clone)]
struct Surf(Vec<Tri>);

impl Surf {
    fn tri(&mut self, a: Vec3, b: Vec3, c: Vec3) {
        let n = (b - a).cross(c - a);
        if n.length_squared() > 1e-14 {
            let n = n.normalize();
            self.0.push([a, b, c].map(|p| Vtx { p, n }));
        }
    }

    fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3) {
        self.tri(a, b, c);
        self.tri(a, c, d);
    }

    /// A sheet through a grid of points, rows joined in order.
    fn grid(&mut self, rows: &[Vec<Vec3>]) {
        for r in rows.windows(2) {
            for i in 1..r[0].len() {
                self.quad(r[0][i - 1], r[0][i], r[1][i], r[1][i - 1]);
            }
        }
    }

    fn add(&mut self, o: Surf) {
        self.0.extend(o.0);
    }

    fn map(mut self, f: impl Fn(Vtx) -> Vtx) -> Surf {
        for t in &mut self.0 {
            *t = t.map(&f);
        }
        self
    }

    fn moved(self, by: Vec3) -> Surf {
        self.map(|v| Vtx { p: v.p + by, n: v.n })
    }

    fn turned(self, q: Quat) -> Surf {
        self.map(|v| Vtx { p: q * v.p, n: q * v.n })
    }

    /// Turns every triangle to face away from a point inside, chosen for its centre.
    fn facing_from(mut self, inside: impl Fn(Vec3) -> Vec3) -> Surf {
        for t in &mut self.0 {
            let c = (t[0].p + t[1].p + t[2].p) / 3.0;
            if t[0].n.dot(c - inside(c)) < 0.0 {
                t.swap(1, 2);
                for v in t {
                    v.n = -v.n;
                }
            }
        }
        self
    }

    /// Turns every triangle to face away from the spine of the car.
    fn outward(self) -> Surf {
        self.facing_from(|c| Vec3::new(c.x.clamp(-1.7, 0.9), 0.62, 0.0))
    }

    /// Smooth normals, keeping a hard edge where faces meet at more than `deg` degrees.
    fn smooth(mut self, deg: f32) -> Surf {
        let key = |p: Vec3| (p * 5000.0).round().as_ivec3();
        let mut at: HashMap<IVec3, Vec<Vec3>> = HashMap::default();
        for t in &self.0 {
            let n = (t[1].p - t[0].p).cross(t[2].p - t[0].p);
            for v in t {
                at.entry(key(v.p)).or_default().push(n);
            }
        }
        let limit = deg.to_radians().cos();
        for t in &mut self.0 {
            let face = t[0].n;
            for v in t {
                let sum: Vec3 = at[&key(v.p)].iter().filter(|n| n.normalize_or_zero().dot(face) > limit).sum();
                v.n = sum.normalize_or(face);
            }
        }
        self
    }

    /// Cuts the surface along f = 0, looking only at triangles `pick` accepts. Returns what is
    /// left, what was cut out (f < 0) and the edge between them.
    fn carve(self, fine: u32, pick: impl Fn(Vec3, Vec3) -> bool, f: impl Fn(Vec3) -> f32) -> (Surf, Surf, Vec<[Vtx; 2]>) {
        let (mut out, mut inn, mut cut) = (Surf::default(), Surf::default(), Vec::new());
        let mut todo: Vec<(Tri, u32)> = Vec::new();
        for t in self.0 {
            if pick((t[0].p + t[1].p + t[2].p) / 3.0, t[0].n + t[1].n + t[2].n) { todo.push((t, fine)) } else { out.0.push(t) }
        }
        while let Some((t, level)) = todo.pop() {
            let d = t.map(|v| f(v.p));
            let size = t[0].p.distance(t[1].p).max(t[1].p.distance(t[2].p)).max(t[2].p.distance(t[0].p));
            let crosses = d.iter().any(|&d| d < 0.0) != d.iter().all(|&d| d < 0.0);
            if level > 0 && size > 0.024 && (crosses || d.iter().any(|d| d.abs() < size * 0.2)) {
                let (ab, bc, ca) = (t[0].mix(t[1], 0.5), t[1].mix(t[2], 0.5), t[2].mix(t[0], 0.5));
                todo.extend([[t[0], ab, ca], [ab, t[1], bc], [ca, bc, t[2]], [ab, bc, ca]].map(|t| (t, level - 1)));
                continue;
            }
            if d.iter().all(|&d| d >= 0.0) {
                out.0.push(t);
                continue;
            }
            if d.iter().all(|&d| d < 0.0) {
                inn.0.push(t);
                continue;
            }
            // One corner is alone on its side of the line.
            let k = (0..3).find(|&k| (d[k] < 0.0) != (d[(k + 1) % 3] < 0.0) && (d[k] < 0.0) != (d[(k + 2) % 3] < 0.0)).unwrap_or(0);
            let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            let (da, db, dc) = (d[k], d[(k + 1) % 3], d[(k + 2) % 3]);
            let (p, q) = (a.mix(b, da / (da - db)), a.mix(c, da / (da - dc)));
            let (one, two) = if da < 0.0 { (&mut inn, &mut out) } else { (&mut out, &mut inn) };
            one.0.push([a, p, q]);
            two.0.extend([[p, b, c], [p, c, q]]);
            cut.push([p, q]);
        }
        (out, inn, cut)
    }

    fn mesh(self) -> Mesh {
        let vs: Vec<Vtx> = self.0.into_iter().flatten().collect();
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, vs.iter().map(|v| v.p.to_array()).collect::<Vec<_>>());
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vs.iter().map(|v| v.n.to_array()).collect::<Vec<_>>());
        // Flat from the front, for the honeycomb: one tile is 52 x 30 mm.
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, vs.iter().map(|v| [v.p.z / 0.052, v.p.y / 0.030]).collect::<Vec<_>>());
        m
    }
}

/// The side walls of an opening: its edge pushed along `by`.
fn walls(cut: &[[Vtx; 2]], by: impl Fn(Vec3) -> Vec3) -> Surf {
    let mut s = Surf::default();
    for [a, b] in cut {
        s.quad(a.p, b.p, b.p + by(b.p), a.p + by(a.p));
    }
    s
}

/// Spins a profile of (radius, z) points round the z axis.
fn revolve(profile: &[(f32, f32)], segs: usize, crease: f32) -> Surf {
    let rows: Vec<Vec<Vec3>> = profile.iter().map(|&(r, z)| (0..=segs).map(|i| (Vec2::from_angle((i % segs) as f32 / segs as f32 * TAU) * r).extend(z)).collect()).collect();
    let mut s = Surf::default();
    s.grid(&rows);
    s.smooth(crease)
}

/// A rounded box: a ball for k = 1, squarer as k falls towards 0.
fn blob(half: Vec3, k: f32) -> Surf {
    let pw = |v: f32| v.signum() * v.abs().powf(k);
    // Boxy or small parts need fewer steps.
    let (rings, segs) = if k < 0.4 || half.max_element() < 0.05 { (6, 8) } else { (8, 16) };
    let rows: Vec<Vec<Vec3>> = (0..=rings)
        .map(|i| {
            let (sv, cv) = (-FRAC_PI_2 + i as f32 / rings as f32 * FRAC_PI_2 * 2.0).sin_cos();
            let cv = cv.max(0.0);
            (0..=segs)
                .map(|j| {
                    let (su, cu) = ((j % segs) as f32 / segs as f32 * TAU).sin_cos();
                    half * Vec3::new(pw(cv) * pw(cu), pw(sv), pw(cv) * pw(su))
                })
                .collect()
        })
        .collect();
    let mut s = Surf::default();
    s.grid(&rows);
    s.facing_from(|_| Vec3::ZERO).smooth(50.0)
}

/// Distance to a polygon's edge, negative inside, with corners rounded outwards by `r`.
fn poly(p: Vec2, pts: &[(f32, f32)], r: f32) -> f32 {
    let v = |i: usize| Vec2::new(pts[i].0, pts[i].1);
    let (mut d, mut inside) = (f32::MAX, false);
    for i in 0..pts.len() {
        let (a, b) = (v(i), v((i + 1) % pts.len()));
        d = d.min(crate::map::closest_on_segment(p, a, b).distance(p));
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            inside = !inside;
        }
    }
    (if inside { -d } else { d }) - r
}

/// A smooth curve through points sorted by x (Catmull-Rom slopes, held flat past the ends).
fn curve(pts: &[(f32, f32)], x: f32) -> f32 {
    let n = pts.len();
    if x <= pts[0].0 {
        return pts[0].1;
    }
    if x >= pts[n - 1].0 {
        return pts[n - 1].1;
    }
    let i = (1..n).find(|&i| x <= pts[i].0).unwrap_or(n - 1) - 1;
    let slope = |i: usize| {
        let (a, b) = (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)]);
        (b.1 - a.1) / (b.0 - a.0)
    };
    let (a, b) = (pts[i], pts[i + 1]);
    let h = b.0 - a.0;
    let t = (x - a.0) / h;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * a.1 + (t3 - 2.0 * t2 + t) * h * slope(i) + (3.0 * t2 - 2.0 * t3) * b.1 + (t3 - t2) * h * slope(i + 1)
}

/// Which way we look at the shell when projecting details onto it.
#[derive(Clone, Copy)]
enum View {
    Front,
    Rear,
    Right,
    Left,
    Top,
}

impl View {
    /// Splits a point into flat coordinates and height towards the viewer.
    fn flat(self, p: Vec3) -> (Vec2, f32) {
        match self {
            View::Front => (Vec2::new(p.z, p.y), p.x),
            View::Rear => (Vec2::new(p.z, p.y), -p.x),
            View::Right => (Vec2::new(p.x, p.y), p.z),
            View::Left => (Vec2::new(p.x, p.y), -p.z),
            View::Top => (Vec2::new(p.x, p.z), p.y),
        }
    }
}

/// Finds the outermost point of a surface along a view.
struct Caster<'a> {
    surf: &'a Surf,
    view: View,
    cells: HashMap<IVec2, Vec<usize>>,
}

const CELL: f32 = 0.06;

impl<'a> Caster<'a> {
    fn new(surf: &'a Surf, view: View) -> Self {
        let mut cells: HashMap<IVec2, Vec<usize>> = HashMap::default();
        for (i, t) in surf.0.iter().enumerate() {
            let q = t.map(|v| view.flat(v.p).0);
            let lo = (q[0].min(q[1]).min(q[2]) / CELL).floor().as_ivec2();
            let hi = (q[0].max(q[1]).max(q[2]) / CELL).floor().as_ivec2();
            for x in lo.x..=hi.x {
                for y in lo.y..=hi.y {
                    cells.entry(IVec2::new(x, y)).or_default().push(i);
                }
            }
        }
        Caster { surf, view, cells }
    }

    fn hit(&self, p: Vec2) -> Option<Vtx> {
        let mut best: Option<(f32, Vtx)> = None;
        for &i in self.cells.get(&(p / CELL).floor().as_ivec2())? {
            let t = &self.surf.0[i];
            let [a, b, c] = t.map(|v| self.view.flat(v.p).0);
            let area = (b - a).perp_dot(c - a);
            if area.abs() < 1e-9 {
                continue;
            }
            let (v, w) = ((p - a).perp_dot(c - a) / area, (b - a).perp_dot(p - a) / area);
            if v < -1e-4 || w < -1e-4 || v + w > 1.0002 {
                continue;
            }
            let u = 1.0 - v - w;
            let hit = Vtx { p: t[0].p * u + t[1].p * v + t[2].p * w, n: (t[0].n * u + t[1].n * v + t[2].n * w).normalize_or(t[0].n) };
            let h = self.view.flat(hit.p).1;
            if best.is_none_or(|b| h > b.0) {
                best = Some((h, hit));
            }
        }
        best.map(|b| b.1)
    }

    /// A thin band along a path drawn in the flat view, lying on the surface.
    fn line(&self, path: &[(f32, f32)], width: f32, lift: f32) -> Surf {
        let mut pts = Vec::new();
        for w in path.windows(2) {
            let (a, b) = (Vec2::new(w[0].0, w[0].1), Vec2::new(w[1].0, w[1].1));
            let n = (a.distance(b) / 0.04).ceil().max(1.0) as usize;
            pts.extend((0..n).map(|i| a.lerp(b, i as f32 / n as f32)));
        }
        pts.extend(path.last().map(|&(x, y)| Vec2::new(x, y)));
        let hits: Vec<Vtx> = pts.iter().filter_map(|&p| self.hit(p)).collect();
        ribbon(&hits, width, lift)
    }
}

fn ribbon(path: &[Vtx], width: f32, lift: f32) -> Surf {
    let mut s = Surf::default();
    let side = |i: usize| {
        let dir = path[(i + 1).min(path.len() - 1)].p - path[i.saturating_sub(1)].p;
        let across = path[i].n.cross(dir).normalize_or_zero() * width * 0.5;
        let mid = path[i].p + path[i].n * lift;
        [mid - across, mid + across].map(|p| Vtx { p, n: path[i].n })
    };
    for i in 1..path.len() {
        // A jump means the path left the surface.
        if path[i].p.distance(path[i - 1].p) > 0.15 {
            continue;
        }
        let ([a, b], [c, d]) = (side(i - 1), side(i));
        s.0.extend([[a, c, d], [a, d, b]]);
    }
    s
}

/// Pen strokes for the few characters on the badges and plates, in a 1 x 1 box.
fn strokes(c: char) -> &'static [&'static [(f32, f32)]] {
    match c {
        'G' => &[&[(0.9, 0.85), (0.6, 1.0), (0.2, 0.9), (0.05, 0.5), (0.2, 0.1), (0.6, 0.0), (0.95, 0.15), (0.95, 0.5), (0.55, 0.5)]],
        'T' => &[&[(0.0, 1.0), (1.0, 1.0)], &[(0.5, 1.0), (0.5, 0.0)]],
        'I' => &[&[(0.5, 1.0), (0.5, 0.0)]],
        'A' => &[&[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)], &[(0.2, 0.4), (0.8, 0.4)]],
        '0' => &[&[(0.5, 1.0), (0.15, 0.85), (0.05, 0.5), (0.15, 0.15), (0.5, 0.0), (0.85, 0.15), (0.95, 0.5), (0.85, 0.85), (0.5, 1.0)]],
        'M' => &[&[(0.0, 0.0), (0.0, 1.0), (0.5, 0.35), (1.0, 1.0), (1.0, 0.0)]],
        '8' => &[&[(0.5, 0.52), (0.15, 0.75), (0.5, 1.0), (0.85, 0.75), (0.5, 0.52), (0.05, 0.25), (0.5, 0.0), (0.95, 0.25), (0.5, 0.52)]],
        '5' => &[&[(0.9, 1.0), (0.15, 1.0), (0.1, 0.55), (0.6, 0.62), (0.95, 0.32), (0.6, 0.0), (0.05, 0.08)]],
        '2' => &[&[(0.08, 0.80), (0.30, 0.98), (0.65, 1.0), (0.90, 0.82), (0.88, 0.58), (0.08, 0.0), (0.95, 0.0)]],
        '3' => &[&[(0.1, 0.9), (0.45, 1.0), (0.85, 0.85), (0.85, 0.62), (0.45, 0.52), (0.9, 0.38), (0.9, 0.12), (0.5, 0.0), (0.08, 0.1)]],
        'V' => &[&[(0.0, 1.0), (0.5, 0.0), (1.0, 1.0)]],
        _ => &[],
    }
}

/// Writing on a plane facing `n`; `right` is the reading direction, `at` the middle.
fn text(s: &str, at: Vec3, right: Vec3, n: Vec3, h: f32, pen: f32) -> Surf {
    let up = n.cross(right);
    let (w, step) = (h * 0.55, h * 0.8);
    let start = -(s.len() as f32 * step - (step - w)) / 2.0;
    let mut out = Surf::default();
    for (i, c) in s.chars().enumerate() {
        for stroke in strokes(c) {
            let path: Vec<Vtx> = stroke.iter().map(|&(x, y)| Vtx { p: at + right * (start + i as f32 * step + x * w) + up * (y - 0.5) * h, n }).collect();
            out.add(ribbon(&path, pen, 0.0));
        }
    }
    out
}

// ---------------------------------------------------------------- the shape of the car

/// Top edge of the lower body along the car.
fn shoulder(x: f32) -> f32 {
    curve(&[(-2.3, 1.038), (-1.8, 1.038), (-1.4, 1.033), (-1.0, 1.020), (-0.47, 0.996), (0.0, 0.967), (0.35, 0.946), (0.7, 0.925), (1.0, 0.885), (1.2, 0.838), (1.4, 0.790), (1.55, 0.758), (1.65, 0.738), (1.72, 0.724), (1.76, 0.715)], x)
}

/// The crease that runs from the front wing through the door handles to the tail lamps.
fn crease(x: f32) -> f32 {
    shoulder(x) - curve(&[(-2.3, 0.192), (-1.2, 0.185), (-0.4, 0.185), (0.3, 0.145), (1.0, 0.10), (1.8, 0.06)], x)
}

/// How the car narrows towards its ends.
fn taper(x: f32) -> f32 {
    curve(&[(-2.3, 0.965), (-1.5, 0.995), (-0.5, 1.0), (0.9, 0.995), (1.9, 0.97)], x)
}

/// Half width at the crease is 0.89; `v` is 0 at the sill, 1 at the crease, 2 at the shoulder.
fn half_width(x: f32, v: f32) -> f32 {
    let w = if v <= 1.0 {
        curve(&[(0.0, 0.822), (0.06, 0.858), (0.16, 0.882), (0.30, 0.880), (0.5, 0.879), (0.75, 0.881), (0.9, 0.884), (1.0, 0.893)], v)
    } else {
        curve(&[(1.0, 0.893), (1.2, 0.878), (1.45, 0.850), (1.7, 0.805), (1.85, 0.772), (2.0, 0.755)], v)
    };
    // Slight flare over each wheel.
    let flare: f32 = [AXLE_F, AXLE_R].iter().map(|a| 0.007 * (-((x - a) / 0.36).powi(4)).exp()).sum();
    w * taper(x) + flare * (1.0 - (v - 0.7).abs()).max(0.0)
}

/// One half of a rounded outline seen from above, from the nose (k = 0) to the tail (k = 1).
struct Outline {
    nose: f32,
    tail: f32,
    /// Length and squareness of the front and rear corners.
    front: (f32, f32),
    rear: (f32, f32),
}

const CORNER_STEPS: usize = 17;
const SIDE_STEPS: usize = 34;
const RING: usize = CORNER_STEPS * 2 + SIDE_STEPS;

impl Outline {
    /// Point i of RING + 1: x, and z as a share of the half width.
    fn at(&self, i: usize) -> (f32, f32) {
        let corner = |len: f32, q: f32, t: f32| {
            let (s, c) = (t * FRAC_PI_2).sin_cos();
            (len * c.max(0.0).powf(2.0 / 2.2), s.powf(2.0 / q))
        };
        if i < CORNER_STEPS {
            let (dx, z) = corner(self.front.0, self.front.1, i as f32 / CORNER_STEPS as f32);
            (self.nose - self.front.0 + dx, z)
        } else if i <= CORNER_STEPS + SIDE_STEPS {
            let t = (i - CORNER_STEPS) as f32 / SIDE_STEPS as f32;
            ((self.nose - self.front.0) * (1.0 - t) + (self.tail + self.rear.0) * t, 1.0)
        } else {
            let (dx, z) = corner(self.rear.0, self.rear.1, (RING - i) as f32 / CORNER_STEPS as f32);
            (self.tail + self.rear.0 - dx, z)
        }
    }
}

fn nose_x(y: f32) -> f32 {
    curve(&[(0.19, 1.80), (0.24, 1.848), (0.31, 1.868), (0.46, 1.874), (0.56, 1.868), (0.62, 1.855), (0.66, 1.836), (0.69, 1.808), (0.705, 1.785), (0.715, 1.76)], y)
}

fn tail_x(y: f32) -> f32 {
    curve(&[(0.21, -2.18), (0.28, -2.245), (0.40, -2.28), (0.56, -2.29), (0.63, -2.27), (0.68, -2.252), (0.85, -2.248), (0.94, -2.238), (0.985, -2.224), (1.038, -2.200)], y)
}

/// Bonnet height: raised middle, falling to the shoulders, with a fold each side that closes in
/// as the nose narrows; `half` is the half width there.
fn bonnet(x: f32, z: f32, half: f32) -> f32 {
    let mid = curve(&[(0.2, 1.0), (0.80, 0.975), (1.0, 0.938), (1.2, 0.892), (1.4, 0.848), (1.55, 0.812), (1.65, 0.780), (1.72, 0.748), (1.76, 0.716)], x);
    let edge = shoulder(x);
    let u = (z.abs() / half.clamp(0.55, 0.84)).min(1.0);
    let fold = curve(&[(0.0, 1.0), (0.45, 0.97), (0.62, 0.93), (0.68, 0.80), (0.85, 0.42), (1.0, 0.0)], u);
    edge + (mid - edge).max(0.0) * fold
}

/// The shell below the windows, with its top closed by the bonnet.
fn lower_shell() -> Surf {
    let rows_v: Vec<f32> = [0.0, 0.03, 0.06, 0.11, 0.17, 0.27, 0.4, 0.53, 0.65, 0.76, 0.85, 0.93, 1.0, 1.1, 1.25, 1.5, 1.75, 1.9, 2.0].to_vec();
    let mut rows: Vec<Vec<Vec3>> = Vec::new();
    for &v in &rows_v {
        rows.push(
            (0..=RING)
                .map(|i| {
                    // Height depends on x and x on height: a few rounds settle it.
                    let (mut y, mut x, mut z) = (0.6, 0.0, 0.0);
                    for _ in 0..6 {
                        let o = Outline { nose: nose_x(y), tail: tail_x(y), front: (0.53, 2.3), rear: (0.39, 3.0) };
                        (x, z) = o.at(i);
                        let sill = 0.19 + 0.02 * (-x * 0.5).clamp(0.0, 1.0);
                        let (c, top) = (crease(x), shoulder(x));
                        y = if v <= 1.0 { sill + (c - sill) * v } else { c + (top - c) * (v - 1.0) };
                    }
                    Vec3::new(x, y, z * half_width(x, v))
                })
                .collect(),
        );
    }
    let mut s = Surf::default();
    s.grid(&rows);
    // Bonnet and the ledge under the windows: across from edge to edge, station by station.
    let edge = &rows[rows.len() - 1];
    let lid = |part: &[Vec3], across: usize| -> Vec<Vec<Vec3>> {
        let station = |e: &Vec3| {
            (0..=across)
                .map(|j| {
                    let z = e.z * j as f32 / across as f32;
                    // Meet the edge exactly, and fade to the bonnet's own height within 8 cm.
                    let k = ((e.z - z) / 0.08).min(1.0);
                    Vec3::new(e.x, if e.x > 0.1 { e.y + (bonnet(e.x, z, e.z.abs()) - e.y) * k } else { e.y }, z)
                })
                .collect()
        };
        part.iter().map(station).collect()
    };
    let split = edge.iter().position(|e| e.x < 0.1).unwrap_or(0);
    s.grid(&lid(&edge[..=split], 12));
    s.grid(&lid(&edge[split..], 1));
    mirrored(s).outward().smooth(34.0)
}

/// Windows, pillars and roof.
fn greenhouse() -> Surf {
    // From the belt (0) to the roof edge (1): height share, half width, windscreen x, hatch x.
    let prof: [(f32, f32, f32, f32, f32); 8] = [
        (0.0, 0.0, 0.752, 0.80, -2.195),
        (0.2, 0.25, 0.722, 0.615, -2.126),
        (0.4, 0.5, 0.672, 0.435, -2.054),
        (0.6, 0.73, 0.607, 0.275, -1.982),
        (0.75, 0.87, 0.583, 0.185, -1.930),
        (0.86, 0.95, 0.572, 0.135, -1.892),
        (0.94, 0.988, 0.560, 0.095, -1.852),
        (1.0, 1.0, 0.540, 0.030, -1.79),
    ];
    let col = |k: usize, t: f32| {
        let pts: Vec<(f32, f32)> = prof.iter().map(|p| (p.0, [p.1, p.2, p.3, p.4][k])).collect();
        curve(&pts, t)
    };
    let rail = |x: f32| curve(&[(-1.9, 1.346), (-1.6, 1.398), (-1.3, 1.418), (-1.05, 1.430), (-0.70, 1.430), (-0.50, 1.419), (-0.30, 1.404), (-0.15, 1.386), (0.0, 1.356), (0.12, 1.323)], x);
    let n = 9;
    let rows: Vec<Vec<Vec3>> = (0..=n)
        .map(|r| {
            let t = r as f32 / n as f32;
            let o = Outline { nose: col(2, t), tail: col(3, t), front: (0.34 - 0.17 * t, 3.0), rear: (0.40 - 0.12 * t, 3.4) };
            (0..=RING)
                .map(|i| {
                    let (x, zk) = o.at(i);
                    let z = zk * col(1, t) * taper(x);
                    // Under the windscreen the base is a smooth bow hidden below the bonnet.
                    let k = ((x + 0.3) / 0.5).clamp(0.0, 1.0);
                    let bow = 0.952 - 0.05 * (zk * zk);
                    let base = (shoulder(x) - 0.012) * (1.0 - k * k * (3.0 - 2.0 * k)) + bow * k * k * (3.0 - 2.0 * k);
                    Vec3::new(x, base + (rail(x) - base) * col(0, t), z)
                })
                .collect()
        })
        .collect();
    let mut s = Surf::default();
    s.grid(&rows);
    let across = 5;
    let roof: Vec<Vec<Vec3>> = rows[n]
        .iter()
        .map(|e| {
            // Hold the centreline up where the front rail now falls, so the header bows up instead
            // of drooping, then add a gentler crown (less dome than before).
            let lift = if e.x > -0.7 { 0.45 * (1.430 - e.y).max(0.0) } else { 0.0 };
            let crown = lift + 0.042 * (((e.x + 1.79) / 0.5).clamp(0.0, 1.0) * ((0.03 - e.x) / 0.65).clamp(0.0, 1.0)).sqrt();
            (0..=across)
                .map(|j| {
                    let u = j as f32 / across as f32;
                    Vec3::new(e.x, e.y + crown * (1.0 - u * u), e.z * u)
                })
                .collect()
        })
        .collect();
    s.grid(&roof);
    mirrored(s).outward().smooth(24.0)
}

fn mirrored(mut s: Surf) -> Surf {
    let other = s.clone().map(|v| Vtx { p: v.p * Vec3::new(1.0, 1.0, -1.0), n: v.n });
    for t in other.0 {
        s.tri(t[0].p, t[2].p, t[1].p);
    }
    s
}

/// Everything fixed to the body, sorted by material.
#[derive(Default)]
struct Parts {
    paint: Surf,
    glass: Surf,
    /// Gloss black pillars and frames.
    gloss: Surf,
    /// Matt black plastic.
    trim: Surf,
    comb: Surf,
    red: Surf,
    chrome: Surf,
    tail: Surf,
    tail_clear: Surf,
    tail_dark: Surf,
    /// Cabin: seats, dashboard, wheel.
    cabin: Surf,
    /// Inside of the roof and pillars, one-sided.
    lining: Surf,
    lens: Surf,
    /// Bright inside of the headlights.
    housing: Surf,
    projector: Surf,
    /// Bright reflectors.
    lamp: Surf,
    plate: Surf,
    blue: Surf,
    /// Daytime running light strips.
    drl: Surf,
}

fn build_body() -> Parts {
    let mut p = Parts::default();
    let low = lower_shell();
    let top = greenhouse();
    let whole = {
        let mut w = low.clone();
        w.add(top.clone());
        w
    };
    let [front, rear, right, left, above] = [View::Front, View::Rear, View::Right, View::Left, View::Top].map(|v| Caster::new(&whole, v));
    let back = |d: f32| move |_: Vec3| Vec3::new(-d, 0.0, 0.0);
    let ahead = |d: f32| move |_: Vec3| Vec3::new(d, 0.0, 0.0);
    let is_front = |c: Vec3, n: Vec3| c.x > 1.15 && n.x > 0.05;
    let is_rear = |c: Vec3, n: Vec3| c.x < -1.75 && n.x < 0.05;

    // Wheel arches, with a rolled lip and a dark liner.
    let (mut skin, _, cut) = low.clone().carve(1, |c, n| c.z.abs() > 0.5 && n.y < 2.4, |q| (q.x - AXLE_F).hypot(q.y - WHEEL_R - DROP).min((q.x - AXLE_R).hypot(q.y - WHEEL_R - DROP)) - ARCH_R);
    p.trim.add(walls(&cut, |q| Vec3::new(0.0, 0.0, -0.03 * q.z.signum())));
    for ax in [AXLE_F, AXLE_R] {
        for s in [-1.0f32, 1.0] {
            let ring = |z: f32, r: f32| -> Vec<Vec3> { (0..=32).map(|i| Vec3::new(ax, WHEEL_R + DROP, z * s) + (Vec2::from_angle(-0.26 + i as f32 / 32.0 * (TAU / 2.0 + 0.52)) * r).extend(0.0)).collect() };
            p.trim.grid(&[ring(0.865, ARCH_R + 0.004), ring(0.5, ARCH_R + 0.004), ring(0.5, 0.0)]);
        }
    }
    // Floor.
    p.trim.quad(Vec3::new(1.6, 0.21, -0.5), Vec3::new(1.6, 0.21, 0.5), Vec3::new(-2.1, 0.23, 0.5), Vec3::new(-2.1, 0.23, -0.5));
    for s in [-1.0f32, 1.0] {
        p.trim.quad(Vec3::new(0.66, 0.2, 0.6 * s), Vec3::new(0.66, 0.2, 0.82 * s), Vec3::new(-1.2, 0.2, 0.82 * s), Vec3::new(-1.2, 0.2, 0.6 * s));
    }

    // Grille: a slim honeycomb band between two red stripes.
    let grille = [(-0.425, 0.646), (0.425, 0.646), (0.41, 0.555), (-0.41, 0.555)];
    let (rest, inn, cut) = skin.carve(1, is_front, |q| poly(Vec2::new(q.z, q.y), &grille, 0.006));
    skin = rest;
    p.trim.add(walls(&cut, back(0.035)));
    let (upper, rest, cut) = inn.carve(0, |_, _| true, |q| q.y - 0.6465);
    p.trim.add(walls(&cut, back(0.035)));
    let (comb, lower, cut) = rest.carve(0, |_, _| true, |q| q.y - 0.581);
    p.trim.add(walls(&cut, back(0.035)));
    // Under the lower stripe, a black gap above the bumper.
    let (lower, gap, _) = lower.carve(0, |_, _| true, |q| q.y - 0.575);
    p.trim.add(gap.moved(Vec3::X * -0.03));
    let mut red = upper;
    red.add(lower);
    p.comb.add(comb.moved(Vec3::X * -0.03));
    p.red.add(red);

    // Headlights: swept back round the corner. `wrap` measures along the bumper round the bend.
    let wrap = |q: Vec3| q.z.abs() + (nose_x(q.y) - q.x);
    // The outline is traced from a photo: level with the grille inside, full and rounded at the wing.
    let lamp_top = [(0.480, 0.646), (0.60, 0.670), (0.70, 0.692), (0.81, 0.721), (0.955, 0.748), (1.08, 0.760), (1.145, 0.756)];
    let lamp_rest = [(1.195, 0.734), (1.230, 0.699), (1.240, 0.661), (1.210, 0.625), (1.10, 0.590), (0.97, 0.574), (0.80, 0.557), (0.53, 0.532), (0.463, 0.575)];
    let lamp: Vec<(f32, f32)> = lamp_top.iter().chain(&lamp_rest).copied().collect();
    let (rest, inn, cut) = skin.carve(1, is_front, |q| poly(Vec2::new(wrap(q), q.y), &lamp, 0.003));
    skin = rest;
    // Straight back beside the grille, and inwards too further round.
    let sink = |q: Vec3| Vec3::new(-0.035, 0.0, -0.025 * q.z.signum() * ((q.z.abs() - 0.46) / 0.15).clamp(0.0, 1.0));
    p.housing.add(walls(&cut, sink));
    p.lens.add(inn.clone());
    // Silver inside. Each reflector is brightest below and behind its projector, which sits at the
    // top and is as pale as the rest: a dark spot ringed by white would look like an eye.
    let bowls: [&[(f32, f32)]; 2] = [
        &[(0.535, 0.600), (0.550, 0.570), (0.585, 0.555), (0.650, 0.562), (0.705, 0.590), (0.742, 0.640), (0.755, 0.688), (0.728, 0.682), (0.710, 0.645), (0.675, 0.610), (0.630, 0.594), (0.580, 0.594)],
        &[(0.780, 0.622), (0.795, 0.592), (0.835, 0.578), (0.920, 0.586), (1.020, 0.614), (1.095, 0.662), (1.125, 0.735), (1.080, 0.742), (1.050, 0.685), (0.995, 0.642), (0.920, 0.620), (0.845, 0.616)],
    ];
    let mut inside = inn;
    for bowl in bowls {
        let (rest, bright, _) = inside.carve(1, |_, _| true, |q| poly(Vec2::new(wrap(q), q.y), bowl, 0.004));
        inside = rest;
        p.lamp.add(bright.map(|v| Vtx { p: v.p + sink(v.p), n: v.n }));
    }
    p.housing.add(inside.map(|v| Vtx { p: v.p + sink(v.p), n: v.n }));
    // The point on the skin at a distance round the bend and a height.
    let on_skin = |w: f32, y: f32, s: f32| {
        let (mut near, mut far) = (0.0f32, 0.88f32);
        for _ in 0..20 {
            let mid = (near + far) / 2.0;
            match front.hit(Vec2::new(mid * s, y)) {
                Some(h) if wrap(h.p) < w => near = mid,
                _ => far = mid,
            }
        }
        front.hit(Vec2::new(near * s, y))
    };
    for s in [-1.0f32, 1.0] {
        // A clear projector lens lying flat above each reflector.
        for (w, y, r) in [(0.636, 0.634, 0.036), (0.925, 0.678, 0.047)] {
            let Some(h) = on_skin(w, y, s) else { continue };
            let face = Quat::from_rotation_arc(Vec3::Z, h.n);
            let at = h.p + sink(h.p) + h.n * 0.004;
            p.projector.add(revolve(&[(r, -0.003), (r * 0.94, 0.003), (r * 0.86, 0.001), (r * 0.5, 0.005), (0.0, 0.007)], 16, 30.0).turned(face).moved(at));
            p.chrome.add(revolve(&[(r * 1.24, -0.006), (r * 1.22, 0.005), (r * 1.08, 0.008), (r * 1.0, 0.001), (r * 1.0, -0.006)], 20, 40.0).turned(face).moved(at));
        }
        // Daytime running light: a thin bright strip along the foot of the lamp.
        let strip: Vec<Vtx> = (0..=12).filter_map(|i| {
            let w = 0.585 + 0.475 * i as f32 / 12.0;
            on_skin(w, 0.560 + (w - 0.53) * 0.098, s).map(|h| Vtx { p: h.p + sink(h.p), n: h.n })
        }).collect();
        if strip.len() > 1 {
            p.drl.add(ribbon(&strip, 0.011, 0.004));
        }
    }
    // The bonnet's front edge: a rolled lip that stands a little proud of the lamps and the grille.
    let mut edge: Vec<Vtx> = Vec::new();
    for s in [-1.0f32, 1.0] {
        let mut half: Vec<Vtx> = lamp_top.iter().filter_map(|&(w, y)| on_skin(w, y + 0.003, s)).collect();
        half.splice(0..0, [0.14, 0.28, 0.40].iter().filter_map(|z| front.hit(Vec2::new(z * s, 0.659))));
        if s < 0.0 {
            half.reverse();
        }
        edge.extend(half);
    }
    let lip: Vec<Vec<Vec3>> = edge.iter().map(|h| [(0.022, -0.001), (0.010, 0.007), (0.0, 0.010), (-0.005, 0.008), (-0.004, -0.004)].map(|(up, out)| h.p + Vec3::Y * up + h.n * out - Vec3::X * up * 0.6).to_vec()).collect();
    let mut s = Surf::default();
    s.grid(&lip);
    p.paint.add(s.facing_from(|c| c - Vec3::new(c.x - 1.0, 0.0, c.z).normalize() * 0.01 + Vec3::Y * 0.005).smooth(50.0));

    // One black band across the bumper: honeycomb in the middle, slats and a fog light each side.
    let band = [(-0.81, 0.440), (-0.50, 0.418), (0.50, 0.418), (0.81, 0.440), (0.82, 0.360), (0.77, 0.270), (0.42, 0.218), (-0.42, 0.218), (-0.77, 0.270), (-0.82, 0.360)];
    let (rest, inn, cut) = skin.carve(1, is_front, |q| poly(Vec2::new(q.z, q.y), &band, 0.010));
    skin = rest;
    p.trim.add(walls(&cut, back(0.03)));
    let intake = [(-0.445, 0.404), (0.445, 0.404), (0.385, 0.248), (-0.385, 0.248)];
    // A tall dark pocket at each end for the fog lamp.
    let pocket = [(0.672, 0.282), (0.672, 0.410), (0.742, 0.414), (0.742, 0.292)];
    let (inn, floor, cut) = inn.carve(1, |c, _| c.z.abs() > 0.6, |q| poly(Vec2::new(q.z.abs(), q.y), &pocket, 0.008));
    p.trim.add(walls(&cut, back(0.045)));
    p.trim.add(floor.moved(Vec3::X * -0.045));
    let (frame, comb, cut) = inn.moved(Vec3::X * -0.012).carve(0, |_, _| true, |q| poly(Vec2::new(q.z, q.y), &intake, 0.012));
    p.trim.add(frame);
    p.trim.add(walls(&cut, back(0.045)));
    p.comb.add(comb.moved(Vec3::X * -0.04));
    for s in [-1.0f32, 1.0] {
        // Slats between the honeycomb and the fog light.
        for y in [0.305, 0.345, 0.385] {
            p.gloss.add(front.line(&[(0.490 * s, y), (0.650 * s, y + 0.012)], 0.014, -0.002));
        }
        // Small round fog lamp, set back in its pocket.
        if let Some(h) = front.hit(Vec2::new(0.707 * s, 0.350)) {
            let face = Quat::from_rotation_y(FRAC_PI_2 - 0.35 * s);
            let at = h.p - Vec3::X * 0.026;
            p.chrome.add(revolve(&[(0.031, -0.015), (0.031, 0.004), (0.027, 0.002)], 18, 40.0).turned(face).moved(at));
            p.chrome.add(revolve(&[(0.027, 0.002), (0.020, -0.007), (0.009, -0.012), (0.0, -0.013)], 18, 60.0).turned(face).moved(at));
        }
    }
    // Chin lip.
    let (rest, inn, _) = skin.carve(0, is_front, |q| q.y - 0.205);
    skin = rest;
    p.trim.add(inn);

    // Tail lamps: wrap from the hatch onto the flanks, with a clear band across the middle.
    let wrap = |q: Vec3| q.z.abs() + (q.x - tail_x(q.y));
    let lamp = [(0.46, 0.808), (0.47, 0.895), (0.60, 0.928), (0.85, 0.950), (1.06, 0.950), (1.17, 0.922), (1.19, 0.860), (1.10, 0.808), (0.90, 0.783), (0.66, 0.786)];
    let (rest, inn, cut) = skin.carve(1, is_rear, |q| poly(Vec2::new(wrap(q), q.y), &lamp, 0.010));
    skin = rest;
    p.trim.add(walls(&cut, ahead(0.015)));
    // Dark cherry outside, a lit lamp in each half, a clear strip along the bottom.
    let (inn, clear, _) = inn.carve(0, |_, _| true, |q| q.y - 0.806);
    let oval = move |q: Vec3, at: Vec2, size: Vec2| (((Vec2::new(wrap(q), q.y) - at) / size).length() - 1.0) * size.min_element();
    let (dark, lit, _) = inn.carve(1, |_, _| true, |q| oval(q, Vec2::new(0.93, 0.880), Vec2::new(0.125, 0.046)).min(oval(q, Vec2::new(0.585, 0.862), Vec2::new(0.075, 0.034))));
    p.tail_dark.add(dark);
    p.tail.add(lit);
    p.tail_clear.add(clear);
    // Black diffuser, raised in the middle, with fins; red reflectors at the corners.
    let (rest, inn, cut) = skin.carve(1, is_rear, |q| poly(Vec2::new(q.z, q.y), &[(-0.72, 0.1), (-0.66, 0.268), (-0.40, 0.330), (0.40, 0.330), (0.66, 0.268), (0.72, 0.1)], 0.012));
    skin = rest;
    p.trim.add(walls(&cut, ahead(0.018)));
    p.trim.add(inn.moved(Vec3::X * 0.015));
    for z in [-0.24, -0.08, 0.08, 0.24] {
        p.trim.add(blob(Vec3::new(0.022, 0.022, 0.006), 0.3).moved(Vec3::new(-2.248, 0.300, z)));
    }
    let (rest, inn, _) = skin.carve(1, is_rear, |q| poly(Vec2::new(wrap(q), q.y), &[(0.74, 0.358), (0.74, 0.366), (1.0, 0.376), (1.0, 0.366)], 0.009));
    skin = rest;
    p.tail_dark.add(inn);
    let (rest, inn, cut) = skin.carve(1, is_rear, |q| poly(Vec2::new(q.z, q.y), &[(-0.27, 0.455), (-0.27, 0.575), (0.27, 0.575), (0.27, 0.455)], 0.02));
    skin = rest;
    p.trim.add(walls(&cut, ahead(0.02)));
    p.paint.add(inn.moved(Vec3::X * 0.02));
    for z in EXHAUSTS {
        let pipe = revolve(&[(0.036, -0.14), (0.036, 0.035), (0.039, 0.045), (0.043, 0.035), (0.043, -0.1)], 20, 40.0);
        p.gloss.add(pipe.turned(Quat::from_rotation_y(-FRAC_PI_2)).moved(Vec3::new(-2.212, 0.275, z)));
        p.trim.add(revolve(&[(0.036, 0.0), (0.0, 0.0)], 28, 40.0).turned(Quat::from_rotation_y(-FRAC_PI_2)).moved(Vec3::new(-2.195, 0.275, z)));
    }
    // The lid under the glass is the cabin floor, cut straight so its edge looks clean through the windscreen.
    let (mut skin, inner, _) = skin.carve(0, |c, n| c.y > 0.85 && n.y > 2.0 && c.x < 0.95 && c.x > -2.15, |q| q.x - 0.68);
    let (outer, floor, _) = inner.carve(0, |_, _| true, |q| q.z.abs() - 0.735);
    skin.add(outer);
    p.cabin.add(floor);
    p.paint.add(skin);

    // Side windows: a black surround, then the two panes, leaving the B-pillar between them.
    let side = |c: Vec3, n: Vec3| c.y > 0.9 && n.z.abs() > 1.2 && c.x > -1.75;
    let frame = [(0.52, 0.962), (0.30, 1.071), (0.04, 1.233), (-0.16, 1.313), (-0.45, 1.358), (-0.80, 1.371), (-1.12, 1.357), (-1.27, 1.333), (-1.335, 1.278), (-1.372, 1.15), (-1.380, 1.058), (-0.5, 1.017)];
    let (shell, black, _) = top.clone().carve(0, side, |q| poly(Vec2::new(q.x, q.y), &frame, 0.014));
    let pane = [(0.33, 0.984), (0.33, 1.024), (0.27, 1.038), (0.02, 1.214), (-0.17, 1.295), (-0.45, 1.340), (-0.80, 1.352), (-1.11, 1.339), (-1.245, 1.317), (-1.302, 1.268), (-1.336, 1.15), (-1.344, 1.073), (-0.5, 1.032)];
    // Only the curved rear end needs the finer cut.
    let glazing = |q: Vec3| poly(Vec2::new(q.x, q.y), &pane, 0.006);
    let (fore, aft, _) = black.carve(0, |_, _| true, |q| q.x + 1.0);
    let (mut black, mut panes, _) = fore.carve(0, |_, _| true, glazing);
    let (black_aft, panes_aft, _) = aft.carve(1, |_, _| true, glazing);
    black.add(black_aft);
    panes.add(panes_aft);
    // The B-pillar is upright; the bar of the rear quarter light leans back.
    for (from, to, lean) in [(-0.51f32, -0.39f32, 0.0f32), (-1.112, -1.076, 0.37)] {
        let (ahead_of, rest, _) = panes.carve(0, |_, _| true, |q| q.x - to + lean * (q.y - 1.02));
        let (pillar, behind, _) = rest.carve(0, |_, _| true, |q| q.x - from + lean * (q.y - 1.02));
        black.add(pillar);
        panes = ahead_of;
        panes.add(behind);
    }
    p.gloss.add(black);
    p.glass.add(panes);
    // Windscreen and hatch glass.
    let (shell, screen, _) = shell.carve(0, |c, n| c.x > -0.5 && n.x > 0.6, |q| poly(Vec2::new(q.z, q.y), &[(-0.655, 0.90), (-0.535, 1.322), (0.535, 1.322), (0.655, 0.90)], 0.02));
    // Black band round the edge of the windscreen.
    let (band, screen, _) = screen.carve(0, |_, _| true, |q| poly(Vec2::new(q.z, q.y), &[(-0.623, 0.90), (-0.512, 1.300), (0.512, 1.300), (0.623, 0.90)], 0.0));
    p.gloss.add(band);
    p.glass.add(screen);
    let (shell, hatch, _) = shell.carve(0, |c, n| c.x < -1.72 && n.x < -0.6, |q| poly(Vec2::new(q.z, q.y), &[(-0.625, 1.060), (-0.525, 1.262), (0.525, 1.262), (0.625, 1.060)], 0.02));
    p.glass.add(hatch);
    p.paint.add(shell);
    // The inside of the pillars and roof: the same shape, cut coarsely, turned round and set in.
    let (lining, inner, _) = top.clone().carve(0, side, |q| poly(Vec2::new(q.x, q.y), &pane, 0.006));
    let (_, pillar, _) = inner.carve(0, |_, _| true, |q| q.x + 0.39);
    let (pillar, _, _) = pillar.carve(0, |_, _| true, |q| q.x + 0.51);
    let (lining, _, _) = lining.carve(0, |c, n| c.x > -0.5 && n.x > 0.6, |q| poly(Vec2::new(q.z, q.y), &[(-0.623, 0.90), (-0.512, 1.300), (0.512, 1.300), (0.623, 0.90)], 0.0));
    let (lining, _, _) = lining.carve(0, |c, n| c.x < -1.72 && n.x < -0.6, |q| poly(Vec2::new(q.z, q.y), &[(-0.625, 1.060), (-0.525, 1.262), (0.525, 1.262), (0.625, 1.060)], 0.02));
    p.lining.add(lining);
    p.lining.add(pillar);
    for t in &mut p.lining.0 {
        t.swap(1, 2);
        *t = t.map(|v| Vtx { p: v.p - v.n * 0.012, n: -v.n });
    }
    // Cowl, wipers.
    p.trim.add(above.line(&[(0.765, -0.60), (0.812, -0.42), (0.828, -0.2), (0.831, 0.0), (0.828, 0.2), (0.812, 0.42), (0.765, 0.60)], 0.030, 0.004));
    p.trim.add(above.line(&[(0.73, 0.45), (0.64, -0.10)], 0.014, 0.012));
    p.trim.add(above.line(&[(0.74, -0.08), (0.60, -0.60)], 0.014, 0.012));
    p.trim.add(rear.line(&[(0.0, 1.082), (0.36, 1.108)], 0.016, 0.010));

    // Roof spoiler over the hatch glass, with the third brake light in its tail.
    let root = |z: f32| above.hit(Vec2::new(-1.72, z)).map_or(1.36, |h| h.p.y);
    let wing: Vec<Vec<Vec3>> = (0..=24)
        .map(|i| {
            let u = i as f32 / 12.0 - 1.0;
            let z = (u * FRAC_PI_2).sin() * 0.530;
            let end = (1.0 - (z / 0.530).abs().powi(6)).max(0.0);
            let y = root(z);
            let under = rear.hit(Vec2::new(z, y - 0.095)).map_or(Vec3::new(-1.905, y - 0.095, z), |h| h.p + Vec3::X * 0.01);
            let tip = -1.935 - 0.035 * end;
            let v = |x: f32, dy: f32| Vec3::new(x, y + dy, z);
            vec![v(-1.71, -0.006), v(-1.795, 0.000), v(-1.865, -0.004), v(tip + 0.012, -0.018), v(tip, -0.028), v(tip + 0.006, -0.052), v(tip + 0.03, -0.062), under]
        })
        .collect();
    let mut s = Surf::default();
    s.grid(&wing);
    for end in [&wing[0], &wing[24]] {
        for i in 2..end.len() {
            s.tri(end[0], end[i - 1], end[i]);
        }
    }
    p.paint.add(s.facing_from(|c| Vec3::new(-1.875, root(c.z * 0.98) - 0.038, c.z * 0.98)).smooth(35.0));
    p.tail.add(blob(Vec3::new(0.004, 0.005, 0.15), 0.3).moved(Vec3::new(-1.971, root(0.0) - 0.040, 0.0)));

    // Aerial at the back of the roof.
    if let Some(h) = above.hit(Vec2::new(-1.55, 0.0)) {
        p.gloss.add(blob(Vec3::new(0.065, 0.016, 0.022), 0.9).moved(h.p));
        p.gloss.add(blob(Vec3::new(0.022, 0.045, 0.007), 0.9).turned(Quat::from_rotation_z(0.5)).moved(h.p + Vec3::new(-0.025, 0.025, 0.0)));
    }
    // Sill blades.
    for s in [-1.0f32, 1.0] {
        p.trim.add(blob(Vec3::new(0.86, 0.020, 0.030), 0.25).moved(Vec3::new(-0.27, 0.212, 0.842 * s)));
    }
    // Black seals along the foot of the side windows, closing the join with the doors.
    for s in [-1.0f32, 1.0] {
        let seal: Vec<Vec<Vec3>> = (0..=12)
            .map(|i| {
                let x = 0.45 - 2.30 * i as f32 / 12.0;
                [(-0.006, 0.760), (0.008, 0.752), (0.010, 0.733)].iter().map(|&(dy, z)| Vec3::new(x, shoulder(x) + dy, z * taper(x) * s)).collect()
            })
            .collect();
        let mut strip = Surf::default();
        strip.grid(&seal);
        p.trim.add(strip.facing_from(|c| Vec3::new(c.x, c.y - 0.1, 0.0)).smooth(40.0));
    }
    cabin(&mut p);

    // Shut lines.
    for (c, s) in [(&right, 1.0f32), (&left, -1.0)] {
        let mut line = |path: &[(f32, f32)]| p.trim.add(c.line(path, 0.006, 0.0015));
        line(&[(0.50, 0.93), (0.56, 0.80), (0.595, 0.60), (0.585, 0.40), (0.55, 0.275)]);
        line(&[(-0.465, 0.975), (-0.465, 0.275)]);
        line(&[(-1.40, 1.010), (-1.38, 0.86), (-1.30, 0.73), (-1.20, 0.60), (-1.15, 0.42), (-1.13, 0.275)]);
        line(&[(0.55, 0.275), (-1.13, 0.275)]);
        // Bumpers to wings.
        line(&[(1.40, 0.70), (1.36, 0.60), (1.345, 0.50)]);
        line(&[(-1.99, 0.80), (-1.93, 0.66), (-1.90, 0.50)]);
        if s > 0.0 {
            line(&[(-1.72, 0.74), (-1.72, 0.88), (-1.87, 0.88), (-1.87, 0.74), (-1.72, 0.74)]);
        }
        // Handles on the crease, over a dark grip.
        for x in [-0.30, -1.20] {
            let y = crease(x) + 0.022;
            if let Some(h) = c.hit(Vec2::new(x, y)) {
                p.gloss.add(blob(Vec3::new(0.085, 0.020, 0.004), 0.5).moved(h.p));
                p.paint.add(blob(Vec3::new(0.098, 0.012, 0.013), 0.5).moved(h.p + Vec3::new(0.0, 0.004, 0.018 * s)));
            }
        }
        // Mirrors: on the door's front corner at the foot of the A-pillar, close in. Body-colour cap
        // over a black lower half, a short black foot, glass facing back.
        let at = Vec3::new(0.425, 1.040, 0.905 * s);
        let turn = Quat::from_rotation_y(0.18 * s);
        p.paint.add(blob(Vec3::new(0.072, 0.056, 0.102), 0.7).turned(turn).moved(at));
        p.gloss.add(blob(Vec3::new(0.069, 0.030, 0.098), 0.6).turned(turn).moved(at - Vec3::Y * 0.034));
        p.gloss.add(blob(Vec3::new(0.040, 0.026, 0.060), 0.6).moved(Vec3::new(0.415, 1.004, 0.800 * s)));
        p.glass.add(blob(Vec3::new(0.006, 0.048, 0.086), 0.6).turned(turn).moved(at - Vec3::X * 0.069));
        // Clear indicator strip along the front of the cap.
        p.lens.add(blob(Vec3::new(0.02, 0.006, 0.080), 0.6).moved(at + Vec3::new(0.056, -0.004, 0.01 * s)));
        // Edges of the bonnet.
        p.trim.add(above.line(&[(0.70, 0.745 * s), (1.0, 0.745 * s), (1.25, 0.735 * s), (1.40, 0.715 * s)], 0.007, 0.005));
    }
    // Hatch: round the tail lamps, down to the top of the bumper.
    for s in [-1.0f32, 1.0] {
        p.trim.add(rear.line(&[(0.70 * s, 1.010), (0.70 * s, 0.790)], 0.006, 0.003));
        p.trim.add(rear.line(&[(0.70 * s, 0.798), (0.685 * s, 0.70), (0.66 * s, 0.655), (0.0, 0.645)], 0.006, 0.0015));
        p.trim.add(rear.line(&[(0.66 * s, 0.655), (0.82 * s, 0.66)], 0.006, 0.0015));
    }

    // Badges: a black roundel in a chrome ring, with the car's own mark, an M.
    for (c, y, n, right) in [(&front, 0.604, Vec3::X, Vec3::NEG_Z), (&rear, 0.885, Vec3::NEG_X, Vec3::Z)] {
        let Some(h) = c.hit(Vec2::new(0.0, y)) else { continue };
        let (at, r) = (h.p + n * if n.x > 0.0 { 0.014 } else { 0.004 }, 0.056);
        let face = Quat::from_rotation_arc(Vec3::Z, n);
        p.gloss.add(revolve(&[(r, -0.02), (r, 0.001), (0.0, 0.002)], 24, 30.0).turned(face).moved(at));
        p.chrome.add(revolve(&[(r, -0.02), (r, 0.004), (r * 0.94, 0.007), (r * 0.86, 0.003)], 28, 40.0).turned(face).moved(at));
        p.chrome.add(text("M", at + n * 0.004, right, n, 0.062, 0.010));
    }
    // GTA on the grille, on the car's right, and on the left of the hatch.
    if let Some(h) = front.hit(Vec2::new(0.315, 0.611)) {
        p.chrome.add(text("GTA", h.p + Vec3::X * 0.004, Vec3::NEG_Z, Vec3::X, 0.036, 0.009));
    }
    if let Some(h) = rear.hit(Vec2::new(-0.44, 0.735)) {
        p.chrome.add(text("GTA", h.p - Vec3::X * 0.014, Vec3::Z, Vec3::NEG_X, 0.046, 0.011));
    }
    // Number plates.
    for (c, y, n, right) in [(&front, 0.462, Vec3::X, Vec3::NEG_Z), (&rear, 0.515, Vec3::NEG_X, Vec3::Z)] {
        let Some(h) = c.hit(Vec2::new(0.0, y)) else { continue };
        let at = h.p + n * if n.x > 0.0 { 0.012 } else { -0.008 };
        let sheet = |s: &mut Surf, z0: f32, z1: f32, d: f32| {
            let q = |z: f32, dy: f32| at + right * z + Vec3::Y * dy + n * d;
            s.quad(q(z0, -0.055), q(z1, -0.055), q(z1, 0.055), q(z0, 0.055));
        };
        sheet(&mut p.plate, -0.26, 0.26, 0.0);
        sheet(&mut p.blue, -0.26, -0.218, 0.0015);
        p.trim.add(blob(Vec3::new(0.005, 0.061, 0.266), 0.15).moved(at - n * 0.0065));
        p.trim.add(text("TM 00 GTA", at + right * 0.02 + n * 0.002, right, n, 0.062, 0.012));
    }
    p
}

/// What shows through the glass: the seats, the dashboard and the steering wheel (on the left).
/// The shell's lid at belt height is the floor.
fn cabin(p: &mut Parts) {
    let mut seat = |x: f32, z: f32, half: Vec3, lean: f32| p.cabin.add(blob(half, 0.45).turned(Quat::from_rotation_z(lean)).moved(Vec3::new(x, 0.0, z) + Vec3::Y * (0.95 + half.y * 0.5)));
    for z in [-0.36, 0.36] {
        seat(-0.42, z, Vec3::new(0.055, 0.21, 0.22), 0.22);
    }
    seat(-1.42, 0.0, Vec3::new(0.06, 0.15, 0.56), 0.28);
    for (x, y, z, w) in [(-0.50, 1.232, -0.36, 0.115), (-0.50, 1.232, 0.36, 0.115), (-1.47, 1.15, -0.34, 0.10), (-1.47, 1.15, 0.34, 0.10)] {
        p.cabin.add(blob(Vec3::new(0.035, 0.065, w), 0.5).turned(Quat::from_rotation_z(0.2)).moved(Vec3::new(x, y, z)));
    }
    p.cabin.add(blob(Vec3::new(0.17, 0.045, 0.64), 0.4).moved(Vec3::new(0.36, 0.955, 0.0)));
    let rim = revolve(&[(0.170, 0.0), (0.180, 0.011), (0.190, 0.0), (0.180, -0.011), (0.170, 0.0)], 24, 70.0);
    p.cabin.add(rim.turned(Quat::from_rotation_z(-0.4) * Quat::from_rotation_y(FRAC_PI_2)).moved(Vec3::new(0.13, 0.985, -0.36)));
}

/// Tyre, painted silver rim, and the dark barrel and recesses; outer side towards +z.
fn build_wheel() -> (Surf, Surf, Surf) {
    let tyre = [(0.222 * RIM, -0.09), (0.231 * RIM, -0.104), (0.280, -0.1125), (0.294, -0.110), (0.305, -0.103), (0.3125, -0.090), (0.3165, -0.070), (0.317, -0.030)];
    let mut prof: Vec<(f32, f32)> = tyre.to_vec();
    // One wide groove, then the same shoulder again.
    prof.extend([(0.311, -0.026), (0.311, 0.026)]);
    prof.extend(tyre.iter().rev().map(|&(r, z)| (r, -z)));
    let rubber = revolve(&prof, 26, 40.0);
    let mut dark = revolve(&[(0.216, 0.094), (0.208, 0.080), (0.203, 0.05), (0.203, -0.09), (0.222, -0.1)].map(|(r, z)| (r * RIM, z)), 24, 35.0);
    dark.add(revolve(&[(0.027, 0.087), (0.0, 0.089)], 20, 35.0));
    for k in 0..5 {
        let at = (Vec2::from_angle((k as f32 + 0.5) * TAU / 5.0) * 0.056).extend(0.0);
        dark.add(revolve(&[(0.0095, 0.0805), (0.0, 0.0812)], 10, 35.0).moved(at));
    }
    (rubber, build_rim(5), dark)
}

/// The silver rim face: a dished disc with `spokes` rounded windows cut into it, leaving that
/// many broad spokes. Swapped live from the garage for an alternate alloy design.
fn build_rim(spokes: usize) -> Surf {
    let seg = TAU / spokes as f32;
    let mut bright = revolve(&[(0.229, 0.094), (0.2295, 0.101), (0.225, 0.104), (0.219, 0.101), (0.216, 0.094)].map(|(r, z)| (r * RIM, z)), 32, 35.0);
    let dish = |r: f32| curve(&[(0.0, 0.074), (0.05, 0.078), (0.10, 0.086), (0.16, 0.094), (0.217, 0.096)], r);
    let disc = [0.0, 0.045, 0.085, 0.110, 0.135, 0.160, 0.183, 0.201, 0.217].map(|r| (r * RIM, dish(r)));
    let face = revolve(&disc, 25, 60.0);
    // Folds the disc onto one segment, centred on angle 0.
    let fold = |q: Vec3, turn: f32| {
        let a = (q.y.atan2(q.x) + turn).rem_euclid(seg) - seg / 2.0;
        Vec2::from_angle(a) * q.truncate().length() / RIM
    };
    // Base window shape, drawn for a fifth; its width scales so more spokes stay slimmer windows.
    let w = (5.0 / spokes as f32).min(1.0);
    let window: Vec<(f32, f32)> = [(0.108, -0.008), (0.108, 0.008), (0.122, 0.025), (0.145, 0.039), (0.170, 0.044), (0.181, 0.038), (0.186, 0.0), (0.181, -0.038), (0.170, -0.044), (0.145, -0.039), (0.122, -0.025)].iter().map(|&(r, t)| (r, t * w)).collect();
    // A rounded edge to each window, then its deep wall, all in silver.
    let (face, edge, cut) = face.carve(1, |_, _| true, |q| poly(fold(q, 0.0), &window, 0.022));
    let (chamfer, _, inner) = edge.carve(0, |_, _| true, |q| poly(fold(q, 0.0), &window, 0.015));
    bright.add(walls(&cut, |_| Vec3::Z * -0.006));
    bright.add(chamfer.moved(Vec3::Z * -0.006));
    bright.add(walls(&inner, |_| Vec3::Z * -0.065));
    bright.add(face);
    // Centre cap.
    bright.add(revolve(&[(0.034, 0.070), (0.034, 0.086), (0.030, 0.089), (0.027, 0.087)], 20, 35.0));
    bright
}

/// A real alloy design: a dished disc with `n` windows between the spokes (`between`, drawn in
/// one segment's frame: x out from the centre, y across, both / RIM) and optionally a slot down
/// the middle of each spoke (`slot`, narrowed by its shrink), so each spoke splits in two.
/// Two-tone wheels return their pockets (window walls and chamfers) separately, for gloss black
/// against the face; otherwise the second surface is a speck hidden behind the centre cap.
fn build_design(n: usize, between: &[(f32, f32)], slot: Option<(&[(f32, f32)], f32)>, two_tone: bool) -> (Surf, Surf) {
    let seg = TAU / n as f32;
    let mut bright = revolve(&[(0.229, 0.094), (0.2295, 0.101), (0.225, 0.104), (0.219, 0.101), (0.216, 0.094)].map(|(r, z)| (r * RIM, z)), 32, 35.0);
    let dish = |r: f32| curve(&[(0.0, 0.074), (0.05, 0.078), (0.10, 0.086), (0.16, 0.094), (0.217, 0.096)], r);
    let disc = [0.0, 0.045, 0.085, 0.110, 0.135, 0.160, 0.183, 0.201, 0.217].map(|r| (r * RIM, dish(r)));
    let face = revolve(&disc, 30, 60.0);
    // Folds the disc onto one segment: turn 0 centres it between two spokes, half a segment on a spoke.
    let fold = |q: Vec3, turn: f32| {
        let a = (q.y.atan2(q.x) + turn).rem_euclid(seg) - seg / 2.0;
        Vec2::from_angle(a) * q.truncate().length() / RIM
    };
    let d = |q: Vec3| {
        let w = poly(fold(q, 0.0), between, 0.0);
        slot.map_or(w, |(sl, shrink)| w.min(poly(fold(q, seg / 2.0), sl, 0.0) + shrink))
    };
    let (face, edge, cut) = face.carve(2, |_, _| true, |q| d(q) - 0.022);
    let (chamfer, _, inner) = edge.carve(1, |_, _| true, |q| d(q) - 0.015);
    let mut accent = Surf::default();
    {
        let pocket = if two_tone { &mut accent } else { &mut bright };
        pocket.add(walls(&cut, |_| Vec3::Z * -0.006));
        pocket.add(chamfer.moved(Vec3::Z * -0.006));
        pocket.add(walls(&inner, |_| Vec3::Z * -0.065));
    }
    bright.add(face);
    bright.add(revolve(&[(0.034, 0.070), (0.034, 0.086), (0.030, 0.089), (0.027, 0.087)], 20, 35.0));
    if !two_tone {
        accent.add(revolve(&[(0.004, 0.05), (0.0, 0.05)], 6, 35.0));
    }
    (bright, accent)
}

/// The alloys offered in the garage, as (face, pocket) surfaces. 0 stands in for the model's own
/// wheel on the code-built car (the Detroit again); 1 Detroit, the Mk6 GTI's 18" two-tone five
/// split-spoke (machined face, black pockets), as on the user's car; 2 Denver, the 17" five
/// twin-spoke; 3 a plain ten-spoke.
fn alloy_designs() -> Vec<(Surf, Surf)> {
    let speck = || revolve(&[(0.004, 0.05), (0.0, 0.05)], 6, 35.0);
    let detroit = [(0.100, -0.012), (0.100, 0.012), (0.125, 0.040), (0.158, 0.060), (0.180, 0.064), (0.189, 0.040), (0.191, 0.0), (0.189, -0.040), (0.180, -0.064), (0.158, -0.060), (0.125, -0.040)];
    let detroit_slot = [(0.122, 0.0), (0.150, -0.003), (0.190, -0.007), (0.190, 0.007), (0.150, 0.003)];
    let denver = [(0.098, -0.014), (0.098, 0.014), (0.122, 0.046), (0.155, 0.066), (0.180, 0.070), (0.190, 0.044), (0.192, 0.0), (0.190, -0.044), (0.180, -0.070), (0.155, -0.066), (0.122, -0.046)];
    let denver_slot = [(0.112, 0.0), (0.140, -0.007), (0.172, -0.013), (0.180, 0.0), (0.172, 0.013), (0.140, 0.007)];
    let stock = build_design(5, &detroit, Some((&detroit_slot, 0.018)), true);
    vec![
        stock.clone(),
        stock,
        build_design(5, &denver, Some((&denver_slot, 0.020)), false),
        (build_rim(10), speck()),
    ]
}

/// The optional body kit: side skirts and a rear diffuser, in gloss black. (The front splitter is
/// always on: the real car has one.)
/// One mesh, parented to the body and hidden until the garage turns it on.
fn build_kit() -> Surf {
    let mut s = Surf::default();
    // Side skirts: a long low blade along each sill.
    for z in [-0.86f32, 0.86] {
        s.add(blob(Vec3::new(1.15, 0.05, 0.05), 0.2).moved(Vec3::new(-0.35, 0.12, z)));
    }
    // Rear diffuser: a deeper blade under the tail.
    s.add(blob(Vec3::new(0.14, 0.06, 0.62), 0.2).moved(Vec3::new(-2.12, 0.13, 0.0)));
    s
}

/// The gloss-black front lip under the nose, as on the real car: always shown. A thin blade (2 cm)
/// under the bumper's lower edge, sticking out ~5 cm, its ends swept back round the corners.
/// `front` is the bumper's lower front edge on the centre line, `y` its height, `sweep` how far
/// back the ends sit. Two fits: the local GLB's bumper and the code-built one.
fn build_splitter(front: f32, y: f32, sweep: f32) -> Surf {
    let mut s = Surf::default();
    s.add(blob(Vec3::new(0.08, 0.009, 0.57), 0.15).moved(Vec3::new(front - 0.03, y - 0.009, 0.0)));
    for side in [-1.0f32, 1.0] {
        // Turned so the wing's outer end (|z| growing) runs back (-x).
        let yaw = -(sweep / 0.26).atan() * side;
        s.add(blob(Vec3::new(0.06, 0.009, 0.17), 0.15).turned(Quat::from_rotation_y(yaw)).moved(Vec3::new(front - 0.03 - sweep * 0.5, y - 0.009, 0.69 * side)));
    }
    s
}

// ---------------------------------------------------------------- spawning

pub fn spawn(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, car: Car) -> Entity {
    // Thin parts are seen from both sides.
    let solid = |c: Color, rough: f32, metallic: f32| StandardMaterial { base_color: c, perceptual_roughness: rough, metallic, double_sided: true, cull_mode: None, ..default() };
    let glow = |m: StandardMaterial, e: LinearRgba| StandardMaterial { emissive: e, ..m };
    let coat = |m: StandardMaterial| StandardMaterial { clearcoat: 1.0, clearcoat_perceptual_roughness: 0.05, ..m };
    // The shell stays one-sided, so the bonnet camera can look out through it.
    let one_sided = |m: StandardMaterial| StandardMaterial { double_sided: false, cull_mode: StandardMaterial::default().cull_mode, ..m };

    let paint = mats.add(one_sided(StandardMaterial { reflectance: 0.2, ..coat(solid(Color::srgb_u8(5, 5, 6), 0.15, 0.0)) }));
    // Premultiplied keeps the reflections at full strength however clear the glass is.
    let glass = mats.add(one_sided(StandardMaterial { reflectance: 0.6, alpha_mode: AlphaMode::Premultiplied, ..solid(Color::srgba(0.006, 0.009, 0.010, 0.74), 0.03, 0.0) }));
    let gloss = mats.add(one_sided(solid(Color::srgb(0.01, 0.01, 0.01), 0.22, 0.0)));
    let kit_mat = mats.add(solid(Color::srgb(0.012, 0.012, 0.013), 0.3, 0.0));
    // The lip sits low and catches the ground's light: rougher and less reflective, so it reads black.
    let lip_mat = mats.add(StandardMaterial { reflectance: 0.15, ..solid(Color::srgb(0.008, 0.008, 0.009), 0.5, 0.0) });
    let trim = mats.add(solid(Color::srgb(0.016, 0.016, 0.018), 0.65, 0.0));
    let comb = mats.add(StandardMaterial { base_color_texture: Some(HONEYCOMB), ..solid(Color::WHITE, 0.5, 0.0) });
    let red = mats.add(solid(Color::srgb(0.78, 0.015, 0.02), 0.35, 0.0));
    let chrome = mats.add(solid(Color::srgb(0.88, 0.89, 0.9), 0.12, 1.0));
    // The car doesn't say when it brakes, so these only ever glow faintly.
    let tail = mats.add(coat(glow(solid(Color::srgb_u8(0x9a, 0x0a, 0x10), 0.15, 0.0), LinearRgba::rgb(0.42, 0.006, 0.010))));
    let tail_clear = mats.add(coat(glow(solid(Color::srgb(0.87, 0.82, 0.73), 0.15, 0.0), LinearRgba::rgb(0.03, 0.027, 0.022))));
    let lens = mats.add(StandardMaterial { alpha_mode: AlphaMode::Premultiplied, ..one_sided(solid(Color::srgba(0.01, 0.012, 0.014, 0.10), 0.03, 0.0)) });
    // Dark smoked insides, so the chrome bowls, rings and lenses stand out.
    let housing = mats.add(solid(Color::srgb(0.035, 0.037, 0.040), 0.30, 0.5));
    let projector = mats.add(glow(solid(Color::srgb(0.70, 0.76, 0.82), 0.08, 0.0), LinearRgba::rgb(0.10, 0.11, 0.125)));
    let drl = mats.add(glow(solid(Color::srgb(0.95, 0.97, 1.0), 0.3, 0.0), LinearRgba::rgb(2.4, 2.5, 2.7)));
    let tail_dark = mats.add(coat(glow(solid(Color::srgb_u8(0x42, 0x07, 0x0b), 0.12, 0.0), LinearRgba::rgb(0.03, 0.001, 0.001))));
    let cabin = mats.add(solid(Color::srgb(0.055, 0.055, 0.06), 0.9, 0.0));
    let lining = mats.add(one_sided(solid(Color::srgb(0.07, 0.07, 0.075), 0.95, 0.0)));
    let lamp = mats.add(glow(solid(Color::srgb(0.80, 0.82, 0.85), 0.16, 1.0), LinearRgba::rgb(0.02, 0.021, 0.023)));
    let plate = mats.add(solid(Color::srgb(0.9, 0.9, 0.88), 0.5, 0.0));
    let blue = mats.add(solid(Color::srgb(0.02, 0.12, 0.5), 0.5, 0.0));
    let rubber = mats.add(solid(Color::srgb(0.028, 0.028, 0.029), 0.88, 0.0));
    let silver = mats.add(solid(Color::srgb_u8(0x9a, 0x9c, 0xa0), 0.35, 0.9));
    let wheel_black = mats.add(solid(Color::srgb(0.015, 0.015, 0.017), 0.35, 0.0));
    let steel = mats.add(solid(Color::srgb(0.22, 0.22, 0.23), 0.45, 1.0));
    let caliper_red = mats.add(solid(Color::srgb(0.7, 0.01, 0.015), 0.35, 0.0));

    let p = build_body();
    let (tyre, bright, dark) = build_wheel();
    let disc = revolve(&[(0.0, 0.034), (0.075, 0.034), (0.078, 0.012), (0.156, 0.012), (0.156, -0.012), (0.08, -0.012)], 22, 35.0);
    // Wraps round the edge of the disc, on its trailing side.
    let caliper = blob(Vec3::new(0.034, 0.078, 0.036), 0.45).moved(Vec3::new(-0.142, 0.0, 0.004));
    if std::env::var("GTI_SHOT").is_ok() {
        let sizes = [&p.paint, &p.glass, &p.gloss, &p.trim, &p.comb, &p.red, &p.chrome, &p.tail, &p.tail_clear, &p.lens, &p.tail_dark, &p.cabin, &p.lining, &p.housing, &p.projector, &p.lamp, &p.plate, &p.blue].map(|s| s.0.len());
        info!("car model sizes {sizes:?}; wheel {:?}", [&tyre, &bright, &dark, &disc, &caliper].map(|s| s.0.len()));
        let body: usize = sizes.iter().sum();
        let wheel: usize = [&tyre, &bright, &dark, &disc, &caliper].iter().map(|s| s.0.len()).sum();
        info!("car model: {} triangles (body {body}, each wheel {wheel})", body + wheel * 4);
    }
    let body = [
        (p.paint, paint.clone()),
        (p.glass, glass.clone()),
        (p.gloss, gloss),
        (p.trim, trim),
        (p.comb, comb),
        (p.red, red),
        (p.chrome, chrome),
        (p.tail, tail),
        (p.tail_clear, tail_clear),
        (p.housing, housing),
        (p.projector, projector),
        (p.tail_dark, tail_dark),
        (p.cabin, cabin),
        (p.lining, lining),
        (p.lamp, lamp),
        (p.plate, plate),
        (p.blue, blue),
        (p.drl, drl),
    ]
    .map(|(s, m)| (Mesh3d(meshes.add(s.mesh())), MeshMaterial3d(m), Transform::from_xyz(0.0, -DROP, 0.0)));
    // Clear, so it must not shade the inside of the lamps.
    let clear = (Mesh3d(meshes.add(p.lens.mesh())), MeshMaterial3d(lens), NotShadowCaster, Transform::from_xyz(0.0, -DROP, 0.0));
    let wheel_black_pocket = mats.add(solid(Color::srgb(0.01, 0.01, 0.011), 0.2, 0.0));
    let wheel = [(tyre, rubber), (bright, silver.clone()), (dark, wheel_black)].map(|(s, m)| (Mesh3d(meshes.add(s.mesh())), MeshMaterial3d(m)));
    let brake = [(disc, steel), (caliper, caliper_red)].map(|(s, m)| (Mesh3d(meshes.add(s.mesh())), MeshMaterial3d(m)));

    // A soft dark patch where the body keeps the sky's light off the road. 2.5 cm up: the garage
    // floor sits at 1.2 cm, and level with it the two fought and the patch showed as shards.
    let ground = mats.add(StandardMaterial { base_color_texture: Some(SHADOW), unlit: true, alpha_mode: AlphaMode::Blend, ..default() });
    let patch = (Mesh3d(meshes.add(Plane3d::default().mesh().size(5.2, 2.9))), MeshMaterial3d(ground), NotShadowCaster, NotShadowReceiver, Transform::from_xyz(-0.2, 0.025, 0.0));

    // Neon underglow strip, hidden until the garage turns it on.
    let neon_mat = mats.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(0.0, 1.6, 2.4), ..default() });
    let neon = (crate::garage::Neon, Mesh3d(meshes.add(Plane3d::default().mesh().size(4.4, 1.8))), MeshMaterial3d(neon_mat.clone()), NotShadowCaster, NotShadowReceiver, Visibility::Hidden, Transform::from_xyz(-0.15, 0.06, 0.0));
    // Let the garage recolour paint, rims, glass and the neon live.
    commands.insert_resource(crate::garage::CarMats { paint: paint.clone(), rims: silver.clone(), glass: glass.clone(), neon: neon_mat });
    // Alloy designs, swapped live from the garage (see alloy_designs).
    let (faces, pockets): (Vec<Handle<Mesh>>, Vec<Handle<Mesh>>) = alloy_designs().into_iter().map(|(f, p)| (meshes.add(f.mesh()), meshes.add(p.mesh()))).unzip();
    let pocket_mesh = pockets[0].clone();
    commands.insert_resource(crate::garage::RimMeshes { faces, pockets });

    commands
        .spawn((Transform::default(), Visibility::default(), car))
        .with_children(|root| {
            root.spawn(patch);
            root.spawn(neon);
            root.spawn((Body, Transform::default(), Visibility::default())).with_children(|b| {
                for part in body {
                    b.spawn((part, Procedural));
                }
                b.spawn((clear, Procedural));
                // Front lip: one fitted to the code-built bumper, one to the local model's (shown
                // when that model takes over).
                b.spawn((Mesh3d(meshes.add(build_splitter(1.66, 0.15, 0.17).mesh())), MeshMaterial3d(lip_mat.clone()), Procedural, Transform::default()));
                b.spawn((ModelLip, Mesh3d(meshes.add(build_splitter(1.76, 0.122, 0.17).mesh())), MeshMaterial3d(lip_mat.clone()), Visibility::Hidden, Transform::default()));
                // Body kit, hidden until the garage turns it on.
                b.spawn((crate::garage::BodyKit, Mesh3d(meshes.add(build_kit().mesh())), MeshMaterial3d(kit_mat.clone()), Visibility::Hidden, Transform::default()));
            });
            for (x, front) in [(AXLE_F, true), (AXLE_R, false)] {
                for side in [-1.0f32, 1.0] {
                    let at = Transform::from_xyz(x, WHEEL_R, side * TRACK);
                    // The parts are built for the right side; half a turn makes the left.
                    let flip = if side < 0.0 { Quat::from_rotation_y(TAU / 2.0) } else { Quat::IDENTITY };
                    root.spawn((Wheel { front }, at, Visibility::default())).with_children(|w| {
                        for (i, part) in wheel.clone().into_iter().enumerate() {
                            let mut e = w.spawn((part, Procedural, Transform::from_rotation(flip)));
                            // Index 1 is the silver rim face; tag it so the garage can swap the alloy.
                            if i == 1 {
                                e.insert(crate::garage::RimFace);
                            }
                            // Index 2 is the dark barrel; with the model it only shows under a garage alloy.
                            if i == 2 {
                                e.insert(crate::garage::RimBarrel);
                            }
                        }
                        // The two-tone pockets, swapped with the face.
                        w.spawn((crate::garage::RimPocket, Mesh3d(pocket_mesh.clone()), MeshMaterial3d(wheel_black_pocket.clone()), Procedural, Transform::from_rotation(flip)));
                    });
                    root.spawn((Hub { front }, at, Visibility::default())).with_children(|h| {
                        h.spawn((brake[0].clone(), Procedural, Transform::from_rotation(flip)));
                        // Not flipped: the caliper sits behind the axle on both sides.
                        h.spawn((brake[1].clone(), Procedural, Transform::from_rotation(Quat::from_rotation_z(-0.35))));
                    });
                }
            }
        })
        .id()
}

#[allow(clippy::type_complexity)]
pub fn update_model(
    mut root: Query<(&Car, &mut Transform), (Without<Wheel>, Without<Body>, Without<Hub>)>,
    mut wheels: Query<(&Wheel, &mut Transform), (Without<Body>, Without<Hub>)>,
    mut hubs: Query<(&Hub, &mut Transform), (Without<Body>, Without<Wheel>)>,
    mut body: Query<&mut Transform, (With<Body>, Without<Wheel>, Without<Hub>)>,
) {
    let Ok((car, mut t)) = root.single_mut() else { return };
    t.translation = Vec3::new(car.pos.x, layer_road_top(), car.pos.y);
    t.rotation = Quat::from_rotation_y(-car.heading);
    let steer = |front: bool| if front { Quat::from_rotation_y(-car.steer) } else { Quat::IDENTITY };
    for (w, mut t) in &mut wheels {
        t.rotation = steer(w.front) * Quat::from_rotation_z(-car.wheel_spin);
    }
    for (h, mut t) in &mut hubs {
        t.rotation = steer(h.front);
    }
    if let Ok(mut t) = body.single_mut() {
        // Flat ground everywhere: no off-road suspension jolt (user: the car hopped too much),
        // only the body's pitch and roll from braking, throttle and cornering.
        t.translation.y = 0.0;
        t.rotation = Quat::from_rotation_z(car.pitch) * Quat::from_rotation_x(car.roll);
    }
}

// ---------------------------------------------------------------- local test model

/// Where a local-only test model may sit, under `assets/`. It is git-ignored and never shipped:
/// when the file is absent the load just fails and the code-built car stays.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = "export function gti_ready() { window.dispatchEvent(new Event('gti-ready')); }
export function gti_param(k) { return new URLSearchParams(window.location.search).get(k) ?? (window.gtiDefaults && window.gtiDefaults[k]) ?? ''; }
export function gti_car(t, x, z, heading, speed, steer, impact, engine_on, rpm, gear) { const c = window.__car; window.__car = { t, x, z, heading, speed, steer, impact, engine_on, rpm, gear, hits: (c ? c.hits : 0) + (impact > 0.5 ? 1 : 0), hardest: Math.max(c ? c.hardest : 0, impact) }; }
export function gti_goto() { const g = window.__goto; window.__goto = null; return g ? g.join(',') : ''; }")]
extern "C" {
    fn gti_ready();
    fn gti_param(key: &str) -> String;
    fn gti_goto() -> String;
    #[allow(clippy::too_many_arguments)]
    fn gti_car(t: f64, x: f32, z: f32, heading: f32, speed: f32, steer: f32, impact: f32, engine_on: bool, rpm: f32, gear: i32);
}

/// Mirrors the car's state into `window.__car` (time s, position m, heading rad, forward speed m/s,
/// front wheel angle rad, this frame's impact m/s, plus a running count of frames with a knock and the
/// hardest knock) for browser test scripts. Only with `?probe=1` in the page URL.
/// Test scripts may also set `window.__goto = [x, z, heading]` to put the car there.
pub fn probe_car(time: Res<Time>, mut cars: Query<&mut crate::car::Car>, mut on: Local<Option<bool>>) {
    if !*on.get_or_insert_with(|| url_param("probe") == "1") {
        return;
    }
    let Ok(mut c) = cars.single_mut() else { return };
    #[cfg(target_arch = "wasm32")]
    {
        let g: Vec<f32> = gti_goto().split(',').filter_map(|v| v.parse().ok()).collect();
        if g.len() == 3 {
            c.place(Vec2::new(g[0], g[1]), g[2]);
        }
    }
    let c = &*c;
    #[cfg(target_arch = "wasm32")]
    gti_car(time.elapsed_secs_f64(), c.pos.x, c.pos.y, c.heading, c.speed(), c.steer, c.impact, c.engine_on, c.rpm, c.gear);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (time, c);
}

/// A page URL query value (`?model=local/x.glb`), for trying things without a rebuild; else the
/// page's `window.gtiDefaults[key]` (the published build sets `model: 'none'`). Empty when absent,
/// and always empty off the web.
pub fn url_param(key: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    return gti_param(key);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
        String::new()
    }
}

/// Tell the page's loading screen the game is up: the car exists, the local model (if any) is
/// shown or failed to load, and a few frames have gone by so the first picture is on screen.
fn splash_ready(mut frames: Local<u32>, assets: Res<AssetServer>, props: Option<Res<crate::props::PropsBuilt>>, bodies: Query<(), With<Body>>, models: Query<(&WorldAssetRoot, &Visibility), With<LocalModel>>) {
    if *frames > 10 || bodies.is_empty() || props.is_none() {
        return;
    }
    if models.iter().any(|(root, vis)| *vis == Visibility::Hidden && !assets.load_state(root.0.id()).is_failed()) {
        return;
    }
    *frames += 1;
    if *frames == 10 {
        #[cfg(target_arch = "wasm32")]
        gti_ready();
    }
}

const LOCAL_MODEL: &str = "local/golf.glb";
/// Model frame (y up, +z forward, +x left) to ours: turned a quarter about y, wheel centres on
/// our axles (its wheel centre sits 0.174 m up, its axles straddle 0.0045 m behind its origin).
const LOCAL_MODEL_AT: Vec3 = Vec3::new(-0.2655, WHEEL_R - 0.174, 0.0);

/// Ask for the local model once the car's body exists; it stays hidden until it is ready.
fn load_local_model(mut commands: Commands, assets: Res<AssetServer>, bodies: Query<Entity, Added<Body>>) {
    for body in &bodies {
        // `?model=local/other.glb` tries another file; `?model=none` keeps the code-built car.
        let path = url_param("model");
        if path == "none" {
            return;
        }
        let path = if path.is_empty() { LOCAL_MODEL.to_string() } else { path };
        let scene = assets.load(GltfAssetLabel::Scene(0).from_asset(path));
        commands.entity(body).with_children(|b| {
            b.spawn((LocalModel, WorldAssetRoot(scene), Transform::from_translation(LOCAL_MODEL_AT).with_rotation(Quat::from_rotation_y(FRAC_PI_2)), Visibility::Hidden))
                .observe(local_model_ready);
        });
    }
}

/// The model is in: show it, hide the code-built parts, give it our paint and rims (so the garage
/// still recolours them), and move its wheels and discs onto our wheels so they spin and steer.
#[allow(clippy::too_many_arguments)]
fn local_model_ready(
    ready: On<WorldInstanceReady>,
    mut commands: Commands,
    children: Query<&Children>,
    parents: Query<&ChildOf>,
    transforms: Query<&Transform>,
    names: Query<&Name>,
    mats: Query<&GltfMaterialName>,
    procedural: Query<Entity, With<Procedural>>,
    lips: Query<Entity, With<ModelLip>>,
    wheels: Query<(Entity, &Wheel, &Transform)>,
    car_mats: Option<Res<crate::garage::CarMats>>,
    rim_parts: Query<Entity, Or<(With<crate::garage::RimFace>, With<crate::garage::RimPocket>, With<crate::garage::RimBarrel>)>>,
) {
    let root = ready.entity;
    commands.entity(root).insert(Visibility::Inherited);
    for e in &lips {
        commands.entity(e).insert(Visibility::Inherited);
    }
    for e in &procedural {
        commands.entity(e).insert(Visibility::Hidden);
    }
    // The garage alloys are drawn for our own 0.264 m rim; the model's tyre seats a 0.243 m one.
    for e in &rim_parts {
        let rotation = transforms.get(e).map(|t| t.rotation).unwrap_or_default();
        commands.entity(e).insert(Transform { rotation, scale: Vec3::splat(MODEL_RIM_SCALE), translation: Vec3::Z * MODEL_RIM_Z });
    }
    // Is `e` part of one of the model's four wheels (not its brakes or the cabin)?
    let in_wheel = |mut e: Entity| loop {
        if names.get(e).is_ok_and(|n| n.as_str().starts_with("WHEEL_")) {
            return true;
        }
        let Ok(p) = parents.get(e) else { return false };
        e = p.parent();
    };
    let root_at = transforms.get(root).copied().unwrap_or_default();
    // A node's place in the car frame: the scene root's transform times every transform below it.
    let in_car = |mut e: Entity| {
        let mut m = Mat4::IDENTITY;
        while e != root {
            m = transforms.get(e).map_or(Mat4::IDENTITY, |t| t.to_matrix()) * m;
            let Ok(p) = parents.get(e) else { break };
            e = p.parent();
        }
        root_at.to_matrix() * m
    };
    // Only the big shapes cast the car's shadow: body, roof, glass and tyres give the same
    // silhouette as all 354 parts, and the shadow pass over every part cost ~14 fps on the web.
    // `?carshadow=0` turns it off entirely, `?carshadow=all` back on for every part.
    let shadow = url_param("carshadow");
    for e in children.iter_descendants(root) {
        let big = mats.get(e).is_ok_and(|m| matches!(m.0.as_str(), "Paint" | "Paint_roof" | "EXT_Tyre" | "GlassMtl" | "GlassDarkMtl" | "GlassInt"));
        if shadow == "0" || (shadow != "all" && !big) {
            commands.entity(e).insert(NotShadowCaster);
        }
        if let (Some(cm), Ok(name)) = (&car_mats, mats.get(e)) {
            match name.0.as_str() {
                "Paint" | "Paint_roof" => {
                    commands.entity(e).insert(MeshMaterial3d(cm.paint.clone()));
                }
                // The model's own alloy (its centre badge is lights_chrome): the garage's rim
                // colour, hidden when the garage fits another design. The same plastic is in the
                // cabin and rims_black is the brake hubs, so only the wheels' own parts.
                "plastic_smooth_int" | "lights_chrome" if in_wheel(e) => {
                    commands.entity(e).insert(crate::garage::ModelRim);
                    if name.0 == "plastic_smooth_int" {
                        commands.entity(e).insert(MeshMaterial3d(cm.rims.clone()));
                    }
                }
                "GlassMtl" | "GlassDarkMtl" => {
                    commands.entity(e).insert(MeshMaterial3d(cm.glass.clone()));
                }
                _ => {}
            }
        }
        let Ok(name) = names.get(e) else { continue };
        let Some(corner) = name.as_str().strip_prefix("WHEEL_").or_else(|| name.as_str().strip_prefix("DISC_")) else { continue };
        let (front, left) = match corner {
            "LF" => (true, true),
            "RF" => (true, false),
            "LR" => (false, true),
            "RR" => (false, false),
            _ => continue,
        };
        let Some((wheel, _, at)) = wheels.iter().find(|(_, w, t)| w.front == front && (t.translation.z < 0.0) == left) else { continue };
        // Its place relative to our (unturned) wheel, centred on our axle so it spins true.
        let (scale, rotation, mut translation) = (Mat4::from_translation(at.translation).inverse() * in_car(e)).to_scale_rotation_translation();
        translation.x = 0.0;
        translation.y = 0.0;
        commands.entity(e).insert((ChildOf(wheel), Transform { translation, rotation, scale }));
    }
}

pub fn layer_road_top() -> f32 {
    crate::world::layer::ROAD + 0.04
}

// ---------------------------------------------------------------- textures and reflections

/// One tile of honeycomb: dark openings between slightly lighter ribs.
fn add_honeycomb(mut images: ResMut<Assets<Image>>) {
    let (w, h) = (104usize, 60usize);
    let mut data = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            // Hexagon centres: the tile's corners and its middle.
            let p = Vec2::new((x as f32 + 0.5) / w as f32 * 1.732, (y as f32 + 0.5) / h as f32);
            let hex = |c: Vec2| {
                let d = (p - c).abs();
                d.y.max(d.x * 0.866 + d.y * 0.5)
            };
            let d = [(0.0, 0.0), (1.732, 0.0), (0.0, 1.0), (1.732, 1.0), (0.866, 0.5)].iter().map(|&(a, b)| hex(Vec2::new(a, b))).fold(f32::MAX, f32::min);
            let rib = ((d - 0.39) / 0.04).clamp(0.0, 1.0);
            let c = (2.0 + rib * 34.0) as u8;
            data.extend([c, c, c, 255]);
        }
    }
    let mut img = Image::new(Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    let _ = images.insert(&HONEYCOMB, img);
}

/// The soft shadow: black, fading out past the car's outline.
fn add_shadow(mut images: ResMut<Assets<Image>>) {
    let (w, h) = (128usize, 72usize);
    let mut data = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            // Metres from the middle; the plane is 5.2 x 2.9 m.
            let p = Vec2::new((x as f32 + 0.5) / w as f32 - 0.5, (y as f32 + 0.5) / h as f32 - 0.5).abs() * Vec2::new(5.2, 2.9);
            let d = (p - Vec2::new(1.75, 0.55)).max(Vec2::ZERO).length();
            let k = (1.0 - d / 0.80).clamp(0.0, 1.0);
            data.extend([0, 0, 0, (k * k * (3.0 - 2.0 * k) * 190.0) as u8]);
        }
    }
    let img = Image::new(Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    let _ = images.insert(&SHADOW, img);
}

/// Smooth noise from 0 to 1 that repeats nowhere near the sizes used here.
fn noise(p: Vec3) -> f32 {
    let (i, f) = (p.floor(), p - p.floor());
    let f = f * f * (3.0 - 2.0 * f);
    let hash = |c: Vec3| ((c.dot(Vec3::new(127.1, 311.7, 74.7))).sin() * 43758.547).rem_euclid(1.0);
    let mut v = 0.0;
    for k in 0..8 {
        let o = Vec3::new((k & 1) as f32, (k >> 1 & 1) as f32, (k >> 2 & 1) as f32);
        let w = (Vec3::ONE - o) * (Vec3::ONE - f) + o * f;
        v += hash(i + o) * w.x * w.y * w.z;
    }
    v
}

/// What the paint reflects in a direction: sky, a bright horizon, the sun, dark ground.
fn sky_colour(d: Vec3) -> Vec3 {
    let sun = crate::SUN_DIR.normalize();
    // The game's own sky, with more contrast so it reads in black paint.
    let up = Vec3::new(d.x, d.y.max(0.0), d.z).normalize_or(Vec3::Y);
    let drawn = crate::sky_colour(up);
    let sky = Vec3::new(drawn.red, drawn.green, drawn.blue);
    let sky = sky * (0.55 + 0.75 * sky.element_sum() / 3.0);
    let ground = Vec3::new(0.15, 0.158, 0.172).lerp(Vec3::new(0.045, 0.047, 0.051), (-d.y * 1.3).clamp(0.0, 1.0));
    // A village skyline all round: trees, with pale house walls between them.
    let round = Vec3::new(d.x, 0.0, d.z).normalize_or_zero();
    let trees = 0.04 + 0.08 * noise(round * 3.0 + 3.0);
    let house = ((noise(round * 3.5 + 40.0) - 0.4) / 0.3).clamp(0.0, 1.0);
    let top = trees + (0.085 - trees) * house;
    let skyline = Vec3::new(0.10, 0.12, 0.085).lerp(Vec3::new(0.24, 0.22, 0.19), house);
    let sky = skyline.lerp(sky, ((d.y - top) / 0.05).clamp(0.0, 1.0));
    let c = ground.lerp(sky, ((d.y + 0.015) / 0.03).clamp(0.0, 1.0));
    let s = d.dot(sun).max(0.0);
    // Soft-edged and not too bright: a hard, hot spot leaves specks when Bevy blurs the map.
    let disc = ((s - 0.9970) / 0.0025).clamp(0.0, 1.0);
    c + Vec3::new(1.0, 0.90, 0.74) * (disc * 16.0 + s.powf(350.0) * 2.5)
}

/// A float as a 16-bit half (positive, ordinary values only).
fn half(v: f32) -> u16 {
    if v < 6.2e-5 {
        return 0;
    }
    let bits = v.min(65000.0).to_bits();
    ((((bits >> 23) as i32 - 112) << 10) as u32 | ((bits >> 13) & 0x3ff)) as u16
}

fn sky_cubemap() -> Image {
    let n = 256usize;
    let mut data = Vec::with_capacity(n * n * 6 * 8);
    for face in 0..6 {
        for y in 0..n {
            for x in 0..n {
                let (u, v) = ((x as f32 + 0.5) / n as f32 * 2.0 - 1.0, (y as f32 + 0.5) / n as f32 * 2.0 - 1.0);
                let d = match face {
                    0 => Vec3::new(1.0, -v, -u),
                    1 => Vec3::new(-1.0, -v, u),
                    2 => Vec3::new(u, 1.0, v),
                    3 => Vec3::new(u, -1.0, -v),
                    4 => Vec3::new(u, -v, 1.0),
                    _ => Vec3::new(-u, -v, -1.0),
                };
                // Cubemaps are left-handed: Bevy flips z when it looks a direction up.
                let c = sky_colour((d * Vec3::new(1.0, 1.0, -1.0)).normalize());
                for k in [c.x, c.y, c.z, 1.0] {
                    data.extend(half(k).to_le_bytes());
                }
            }
        }
    }
    let mut img = Image::new(Extent3d { width: n as u32, height: n as u32, depth_or_array_layers: 6 }, TextureDimension::D2, data, TextureFormat::Rgba16Float, RenderAssetUsages::RENDER_WORLD);
    img.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..default() });
    img
}

/// Gives the camera the sky as its reflection source, once. Bevy filters the sky again every
/// frame while the generator is there, which is costly, and our sky never changes: so once the
/// filter has surely run (its shaders load in the background), keep only the finished result.
/// Native: filter the sky with the GPU generator (best quality), then drop the generator once the
/// filtered result is baked, because our sky never changes.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::type_complexity)]
fn add_reflections(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut frames: Local<u32>,
    bare: Query<Entity, (With<Camera3d>, Without<GeneratedEnvironmentMapLight>, Without<EnvironmentMapLight>)>,
    filtering: Query<Entity, (With<GeneratedEnvironmentMapLight>, With<EnvironmentMapLight>)>,
    time: Res<Time<Real>>,
    mut since: Local<f32>,
) {
    for cam in &bare {
        commands.entity(cam).insert(GeneratedEnvironmentMapLight { environment_map: images.add(sky_cubemap()), intensity: SKY_LIGHT, ..default() });
        (*frames, *since) = (0, 0.0);
    }
    for cam in &filtering {
        *frames += 1;
        *since += time.delta_secs();
        if *frames > 120 && *since > 5.0 {
            commands.entity(cam).remove::<GeneratedEnvironmentMapLight>();
        }
    }
}

/// Web: WebGL2 has no compute, so the GPU env-map generator can't run and the paint would be flat
/// black. Instead give the camera a plain EnvironmentMapLight straight from the static sky cubemap
/// (with a mip chain for rougher surfaces), once. The glossy clearcoat then reflects the sky, which
/// is what makes the car read as real.
#[cfg(target_arch = "wasm32")]
fn add_reflections(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    bare: Query<Entity, (With<Camera3d>, Without<EnvironmentMapLight>)>,
) {
    for cam in &bare {
        let map = images.add(sky_cubemap());
        commands.entity(cam).insert(EnvironmentMapLight {
            diffuse_map: map.clone(),
            specular_map: map,
            intensity: SKY_LIGHT,
            ..default()
        });
    }
}

/// Self-check hook: GTI_ORBIT="angle,distance,height" looks at the car from around it
/// (0 = from the front, 90 = its right side, 180 = behind; default 4.8 m away, 1.3 m up).
fn orbit_camera(cars: Query<&Car>, mut cam: Query<&mut Transform, With<Camera3d>>) {
    let Ok(spec) = std::env::var("GTI_ORBIT") else { return };
    let (Ok(car), Ok(mut t)) = (cars.single(), cam.single_mut()) else { return };
    let v: Vec<f32> = spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    let get = |i: usize, d: f32| v.get(i).copied().unwrap_or(d);
    let a = car.heading + get(0, 0.0).to_radians();
    let base = Vec3::new(car.pos.x, layer_road_top(), car.pos.y);
    // The middle of the car is a little behind the centre of gravity.
    let mid = base + Vec3::new(car.heading.cos(), 0.0, car.heading.sin()) * -0.2;
    let eye = mid + Vec3::new(a.cos(), 0.0, a.sin()) * get(1, 4.8) + Vec3::Y * get(2, 1.3);
    *t = Transform::from_translation(eye).looking_at(mid + Vec3::Y * 0.65, Vec3::Y);
}

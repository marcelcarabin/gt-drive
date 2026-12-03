//! The garage room: a code-built detailing workshop that appears around the car when the garage opens.
//!
//! Everything static is merged into one mesh per material (4 draw calls in total) with vertex colours
//! carrying the paint, so the cost while open is tiny and nothing exists on screen while closed (the root
//! is `Visibility::Hidden`). Lighting is deliberately not done with point/spot lights (clustered-light cost
//! on WebGL2, and daynight.rs expects exactly one DirectionalLight): the ceiling strips are unlit-white
//! emissive, the floor is a low-roughness epoxy that reflects the sky environment light, and while the room
//! is open the global ambient is lifted so it looks like a lit showroom by day and by night. The parts are
//! NotShadowCaster so the sun's single cascade does not black out the interior (the ceiling would shadow it).
//!
//! Local frame of the room root: +X is the car's heading, +Y up, +Z the car's right, origin on the road
//! under the car. The room spans x -9..9, z -6..6, y 0..4 so the chase camera (6.2 m back, orbiting) stays
//! inside. All faces are single-sided, so a camera outside a wall (the top-down view, camera 2) sees through it.

use super::Garage;
use crate::car::Car;
use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::Aabb;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

const X0: f32 = -9.0;
const X1: f32 = 9.0;
const HW: f32 = 6.0;
const H: f32 = 4.0;
/// Global ambient brightness while the garage is open (the world's day value is 1000).
const AMBIENT_OPEN: f32 = 6500.0;

#[derive(Component)]
pub struct GarageRoom;

/// Marks the merged room meshes so the world-hiding pass leaves them alone.
#[derive(Component)]
pub struct RoomPart;

/// Accumulates one merged mesh: positions, normals, linear vertex colours, triangles.
#[derive(Default)]
struct Mb {
    pos: Vec<[f32; 3]>,
    nor: Vec<[f32; 3]>,
    col: Vec<[f32; 4]>,
    idx: Vec<u32>,
}

fn lin(c: [f32; 3]) -> [f32; 4] {
    let l = Color::srgb(c[0], c[1], c[2]).to_linear();
    [l.red, l.green, l.blue, 1.0]
}

fn shade(c: [f32; 3], k: f32) -> [f32; 3] {
    [(c[0] * k).min(1.0), (c[1] * k).min(1.0), (c[2] * k).min(1.0)]
}

impl Mb {
    /// A quad a-b-c-d (counter-clockwise seen from the front) with a colour per corner.
    fn quad(&mut self, p: [Vec3; 4], c: [[f32; 3]; 4]) {
        let n = (p[1] - p[0]).cross(p[3] - p[0]).normalize_or_zero();
        let b = self.pos.len() as u32;
        for i in 0..4 {
            self.pos.push(p[i].to_array());
            self.nor.push(n.to_array());
            self.col.push(lin(c[i]));
        }
        self.idx.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
    }

    /// Axis-aligned box, centre `c`, size `s`, with a top/side/end shading so the faces read.
    fn cuboid(&mut self, c: Vec3, s: Vec3, col: [f32; 3]) {
        let (a, b) = (c - s * 0.5, c + s * 0.5);
        let v = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let (t, f, e) = (shade(col, 1.12), col, shade(col, 0.82));
        // +X, -X, +Z, -Z, +Y, -Y (bottom hidden: never visible)
        self.quad([v(b.x, a.y, a.z), v(b.x, b.y, a.z), v(b.x, b.y, b.z), v(b.x, a.y, b.z)], [f; 4]);
        self.quad([v(a.x, a.y, b.z), v(a.x, b.y, b.z), v(a.x, b.y, a.z), v(a.x, a.y, a.z)], [f; 4]);
        self.quad([v(b.x, a.y, b.z), v(b.x, b.y, b.z), v(a.x, b.y, b.z), v(a.x, a.y, b.z)], [e; 4]);
        self.quad([v(a.x, a.y, a.z), v(a.x, b.y, a.z), v(b.x, b.y, a.z), v(b.x, a.y, a.z)], [e; 4]);
        self.quad([v(a.x, b.y, b.z), v(b.x, b.y, b.z), v(b.x, b.y, a.z), v(a.x, b.y, a.z)], [t; 4]);
    }

    /// Cylinder around `axis` (unit), centre `c`, with a solid cap at each end; `ring` makes the +axis cap a
    /// ring with a dark hub of that inner radius (tyres, hose drum).
    fn cylinder(&mut self, c: Vec3, axis: Vec3, r: f32, len: f32, seg: usize, col: [f32; 3], ring: Option<(f32, [f32; 3])>) {
        let u = if axis.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
        let u = (u - axis * u.dot(axis)).normalize();
        let w = axis.cross(u);
        let ring_pt = |i: usize, rad: f32, h: f32| {
            let a = i as f32 / seg as f32 * std::f32::consts::TAU;
            c + axis * h + (u * a.cos() + w * a.sin()) * rad
        };
        let (top, bot) = (len * 0.5, -len * 0.5);
        for i in 0..seg {
            let j = (i + 1) % seg;
            let k = if (i + seg / 4) % 2 == 0 { 1.0 } else { 0.9 };
            self.quad([ring_pt(i, r, bot), ring_pt(j, r, bot), ring_pt(j, r, top), ring_pt(i, r, top)], [shade(col, k); 4]);
            // Cap: triangle fan as degenerate quad (centre repeated) keeps one code path.
            let (inner, ic) = ring.unwrap_or((0.0, col));
            if inner > 0.0 {
                self.quad(
                    [ring_pt(i, inner, top), ring_pt(j, inner, top), ring_pt(j, r, top), ring_pt(i, r, top)].map(|p| p),
                    [shade(col, 1.15); 4],
                );
                self.quad([ring_pt(i, inner, top - 0.03), ring_pt(j, inner, top - 0.03), ring_pt(j, inner, top), ring_pt(i, inner, top)], [ic; 4]);
                self.quad(
                    [c + axis * (top - 0.03), c + axis * (top - 0.03), ring_pt(j, inner, top - 0.03), ring_pt(i, inner, top - 0.03)],
                    [ic; 4],
                );
            } else {
                self.quad([c + axis * top, ring_pt(i, r, top), ring_pt(j, r, top), c + axis * top], [shade(col, 1.15); 4]);
            }
        }
    }

    fn mesh(self) -> Mesh {
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        let uv: Vec<[f32; 2]> = vec![[0.0, 0.0]; self.pos.len()];
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.nor);
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.col);
        m.insert_indices(Indices::U32(self.idx));
        m
    }
}

/// A vertical wall piece on plane `fixed` (an x or z constant), from `a` to `b` along the wall, `y0..y1`, with a
/// colour at the bottom and top. `nx` true: wall is at x = `fixed` and faces +X if `face > 0`; else it is at z.
fn wall(m: &mut Mb, along_x: bool, fixed: f32, face: f32, a: f32, b: f32, y0: f32, y1: f32, c0: [f32; 3], c1: [f32; 3]) {
    let p = |t: f32, y: f32| if along_x { Vec3::new(t, y, fixed) } else { Vec3::new(fixed, y, t) };
    let q = [p(a, y0), p(b, y0), p(b, y1), p(a, y1)];
    let want = if along_x { Vec3::new(0.0, 0.0, face) } else { Vec3::new(face, 0.0, 0.0) };
    if (q[1] - q[0]).cross(q[3] - q[0]).dot(want) >= 0.0 {
        m.quad(q, [c0, c0, c1, c1]);
    } else {
        m.quad([q[1], q[0], q[3], q[2]], [c0, c0, c1, c1]);
    }
}

/// Horizontal rectangle at height y facing up (`up`) or down, x0..x1, z0..z1.
fn flat(m: &mut Mb, y: f32, x0: f32, x1: f32, z0: f32, z1: f32, up: bool, c: [[f32; 3]; 4]) {
    let q = [Vec3::new(x0, y, z1), Vec3::new(x1, y, z1), Vec3::new(x1, y, z0), Vec3::new(x0, y, z0)];
    if up {
        m.quad(q, c);
    } else {
        m.quad([q[3], q[2], q[1], q[0]], [c[3], c[2], c[1], c[0]]);
    }
}

/// Deterministic noise in 0..1 for the scattered tool shapes.
fn hash(i: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B1) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

pub fn build(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let mut matte = Mb::default(); // painted walls, ceiling, door, shelving, chest, tyres
    let mut metal = Mb::default(); // tools, handles, lift, drain
    let mut glow = Mb::default(); // unlit ceiling panels and window strips
    let mut floor = Mb::default(); // polished epoxy with baked light pools

    // ---- Floor: 0.5 m grid with vertex colours: base grey, darker by the walls, bright pools under the strips.
    let strips: Vec<(f32, f32)> = [-2.6f32, 2.6].iter().flat_map(|&z| [-6.0f32, -2.0, 2.0, 6.0].iter().map(move |&x| (x, z))).collect();
    let floor_col = |x: f32, z: f32| {
        let edge = ((HW - z.abs()).min((x - X0).min(X1 - x)) / 1.6).clamp(0.0, 1.0);
        let mut k = 0.50 + 0.12 * edge;
        for &(sx, sz) in &strips {
            let (dx, dz) = ((x - sx) / 2.4, (z - sz) / 0.9);
            k += 0.17 * (-(dx * dx + dz * dz)).exp();
        }
        let g = k.min(0.9);
        [g * 1.02, g, g * 0.97]
    };
    let step = 0.5;
    let (nx, nz) = (((X1 - X0) / step) as i32, ((2.0 * HW) / step) as i32);
    for i in 0..nx {
        for j in 0..nz {
            let (xa, za) = (X0 + i as f32 * step, -HW + j as f32 * step);
            let (xb, zb) = (xa + step, za + step);
            let c = [floor_col(xa, zb), floor_col(xb, zb), floor_col(xb, za), floor_col(xa, za)];
            flat(&mut floor, 0.0, xa, xb, za, zb, true, c);
        }
    }

    // ---- Walls: black rubber foot, dark skirting band with a lighter trim line, pale paint above that.
    let foot = [0.05, 0.05, 0.06];
    let skirt = [0.17, 0.19, 0.23];
    let trim = [0.62, 0.64, 0.68];
    let paint = [0.86, 0.87, 0.88];
    let paint_top = [0.74, 0.75, 0.78];
    for (along_x, fixed, face, a, b) in [(true, -HW, 1.0, X0, X1), (true, HW, -1.0, X0, X1), (false, X0, 1.0, -HW, HW), (false, X1, -1.0, -HW, HW)] {
        wall(&mut matte, along_x, fixed, face, a, b, 0.0, 0.12, foot, foot);
        wall(&mut matte, along_x, fixed, face, a, b, 0.12, 1.0, shade(skirt, 0.8), skirt);
        wall(&mut matte, along_x, fixed, face, a, b, 1.0, 1.04, trim, trim);
        wall(&mut matte, along_x, fixed, face, a, b, 1.04, H, paint, paint_top);
    }
    // Vertical seams between wall panels, every 3 m, to break up the flat paint.
    for k in 1..6 {
        let x = X0 + k as f32 * 3.0;
        for (zf, face) in [(-HW, 1.0), (HW, -1.0)] {
            wall(&mut matte, true, zf + 0.004 * face, face, x - 0.015, x + 0.015, 1.04, H, shade(paint, 0.7), shade(paint, 0.7));
        }
    }
    // Ceiling and cross beams.
    flat(&mut matte, H, X0, X1, -HW, HW, false, [[0.93, 0.94, 0.95]; 4]);
    for k in 0..5 {
        let x = X0 + 1.8 + k as f32 * 3.6;
        matte.cuboid(Vec3::new(x, H - 0.17, 0.0), Vec3::new(0.3, 0.34, 2.0 * HW), [0.78, 0.8, 0.83]);
    }
    // LED panels: white housing frame (matte) plus the emissive strip below.
    for &(sx, sz) in &strips {
        matte.cuboid(Vec3::new(sx, H - 0.372, sz), Vec3::new(3.5, 0.04, 0.46), [0.9, 0.9, 0.92]);
        flat(&mut glow, H - 0.395, sx - 1.7, sx + 1.7, sz - 0.2, sz + 0.2, false, [[1.0, 1.0, 1.0]; 4]);
    }
    // High window strips on the side walls (pale sky-blue, unlit).
    for k in 0..4 {
        let x = -6.0 + k as f32 * 4.0;
        for (zf, face) in [(-HW + 0.01, 1.0), (HW - 0.01, -1.0)] {
            wall(&mut glow, true, zf, face, x - 1.1, x + 1.1, 2.55, 3.3, [0.78, 0.9, 1.0], [0.95, 0.98, 1.0]);
            matte.cuboid(Vec3::new(x, 2.55, zf + 0.02 * face), Vec3::new(2.3, 0.05, 0.05), [0.3, 0.32, 0.36]);
            matte.cuboid(Vec3::new(x, 3.3, zf + 0.02 * face), Vec3::new(2.3, 0.05, 0.05), [0.3, 0.32, 0.36]);
        }
    }

    // ---- Roller door on the back wall: white slats with thin grooves, side guides, a box on top.
    let dz = 2.7;
    let dx = X0 + 0.03;
    matte.cuboid(Vec3::new(dx, 1.58, 0.0), Vec3::new(0.06, 3.16, 2.0 * dz), [0.95, 0.95, 0.96]);
    for k in 1..16 {
        matte.cuboid(Vec3::new(dx + 0.035, k as f32 * 0.2, 0.0), Vec3::new(0.01, 0.02, 2.0 * dz), [0.62, 0.64, 0.68]);
    }
    for s in [-1.0f32, 1.0] {
        matte.cuboid(Vec3::new(dx + 0.05, 1.65, s * (dz + 0.1)), Vec3::new(0.12, 3.3, 0.2), [0.35, 0.37, 0.41]);
    }
    matte.cuboid(Vec3::new(dx + 0.12, 3.45, 0.0), Vec3::new(0.24, 0.5, 2.0 * dz + 0.4), [0.9, 0.91, 0.93]);
    metal.cuboid(Vec3::new(dx + 0.08, 0.95, dz - 0.35), Vec3::new(0.03, 0.14, 0.05), [0.8, 0.8, 0.82]);

    // ---- Front wall (what the chase camera looks at): pegboard with tools, red tool chest, hose reel.
    let fx = X1 - 0.02;
    matte.cuboid(Vec3::new(fx - 0.01, 1.95, 2.0), Vec3::new(0.03, 1.3, 3.4), [0.45, 0.5, 0.58]);
    for k in 0..16 {
        let z = 0.4 + k as f32 * 0.2;
        matte.cuboid(Vec3::new(fx - 0.03, 1.95, z), Vec3::new(0.005, 1.3, 0.006), [0.36, 0.4, 0.47]);
    }
    for k in 0..26u32 {
        // Tools hung in rows: long spanners, hammers, pliers, screwdrivers.
        let row = k / 9;
        let col = k % 9;
        let z = 0.5 + col as f32 * 0.36 + hash(k) * 0.05;
        let y = 2.35 - row as f32 * 0.4;
        let len = 0.18 + hash(k + 40) * 0.2;
        let tone = 0.6 + hash(k + 90) * 0.3;
        metal.cuboid(Vec3::new(fx - 0.06, y - len * 0.5, z), Vec3::new(0.025, len, 0.035), [tone, tone, tone + 0.03]);
        if k % 3 == 0 {
            matte.cuboid(Vec3::new(fx - 0.06, y + 0.07, z), Vec3::new(0.035, 0.14, 0.05), [0.85, 0.15, 0.08]);
        }
    }
    // Rolling tool chest (red) with a top box, drawer lines and chrome handles.
    let (cz, cw) = (-3.0, 1.5);
    let red = [0.78, 0.06, 0.07];
    matte.cuboid(Vec3::new(X1 - 0.4, 0.5, cz), Vec3::new(0.7, 1.0, cw), red);
    matte.cuboid(Vec3::new(X1 - 0.42, 1.2, cz), Vec3::new(0.62, 0.4, cw - 0.1), shade(red, 0.92));
    matte.cuboid(Vec3::new(X1 - 0.4, 1.42, cz), Vec3::new(0.72, 0.04, cw + 0.04), [0.2, 0.2, 0.22]);
    for k in 0..5 {
        let y = 0.14 + k as f32 * 0.2;
        matte.cuboid(Vec3::new(X1 - 0.745, y + 0.1, cz), Vec3::new(0.01, 0.012, cw - 0.06), [0.2, 0.0, 0.0]);
        metal.cuboid(Vec3::new(X1 - 0.76, y, cz), Vec3::new(0.03, 0.025, 0.6), [0.85, 0.86, 0.88]);
    }
    for s in [-1.0f32, 1.0] {
        matte.cuboid(Vec3::new(X1 - 0.4, 0.04, cz + s * (cw * 0.5 - 0.1)), Vec3::new(0.5, 0.08, 0.1), [0.05, 0.05, 0.06]);
    }
    // Air hose reel: wall bracket, yellow drum flanges, dark hose.
    let hz = -0.9;
    metal.cuboid(Vec3::new(X1 - 0.04, 1.75, hz), Vec3::new(0.04, 0.55, 0.45), [0.4, 0.42, 0.46]);
    matte.cylinder(Vec3::new(X1 - 0.23, 1.75, hz), -Vec3::X, 0.3, 0.1, 18, [0.95, 0.75, 0.1], None);
    matte.cylinder(Vec3::new(X1 - 0.23, 1.75, hz), -Vec3::X, 0.21, 0.2, 18, [0.06, 0.07, 0.07], None);
    matte.cylinder(Vec3::new(X1 - 0.34, 1.75, hz), -Vec3::X, 0.3, 0.02, 18, [0.95, 0.75, 0.1], None);
    metal.cuboid(Vec3::new(X1 - 0.3, 1.38, hz), Vec3::new(0.12, 0.1, 0.1), [0.8, 0.8, 0.84]);
    // Hose hanging to a loop on the floor.
    for k in 0..10 {
        let t = k as f32 / 9.0;
        matte.cuboid(Vec3::new(X1 - 0.31 - 0.5 * t * (1.0 - t), 1.38 - 1.3 * t, hz + 0.15 * t), Vec3::splat(0.05), [0.06, 0.07, 0.07]);
    }
    // Floor drain just ahead of the car, plus a yellow bay outline.
    matte.cuboid(Vec3::new(3.6, 0.004, 0.0), Vec3::new(0.55, 0.008, 0.55), [0.12, 0.12, 0.13]);
    for k in 0..7 {
        metal.cuboid(Vec3::new(3.6, 0.009, -0.21 + k as f32 * 0.07), Vec3::new(0.5, 0.004, 0.025), [0.3, 0.3, 0.32]);
    }
    for s in [-1.0f32, 1.0] {
        matte.cuboid(Vec3::new(0.0, 0.003, s * 3.4), Vec3::new(15.0, 0.006, 0.1), [0.92, 0.75, 0.08]);
    }

    // ---- Left wall: warehouse shelving with tyre stacks, and two stacks on the floor.
    let sz = -HW + 0.4;
    let blue = [0.1, 0.24, 0.55];
    let orange = [0.9, 0.42, 0.06];
    for k in 0..4 {
        let x = 1.5 + k as f32 * 2.2;
        for s in [-0.4f32, 0.4] {
            matte.cuboid(Vec3::new(x, 1.15, sz + s * 0.9), Vec3::new(0.06, 2.3, 0.06), blue);
        }
    }
    for lvl in [0.35f32, 1.2, 2.05] {
        matte.cuboid(Vec3::new(5.0, lvl, sz - 0.34), Vec3::new(6.7, 0.06, 0.05), orange);
        matte.cuboid(Vec3::new(5.0, lvl, sz + 0.34), Vec3::new(6.7, 0.06, 0.05), orange);
        matte.cuboid(Vec3::new(5.0, lvl + 0.02, sz), Vec3::new(6.7, 0.02, 0.7), [0.6, 0.6, 0.62]);
    }
    for (i, lvl) in [0.38f32, 1.23].iter().enumerate() {
        for k in 0..6 {
            // Tyres standing on their tread, axis across the shelf (Z).
            let x = 2.0 + k as f32 * 1.0 + if i == 1 { 0.3 } else { 0.0 };
            matte.cylinder(Vec3::new(x, lvl + 0.32, sz), Vec3::Z, 0.32, 0.22, 14, [0.05, 0.05, 0.055], Some((0.18, [0.5, 0.52, 0.56])));
        }
    }
    matte.cuboid(Vec3::new(4.0, 2.2, sz), Vec3::new(1.2, 0.3, 0.5), [0.55, 0.38, 0.2]); // boxes on top
    matte.cuboid(Vec3::new(6.6, 2.2, sz), Vec3::new(1.0, 0.28, 0.5), [0.6, 0.42, 0.24]);
    for (x, n) in [(-1.0f32, 4), (-2.0, 3)] {
        for k in 0..n {
            matte.cylinder(
                Vec3::new(x, 0.11 + k as f32 * 0.22, -HW + 0.5),
                Vec3::Y,
                0.33,
                0.22,
                16,
                [0.05, 0.05, 0.055],
                Some((0.19, [0.5, 0.52, 0.56])),
            );
        }
    }
    // Oil drums in the front-right corner.
    for (x, z) in [(8.0f32, 5.2f32), (8.0, 4.4), (7.3, 5.4)] {
        matte.cylinder(Vec3::new(x, 0.45, z), Vec3::Y, 0.28, 0.9, 14, [0.1, 0.22, 0.5], None);
        matte.cylinder(Vec3::new(x, 0.9, z), Vec3::Y, 0.285, 0.05, 14, [0.55, 0.57, 0.6], None);
    }

    // ---- Two-post lift silhouette along the right wall, arms folded, near the back.
    for x in [-5.6f32, -2.6] {
        let z = 4.3;
        metal.cuboid(Vec3::new(x, 1.6, z), Vec3::new(0.34, 3.2, 0.5), [0.9, 0.5, 0.08]);
        metal.cuboid(Vec3::new(x, 0.02, z), Vec3::new(0.7, 0.04, 0.9), [0.25, 0.26, 0.28]);
        metal.cuboid(Vec3::new(x, 0.55, z - 0.45), Vec3::new(0.2, 0.12, 0.9), [0.3, 0.32, 0.35]);
    }
    metal.cuboid(Vec3::new(-4.1, 3.2, 4.3), Vec3::new(3.3, 0.14, 0.4), [0.85, 0.46, 0.07]);

    let m_floor = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.2,
        reflectance: 0.5,
        ..default()
    });
    let m_matte = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.85,
        reflectance: 0.3,
        ..default()
    });
    let m_metal = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        metallic: 0.85,
        perceptual_roughness: 0.32,
        ..default()
    });
    let m_glow = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        unlit: true,
        cull_mode: Some(bevy::render::render_resource::Face::Back),
        ..default()
    });

    let root = commands.spawn((GarageRoom, Transform::default(), Visibility::Hidden)).id();
    for (mb, mat, receive) in [(floor, m_floor, false), (matte, m_matte, false), (metal, m_metal, false), (glow, m_glow, false)] {
        let mut e = commands.spawn((Mesh3d(meshes.add(mb.mesh())), MeshMaterial3d(mat), NotShadowCaster, RoomPart, ChildOf(root)));
        if !receive {
            e.insert(NotShadowReceiver);
        }
    }
}

/// Places the room at the car's pose the moment the garage opens, shows/hides it, and lifts the ambient
/// light while it is open (restored on close; a day/night change mid-visit is picked up as the new value to restore).
pub fn update(
    garage: Res<Garage>,
    cars: Query<&Car>,
    mut room: Query<(&mut Transform, &mut Visibility), With<GarageRoom>>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut sun: Query<&mut DirectionalLight>,
    mut was_open: Local<bool>,
    mut saved: Local<f32>,
) {
    let Ok((mut tf, mut vis)) = room.single_mut() else { return };
    if garage.open {
        if !*was_open {
            if let Ok(car) = cars.single() {
                // Local +X = car forward: yaw about Y by -heading (world z is south).
                *tf = Transform::from_translation(Vec3::new(car.pos.x, crate::car::layer_road_top() + 0.012, car.pos.y)).with_rotation(Quat::from_rotation_y(-car.heading));
            }
            vis.set_if_neq(Visibility::Inherited);
            *was_open = true;
        }
        // Indoors: no sun shadows (its cascade only threw shards of the car's shadow on the floor).
        for mut l in &mut sun {
            if l.shadow_maps_enabled {
                l.shadow_maps_enabled = false;
            }
        }
        if ambient.brightness != AMBIENT_OPEN {
            *saved = ambient.brightness;
            ambient.brightness = AMBIENT_OPEN;
        }
    } else if *was_open {
        vis.set_if_neq(Visibility::Hidden);
        ambient.brightness = *saved;
        for mut l in &mut sun {
            l.shadow_maps_enabled = true;
        }
        *was_open = false;
    }
}

/// While the garage is open, hides every big world mesh (ground, road and building tiles, prop tiles, the sky
/// dome) whose bounds reach the room, so the village's fences and houses do not poke through the walls and
/// their sun shadows do not fall into the room. Small top-level meshes go too (road patches, verges and
/// driveways poke up through the floor and catch the car's shadow); the car's parts are children and stay,
/// and the effects (skid marks, flames) are under 0.6 m so they stay. Runs in PostUpdate before visibility propagation, every frame while open, because the
/// props' web_cull rewrites its tiles' visibility each Update; `hidden` remembers what to give back on close
/// (only entities that were showing, so web_cull's own culled tiles stay culled).
pub fn hide_world(
    garage: Res<Garage>,
    room: Query<&Transform, With<GarageRoom>>,
    mut meshes: Query<(Entity, &Aabb, &GlobalTransform, &mut Visibility, Has<ChildOf>), (With<Mesh3d>, Without<RoomPart>)>,
    mut hidden: Local<Vec<Entity>>,
) {
    if !garage.open {
        for e in hidden.drain(..) {
            if let Ok((_, _, _, mut v, _)) = meshes.get_mut(e) {
                v.set_if_neq(Visibility::Inherited);
            }
        }
        return;
    }
    let Ok(rt) = room.single() else { return };
    let c = rt.translation;
    for (e, aabb, gt, mut v, child) in &mut meshes {
        let hl = aabb.half_extents.length() * gt.scale().max_element();
        if hl < if child { 5.0 } else { 0.6 } || *v == Visibility::Hidden {
            continue;
        }
        if gt.transform_point(Vec3::from(aabb.center)).distance(c) < hl + 14.0 {
            *v = Visibility::Hidden;
            hidden.push(e);
        }
    }
}

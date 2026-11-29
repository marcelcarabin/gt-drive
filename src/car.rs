//! The car: a black five-door Golf 6 GTI. Driving model (front-wheel drive, 2.0 turbo,
//! six-speed) and the 3D model built from code.

use crate::map::*;
use bevy::asset::RenderAssetUsages;
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;

pub const WHEEL_R: f32 = 0.317;
const MASS: f32 = 1395.0;
const IZ: f32 = 2100.0;
const CG_FRONT: f32 = 1.02;
const CG_REAR: f32 = 1.56;
const G: f32 = 9.81;
pub const RATIOS: [f32; 6] = [3.357, 2.087, 1.469, 1.098, 0.882, 0.733];
const REVERSE: f32 = 3.0;
const FINAL: f32 = 3.65;
pub const IDLE: f32 = 850.0;
pub const REDLINE: f32 = 6600.0;

#[derive(Default, Clone, Copy)]
pub struct Controls {
    pub throttle: f32,
    pub brake: f32,
    pub steer: f32,
    pub handbrake: bool,
    pub shift_up: bool,
    pub shift_down: bool,
}

#[derive(Component)]
pub struct Car {
    pub pos: Vec2,
    pub heading: f32,
    pub vel: Vec2,
    pub yaw_rate: f32,
    pub steer: f32,
    pub rpm: f32,
    /// -1 reverse, 0 neutral, 1..6.
    pub gear: i32,
    pub automatic: bool,
    pub shift_timer: f32,
    pub wheel_spin: f32,
    pub pitch: f32,
    pub roll: f32,
    pub throttle: f32,
    pub impact: f32,
    pub on_road: bool,
    pub slip: f32,
    last_safe: Vec2,
}

impl Car {
    pub fn new(pos: Vec2, heading: f32) -> Car {
        Car {
            pos,
            heading,
            vel: Vec2::ZERO,
            yaw_rate: 0.0,
            steer: 0.0,
            rpm: IDLE,
            gear: 1,
            automatic: true,
            shift_timer: 0.0,
            wheel_spin: 0.0,
            pitch: 0.0,
            roll: 0.0,
            throttle: 0.0,
            impact: 0.0,
            on_road: true,
            slip: 0.0,
            last_safe: pos,
        }
    }

    pub fn forward(&self) -> Vec2 {
        Vec2::new(self.heading.cos(), self.heading.sin())
    }

    pub fn speed(&self) -> f32 {
        self.vel.dot(self.forward())
    }

    pub fn place(&mut self, pos: Vec2, heading: f32) {
        *self = Car { automatic: self.automatic, ..Car::new(pos, heading) };
    }

    pub fn step(&mut self, dt: f32, c: Controls, map: &Map) {
        let fwd = self.forward();
        let right = fwd.perp();
        let mut vx = self.vel.dot(fwd);
        let mut vy = self.vel.dot(right);
        let speed = self.vel.length();

        let road = map.road_at(self.pos);
        self.on_road = road.is_some();
        let (mu, rolling) = match road {
            Some(r) if r.dirt => (0.75, 160.0),
            Some(_) => (1.0, 90.0),
            None => (0.68, 420.0),
        };

        // Arcade reverse: holding brake at a standstill selects reverse, throttle selects first.
        let (mut throttle, mut brake) = (c.throttle, c.brake);
        if self.automatic {
            if self.gear >= 1 && vx.abs() < 0.6 && c.brake > 0.5 && c.throttle < 0.1 {
                self.gear = -1;
            } else if self.gear == -1 && vx.abs() < 0.6 && c.throttle > 0.1 {
                self.gear = 1;
            }
            if self.gear == -1 {
                std::mem::swap(&mut throttle, &mut brake);
            }
        } else {
            if c.shift_up && self.gear < 6 {
                self.gear += 1;
                self.shift_timer = 0.25;
            }
            if c.shift_down && self.gear > -1 {
                self.gear -= 1;
                self.shift_timer = 0.2;
            }
        }
        self.throttle = throttle;

        // Steering: quick at parking speed, calmer on the boulevard.
        let max_steer = 0.62 / (1.0 + speed / 18.0);
        let target = c.steer * max_steer;
        let rate = 2.6 * dt;
        self.steer += (target - self.steer).clamp(-rate, rate);

        // Engine and gearbox.
        let ratio = match self.gear {
            -1 => -REVERSE,
            0 => 0.0,
            g => RATIOS[(g - 1) as usize],
        } * FINAL;
        let wheel_rpm = vx / WHEEL_R * 60.0 / std::f32::consts::TAU;
        self.shift_timer = (self.shift_timer - dt).max(0.0);
        let shifting = self.shift_timer > 0.0;
        let mut drive = 0.0;
        if ratio != 0.0 && !shifting {
            let coupled = wheel_rpm * ratio;
            // Clutch slips below 1500 rpm so the car can pull away.
            let launch = IDLE + throttle * 2600.0;
            self.rpm = if coupled < 1500.0 { coupled.max(launch.min(2600.0)).max(IDLE) } else { coupled };
            if self.rpm > REDLINE + 150.0 {
                self.rpm = REDLINE + 150.0;
            }
            let limiter = if self.rpm >= REDLINE { 0.0 } else { 1.0 };
            let torque = torque_at(self.rpm) * throttle * limiter;
            drive = torque * ratio * 0.9 / WHEEL_R;
            // Engine braking.
            if throttle < 0.05 && vx.abs() > 1.0 {
                drive -= (self.rpm / 1000.0) * 120.0 * ratio.signum() * vx.signum() * ratio.abs() / 10.0;
            }
        } else {
            let free = IDLE + throttle * (REDLINE - IDLE);
            self.rpm += (free - self.rpm) * (dt * 6.0).min(1.0);
        }
        if self.automatic && !shifting && self.gear >= 1 {
            if self.rpm > 6300.0 && self.gear < 6 {
                self.gear += 1;
                self.shift_timer = 0.18;
            } else if self.rpm < 2100.0 && self.gear > 1 && vx > 2.0 {
                self.gear -= 1;
                self.shift_timer = 0.15;
            }
        }

        // Loads on each axle, with weight moving under braking and acceleration.
        let wb = CG_FRONT + CG_REAR;
        let ax_est = (drive - brake * 9000.0 * vx.signum()) / MASS;
        let fz_f = (MASS * G * CG_REAR / wb - MASS * ax_est * 0.55 / wb).max(1500.0);
        let fz_r = (MASS * G * CG_FRONT / wb + MASS * ax_est * 0.55 / wb).max(1500.0);

        // Front tyres both drive and steer: drive force capped by their grip.
        let drive = drive.clamp(-mu * fz_f, mu * fz_f);
        let wheelspin = (drive.abs() >= mu * fz_f * 0.98 && throttle > 0.5 && vx.abs() < 15.0) as i32 as f32;

        // Slip angles and side forces.
        let vxa = vx.abs().max(2.0);
        let dir = if vx >= 0.0 { 1.0 } else { -1.0 };
        let af = ((vy + CG_FRONT * self.yaw_rate) / vxa).atan() - self.steer * dir;
        let ar = ((vy - CG_REAR * self.yaw_rate) / vxa).atan();
        let c_alpha = 95_000.0;
        let rear_mu = if c.handbrake { mu * 0.5 } else { mu };
        // The front's grip is shared between driving and turning.
        let front_left = (1.0 - (drive / (mu * fz_f)).powi(2)).max(0.2).sqrt();
        let fy_f = (-c_alpha * af).clamp(-mu * fz_f * front_left, mu * fz_f * front_left);
        let fy_r = (-c_alpha * 1.1 * ar).clamp(-rear_mu * fz_r, rear_mu * fz_r);
        self.slip = (af.abs().max(ar.abs()) - 0.08).max(0.0) * vx.abs().min(25.0) / 25.0 + wheelspin * 0.5;

        let brake_force = brake * 10_500.0 + if c.handbrake { 3500.0 } else { 0.0 };
        let drag = 0.43 * vx * vx.abs() + rolling * vx.clamp(-1.0, 1.0) + 4.0 * vx;
        let mut fx = drive - drag - fy_f * self.steer.sin();
        // Brakes stop the car; they never push it backwards.
        let stop = brake_force * vx.signum();
        if vx.abs() < 0.4 && brake_force > 0.0 && drive.abs() < 1.0 {
            vx = 0.0;
        } else {
            fx -= stop;
        }
        let fy = fy_f * self.steer.cos() + fy_r;
        let ax = fx / MASS + vy * self.yaw_rate;
        let ay = fy / MASS - vx * self.yaw_rate;
        let yaw_acc = (CG_FRONT * fy_f * self.steer.cos() - CG_REAR * fy_r) / IZ;
        vx += ax * dt;
        vy += ay * dt;
        self.yaw_rate += yaw_acc * dt;
        // At walking pace the tyre model gets jumpy: settle the sideways motion instead.
        if vx.abs() < 2.0 {
            let k = (1.0 - vx.abs() / 2.0) * (dt * 8.0).min(1.0);
            vy -= vy * k;
            self.yaw_rate += (vx * self.steer.tan() / wb - self.yaw_rate) * k;
        }
        self.heading += self.yaw_rate * dt;
        let fwd = self.forward();
        self.vel = fwd * vx + fwd.perp() * vy;
        let prev = self.pos;
        self.pos += self.vel * dt;

        self.collide(map, prev);

        self.wheel_spin += (vx / WHEEL_R + wheelspin * 15.0) * dt;
        // Body motion for the eye: dive and squat, lean in corners.
        let pitch_t = (-ax * 0.012).clamp(-0.05, 0.05);
        let roll_t = (ay * 0.008).clamp(-0.05, 0.05);
        self.pitch += (pitch_t - self.pitch) * (dt * 6.0).min(1.0);
        self.roll += (roll_t - self.roll) * (dt * 6.0).min(1.0);
    }

    fn collide(&mut self, map: &Map, prev: Vec2) {
        self.impact = 0.0;
        let fwd = self.forward();
        for _ in 0..2 {
            for off in [1.35, 0.0, -1.35] {
                let c = self.pos + fwd * off;
                for b in map.buildings_near(c) {
                    if c.x < b.min.x - 1.0 || c.y < b.min.y - 1.0 || c.x > b.max.x + 1.0 || c.y > b.max.y + 1.0 {
                        continue;
                    }
                    if let Some((push, n)) = push_circle_out(c, 0.88, &b.ring) {
                        self.pos += push;
                        let vn = self.vel.dot(n);
                        if vn < 0.0 {
                            self.impact = self.impact.max(-vn);
                            self.vel -= n * vn * 1.25;
                            self.vel *= 0.85;
                            self.yaw_rate *= 0.5;
                        }
                    }
                }
            }
        }
        if map.in_water(self.pos) {
            self.impact = self.impact.max(self.vel.length());
            self.pos = if map.in_water(prev) { self.last_safe } else { prev };
            self.vel *= -0.2;
            self.yaw_rate = 0.0;
        } else {
            self.last_safe = self.pos;
        }
    }
}

/// EA888 2.0 TSI: 280 Nm from 1700 to 5200 rpm, about 155 kW at the top.
pub fn torque_at(rpm: f32) -> f32 {
    let pts = [(800.0, 150.0), (1300.0, 220.0), (1700.0, 280.0), (5200.0, 280.0), (6000.0, 252.0), (6700.0, 215.0)];
    if rpm <= pts[0].0 {
        return pts[0].1;
    }
    for w in pts.windows(2) {
        if rpm <= w[1].0 {
            let t = (rpm - w[0].0) / (w[1].0 - w[0].0);
            return w[0].1 + (w[1].1 - w[0].1) * t;
        }
    }
    pts[pts.len() - 1].1
}

// ---------------------------------------------------------------- the model

#[derive(Component)]
pub struct Wheel {
    pub front: bool,
}

#[derive(Component)]
pub struct Body;

#[derive(Default)]
struct Mb {
    pos: Vec<[f32; 3]>,
    idx: Vec<u32>,
}

impl Mb {
    fn tri(&mut self, a: Vec3, b: Vec3, c: Vec3) {
        let i = self.pos.len() as u32;
        self.pos.extend([a.to_array(), b.to_array(), c.to_array()]);
        self.idx.extend([i, i + 1, i + 2]);
    }
    fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3) {
        self.tri(a, b, c);
        self.tri(a, c, d);
    }
    fn mesh(self) -> Mesh {
        let n = self.pos.len();
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.pos);
        // Every triangle has its own three vertices: no index buffer, so flat normals work.
        m.compute_flat_normals();
        let _ = n;
        m
    }
}

/// Lofts closed half-sections (mirrored across z) between stations along x.
fn loft(mb: &mut Mb, stations: &[(f32, Vec<Vec2>)], cap_ends: bool) {
    // Each section: points (half-width z, height y) from the bottom centre round to the top centre.
    let full = |sec: &Vec<Vec2>| -> Vec<Vec2> {
        let mut v: Vec<Vec2> = sec.clone();
        v.extend(sec.iter().rev().skip(1).take(sec.len().saturating_sub(2)).map(|p| Vec2::new(-p.x, p.y)));
        v
    };
    for w in stations.windows(2) {
        let (xa, sa) = (&w[0].0, full(&w[0].1));
        let (xb, sb) = (&w[1].0, full(&w[1].1));
        let n = sa.len();
        for i in 0..n {
            let j = (i + 1) % n;
            let a = Vec3::new(*xa, sa[i].y, sa[i].x);
            let b = Vec3::new(*xb, sb[i].y, sb[i].x);
            let c = Vec3::new(*xb, sb[j].y, sb[j].x);
            let d = Vec3::new(*xa, sa[j].y, sa[j].x);
            mb.quad(a, d, c, b);
        }
    }
    if cap_ends {
        for (k, (x, sec)) in [stations.first().unwrap(), stations.last().unwrap()].iter().enumerate() {
            let s = full(sec);
            let c = s.iter().copied().sum::<Vec2>() / s.len() as f32;
            for i in 0..s.len() {
                let j = (i + 1) % s.len();
                let (p, q) = (Vec3::new(*x, s[i].y, s[i].x), Vec3::new(*x, s[j].y, s[j].x));
                let m = Vec3::new(*x, c.y, c.x);
                if k == 0 {
                    mb.tri(m, p, q);
                } else {
                    mb.tri(m, q, p);
                }
            }
        }
    }
}

fn body_section(bottom: f32, top: f32, hw: f32) -> Vec<Vec2> {
    vec![
        Vec2::new(0.0, bottom),
        Vec2::new(hw * 0.9, bottom),
        Vec2::new(hw, bottom + 0.14),
        Vec2::new(hw, top - 0.2),
        Vec2::new(hw * 0.96, top - 0.06),
        Vec2::new(hw * 0.82, top),
        Vec2::new(0.0, top + 0.02),
    ]
}

pub fn spawn(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, car: Car) -> Entity {
    let paint = mats.add(StandardMaterial {
        base_color: Color::srgb(0.012, 0.012, 0.014),
        perceptual_roughness: 0.18,
        metallic: 0.0,
        reflectance: 0.6,
        clearcoat: 1.0,
        clearcoat_perceptual_roughness: 0.06,
        ..default()
    });
    let glass = mats.add(StandardMaterial { base_color: Color::srgb(0.03, 0.04, 0.05), perceptual_roughness: 0.04, reflectance: 0.9, ..default() });
    let trim = mats.add(StandardMaterial { base_color: Color::srgb(0.02, 0.02, 0.02), perceptual_roughness: 0.6, ..default() });
    let red = mats.add(StandardMaterial { base_color: Color::srgb(0.75, 0.02, 0.02), emissive: LinearRgba::rgb(0.15, 0.0, 0.0), perceptual_roughness: 0.3, ..default() });
    let head = mats.add(StandardMaterial { base_color: Color::srgb(0.9, 0.92, 0.95), emissive: LinearRgba::rgb(2.0, 2.0, 2.1), perceptual_roughness: 0.1, ..default() });
    let tail = mats.add(StandardMaterial { base_color: Color::srgb(0.6, 0.02, 0.02), emissive: LinearRgba::rgb(1.4, 0.02, 0.02), ..default() });
    let plate = mats.add(StandardMaterial { base_color: Color::srgb(0.92, 0.92, 0.9), perceptual_roughness: 0.5, ..default() });
    let chrome = mats.add(StandardMaterial { base_color: Color::srgb(0.85, 0.86, 0.88), metallic: 1.0, perceptual_roughness: 0.18, ..default() });
    let rubber = mats.add(StandardMaterial { base_color: Color::srgb(0.035, 0.035, 0.035), perceptual_roughness: 0.85, ..default() });
    let machined = mats.add(StandardMaterial { base_color: Color::srgb(0.78, 0.79, 0.8), metallic: 0.9, perceptual_roughness: 0.25, ..default() });
    let wheel_black = mats.add(StandardMaterial { base_color: Color::srgb(0.03, 0.03, 0.035), metallic: 0.5, perceptual_roughness: 0.35, ..default() });

    // Lower body: lofted along the car, front at +x.
    let stations: Vec<(f32, Vec<Vec2>)> = [
        (-2.11, 0.44, 0.93, 0.78),
        (-2.05, 0.34, 0.99, 0.85),
        (-1.88, 0.30, 1.02, 0.885),
        (-1.0, 0.30, 1.01, 0.89),
        (0.0, 0.30, 1.0, 0.89),
        (0.9, 0.30, 0.97, 0.885),
        (1.45, 0.30, 0.93, 0.875),
        (1.85, 0.32, 0.86, 0.84),
        (2.04, 0.36, 0.76, 0.76),
        (2.12, 0.44, 0.64, 0.66),
    ]
    .iter()
    .map(|&(x, b, t, hw)| (x, body_section(b, t, hw)))
    .collect();
    let mut body = Mb::default();
    loft(&mut body, &stations, true);

    // Greenhouse: glass all round, with the roof panel in paint.
    let gh = [(-1.99, 0.98, 1.04, 0.80, 0.70), (-1.78, 1.01, 1.42, 0.84, 0.66), (-1.2, 1.01, 1.465, 0.85, 0.67), (-0.4, 1.0, 1.47, 0.85, 0.67), (0.08, 0.99, 1.44, 0.84, 0.66), (0.66, 0.965, 1.0, 0.80, 0.7)];
    let mut glass_mb = Mb::default();
    let mut roof = Mb::default();
    for w in gh.windows(2) {
        let (a, b) = (w[0], w[1]);
        for side in [-1.0f32, 1.0] {
            let p = |x: f32, y: f32, z: f32| Vec3::new(x, y, z * side);
            let (q0, q1, q2, q3) = (p(a.0, a.1, a.3), p(b.0, b.1, b.3), p(b.0, b.2, b.4), p(a.0, a.2, a.4));
            if side > 0.0 {
                glass_mb.quad(q0, q3, q2, q1);
            } else {
                glass_mb.quad(q0, q1, q2, q3);
            }
        }
        let top = [Vec3::new(a.0, a.2, -a.4), Vec3::new(b.0, b.2, -b.4), Vec3::new(b.0, b.2, b.4), Vec3::new(a.0, a.2, a.4)];
        let is_roof = a.0 >= -1.78 && b.0 <= 0.08;
        if is_roof {
            roof.quad(top[0], top[3], top[2], top[1]);
        } else {
            glass_mb.quad(top[0], top[3], top[2], top[1]);
        }
    }

    let id = commands
        .spawn((Transform::default(), Visibility::default(), car))
        .with_children(|root| {
            root.spawn((Body, Transform::default(), Visibility::default())).with_children(|b| {
                b.spawn((Mesh3d(meshes.add(body.mesh())), MeshMaterial3d(paint.clone())));
                b.spawn((Mesh3d(meshes.add(roof.mesh())), MeshMaterial3d(paint.clone())));
                b.spawn((Mesh3d(meshes.add(glass_mb.mesh())), MeshMaterial3d(glass.clone())));
                let cube = |s: Vec3| Mesh::from(Cuboid::new(s.x, s.y, s.z));
                let mut part = |mesh: Mesh, mat: &Handle<StandardMaterial>, at: Vec3| {
                    b.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(mat.clone()), Transform::from_translation(at)));
                };
                // Front: honeycomb grille with the red stripe, headlights, lower intake, fogs, plate.
                part(cube(Vec3::new(0.04, 0.12, 0.9)), &trim, Vec3::new(2.11, 0.63, 0.0));
                part(cube(Vec3::new(0.045, 0.022, 1.02)), &red, Vec3::new(2.12, 0.705, 0.0));
                part(cube(Vec3::new(0.045, 0.016, 0.9)), &red, Vec3::new(2.12, 0.565, 0.0));
                for z in [-0.55, 0.55] {
                    part(cube(Vec3::new(0.06, 0.12, 0.34)), &head, Vec3::new(2.06, 0.70, z));
                    part(cube(Vec3::new(0.04, 0.07, 0.14)), &chrome, Vec3::new(2.03, 0.45, z * 1.25));
                }
                part(cube(Vec3::new(0.04, 0.16, 1.1)), &trim, Vec3::new(2.07, 0.43, 0.0));
                part(cube(Vec3::new(0.02, 0.11, 0.52)), &plate, Vec3::new(2.13, 0.50, 0.0));
                // Rear: tail lights, plate, roof spoiler, twin exhausts on the left.
                for z in [-0.62, 0.62] {
                    part(cube(Vec3::new(0.05, 0.13, 0.32)), &tail, Vec3::new(-2.09, 0.86, z));
                }
                part(cube(Vec3::new(0.02, 0.11, 0.52)), &plate, Vec3::new(-2.12, 0.62, 0.0));
                part(cube(Vec3::new(0.3, 0.04, 1.2)), &paint, Vec3::new(-1.86, 1.43, 0.0));
                for z in [-0.55, -0.4] {
                    part(Mesh::from(Cylinder::new(0.045, 0.12)), &chrome, Vec3::new(-2.1, 0.36, z));
                }
                // Five doors: shut lines, pillars between the side windows, door handles.
                for z in [-1.0f32, 1.0] {
                    let zs = z * 0.893;
                    for x in [0.74, -0.18, -1.26] {
                        part(cube(Vec3::new(0.012, 0.6, 0.006)), &trim, Vec3::new(x, 0.68, zs));
                    }
                    // B-pillar and the pillar behind the rear door window.
                    part(cube(Vec3::new(0.1, 0.44, 0.012)), &paint, Vec3::new(-0.2, 1.22, z * 0.765));
                    part(cube(Vec3::new(0.08, 0.42, 0.012)), &paint, Vec3::new(-1.3, 1.22, z * 0.77));
                    for x in [0.05, -1.0] {
                        part(cube(Vec3::new(0.16, 0.03, 0.02)), &paint, Vec3::new(x, 0.9, z * 0.9));
                    }
                }
                // Mirrors and black sills.
                for z in [-0.98, 0.98] {
                    part(cube(Vec3::new(0.18, 0.12, 0.16)), &paint, Vec3::new(0.52, 1.07, z));
                }
                for z in [-0.885, 0.885] {
                    part(cube(Vec3::new(2.4, 0.08, 0.03)), &trim, Vec3::new(-0.2, 0.34, z));
                }
            });
            // Wheels: 225/40 R18 on two-tone five-spoke rims, red calipers behind.
            for (x, z, front) in [(1.29, -0.765, true), (1.29, 0.765, true), (-1.29, -0.765, false), (-1.29, 0.765, false)] {
                let side: f32 = if z < 0.0 { -1.0 } else { 1.0 };
                root.spawn((Wheel { front }, Transform::from_xyz(x, WHEEL_R, z), Visibility::default())).with_children(|w| {
                    w.spawn((
                        Mesh3d(meshes.add(Mesh::from(Cylinder::new(WHEEL_R, 0.225)))),
                        MeshMaterial3d(rubber.clone()),
                        Transform::from_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                    ));
                    w.spawn((
                        Mesh3d(meshes.add(Mesh::from(Cylinder::new(0.235, 0.02)))),
                        MeshMaterial3d(wheel_black.clone()),
                        Transform::from_xyz(0.0, 0.0, side * 0.105).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                    ));
                    for k in 0..5 {
                        let a = k as f32 / 5.0 * std::f32::consts::TAU;
                        w.spawn((
                            Mesh3d(meshes.add(Mesh::from(Cuboid::new(0.07, 0.2, 0.02)))),
                            MeshMaterial3d(machined.clone()),
                            Transform::from_xyz(a.sin() * 0.115, a.cos() * 0.115, side * 0.117).with_rotation(Quat::from_rotation_z(-a)),
                        ));
                    }
                    w.spawn((
                        Mesh3d(meshes.add(Mesh::from(Torus::new(0.222, 0.245)))),
                        MeshMaterial3d(machined.clone()),
                        Transform::from_xyz(0.0, 0.0, side * 0.112).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                    ));
                    w.spawn((
                        Mesh3d(meshes.add(Mesh::from(Cylinder::new(0.045, 0.03)))),
                        MeshMaterial3d(machined.clone()),
                        Transform::from_xyz(0.0, 0.0, side * 0.12).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                    ));
                });
                // Calipers don't turn with the wheel.
                root.spawn((
                    Mesh3d(meshes.add(Mesh::from(Cuboid::new(0.14, 0.11, 0.05)))),
                    MeshMaterial3d(red.clone()),
                    Transform::from_xyz(x - 0.11, WHEEL_R + 0.1, z + side * 0.05),
                ));
            }
        })
        .id();
    let _ = (head, tail);
    id
}

pub fn update_model(cars: Query<&Car>, mut root: Query<(&Car, &mut Transform), (Without<Wheel>, Without<Body>)>, mut wheels: Query<(&Wheel, &mut Transform), Without<Body>>, mut body: Query<&mut Transform, (With<Body>, Without<Wheel>)>) {
    let Ok(car) = cars.single() else { return };
    if let Ok((_, mut t)) = root.single_mut() {
        t.translation = Vec3::new(car.pos.x, layer_road_top(), car.pos.y);
        t.rotation = Quat::from_rotation_y(-car.heading);
    }
    for (w, mut t) in &mut wheels {
        let steer = if w.front { Quat::from_rotation_y(-car.steer) } else { Quat::IDENTITY };
        t.rotation = steer * Quat::from_rotation_z(-car.wheel_spin);
    }
    if let Ok(mut t) = body.single_mut() {
        t.rotation = Quat::from_rotation_z(car.pitch) * Quat::from_rotation_x(car.roll);
        t.translation.y = 0.02 * (car.throttle - 0.5).abs() * 0.0;
    }
}

pub fn layer_road_top() -> f32 {
    crate::world::layer::ROAD + 0.04
}

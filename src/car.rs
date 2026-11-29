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

// The 3D model lives in model.rs, as a child module of this one.
#[path = "model.rs"]
mod model;
pub use model::{layer_road_top, plugin, spawn, update_model};

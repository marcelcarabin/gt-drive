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
/// Air drag, N per (m/s)². With the gearing this tops out at about 238 km/h.
const DRAG: f32 = 0.438;
/// Longitudinal grip of the driven wheels over `mu`: sets the launch, so 0-100 km/h.
const TRACTION: f32 = 0.96;
/// Lateral grip over `mu`. The front has less than the rear: mild understeer at the limit.
const GRIP_FRONT: f32 = 0.98;
const GRIP_REAR: f32 = 1.10;
/// Cornering stiffness per axle, N per radian.
const STIFF_FRONT: f32 = 95_000.0;
const STIFF_REAR: f32 = 115_000.0;
/// Rear grip left while the handbrake locks the back wheels.
const HANDBRAKE_GRIP: f32 = 0.45;
/// Front wheel angle at parking speed, radians.
const FULL_LOCK: f32 = 0.60;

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
    /// The steering wheel, -1..1: eases towards the keys so a tap is a small correction.
    pub wheel: f32,
    /// Front and rear slip angles, radians.
    pub slip_front: f32,
    pub slip_rear: f32,
    /// 1 is full rear grip; the handbrake takes it away and it comes back gradually.
    rear_grip: f32,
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
            wheel: 0.0,
            slip_front: 0.0,
            slip_rear: 0.0,
            rear_grip: 1.0,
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

        let road = map.road_at(self.pos);
        self.on_road = road.is_some();
        let (mu, rolling) = match road {
            Some(r) if r.dirt => (0.75, 230.0),
            Some(_) => (1.0, 150.0),
            None => (0.68, 480.0),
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
                self.shift_timer = 0.2;
            }
            if c.shift_down && self.gear > -1 {
                self.gear -= 1;
                self.shift_timer = 0.15;
            }
        }
        self.throttle = throttle;

        self.steer_wheels(dt, c.steer, vx, vy, mu);

        // Engine and gearbox.
        let ratio = gear_ratio(self.gear);
        let wheel_rpm = vx / WHEEL_R * 60.0 / std::f32::consts::TAU;
        self.shift_timer = (self.shift_timer - dt).max(0.0);
        let shifting = self.shift_timer > 0.0;
        let mut drive = 0.0;
        let coupled = wheel_rpm * ratio;
        if ratio != 0.0 {
            // In first and reverse the clutch slips so the car can pull away.
            let floor = if self.gear.abs() == 1 { IDLE + throttle * 1900.0 } else { IDLE };
            let target = coupled.clamp(floor, REDLINE + 150.0);
            // The needle (and the engine note) sweeps to the new gear instead of jumping.
            let rate = if shifting { 18.0 } else { 40.0 };
            self.rpm += (target - self.rpm) * (dt * rate).min(1.0);
            let limiter = if target >= REDLINE { 0.0 } else { 1.0 };
            // A twin-clutch box: a short dip in pull during a shift, never a dead gap.
            let dip = if shifting { 0.35 } else { 1.0 };
            drive = torque_at(self.rpm) * throttle * limiter * dip * ratio * 0.9 / WHEEL_R;
            // Engine braking off the throttle, stronger the higher the revs and the lower the gear.
            let lift = (1.0 - throttle / 0.15).max(0.0);
            if coupled > IDLE + 100.0 {
                let torque = 16.0 + 11.0 * target / 1000.0;
                drive -= torque * lift * ratio.abs() / WHEEL_R * vx.signum();
            }
        } else {
            let free = IDLE + throttle * (REDLINE - IDLE);
            self.rpm += (free - self.rpm) * (dt * 6.0).min(1.0);
        }
        if self.automatic && !shifting && self.gear >= 1 {
            self.auto_shift(throttle, brake, wheel_rpm, vx);
        }

        // Loads on each axle, with weight moving under braking and acceleration.
        let wb = CG_FRONT + CG_REAR;
        let brake_force = brake * 12_500.0 * mu + if c.handbrake { 3800.0 * mu } else { 0.0 };
        let ax_est = ((drive - brake_force * vx.clamp(-1.0, 1.0)) / MASS).clamp(-mu * G, mu * G);
        let fz_f = (MASS * G * CG_REAR / wb - MASS * ax_est * 0.5 / wb).max(1500.0);
        let fz_r = (MASS * G * CG_FRONT / wb + MASS * ax_est * 0.5 / wb).max(1500.0);

        // Front tyres both drive and steer: drive force capped by their grip.
        let traction = mu * TRACTION * fz_f;
        let wheelspin = (drive.abs() > traction && throttle > 0.5 && vx.abs() < 15.0) as i32 as f32;
        // A clutch dumped open by the handbrake: the engine can't fight the locked rears.
        let drive = drive.clamp(-traction, traction) * if c.handbrake { 0.2 } else { 1.0 };

        // The handbrake takes rear grip at once; it returns over a moment so the tail doesn't snap back.
        if c.handbrake {
            self.rear_grip += (HANDBRAKE_GRIP - self.rear_grip) * (dt * 15.0).min(1.0);
        } else {
            self.rear_grip = (self.rear_grip + dt * 1.6).min(1.0);
        }

        // Slip angles and side forces.
        let vxa = vx.abs().max(2.0);
        let dir = if vx >= 0.0 { 1.0 } else { -1.0 };
        let af = ((vy + CG_FRONT * self.yaw_rate) / vxa).atan() - self.steer * dir;
        let ar = ((vy - CG_REAR * self.yaw_rate) / vxa).atan();
        self.slip_front = af;
        self.slip_rear = ar;
        // The front's grip is shared between driving and turning.
        let front_left = (1.0 - (drive / traction).powi(2)).max(0.0).sqrt().max(0.55);
        let fy_f = tyre(af, STIFF_FRONT, mu * GRIP_FRONT * fz_f * front_left);
        let fy_r = tyre(ar, STIFF_REAR, mu * GRIP_REAR * fz_r * self.rear_grip);
        self.slip = (af.abs().max(ar.abs()) - 0.11).max(0.0) * vx.abs().min(25.0) / 25.0 + wheelspin * 0.5;

        let drag = DRAG * vx * vx.abs() + rolling * vx.clamp(-1.0, 1.0);
        let mut fx = drive - drag - fy_f * self.steer.sin() * dir;
        // Brakes stop the car and hold it; they never push it backwards.
        if vx.abs() < 0.4 && brake_force > drive.abs() {
            vx = 0.0;
            fx = 0.0;
        } else {
            fx -= brake_force * vx.signum();
        }
        let fy = fy_f * self.steer.cos() + fy_r;
        let ax = fx / MASS + vy * self.yaw_rate;
        let ay = fy / MASS - vx * self.yaw_rate;
        let yaw_acc = (CG_FRONT * fy_f * self.steer.cos() - CG_REAR * fy_r) / IZ;
        vx += ax * dt;
        vy += ay * dt;
        self.yaw_rate += yaw_acc * dt;

        // Stability control: catch the tail when it turns faster than the steering asks for.
        // The handbrake switches it off, and it fades back in with the rear grip.
        let esp = ((self.rear_grip - 0.7) / 0.3).clamp(0.0, 1.0);
        if vx > 4.0 && esp > 0.0 {
            let asked = (vx * self.steer.tan() / wb).abs().min(mu * G / vx);
            let limit = asked * 1.1 + 0.08;
            if self.yaw_rate.abs() > limit {
                self.yaw_rate += (limit.copysign(self.yaw_rate) - self.yaw_rate) * (dt * 8.0 * esp).min(1.0);
            }
        }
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
        let pitch_t = (-fx / MASS * 0.0045).clamp(-0.04, 0.04);
        let roll_t = (fy / MASS * 0.0050).clamp(-0.05, 0.05);
        self.pitch += (pitch_t - self.pitch) * (dt * 6.0).min(1.0);
        self.roll += (roll_t - self.roll) * (dt * 6.0).min(1.0);
    }

    /// Eases the steering wheel towards the keys and sets the front wheel angle.
    /// The faster the car, the slower the wheel turns and the less lock it has.
    fn steer_wheels(&mut self, dt: f32, input: f32, vx: f32, vy: f32, mu: f32) {
        let speed = vx.hypot(vy);
        // Letting go (or reversing the wheel) centres quickly; winding on lock is gentler.
        let returning = input == 0.0 || input * self.wheel < 0.0;
        let rate = if returning { 5.0 } else { 3.0 / (1.0 + speed / 40.0) };
        self.wheel += (input - self.wheel).clamp(-rate * dt, rate * dt);
        // Full lock asks for about what the tyres can give at this speed, plus a little slip.
        let wb = CG_FRONT + CG_REAR;
        let mut lock = (wb * mu * G / speed.max(1.0).powi(2) + 0.085 / (1.0 + speed / 55.0)).min(FULL_LOCK);
        // In a slide, allow enough opposite lock to catch it.
        if vx > 3.0 && vy * self.wheel > 0.0 {
            lock = (lock + (vy / vx).atan().abs()).min(FULL_LOCK);
        }
        // A soft centre: small movements of the wheel do less.
        let shaped = self.wheel * (0.6 + 0.4 * self.wheel.abs());
        self.steer += (shaped * lock - self.steer).clamp(-3.0 * dt, 3.0 * dt);
    }

    /// The automatic: revs to the limit at full throttle, short-shifts when cruising,
    /// kicks down when you floor it and steps down under braking.
    fn auto_shift(&mut self, throttle: f32, brake: f32, wheel_rpm: f32, vx: f32) {
        let rpm = |g: i32| wheel_rpm * gear_ratio(g);
        let mut up = 2300.0 + 4150.0 * throttle.powf(1.5);
        if self.gear == 5 {
            // Change into sixth early enough to reach top speed in it.
            up = up.min(6100.0);
        }
        let down = 1250.0 + 2200.0 * throttle.powi(3) + 1100.0 * brake;
        if self.gear < 6 && rpm(self.gear) > up && throttle > brake {
            self.gear += 1;
            self.shift_timer = 0.16;
        } else if self.gear > 1 && vx > 2.0 && rpm(self.gear) < down && rpm(self.gear - 1) < (2300.0 + 4150.0 * throttle.powf(1.5)).max(3600.0) - 500.0 {
            self.gear -= 1;
            self.shift_timer = 0.14;
        }
    }

    fn collide(&mut self, map: &Map, prev: Vec2) {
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
                            // Friction along the wall grows with how hard we hit it, so a
                            // scrape slows the car a little and a square hit stops it.
                            let along = n.perp();
                            let vt = self.vel.dot(along);
                            self.vel -= along * vt.signum() * (-vn * 0.35).min(vt.abs());
                            self.yaw_rate *= 1.0 - (-vn * 0.12).min(0.5);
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

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 0.004;

    /// One straight, very wide asphalt road running east from the origin, nothing else.
    fn test_track() -> Map {
        let mut b = b"GTIMAP2\0".to_vec();
        b.extend(1u32.to_le_bytes());
        b.push(1); // primary
        b.extend(600f32.to_le_bytes());
        // One-way, so the loader keeps the full test width.
        b.extend([0, 0, 1, 0]); // dirt, bridge, oneway, empty name
        b.extend(2u32.to_le_bytes());
        for v in [-500f32, 0.0, 9000.0, 0.0] {
            b.extend(v.to_le_bytes());
        }
        // Buildings, water, rivers, land, trees, signals, places, traffic calming: none.
        for _ in 0..8 {
            b.extend(0u32.to_le_bytes());
        }
        Map::load(&b)
    }

    fn run(car: &mut Car, map: &Map, seconds: f32, c: Controls) {
        for _ in 0..(seconds / DT).round() as usize {
            car.step(DT, c, map);
        }
    }

    /// A car already rolling at `kmh`, settled in the right gear.
    fn rolling(map: &Map, kmh: f32) -> Car {
        let mut car = Car::new(Vec2::ZERO, 0.0);
        while car.speed() * 3.6 < kmh {
            car.step(DT, gas(1.0), map);
        }
        car.pos = Vec2::ZERO;
        car
    }

    fn gas(throttle: f32) -> Controls {
        Controls { throttle, ..default() }
    }

    /// The angle between where the car points and where it goes, radians.
    fn drift(car: &Car) -> f32 {
        if car.vel.length() < 0.5 {
            return 0.0;
        }
        car.vel.dot(car.forward().perp()).atan2(car.speed()).abs()
    }

    #[test]
    fn zero_to_hundred_like_a_gti() {
        let map = test_track();
        let mut car = Car::new(Vec2::ZERO, 0.0);
        let mut t = 0.0;
        while car.speed() * 3.6 < 100.0 && t < 20.0 {
            car.step(DT, gas(1.0), &map);
            t += DT;
        }
        println!("0-100 km/h: {t:.2} s in gear {}", car.gear);
        assert!((6.6..=7.2).contains(&t), "0-100 took {t:.2} s");
    }

    #[test]
    fn top_speed_in_sixth_without_gear_hunting() {
        let map = test_track();
        let mut car = Car::new(Vec2::ZERO, 0.0);
        let (mut t, mut gear, mut changes) = (0.0, 1, 0);
        while t < 90.0 {
            car.step(DT, gas(1.0), &map);
            // Stay on the track however long the run.
            car.pos.x = car.pos.x.rem_euclid(8000.0);
            if car.gear != gear {
                assert!(car.gear > gear, "downshift at full throttle: {gear} -> {} at {:.0} km/h", car.gear, car.speed() * 3.6);
                gear = car.gear;
                changes += 1;
            }
            t += DT;
        }
        let top = car.speed() * 3.6;
        println!("top speed: {top:.1} km/h in gear {gear}");
        assert!((233.0..=242.0).contains(&top), "top speed {top:.1}");
        assert_eq!((gear, changes), (6, 5));
        assert!(car.yaw_rate.abs() < 1e-3);
    }

    #[test]
    fn full_lock_at_fifty_understeers_without_spinning() {
        let map = test_track();
        for steer in [-1.0, 1.0] {
            let mut car = rolling(&map, 50.0);
            let (mut worst_drift, mut turned) = (0.0f32, 0.0);
            for i in 0..(4.0 / DT) as usize {
                // Hold the speed roughly while turning.
                let c = Controls { steer, ..gas(if car.speed() * 3.6 < 50.0 { 0.5 } else { 0.0 }) };
                car.step(DT, c, &map);
                worst_drift = worst_drift.max(drift(&car));
                turned += car.yaw_rate * DT;
                if i as f32 * DT > 1.0 {
                    assert!(car.slip_front.abs() > car.slip_rear.abs(), "front must run wider than rear: {} vs {}", car.slip_front, car.slip_rear);
                }
            }
            println!("full lock at 50: turned {:.0}°, drift up to {:.1}°, front/rear slip {:.1}°/{:.1}°", turned.to_degrees(), worst_drift.to_degrees(), car.slip_front.to_degrees(), car.slip_rear.to_degrees());
            assert!(worst_drift < 10f32.to_radians(), "spun: {}°", worst_drift.to_degrees());
            assert!(turned * steer > 1.2, "barely turned: {turned}");
        }
    }

    #[test]
    fn handbrake_swings_the_tail_and_recovers() {
        let map = test_track();
        let mut car = rolling(&map, 50.0);
        run(&mut car, &map, 0.35, Controls { steer: 1.0, ..default() });
        let (mut worst, mut turned) = (0.0f32, 0.0);
        for _ in 0..(1.0 / DT) as usize {
            car.step(DT, Controls { steer: 1.0, handbrake: true, ..default() }, &map);
            worst = worst.max(drift(&car));
            turned += car.yaw_rate * DT;
        }
        println!("handbrake: turned {:.0}°, drift up to {:.0}°", turned.to_degrees(), worst.to_degrees());
        assert!(worst > 20f32.to_radians(), "tail never stepped out: {}°", worst.to_degrees());
        assert!(turned > 70f32.to_radians());
        // Let go and drive out of it.
        run(&mut car, &map, 2.5, gas(0.4));
        assert!(car.speed() > 4.0, "didn't drive out: {}", car.speed());
        assert!(drift(&car) < 0.05 && car.yaw_rate.abs() < 0.05, "didn't settle: drift {} yaw {}", drift(&car), car.yaw_rate);
    }

    #[test]
    fn a_flick_at_motorway_speed_settles() {
        let map = test_track();
        let mut car = rolling(&map, 180.0);
        run(&mut car, &map, 0.5, Controls { steer: 1.0, ..gas(0.6) });
        run(&mut car, &map, 0.5, Controls { steer: -1.0, ..gas(0.6) });
        let mut worst = 0.0f32;
        for _ in 0..(1.5 / DT) as usize {
            car.step(DT, gas(0.6), &map);
            worst = worst.max(drift(&car));
        }
        println!("180 km/h flick: drift {:.1}°, yaw rate left {:.3}", worst.to_degrees(), car.yaw_rate);
        assert!(worst < 8f32.to_radians());
        assert!(car.yaw_rate.abs() < 0.02, "still weaving: {}", car.yaw_rate);
    }

    #[test]
    fn a_tap_is_a_small_correction() {
        let map = test_track();
        let mut car = rolling(&map, 90.0);
        let start = car.heading;
        run(&mut car, &map, 0.12, Controls { steer: 1.0, ..gas(0.4) });
        run(&mut car, &map, 1.5, gas(0.4));
        let turned = (car.heading - start).to_degrees();
        println!("tap at 90 km/h: {turned:.2}°");
        assert!((0.15..=3.0).contains(&turned), "tap turned {turned}°");
    }

    #[test]
    fn lifting_off_slows_gently_and_brakes_stop_without_reversing() {
        let map = test_track();
        let mut car = rolling(&map, 100.0);
        let v = car.speed();
        run(&mut car, &map, 3.0, Controls::default());
        let lift = (v - car.speed()) / 3.0;
        println!("lift-off at 100 km/h: {lift:.2} m/s²");
        assert!((0.5..=2.0).contains(&lift));
        let mut car = rolling(&map, 100.0);
        car.automatic = false;
        let mut dist = 0.0;
        while car.speed() > 0.01 && dist < 100.0 {
            car.step(DT, Controls { brake: 1.0, ..default() }, &map);
            dist += car.speed() * DT;
        }
        println!("100-0 km/h: {dist:.1} m");
        assert!((34.0..=48.0).contains(&dist));
        run(&mut car, &map, 1.0, Controls { brake: 1.0, ..default() });
        assert!(car.speed().abs() < 0.01);
    }
}

/// Gear ratio times final drive; negative in reverse, 0 in neutral.
fn gear_ratio(gear: i32) -> f32 {
    match gear {
        -1 => -REVERSE * FINAL,
        0 => 0.0,
        g => RATIOS[(g - 1) as usize] * FINAL,
    }
}

/// Side force of one axle: linear for small slip angles, levelling off at `peak`.
fn tyre(slip: f32, stiffness: f32, peak: f32) -> f32 {
    -peak * (stiffness * slip / peak).tanh()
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

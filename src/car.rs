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
/// Most the brakes can decelerate the car, in g, on full grip: 100-0 km/h in about 27 m
/// (30% stronger than a stock Mk6 GTI's ~35 m).
const BRAKE_G: f32 = 1.45;
/// Tall fifth and sixth so the tuned engine runs on to 300 km/h.
pub const RATIOS: [f32; 6] = [3.357, 2.087, 1.469, 1.098, 0.82, 0.677];
/// Tuned engine: about twice the stock EA888 torque everywhere (1.4 × 1.2 × 1.2: +20% pull, twice).
const ENGINE_BOOST: f32 = 2.016;
const REVERSE: f32 = 3.0;
const FINAL: f32 = 3.65;
pub const IDLE: f32 = 850.0;
pub const REDLINE: f32 = 6600.0;
/// Air drag, N per (m/s)². With the gearing and the tuned engine this tops out just over 300 km/h.
const DRAG: f32 = 0.28;
/// Longitudinal grip of the driven wheels over `mu`: sets the launch, so 0-100 km/h.
const TRACTION: f32 = 2.52;
/// Lateral grip over `mu`. The front has less than the rear: mild understeer at the limit.
const GRIP_FRONT: f32 = 1.04;
const GRIP_REAR: f32 = 1.10;
/// Cornering stiffness per axle, N per radian.
const STIFF_FRONT: f32 = 120_000.0;
const STIFF_REAR: f32 = 130_000.0;
/// Rear grip left while the handbrake locks the back wheels.
const HANDBRAKE_GRIP: f32 = 0.45;
/// Front wheel angle at parking speed, radians: ~28 deg, from a Mk6 Golf's 10.9 m turning circle.
const FULL_LOCK: f32 = 0.49;

#[derive(Default, Clone, Copy)]
pub struct Controls {
    pub throttle: f32,
    pub brake: f32,
    pub steer: f32,
    pub handbrake: bool,
    pub shift_up: bool,
    pub shift_down: bool,
    /// Pressed this frame: cranks a stopped engine, or shuts a running one off.
    pub ignition: bool,
    /// Gas or brake pressed this frame: cranks a stopped engine (never shuts it off).
    pub wake: bool,
}

#[derive(Component)]
pub struct Car {
    pub pos: Vec2,
    pub heading: f32,
    pub vel: Vec2,
    pub yaw_rate: f32,
    pub steer: f32,
    pub rpm: f32,
    /// False until the driver cranks it; off means no idle, no drive, no sound.
    pub engine_on: bool,
    /// Seconds of cranking left before the engine catches.
    pub crank: f32,
    /// -1 reverse, 0 neutral, 1..6.
    pub gear: i32,
    pub automatic: bool,
    pub shift_timer: f32,
    /// Automatic: S at a standstill selects reverse only once armed (brake let go while stopped),
    /// so braking to a stop and holding S at a junction never rolls you backwards.
    rev_armed: bool,
    /// 0 dry, 1 full rain: wet roads hold a fifth less.
    pub wet: f32,
    /// Settings: trunks and poles stop the car; brakes limited by tyre grip.
    pub solid_trees: bool,
    pub real_brakes: bool,
    pub wheel_spin: f32,
    pub pitch: f32,
    pub roll: f32,
    /// Throttle actually applied: eases towards the pedal so a key press isn't a torque step.
    pub throttle: f32,
    /// Raw throttle pedal (the key), before easing.
    pub pedal: f32,
    /// Brake pressure, eased the same way.
    brake_in: f32,
    /// Seconds left of the rev limiter's fuel cut.
    pub limit_cut: f32,
    /// Last step's wheelspin, 0..1: flares the revs.
    spin: f32,
    pub impact: f32,
    pub on_road: bool,
    pub slip: f32,
    /// The steering wheel, -1..1: eases towards the keys so a tap is a small correction.
    pub wheel: f32,
    /// Front and rear slip angles, radians.
    pub slip_front: f32,
    pub slip_rear: f32,
    /// How hard the tyres are sliding or locked, for the skid marks.
    pub skid: f32,
    /// 1 is full rear grip; the handbrake takes it away and it comes back gradually.
    rear_grip: f32,
    last_safe: Vec2,
    /// Garage tuning multipliers, 1.0 stock: engine power and tyre grip.
    pub power: f32,
    pub grip: f32,
    /// 0 clean, 1 filthy: dirt builds while driving and jumps on impacts.
    pub grime: f32,
}

impl Car {
    pub fn new(pos: Vec2, heading: f32) -> Car {
        Car {
            pos,
            heading,
            vel: Vec2::ZERO,
            yaw_rate: 0.0,
            steer: 0.0,
            rpm: 0.0,
            engine_on: false,
            crank: 0.0,
            gear: 1,
            automatic: true,
            shift_timer: 0.0,
            rev_armed: true,
            wet: 0.0,
            solid_trees: true,
            real_brakes: true,
            wheel_spin: 0.0,
            pitch: 0.0,
            roll: 0.0,
            throttle: 0.0,
            pedal: 0.0,
            brake_in: 0.0,
            limit_cut: 0.0,
            spin: 0.0,
            impact: 0.0,
            on_road: true,
            slip: 0.0,
            wheel: 0.0,
            slip_front: 0.0,
            slip_rear: 0.0,
            skid: 0.0,
            rear_grip: 1.0,
            last_safe: pos,
            power: 1.0,
            grip: 1.0,
            grime: 0.0,
        }
    }

    pub fn forward(&self) -> Vec2 {
        Vec2::new(self.heading.cos(), self.heading.sin())
    }

    pub fn speed(&self) -> f32 {
        self.vel.dot(self.forward())
    }

    pub fn place(&mut self, pos: Vec2, heading: f32) {
        let (engine_on, automatic, power, grip, grime) = (self.engine_on, self.automatic, self.power, self.grip, self.grime);
        *self = Car { automatic, power, grip, grime, ..Car::new(pos, heading) };
        // Keep the engine as it was: a jump shouldn't stall a running car.
        if engine_on {
            self.engine_on = true;
            self.rpm = IDLE;
        }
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
            None => (0.68, 480.0 + 60.0 * vx.abs()),
        };
        let mu = mu * (1.0 - 0.2 * self.wet);

        // Arcade reverse: holding brake at a standstill selects reverse, throttle selects first.
        let (mut throttle, mut brake) = (c.throttle, c.brake);
        if self.automatic {
            let stopped = vx.abs() < 0.6;
            if !stopped {
                self.rev_armed = false;
            } else if c.brake < 0.1 {
                self.rev_armed = true;
            }
            if self.gear >= 1 && stopped && c.brake > 0.5 && c.throttle < 0.1 && self.rev_armed {
                self.gear = -1;
            } else if self.gear == -1 && c.throttle > 0.1 {
                // Throttle leaves reverse at once: first gear then brakes and pulls forward,
                // instead of W only braking the roll-back until the car nearly stops.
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
        // Ignition: the engine starts off. Enter (or the first W/S) cranks it; it catches after a moment
        // and idles. A press while running shuts it off. Off, it makes no drive and no idle.
        if c.wake && !self.engine_on && self.crank <= 0.0 {
            self.crank = 0.9;
        }
        if c.ignition {
            if self.engine_on {
                self.engine_on = false;
            } else if self.crank <= 0.0 {
                self.crank = 0.9;
            }
        }
        if self.crank > 0.0 {
            self.crank -= dt;
            if self.crank <= 0.0 {
                self.engine_on = true;
                self.rpm = IDLE;
            }
        }
        if !self.engine_on {
            throttle = 0.0;
        }
        // Reverse stays slow (a parking crawl), so a tap of W brings you forward at once.
        if self.gear == -1 && vx < -5.0 {
            throttle = 0.0;
        }
        // Keys are on/off: ease the pedal in (~0.17 s) and out a little faster, so turn-in under
        // power doesn't jump the front's grip and a tap is part throttle.
        self.pedal = throttle;
        let rate = if throttle > self.throttle { 6.0 } else { 12.0 };
        self.throttle += (throttle - self.throttle).clamp(-rate * dt, rate * dt);
        let throttle = self.throttle;

        self.steer_wheels(dt, c.steer, vx, vy, mu);

        // Engine and gearbox.
        let ratio = gear_ratio(self.gear);
        let wheel_rpm = vx / WHEEL_R * 60.0 / std::f32::consts::TAU;
        self.shift_timer = (self.shift_timer - dt).max(0.0);
        let shifting = self.shift_timer > 0.0;
        let mut drive = 0.0;
        let coupled = wheel_rpm * ratio;
        if !self.engine_on {
            // Handled below: no drive, the needle at zero or spinning while cranking.
        } else if ratio != 0.0 {
            // In first and reverse the clutch slips so the car can pull away.
            let floor = if self.gear.abs() == 1 { IDLE + throttle * 1900.0 } else { IDLE };
            // Wheelspin lets the revs flare above the road speed.
            let target = (coupled * (1.0 + 0.3 * self.spin)).clamp(floor, REDLINE + 150.0);
            // The needle (and the engine note) sweeps to the new gear instead of jumping.
            let rate = if shifting { 18.0 } else { 40.0 };
            self.rpm += (target - self.rpm) * (dt * rate).min(1.0);
            // Rev limiter: at the redline the fuel is cut for 80 ms and the revs dip ~200 rpm,
            // then it fires again: a steady ~8 Hz bounce, independent of the frame rate.
            if self.rpm >= REDLINE {
                self.limit_cut = 0.08;
            }
            self.limit_cut = (self.limit_cut - dt).max(0.0);
            let limiter = if self.limit_cut > 0.0 { 0.0 } else { 1.0 };
            if self.limit_cut > 0.0 {
                self.rpm -= 8000.0 * dt;
            }
            // A twin-clutch box: a short dip in pull during a shift, never a dead gap.
            let dip = if shifting { 0.35 } else { 1.0 };
            drive = torque_at(self.rpm) * ENGINE_BOOST * throttle * limiter * dip * ratio * 0.9 / WHEEL_R * self.power;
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
        // Engine off: no propulsion; the needle sits at zero, or spins while cranking.
        if !self.engine_on {
            drive = 0.0;
            let target = if self.crank > 0.0 { 300.0 } else { 0.0 };
            self.rpm += (target - self.rpm) * (dt * 5.0).min(1.0);
        }
        if self.automatic && !shifting && self.gear >= 1 {
            self.auto_shift(throttle, brake, wheel_rpm, vx);
        }

        // Loads on each axle, with weight moving under braking and acceleration.
        let wb = CG_FRONT + CG_REAR;
        // Pressing the throttle while still rolling backward brakes the roll hard, then pulls
        // forward, so W feels like forward at once instead of fighting the reverse momentum.
        if self.gear >= 1 && vx < -0.2 && throttle > 0.1 {
            brake = brake.max(0.9);
        }
        // The brake key builds pressure over ~0.17 s and releases in ~0.1 s.
        self.brake_in += (brake - self.brake_in).clamp(-10.0 * dt, 6.0 * dt);
        let brake = self.brake_in;
        // Strong pedal, but the tyres set the limit: about 1.45 g on dry asphalt (less on dirt,
        // grass and in the rain), so a full stamp no longer stops faster than grip allows.
        let brake_cap = mu * BRAKE_G * MASS * G * self.grip;
        let pedal = brake * 30_000.0 * mu;
        let brake_force = if self.real_brakes { pedal.min(brake_cap) } else { pedal } + if c.handbrake { 3800.0 * mu } else { 0.0 };
        // Weight transfer from the drive the tyres can actually put down, not the raw engine pull.
        let static_traction = mu * TRACTION * self.grip * MASS * G * CG_REAR / wb;
        let ax_est = ((drive.clamp(-static_traction, static_traction) - brake_force * vx.clamp(-1.0, 1.0)) / MASS).clamp(-mu * G, mu * G);
        let fz_f = (MASS * G * CG_REAR / wb - MASS * ax_est * 0.5 / wb).max(1500.0);
        let fz_r = (MASS * G * CG_FRONT / wb + MASS * ax_est * 0.5 / wb).max(1500.0);

        // Front tyres both drive and steer: drive force capped by their grip.
        let traction = mu * TRACTION * fz_f * self.grip;
        // How far the pull exceeds the grip, fading out as the car gets going.
        let wheelspin = if throttle > 0.5 { ((drive.abs() / traction - 1.0) / 0.4).clamp(0.0, 1.0) * (1.0 - vx.abs() / 15.0).clamp(0.0, 1.0) } else { 0.0 };
        self.spin = wheelspin;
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
        // Braking uses grip too (the friction circle): hard on the brakes, less left for turning,
        // so braking into a bend runs a little wide instead of turning as if coasting.
        let braking_left = if self.real_brakes { (1.0 - (brake_force / brake_cap.max(1.0) * 0.8).min(1.0).powi(2)).sqrt().max(0.6) } else { 1.0 };
        let peak_f = mu * GRIP_FRONT * fz_f * front_left * braking_left * self.grip;
        let peak_r = mu * GRIP_REAR * fz_r * self.rear_grip * braking_left * self.grip;
        let fy_f = tyre(af, STIFF_FRONT, peak_f);
        let fy_r = tyre(ar, STIFF_REAR, peak_r);
        // Tyre noise from how far into saturation either axle is, so hard grip cornering squeals
        // too, not only slides and wheelspin.
        let sat = (af.abs() * STIFF_FRONT / peak_f.max(1.0)).max(ar.abs() * STIFF_REAR / peak_r.max(1.0));
        self.slip = ((sat - 1.2) / 1.2).clamp(0.0, 1.0) * (vx.abs() / 10.0).min(1.0) * 0.6 + wheelspin * 0.5;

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
            // Counter-steer asks for no rotation: ESP stays on to help catch the slide.
            let want = vx * self.steer.tan() / wb;
            let asked = if want * self.yaw_rate < 0.0 { 0.0 } else { want.abs().min(mu * G / vx) };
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
        // Skid intensity for the tyre marks: only braking leaves marks. Hard braking at speed
        // locks the wheels; the handbrake drags the rears, more so in a slide. Wheelspin and
        // slides under power leave none.
        let moving = self.vel.length() > 4.0;
        // `brake`, not `c.brake`: in automatic reverse the S key is the throttle.
        let braking = if brake > 0.5 && moving { (brake - 0.3) * 1.2 } else { 0.0 };
        let handbrake = if c.handbrake && moving { 0.5 + self.slip } else { 0.0 };
        self.skid = braking.max(handbrake);
        // Dirt builds slowly with distance, faster off-road, and jumps on each knock.
        let road_mul = if self.on_road { 1.0 } else { 4.0 };
        self.grime = (self.grime + self.vel.length() * dt * 0.0006 * road_mul + self.impact * 0.004).min(1.0);
    }

    /// Eases the steering wheel towards the keys and sets the front wheel angle.
    /// The faster the car, the slower the wheel turns and the less lock it has.
    fn steer_wheels(&mut self, dt: f32, input: f32, vx: f32, vy: f32, mu: f32) {
        let speed = vx.hypot(vy);
        // Letting go (or reversing the wheel) centres quickly; winding on lock is gentler.
        let returning = input == 0.0 || input * self.wheel < 0.0;
        // Winding on: ~0.18 s to full at a crawl, 0.27 s at 50 km/h, 0.35 s at 100, 0.5 s at 180.
        let rate = if returning { 7.0 } else { 5.5 / (1.0 + speed / 30.0) };
        self.wheel += (input - self.wheel).clamp(-rate * dt, rate * dt);
        // Full lock asks for about what the tyres can give at this speed, plus a little slip.
        let wb = CG_FRONT + CG_REAR;
        let mut lock = (wb * mu * G / speed.max(1.0).powi(2) + 0.09 / (1.0 + speed / 55.0)).min(FULL_LOCK);
        // In a slide, allow enough opposite lock to catch it.
        // Counter-steering means the wheel points against the rotation.
        if vx > 3.0 && self.yaw_rate * self.wheel < 0.0 {
            lock = (lock + self.slip_rear.abs()).min(FULL_LOCK);
        }
        // A soft centre: small movements of the wheel do less. Kept mild so turn-in stays sharp.
        let shaped = self.wheel * (0.8 + 0.2 * self.wheel.abs());
        self.steer += (shaped * lock - self.steer).clamp(-8.0 * dt, 8.0 * dt);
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
                    if b.plant && !self.solid_trees {
                        continue;
                    }
                    if c.x < b.min.x - 1.0 || c.y < b.min.y - 1.0 || c.x > b.max.x + 1.0 || c.y > b.max.y + 1.0 {
                        continue;
                    }
                    if let Some((push, n)) = push_circle_out(c, 0.88, &b.ring) {
                        self.pos += push;
                        let vn = self.vel.dot(n);
                        if vn < 0.0 {
                            self.impact = self.impact.max(-vn);
                            // A quarter of the speed into the wall comes back, at most 2 m/s.
                            self.vel += n * (-vn + (-vn * 0.25).min(2.0));
                            // Friction along the wall grows with how hard we hit it, so a
                            // scrape slows the car a little and a square hit stops it.
                            let along = n.perp();
                            let vt = self.vel.dot(along);
                            self.vel -= along * vt.signum() * (-vn * 0.35).min(vt.abs());
                            self.yaw_rate *= 1.0 - (-vn * 0.12).min(0.5);
                            // A hit off the centre line (nose or tail circle) turns the car.
                            self.yaw_rate = (self.yaw_rate + off * fwd.perp_dot(n) * -vn * 0.08).clamp(-2.5, 2.5);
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
        let mut car = new_on(Vec2::ZERO, 0.0);
        while car.speed() * 3.6 < kmh {
            car.step(DT, gas(1.0), map);
        }
        car.pos = Vec2::ZERO;
        car
    }

    /// A car with its engine already running, as the handling tests assume.
    fn new_on(pos: Vec2, heading: f32) -> Car {
        let mut c = Car::new(pos, heading);
        c.engine_on = true;
        c.rpm = IDLE;
        c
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
    fn reverse_then_forward() {
        let map = test_track();
        let mut car = new_on(Vec2::ZERO, 0.0);
        // Back up: hold the brake, which selects reverse and drives backward.
        for _ in 0..(2.0 / DT) as i32 {
            car.step(DT, Controls { brake: 1.0, ..default() }, &map);
        }
        println!("after reverse: vx={:.2} gear={}", car.speed(), car.gear);
        assert!(car.speed() < -0.5, "should be reversing: {}", car.speed());
        // Now hold the throttle: it should brake the reverse, flip to first, and go forward.
        let mut fwd = false;
        for _ in 0..(5.0 / DT) as i32 {
            car.step(DT, gas(1.0), &map);
            if car.speed() > 2.0 {
                fwd = true;
                break;
            }
        }
        println!("after throttle: vx={:.2} gear={}", car.speed(), car.gear);
        assert!(fwd, "throttle must drive forward after reversing: vx={} gear={}", car.speed(), car.gear);
    }

    #[test]
    fn zero_to_hundred_like_a_gti() {
        let map = test_track();
        let mut car = new_on(Vec2::ZERO, 0.0);
        let mut t = 0.0;
        while car.speed() * 3.6 < 100.0 && t < 20.0 {
            car.step(DT, gas(1.0), &map);
            t += DT;
        }
        println!("0-100 km/h: {t:.2} s in gear {}", car.gear);
        // About twice as quick as a stock GTI's ~6.6 s (tuned, then +20% acceleration twice).
        assert!((2.9..=3.4).contains(&t), "0-100 took {t:.2} s");
    }

    #[test]
    fn top_speed_in_sixth_without_gear_hunting() {
        let map = test_track();
        let mut car = new_on(Vec2::ZERO, 0.0);
        let (mut t, mut gear, mut changes, mut t300) = (0.0, 1, 0, 0.0);
        while t < 150.0 {
            car.step(DT, gas(1.0), &map);
            // Stay on the track however long the run.
            car.pos.x = car.pos.x.rem_euclid(8000.0);
            if t300 == 0.0 && car.speed() * 3.6 >= 300.0 {
                t300 = t;
            }
            if car.gear != gear {
                assert!(car.gear > gear, "downshift at full throttle: {gear} -> {} at {:.0} km/h", car.gear, car.speed() * 3.6);
                gear = car.gear;
                changes += 1;
            }
            t += DT;
        }
        let top = car.speed() * 3.6;
        println!("top speed: {top:.1} km/h in gear {gear}, 300 km/h after {t300:.1} s");
        assert!((300.0..=325.0).contains(&top), "top speed {top:.1}");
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
        // Capped at BRAKE_G (1.45 g) plus drag: about 27 m.
        assert!((24.0..=30.0).contains(&dist), "100-0 took {dist:.1} m");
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

// The 3D model lives in model.rs, as a child module of this one.
#[path = "model.rs"]
mod model;
pub use model::{layer_road_top, plugin, spawn, update_model, url_param};

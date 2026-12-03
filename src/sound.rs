//! Engine, turbo, tyre, road and crash sounds.
//!
//! The engine is synthesized live on the audio thread from the car's rpm and throttle: a
//! train of firing pulses, one per cylinder, rung through fixed filters that stand in for
//! the exhaust and intake. Because the filters stay put while the firing rate moves, the
//! engine keeps its character across the rev range instead of sliding up and down like a
//! sped-up tape.

use crate::car::{Car, IDLE, REDLINE};
use bevy::audio::{AddAudioSource, AudioSource, ChannelCount, Decodable, Sample, SampleRate, Source, Volume};
use bevy::prelude::*;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

const RATE: u32 = 44_100;

/// What the game tells the synth, written each frame and read on the audio thread.
#[derive(Default)]
pub struct Params {
    rpm: AtomicU32,
    throttle: AtomicU32,
    speed: AtomicU32,
    slip: AtomicU32,
    volume: AtomicU32,
    /// 1 while the starter cranks the engine, 0 otherwise.
    crank: AtomicU32,
    /// 1 while the engine is running, 0 when off. Drives the engine fade; off means silence.
    running: AtomicU32,
}

impl Params {
    fn set(a: &AtomicU32, v: f32) {
        a.store(v.to_bits(), Relaxed);
    }
    fn get(a: &AtomicU32) -> f32 {
        f32::from_bits(a.load(Relaxed))
    }
}

/// The car's sound as a never-ending audio source.
#[derive(Asset, TypePath, Clone)]
pub struct CarSynth {
    params: Arc<Params>,
}

impl Decodable for CarSynth {
    type Decoder = Voice;
    fn decoder(&self) -> Voice {
        Voice::new(self.params.clone())
    }
}

#[derive(Resource)]
pub struct Link(Arc<Params>);
#[derive(Resource)]
pub struct Crash(Handle<AudioSource>);
/// One-shot ignition sounds: the engine catching and shutting off.
#[derive(Resource)]
pub struct Ignition {
    start: Handle<AudioSource>,
    stop: Handle<AudioSource>,
}

pub fn plugin(app: &mut App) {
    app.add_audio_source::<CarSynth>();
}

// ---------------------------------------------------------------- filters

/// A two-pole band-pass (RBJ cookbook, 0 dB peak).
#[derive(Default, Clone, Copy)]
struct Band {
    b0: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Band {
    fn new(freq: f32, q: f32) -> Self {
        let mut b = Band::default();
        b.tune(freq, q);
        b
    }
    fn tune(&mut self, freq: f32, q: f32) {
        let w = TAU * freq / RATE as f32;
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        self.b0 = alpha / a0;
        self.a1 = -2.0 * w.cos() / a0;
        self.a2 = (1.0 - alpha) / a0;
    }
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * (x - self.x2) - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// A one-pole low-pass.
#[derive(Default, Clone, Copy)]
struct Low {
    k: f32,
    y: f32,
}

impl Low {
    fn new(freq: f32) -> Self {
        Low { k: 1.0 - (-TAU * freq / RATE as f32).exp(), y: 0.0 }
    }
    fn run(&mut self, x: f32) -> f32 {
        self.y += self.k * (x - self.y);
        self.y
    }
}

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

// ---------------------------------------------------------------- the voice

pub struct Voice {
    params: Arc<Params>,
    noise: Noise,
    n: u32,
    // Smoothed inputs.
    rpm: f32,
    throttle: f32,
    speed: f32,
    slip: f32,
    volume: f32,
    crank: f32,
    /// Eases 0->1 as the engine comes alive, so the launch has no harsh transient.
    warm: f32,
    // Engine.
    starter: f32,
    cycle: f32,
    slot: usize,
    kick: f32,
    body: Band,
    pipe: Band,
    rasp: Band,
    muffle: Low,
    dc: Low,
    /// Gentle anti-alias roll-off on the final engine voice, to kill the sharp-pulse fizz.
    smooth: Low,
    // Turbo.
    boost: f32,
    whine: f32,
    blow: f32,
    hiss: Band,
    // Tyres, road and wind.
    squeal: Band,
    wobble: f32,
    road: Low,
    road2: Low,
    wind: Band,
}

/// How strongly each cylinder fires: never quite even, which is what makes an engine burble.
const CYL: [f32; 4] = [1.0, 0.84, 0.95, 0.88];

impl Voice {
    fn new(params: Arc<Params>) -> Self {
        Voice {
            params,
            noise: Noise(0x2545_F491),
            n: 0,
            rpm: IDLE,
            throttle: 0.0,
            speed: 0.0,
            slip: 0.0,
            volume: 0.0,
            crank: 0.0,
            warm: 0.0,
            starter: 0.0,
            cycle: 0.0,
            slot: 0,
            kick: 1.0,
            body: Band::new(125.0, 1.2),
            pipe: Band::new(480.0, 2.2),
            rasp: Band::new(2200.0, 1.6),
            muffle: Low::new(2600.0),
            dc: Low::new(25.0),
            smooth: Low::new(6500.0),
            boost: 0.0,
            whine: 0.0,
            blow: 0.0,
            hiss: Band::new(3200.0, 1.2),
            squeal: Band::new(950.0, 9.0),
            wobble: 0.0,
            road: Low::new(180.0),
            road2: Low::new(180.0),
            wind: Band::new(700.0, 0.6),
        }
    }

    fn sample(&mut self) -> f32 {
        // Read the game's state every 32 samples, and glide towards it so steps don't click.
        if self.n % 32 == 0 {
            let p = &self.params;
            let throttle = Params::get(&p.throttle);
            let k = 0.06;
            self.rpm += (Params::get(&p.rpm).clamp(0.0, REDLINE + 200.0) - self.rpm) * 0.25;
            self.crank += (Params::get(&p.crank) - self.crank) * 0.3;
            // Fade the whole engine in over ~3 s when it comes alive, so the harsh launch
            // burst is suppressed; fade out fast when off. Gated on the engine actually
            // running (or cranking), never on rpm, so a stopped engine is silent.
            let live = (Params::get(&p.running) > 0.5 || self.crank > 0.5) as i32 as f32;
            self.warm += (live - self.warm) * if live > 0.5 { 0.00073 } else { 0.03 };
            // A quick lift with boost up opens the blow-off valve.
            if self.throttle - throttle > 0.5 && self.boost > 0.45 && self.blow < 0.05 {
                self.blow = self.boost;
            }
            self.throttle += (throttle - self.throttle) * 0.2;
            self.speed += (Params::get(&p.speed) - self.speed) * k;
            self.slip += (Params::get(&p.slip) - self.slip) * 0.1;
            self.volume += (Params::get(&p.volume) - self.volume) * 0.1;
            // Boost builds with load above about 1800 rpm, and falls away off throttle.
            let target = (self.throttle * ((self.rpm - 1700.0) / 1800.0).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let rate = if target > self.boost { 0.004 } else { 0.03 };
            self.boost += (target - self.boost) * rate;
            self.wobble += 32.0 / RATE as f32 * 5.3;
            let squeal = 920.0 + 70.0 * (TAU * self.wobble).sin() + 40.0 * (TAU * self.wobble * 2.7).sin();
            self.squeal.tune(squeal, 9.0);
        }
        self.n = self.n.wrapping_add(1);
        let white = self.noise.next();

        // ---- engine: four firings per two crank turns.
        self.cycle += self.rpm / 120.0 / RATE as f32;
        if self.cycle >= 1.0 {
            self.cycle -= 1.0;
        }
        let slot = (self.cycle * 4.0) as usize % 4;
        let p = (self.cycle * 4.0).fract();
        if slot != self.slot {
            self.slot = slot;
            // Each combustion varies a little, more so at idle and off load.
            let rough = 0.06 + 0.12 * (1.0 - self.throttle) * (1.0 - ((self.rpm - IDLE) / 2000.0).clamp(0.0, 1.0));
            self.kick = CYL[slot] * (1.0 + rough * self.noise.next());
        }
        let load = 0.4 + 0.6 * self.throttle;
        // Softer attack (28 not 45) so the firing spike carries less aliasing fizz.
        let pulse = self.kick * ((-p * 5.0).exp() - (-p * 28.0).exp());
        let roar = white * (-p * 3.5).exp() * (0.35 + 0.35 * self.throttle);
        let x = pulse * load + roar * 0.22 * load;
        // Aftermarket cat-back: barely muffled, hard burble, raspy top end.
        let low = self.muffle.run(x);
        let rasp = self.rasp.run(x) * (0.3 + 0.7 * self.throttle);
        let engine = low * 0.6 + self.body.run(x) * 1.9 + self.pipe.run(x) * 0.95 + rasp * 0.4;
        let engine = engine - self.dc.run(engine);
        let rev = ((self.rpm - IDLE) / (REDLINE - IDLE)).clamp(0.0, 1.0);
        let engine = engine * (0.85 + 0.35 * rev) * (0.6 + 0.4 * load);
        // Roll off the aliased highs for a cleaner, sharper tone.
        let engine = self.smooth.run(engine);

        // ---- turbo: a faint whine with boost, and a whoosh when the throttle snaps shut.
        let whine_hz = 2400.0 + 3200.0 * self.boost * (0.4 + 0.6 * rev);
        self.whine = (self.whine + whine_hz / RATE as f32).fract();
        let turbo = (TAU * self.whine).sin() * 0.018 * self.boost * self.boost;
        let blow = self.hiss.run(white) * self.blow * 0.5;
        self.blow *= 1.0 - 4.5 / RATE as f32;

        // ---- road and wind.
        let v = self.speed.abs();
        let road = self.road2.run(self.road.run(white)) * (v / 30.0).min(1.5) * 0.9;
        let wind = self.wind.run(white) * (v / 45.0).powi(2).min(1.5) * 0.12;

        // ---- starter motor: a dry electric whir while cranking.
        self.starter = (self.starter + 58.0 / RATE as f32).fract();
        let whir = ((self.starter * TAU).sin() + (self.starter * TAU * 2.0).sin() * 0.4) * 0.22;
        let starter = (whir + white * 0.02) * self.crank;

        // ---- tyres: a scrub when they slide or the brakes bite hard. A third of the old level
        // (removed once as too loud), fading in with speed so a slow turn stays quiet.
        let scrub_amt = ((self.slip - 0.15) * 2.0).clamp(0.0, 1.0) * (v / 8.0).min(1.0);
        let scrub = self.squeal.run(white) * scrub_amt * 0.7;

        let mix = (engine + turbo + blow) * self.warm + road + wind + scrub;
        // Soft limit, so a crash of everything at once doesn't clip harshly. The engine fades in
        // with `warm`; road and wind do not (coasting with the engine off still sounds of the
        // road), and the starter bypasses it so cranking is heard at once.
        ((mix * 1.8).tanh() + starter).clamp(-1.0, 1.0) * self.volume
    }
}

impl Iterator for Voice {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        Some(self.sample() as Sample)
    }
}

impl Source for Voice {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(1).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

// ---------------------------------------------------------------- crash

fn wav(samples: &[f32]) -> AudioSource {
    let data_len = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 30000.0) as i16).to_le_bytes());
    }
    AudioSource { bytes: Arc::from(out.into_boxed_slice()) }
}

/// The engine catching: a brief starter churn, then a rpm flare that eases toward idle.
fn start() -> Vec<f32> {
    let n = (RATE as f32 * 0.8) as usize;
    let mut noise = Noise(7);
    let mut body = Band::new(150.0, 1.1);
    let mut pipe = Band::new(470.0, 1.6);
    let mut dc = Low::new(25.0);
    let (mut cycle, mut slot, mut kick) = (0.0f32, 0usize, 1.0f32);
    (0..n)
        .map(move |i| {
            let t = i as f32 / RATE as f32;
            // Starter churn, gone by ~0.4 s as the engine fires.
            let churn = ((t * 58.0 * TAU).sin() + (t * 116.0 * TAU).sin() * 0.4) * 0.22 * (1.0 - (t / 0.4).min(1.0));
            let catch = (t / 0.3).min(1.0);
            let rpm = 300.0 + catch * (1500.0 * (-((t - 0.35) * 6.0).powi(2)).exp() + 850.0);
            cycle += rpm / 120.0 / RATE as f32;
            if cycle >= 1.0 {
                cycle -= 1.0;
            }
            let s = (cycle * 4.0) as usize % 4;
            let p = (cycle * 4.0).fract();
            if s != slot {
                slot = s;
                kick = CYL[s] * (1.0 + 0.1 * noise.next());
            }
            let pulse = kick * ((-p * 5.0).exp() - (-p * 45.0).exp());
            let eng = body.run(pulse) * 1.6 + pipe.run(pulse) * 0.7;
            let eng = eng - dc.run(eng);
            ((churn + eng * catch) * 0.9).clamp(-1.0, 1.0)
        })
        .collect()
}

/// The engine shutting off: firing slows to nothing with a soft clunk at the end.
fn stop() -> Vec<f32> {
    let n = (RATE as f32 * 0.9) as usize;
    let mut noise = Noise(31);
    let mut body = Band::new(150.0, 1.1);
    let mut pipe = Band::new(470.0, 1.6);
    let mut dc = Low::new(25.0);
    let (mut cycle, mut slot, mut kick) = (0.0f32, 0usize, 1.0f32);
    (0..n)
        .map(move |i| {
            let t = i as f32 / RATE as f32;
            let rpm = (850.0 * (1.0 - t / 0.6)).max(0.0);
            let amp = (1.0 - t / 0.7).max(0.0);
            cycle += rpm / 120.0 / RATE as f32;
            if cycle >= 1.0 {
                cycle -= 1.0;
            }
            let s = (cycle * 4.0) as usize % 4;
            let p = (cycle * 4.0).fract();
            if s != slot {
                slot = s;
                kick = CYL[s] * (1.0 + 0.15 * noise.next());
            }
            let pulse = kick * ((-p * 5.0).exp() - (-p * 45.0).exp());
            let eng = body.run(pulse) * 1.6 + pipe.run(pulse) * 0.7;
            let eng = eng - dc.run(eng);
            let clunk = (TAU * 70.0 * t).sin() * (-((t - 0.62) * 40.0).powi(2)).exp() * 0.5;
            ((eng * amp + clunk) * 0.9).clamp(-1.0, 1.0)
        })
        .collect()
}

/// A body-panel thump with a short metallic ring and some grit.
fn crash() -> Vec<f32> {
    let n = (RATE as f32 * 0.7) as usize;
    let mut noise = Noise(99);
    let mut lp = Low::new(900.0);
    let mut ring = Band::new(310.0, 12.0);
    (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let w = noise.next();
            let grit = lp.run(w) * 1.8 * (-t * 10.0).exp();
            let thump = (TAU * 62.0 * t + 2.0 * (-t * 30.0).exp()).sin() * (-t * 12.0).exp();
            let metal = ring.run(w) * 3.0 * (-t * 6.0).exp();
            (grit + thump * 0.9 + metal * 0.5).clamp(-1.0, 1.0)
        })
        .collect()
}

// ---------------------------------------------------------------- systems

pub fn setup(mut commands: Commands, mut synths: ResMut<Assets<CarSynth>>, mut sources: ResMut<Assets<AudioSource>>) {
    let params = Arc::new(Params::default());
    Params::set(&params.rpm, IDLE);
    commands.spawn(AudioPlayer(synths.add(CarSynth { params: params.clone() })));
    commands.insert_resource(Link(params));
    commands.insert_resource(Crash(sources.add(wav(&crash()))));
    commands.insert_resource(Ignition {
        start: sources.add(wav(&start())),
        stop: sources.add(wav(&stop())),
    });
}

#[allow(clippy::too_many_arguments)]
pub fn update(mut commands: Commands, cars: Query<&Car>, link: Res<Link>, crash: Res<Crash>, ign: Res<Ignition>, muted: Res<crate::Muted>, settings: Option<Res<crate::settings::Settings>>, time: Res<Time>, mut last_crash: Local<f32>, mut was_on: Local<Option<bool>>) {
    let Ok(car) = cars.single() else { return };
    let p = &link.0;
    // Ring the one-shot start/stop as the engine flips on or off. Skip the first frame so the
    // initial state doesn't fire a sound.
    let on = car.engine_on;
    if let Some(prev) = *was_on {
        if on != prev && !muted.0 {
            let h = if on { ign.start.clone() } else { ign.stop.clone() };
            commands.spawn((AudioPlayer(h), PlaybackSettings::DESPAWN.with_volume(Volume::Linear(0.9))));
        }
    }
    *was_on = Some(on);
    Params::set(&p.rpm, car.rpm);
    Params::set(&p.throttle, car.throttle);
    Params::set(&p.speed, car.speed());
    // Sliding, or the hard-braking scrub the skid marks show.
    let squeal = settings.is_none_or(|s| s.squeal);
    Params::set(&p.slip, if squeal { car.slip.max((car.skid - 0.3).max(0.0) * 0.5) } else { 0.0 });
    Params::set(&p.volume, if muted.0 { 0.0 } else { 0.8 });
    Params::set(&p.crank, if car.crank > 0.0 { 1.0 } else { 0.0 });
    Params::set(&p.running, if car.engine_on { 1.0 } else { 0.0 });
    let now = time.elapsed_secs();
    // Scraping along a wall reports an impact every frame; only ring out a fresh hit.
    if car.impact > 3.0 && !muted.0 && now - *last_crash > 0.35 {
        *last_crash = now;
        commands.spawn((AudioPlayer(crash.0.clone()), PlaybackSettings::DESPAWN.with_volume(Volume::Linear((car.impact / 15.0).clamp(0.2, 1.0)))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the voice through idle, a full-throttle pull, a lift and a skid; it must stay
    /// finite and inside full scale. With GTI_SOUND_WAV set, writes it out to listen to.
    #[test]
    fn engine_sweep_is_clean() {
        let params = Arc::new(Params::default());
        Params::set(&params.volume, 0.8);
        Params::set(&params.running, 1.0);
        let mut v = Voice::new(params.clone());
        let mut out = Vec::new();
        let secs = 9.0;
        for i in 0..(RATE as f32 * secs) as usize {
            let t = i as f32 / RATE as f32;
            let (rpm, thr, slip) = match t {
                t if t < 2.0 => (IDLE, 0.0, 0.0),
                t if t < 6.0 => (IDLE + (REDLINE - 400.0 - IDLE) * ((t - 2.0) / 4.0), 1.0, 0.0),
                t if t < 7.5 => (REDLINE - 400.0 - (t - 6.0) * 2000.0, 0.0, 0.0),
                _ => (2500.0, 0.3, 0.6),
            };
            if i % 512 == 0 {
                Params::set(&params.rpm, rpm);
                Params::set(&params.throttle, thr);
                Params::set(&params.speed, t * 4.0);
                Params::set(&params.slip, slip);
            }
            out.push(v.sample());
        }
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        let rms = (out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32).sqrt();
        assert!(rms > 0.02 && rms < 0.6, "rms {rms}");
        if let Ok(path) = std::env::var("GTI_SOUND_WAV") {
            std::fs::write(path, &wav(&out).bytes[..]).unwrap();
        }
    }
}

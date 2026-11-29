//! Engine, tyre and crash sounds, synthesized at start-up.

use crate::car::{Car, IDLE};
use bevy::audio::{AudioSinkPlayback, AudioSource, Volume};
use bevy::prelude::*;
use std::f32::consts::TAU;
use std::sync::Arc;

const RATE: u32 = 44_100;
/// The engine loop is recorded at this rpm; playback speed scales it.
const BASE_RPM: f32 = 3000.0;

#[derive(Component)]
pub struct EngineSound;
#[derive(Component)]
pub struct TyreSound;
#[derive(Resource)]
pub struct Crash(Handle<AudioSource>);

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

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// A four-cylinder at 3000 rpm: firing pulses at 100 Hz with a rumble under them.
fn engine() -> Vec<f32> {
    let fire = BASE_RPM / 60.0 * 2.0;
    // Exactly 50 firing cycles, so the loop is seamless.
    let n = (RATE as f32 / fire * 50.0) as usize;
    let mut noise = Noise(12345);
    let mut lp = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let ph = (t * fire).fract();
            // Each firing: a sharp pulse that rings down.
            let pulse = (-ph * 7.0).exp() * (TAU * ph * 3.0).sin();
            let half = (TAU * fire * 0.5 * t).sin() * 0.35;
            let body = (TAU * fire * t).sin() * 0.5 + (TAU * fire * 2.0 * t).sin() * 0.25 + (TAU * fire * 3.0 * t).sin() * 0.12;
            lp += 0.25 * (noise.next() - lp);
            0.32 * (pulse * 0.8 + body + half + lp * 0.25)
        })
        .collect()
}

fn tyres() -> Vec<f32> {
    let n = RATE as usize;
    let mut noise = Noise(777);
    let (mut a, mut b) = (0.0f32, 0.0f32);
    (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let x = noise.next();
            a += 0.18 * (x - a);
            b += 0.05 * (a - b);
            let squeal = (TAU * 920.0 * t + 3.0 * (TAU * 7.0 * t).sin()).sin() * 0.25;
            (a - b) * 1.4 + squeal
        })
        .collect()
}

fn crash() -> Vec<f32> {
    let n = (RATE as f32 * 0.6) as usize;
    let mut noise = Noise(99);
    let mut lp = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            lp += 0.3 * (noise.next() - lp);
            let thump = (TAU * 70.0 * t).sin() * (-t * 14.0).exp();
            (lp * 1.6 * (-t * 9.0).exp() + thump * 0.9).clamp(-1.0, 1.0)
        })
        .collect()
}

pub fn setup(mut commands: Commands, mut sources: ResMut<Assets<AudioSource>>) {
    let e = sources.add(wav(&engine()));
    let t = sources.add(wav(&tyres()));
    commands.spawn((EngineSound, AudioPlayer(e), PlaybackSettings::LOOP.with_volume(Volume::Linear(0.0))));
    commands.spawn((TyreSound, AudioPlayer(t), PlaybackSettings::LOOP.with_volume(Volume::Linear(0.0))));
    commands.insert_resource(Crash(sources.add(wav(&crash()))));
}

pub fn update(
    mut commands: Commands,
    cars: Query<&Car>,
    crash: Res<Crash>,
    muted: Res<crate::Muted>,
    mut engine: Query<&mut AudioSink, (With<EngineSound>, Without<TyreSound>)>,
    mut tyre: Query<&mut AudioSink, (With<TyreSound>, Without<EngineSound>)>,
) {
    let Ok(car) = cars.single() else { return };
    let m = if muted.0 { 0.0 } else { 1.0 };
    if let Ok(mut s) = engine.single_mut() {
        s.set_speed((car.rpm / BASE_RPM).clamp(IDLE / BASE_RPM, 2.4));
        s.set_volume(Volume::Linear(m * (0.28 + 0.4 * car.throttle + 0.1 * car.rpm / 6000.0)));
    }
    if let Ok(mut s) = tyre.single_mut() {
        let k = (car.slip * 2.0).clamp(0.0, 1.0);
        s.set_volume(Volume::Linear(m * k * 0.55));
        s.set_speed(0.9 + 0.2 * k);
    }
    if car.impact > 3.0 && !muted.0 {
        commands.spawn((AudioPlayer(crash.0.clone()), PlaybackSettings::DESPAWN.with_volume(Volume::Linear((car.impact / 15.0).clamp(0.2, 1.0)))));
    }
}

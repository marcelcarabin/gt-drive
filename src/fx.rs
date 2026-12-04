//! Ground effects: tyre skid marks under hard braking or the handbrake, and flame pops/bangs out
//! of the exhaust when the throttle snaps shut at revs.

use crate::car::{layer_road_top, Car};
use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

// Wheel and exhaust positions in the car's local frame, mirrored from the model.
const AXLE_F: f32 = 1.02;
const AXLE_R: f32 = -1.56;
const TRACK: f32 = 0.77;
// The tips of the GTI pipes on the shown model (assets/local tools/gti.py: from x -2.13, 0.14 m
// long, centre 0.245 m up). The flames start here and burn backwards out of the pipe, not inside it.
const EXHAUST_X: f32 = -2.27;
const EXHAUST_Y: f32 = 0.245;
/// Side length of the flame quad mesh.
const FLAME_QUAD: f32 = 0.34;
const EXHAUST_Z: [f32; 2] = [-0.56, 0.56];

/// A single dark tyre mark on the road; fades out over its life.
#[derive(Component)]
struct SkidMark {
    life: f32,
    alpha0: f32,
    /// Index into FxAssets::skid_mats of the material shown now.
    level: usize,
}

/// Skid marks share a few materials of stepped darkness and fade by swapping between them, so
/// a long drift does not make a material (and a draw batch) per patch.
const SKID_LEVELS: usize = 10;
/// Mesh length of one patch; each is stretched to its segment.
const SKID_LEN: f32 = 0.45;
const SKID_ALPHA_MAX: f32 = 0.75;

fn skid_level(alpha: f32) -> usize {
    ((alpha / SKID_ALPHA_MAX * SKID_LEVELS as f32).round() as usize).clamp(1, SKID_LEVELS) - 1
}

/// A short-lived flame flash at the exhaust tip.
#[derive(Component)]
struct Flame {
    life: f32,
    max: f32,
    size: f32,
    /// The pipe tip it burns from (car frame), so it stays at the tailpipe at speed.
    at: Vec3,
}

impl Flame {
    /// Car-frame centre for the current size: pushed back out of the pipe by most of its radius,
    /// so the flame burns behind the tip instead of half inside the bumper.
    fn centre(&self, s: f32) -> Vec3 {
        self.at - Vec3::X * (FLAME_QUAD * s * 0.4 + 0.01)
    }
}

/// Where a flame of size `s` sits in the world, turned to face the camera: a round puff that
/// reads the same from every side (crossed or fixed quads show as thin streaks edge-on).
fn flame_transform(f: &Flame, s: f32, car: &Car, cam: Option<Vec3>) -> Transform {
    let pos = body_frame(car).transform_point(f.centre(s));
    let to_cam = cam.map(|c| c - pos).filter(|d| d.length_squared() > 1e-4).map(Vec3::normalize).unwrap_or(Vec3::NEG_X);
    Transform::from_translation(pos).with_rotation(Quat::from_rotation_arc(Vec3::Y, to_cam)).with_scale(Vec3::splat(s))
}

/// The car body's frame in the world: heading, then the body's pitch and roll (as the model).
fn body_frame(car: &Car) -> Transform {
    Transform::from_translation(Vec3::new(car.pos.x, layer_road_top(), car.pos.y))
        .with_rotation(Quat::from_rotation_y(-car.heading) * Quat::from_rotation_z(car.pitch) * Quat::from_rotation_x(car.roll))
}

/// Shared meshes for the effects.
#[derive(Resource)]
struct FxAssets {
    skid: Handle<Mesh>,
    skid_mats: Vec<Handle<StandardMaterial>>,
    flame: Handle<Mesh>,
    flame_mat: Handle<StandardMaterial>,
}

/// Last point a mark was laid under each wheel (world x,z), or None when not skidding.
#[derive(Resource, Default)]
struct Trails([Option<Vec2>; 4]);

/// Throttle last frame plus a tiny RNG, to detect lift-off and time the overrun bangs.
#[derive(Resource)]
struct Lift {
    prev: f32,
    bang: f32,
    rng: u32,
}

impl Lift {
    /// xorshift in 0..1.
    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as f32 / u32::MAX as f32
    }
}

pub fn plugin(app: &mut App) {
    app.insert_resource(Trails::default())
        .insert_resource(Lift { prev: 0.0, bang: 0.0, rng: 0x9E37_79B9 })
        .add_systems(Startup, setup)
        .add_systems(Update, (skid_marks, exhaust_pops, fade));
}

fn setup(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    let tex = images.add(flame_texture());
    let flame_mat = mats.add(StandardMaterial {
        // The texture's radial alpha shapes a soft glow; emissive drives the colour and bloom.
        base_color: Color::srgba(0.0, 0.0, 0.0, 1.0),
        base_color_texture: Some(tex.clone()),
        emissive: LinearRgba::rgb(9.0, 3.2, 0.6),
        emissive_texture: Some(tex),
        alpha_mode: AlphaMode::Blend,
        double_sided: true,
        cull_mode: None,
        ..default()
    });
    commands.insert_resource(FxAssets {
        // A patch of tyre width, a touch longer than the spacing so marks join into a line.
        skid: meshes.add(Plane3d::default().mesh().size(SKID_LEN, 0.22)),
        skid_mats: (1..=SKID_LEVELS)
            .map(|i| {
                mats.add(StandardMaterial {
                    base_color: Color::srgba(0.02, 0.02, 0.02, SKID_ALPHA_MAX * i as f32 / SKID_LEVELS as f32),
                    unlit: true,
                    alpha_mode: AlphaMode::Blend,
                    ..default()
                })
            })
            .collect(),
        flame: meshes.add(Plane3d::default().mesh().size(FLAME_QUAD, FLAME_QUAD)),
        flame_mat,
    });
}

/// A soft round flame puff: hot core fading to transparent at the edges, so the quad reads as
/// a glow and not a square.
fn flame_texture() -> Image {
    let (w, h) = (48usize, 48usize);
    let mut data = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
            let d = (u * u + v * v).sqrt();
            let core = (1.0 - d).clamp(0.0, 1.0);
            // Soft edge, hot centre.
            let a = core.powf(1.8);
            let r = 255.0;
            let g = (90.0 + 165.0 * core) as u8;
            let b = (15.0 + 70.0 * core * core) as u8;
            data.extend([r as u8, g, b, (a * 255.0) as u8]);
        }
    }
    let mut img = Image::new(Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    img
}

/// Lay dark patches under each wheel while the tyres slide or lock.
fn skid_marks(
    car_q: Query<&Car>,
    fx: Res<FxAssets>,
    mut trails: ResMut<Trails>,
    mut commands: Commands,
) {
    let Ok(car) = car_q.single() else { return };
    let rot = Quat::from_rotation_y(-car.heading);
    let base = Vec3::new(car.pos.x, layer_road_top() + 0.02, car.pos.y);
    let active = car.skid > 0.3 && car.vel.length() > 2.0;
    let wheels = [(AXLE_F, 1.0f32), (AXLE_F, -1.0), (AXLE_R, 1.0), (AXLE_R, -1.0)];
    for (i, (ax, side)) in wheels.iter().enumerate() {
        let wp = base + rot * Vec3::new(*ax, 0.0, side * TRACK);
        let here = Vec2::new(wp.x, wp.z);
        if !active {
            trails.0[i] = None;
            continue;
        }
        let lay = match trails.0[i] {
            Some(prev) => (here - prev).length() > 0.2,
            None => true,
        };
        if lay {
            // From the last patch to here (or a short patch along the car for the first one),
            // stretched to cover the gap so marks stay a line at any speed.
            let (from, dir) = match trails.0[i] {
                Some(prev) => (prev, here - prev),
                None => (here, car.forward() * 0.2),
            };
            let len = dir.length().max(0.2);
            let yaw = -dir.y.atan2(dir.x);
            let mid = (from + here) * 0.5;
            let dark = (car.skid - 0.3).clamp(0.0, 0.6) / 0.6;
            let alpha0 = 0.35 + 0.4 * dark;
            let level = skid_level(alpha0);
            commands.spawn((
                SkidMark { life: 7.0, alpha0, level },
                Mesh3d(fx.skid.clone()),
                MeshMaterial3d(fx.skid_mats[level].clone()),
                NotShadowCaster,
                NotShadowReceiver,
                Transform::from_xyz(mid.x, wp.y, mid.y).with_rotation(Quat::from_rotation_y(yaw)).with_scale(Vec3::new((len + 0.25) / SKID_LEN, 1.0, 1.0)),
            ));
            trails.0[i] = Some(here);
        }
    }
}

/// Flame out of the exhaust when the throttle snaps shut at revs, and random bangs on a
/// sustained overrun.
fn exhaust_pops(car_q: Query<&Car>, cam_q: Query<&Transform, With<Camera3d>>, fx: Res<FxAssets>, mut lift: ResMut<Lift>, time: Res<Time>, link: Option<Res<crate::sound::Link>>, mut commands: Commands) {
    let Ok(car) = car_q.single() else { return };
    let cam = cam_q.single().ok().map(|c| c.translation);
    // The raw pedal: the eased throttle never drops fast enough to read as a snap lift.
    let dropped = lift.prev - car.pedal;
    lift.prev = car.pedal;

    let fire = |big: f32, commands: &mut Commands| {
        // Every flame is heard as a crackle from the exhaust.
        if let Some(link) = &link {
            link.pop(big);
        }
        for z in EXHAUST_Z {
            let f = Flame { life: 0.2, max: 0.2, size: big * 1.5, at: Vec3::new(EXHAUST_X, EXHAUST_Y, z) };
            let t = flame_transform(&f, 0.05, car, cam);
            commands.spawn((f, Mesh3d(fx.flame.clone()), MeshMaterial3d(fx.flame_mat.clone()), NotShadowCaster, NotShadowReceiver, t));
        }
    };

    // A clear lift off a decent throttle while the engine is spinning hard: one bang.
    if car.engine_on && dropped > 0.4 && car.rpm > 3200.0 {
        fire(1.0, &mut commands);
        lift.bang = 0.35 + 0.3 * lift.rand();
    }
    // Sustained high-rev overrun (coasting off throttle at speed): the odd pop, not a stream.
    if car.engine_on && car.pedal < 0.05 && car.rpm > 4200.0 && car.vel.length() > 9.0 {
        lift.bang -= time.delta_secs();
        if lift.bang <= 0.0 {
            fire(0.55 + 0.5 * lift.rand(), &mut commands);
            lift.bang = 0.25 + 0.5 * lift.rand();
        }
    }
}

/// Fade skid marks over their life and pulse-then-kill the flames.
fn fade(
    time: Res<Time>,
    mut commands: Commands,
    fx: Res<FxAssets>,
    car_q: Query<&Car>,
    mut marks: Query<(Entity, &mut SkidMark, &mut MeshMaterial3d<StandardMaterial>)>,
    mut flames: Query<(Entity, &mut Flame, &mut Transform), Without<Camera3d>>,
    cam_q: Query<&Transform, (With<Camera3d>, Without<Flame>)>,
) {
    let dt = time.delta_secs();
    for (e, mut m, mut mat) in &mut marks {
        m.life -= dt;
        if m.life <= 0.0 {
            commands.entity(e).despawn();
        } else if m.life < 1.5 {
            let level = skid_level(m.alpha0 * (m.life / 1.5));
            if level != m.level {
                m.level = level;
                mat.0 = fx.skid_mats[level].clone();
            }
        }
    }
    let car = car_q.single().ok();
    for (e, mut f, mut t) in &mut flames {
        f.life -= dt;
        if f.life <= 0.0 {
            commands.entity(e).despawn();
        } else {
            // Flare up fast then shrink.
            let k = (f.life / f.max).clamp(0.0, 1.0);
            let s = (f.size * (0.5 + 0.9 * k) * (1.3 - k)).max(0.05);
            // Ride with the car, its body pitch and roll included, facing the camera.
            if let Some(car) = car {
                *t = flame_transform(&f, s, car, cam_q.single().ok().map(|c| c.translation));
            }
        }
    }
}

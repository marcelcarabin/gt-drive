//! Day and night. Press L to bring on the night: the sun sinks to moonlight, the sky and fog
//! go dark, and the car's headlights light the road. Eases between the two over a moment.

use crate::car::Car;
use crate::Sky;
use bevy::camera::Exposure;
use bevy::light::{DirectionalLight, SpotLight};
use bevy::pbr::DistanceFog;
use bevy::prelude::*;

/// Daytime values, mirrored from main's lighting so night can blend away from them.
const SUN_LUX: f32 = 26_000.0;
const AMBIENT_DAY: f32 = 1000.0;
const HORIZON: Color = Color::srgb(0.80, 0.82, 0.84);
const NIGHT_SKY: Color = Color::srgb(0.02, 0.03, 0.07);

/// 0 is full day, 1 is full night; `target` is where L is taking it.
#[derive(Resource, Default)]
struct Night {
    now: f32,
    target: f32,
}

#[derive(Component)]
struct Headlight;

pub fn plugin(app: &mut App) {
    app.init_resource::<Night>().add_systems(Update, (toggle, apply).chain());
}

/// Bolt two headlights onto the front of the car. Off until night falls.
pub fn setup(mut commands: Commands, car: Query<Entity, With<Car>>) {
    // Self-check: GTI_NIGHT starts at night so a screenshot can show it.
    if std::env::var("GTI_NIGHT").is_ok() {
        commands.insert_resource(Night { now: 1.0, target: 1.0 });
    }
    let Ok(car) = car.single() else { return };
    // WebGL2 has no storage buffers, so a single spot light forces Bevy's clustered-light
    // uniform path, which overflows its binding and quits rendering. Skip the headlights on
    // the web build: night still dims the sky, just without the beams.
    #[cfg(target_arch = "wasm32")]
    {
        let _ = car;
    }
    #[cfg(not(target_arch = "wasm32"))]
    commands.entity(car).with_children(|c| {
        for z in [0.62f32, -0.62] {
            c.spawn((
                Headlight,
                SpotLight {
                    intensity: 0.0,
                    color: Color::srgb(1.0, 0.95, 0.85),
                    range: 70.0,
                    radius: 0.05,
                    inner_angle: 0.22,
                    outer_angle: 0.5,
                    ..default()
                },
                // At the front (local +x), shining forward and a little down.
                Transform::from_xyz(1.95, 0.62, z).looking_at(Vec3::new(14.0, -3.0, z), Vec3::Y),
                Visibility::default(),
            ));
        }
    });
}

fn toggle(keys: Res<ButtonInput<KeyCode>>, mut night: ResMut<Night>) {
    if keys.just_pressed(KeyCode::KeyL) {
        night.target = if night.target > 0.5 { 0.0 } else { 1.0 };
    }
}

#[allow(clippy::too_many_arguments)]
fn apply(
    time: Res<Time>,
    mut night: ResMut<Night>,
    mut clear: ResMut<ClearColor>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut sun: Query<(&mut DirectionalLight, &mut Transform), Without<Headlight>>,
    mut heads: Query<&mut SpotLight, With<Headlight>>,
    mut exposure: Query<&mut Exposure>,
    mut fog: Query<&mut DistanceFog>,
    sky: Query<&MeshMaterial3d<StandardMaterial>, With<Sky>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    weather: Option<Res<crate::weather::Weather>>,
    mut last: Local<(f32, u32, f32)>,
) {
    let dt = time.delta_secs().clamp(0.001, 0.05);
    night.now += (night.target - night.now) * (dt * 1.5).min(1.0);
    let n = night.now;
    // Rain: 0 dry, 1 full. Overcast greys the sky and fog and takes most of the sun.
    let r = weather.map_or(0.0, |w| w.now);
    // Once the blend has settled nothing below changes; skip so lights, fog and the sky material
    // are not marked changed (and re-extracted / re-prepared) every frame. Run the first frames
    // unconditionally so late-spawned entities still get their values.
    if last.1 >= 10 && last.0 == n && last.2 == r {
        return;
    }
    last.1 = last.1.saturating_add(1);
    last.0 = n;
    last.2 = r;
    // Towards a flat grey (darker at night) by the rain.
    let overcast = |c: Color, k: f32| {
        let grey = LinearRgba::from(Color::srgb(0.50, 0.53, 0.58)) * (1.0 - 0.85 * n);
        let c = c.to_linear();
        Color::from(c * (1.0 - k * r) + grey * (k * r))
    };
    let lerp = |a: Color, b: Color| {
        let (a, b) = (a.to_linear(), b.to_linear());
        Color::from(a * (1.0 - n) + b * n)
    };

    clear.0 = overcast(lerp(HORIZON, NIGHT_SKY), 0.85);
    ambient.brightness = AMBIENT_DAY * (1.0 - n) + 11.0 * n;
    ambient.color = lerp(Color::srgb(0.82, 0.88, 1.0), Color::srgb(0.28, 0.36, 0.60));
    // Open the lens at night so the moonlit scene stays readable and the headlights pop.
    if let Ok(mut e) = exposure.single_mut() {
        e.ev100 = 12.7 * (1.0 - n) + 11.7 * n;
    }

    if let Ok((mut light, mut tf)) = sun.single_mut() {
        light.illuminance = (SUN_LUX * (1.0 - n) + 110.0 * n) * (1.0 - 0.7 * r);
        light.color = lerp(Color::srgb(1.0, 0.90, 0.74), Color::srgb(0.55, 0.65, 0.95));
        // Drop the sun below and swing it to a moon overhead-ish as night comes on.
        let day = Vec3::new(-0.68, 0.50, 0.53);
        let moon = Vec3::new(0.35, 0.80, -0.25);
        let dir = (day * (1.0 - n) + moon * n).normalize();
        *tf = Transform::from_translation(dir).looking_at(Vec3::ZERO, Vec3::Y);
    }
    for mut h in &mut heads {
        h.intensity = 26_000_000.0 * (n - 0.15).max(0.0);
    }
    if let Ok(mut f) = fog.single_mut() {
        f.color = overcast(lerp(HORIZON, Color::srgb(0.03, 0.04, 0.09)), 0.85);
    }
    if let Ok(m) = sky.single() {
        if let Some(mut mat) = mats.get_mut(&m.0) {
            // The sky dome's texture is tinted by this: grey it down under rain cloud.
            mat.base_color = overcast(lerp(Color::WHITE, Color::srgb(0.10, 0.13, 0.22)), 0.6);
        }
    }
}

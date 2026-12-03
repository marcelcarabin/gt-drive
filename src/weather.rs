//! Weather. Press J to bring on the rain: the sky and fog darken, a cold overlay washes the
//! screen, and streaks fall around the camera. Eases between dry and wet over a moment.

use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;

/// 0 is dry, 1 is full rain; `target` is where J is taking it.
#[derive(Resource, Default)]
pub struct Weather {
    /// Read by daynight.rs, which greys the sky and dims the sun as the rain comes.
    pub now: f32,
    target: f32,
    spawned: bool,
}

#[derive(Component)]
struct RainDrop {
    /// Fall speed, metres per second; varied so the sheet looks deep.
    fall: f32,
}

#[derive(Resource)]
struct RainMat(Handle<StandardMaterial>);

/// A dark-blue full-screen veil whose opacity rises with the rain.
#[derive(Component)]
struct RainVeil;

const DROPS: usize = 420;
const BOX: f32 = 26.0; // half-width of the column of rain around the camera
const TOP: f32 = 18.0; // how high above the camera drops respawn

pub fn plugin(app: &mut App) {
    app.init_resource::<Weather>()
        .add_systems(Startup, setup)
        .add_systems(Update, (toggle, apply));
}

fn setup(mut commands: Commands, mut mats: ResMut<Assets<StandardMaterial>>) {
    // Self-check: GTI_RAIN starts wet so a screenshot can show it.
    if std::env::var("GTI_RAIN").is_ok() {
        commands.insert_resource(Weather { now: 1.0, target: 1.0, spawned: false });
    }
    let mat = mats.add(StandardMaterial {
        base_color: Color::srgba(0.72, 0.78, 0.86, 0.5),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    commands.insert_resource(RainMat(mat));

    // A thin dark veil over everything, hidden until the rain comes.
    commands.spawn((
        RainVeil,
        Node { position_type: PositionType::Absolute, left: Val::Px(0.0), top: Val::Px(0.0), width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() },
        BackgroundColor(Color::srgba(0.05, 0.07, 0.11, 0.0)),
        GlobalZIndex(5),
        Visibility::Hidden,
    ));
}

fn toggle(keys: Res<ButtonInput<KeyCode>>, mut w: ResMut<Weather>) {
    if keys.just_pressed(KeyCode::KeyJ) {
        w.target = if w.target > 0.5 { 0.0 } else { 1.0 };
    }
}

#[allow(clippy::too_many_arguments)]
fn apply(
    time: Res<Time>,
    mut commands: Commands,
    mut w: ResMut<Weather>,
    rain_mat: Res<RainMat>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    cam: Query<&Transform, (With<Camera3d>, Without<RainDrop>)>,
    mut drops: Query<(&RainDrop, &mut Transform, &mut Visibility), (Without<Camera3d>, Without<RainVeil>)>,
    mut veil: Query<(&mut BackgroundColor, &mut Visibility), With<RainVeil>>,
    mut last: Local<(f32, u32)>,
) {
    let dt = time.delta_secs().clamp(0.001, 0.05);
    w.now += (w.target - w.now) * (dt * 1.5).min(1.0);
    let n = w.now;

    let cam_pos = cam.single().map(|t| t.translation).unwrap_or(Vec3::ZERO);

    // Spawn the sheet once, lazily, as a column around the camera's current spot.
    if !w.spawned {
        w.spawned = true;
        let mesh = meshes.add(Plane3d::new(Vec3::Z, Vec2::new(0.03, 0.55)).mesh().build());
        let mut seed = 12345u32;
        let mut rng = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / 16_777_216.0
        };
        for _ in 0..DROPS {
            let x = cam_pos.x + (rng() - 0.5) * 2.0 * BOX;
            let y = cam_pos.y + rng() * (TOP + 20.0) - 2.0;
            let z = cam_pos.z + (rng() - 0.5) * 2.0 * BOX;
            commands.spawn((
                RainDrop { fall: 24.0 + rng() * 14.0 },
                Mesh3d(mesh.clone()),
                MeshMaterial3d(rain_mat.0.clone()),
                NotShadowCaster,
                NotShadowReceiver,
                Visibility::Hidden,
                Transform::from_xyz(x, y, z).with_rotation(Quat::from_rotation_x(0.18)),
            ));
        }
    }

    // Dry and already hidden: nothing to move, recolour or show (skips ~all rain work every frame).
    if n <= 0.02 && last.0 <= 0.02 && last.1 >= 3 {
        return;
    }
    last.1 = last.1.saturating_add(1);
    last.0 = n;

    // Drop opacity tracks the rain; fully hidden when dry so nothing renders.
    let rain_col = Color::srgba(0.80, 0.85, 0.92, 0.7 * n);
    if mats.get(&rain_mat.0).is_some_and(|m| m.base_color != rain_col) {
        if let Some(mut m) = mats.get_mut(&rain_mat.0) {
            m.base_color = rain_col;
        }
    }
    let show = if n > 0.02 { Visibility::Inherited } else { Visibility::Hidden };

    for (drop, mut t, mut v) in &mut drops {
        t.translation.y -= drop.fall * dt;
        // Recycle back to the top of the column once it falls past the camera's feet,
        // and keep the whole column centred on the camera so rain is always around you.
        if t.translation.y < cam_pos.y - 6.0 {
            t.translation.y += TOP + 20.0;
        }
        let dx = t.translation.x - cam_pos.x;
        let dz = t.translation.z - cam_pos.z;
        if dx.abs() > BOX {
            t.translation.x -= dx.signum() * 2.0 * BOX;
        }
        if dz.abs() > BOX {
            t.translation.z -= dz.signum() * 2.0 * BOX;
        }
        // Billboard the streak to face the camera (quad normal is +Z), with a slight slant.
        let to = cam_pos - t.translation;
        let yaw = to.x.atan2(to.z);
        t.rotation = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(0.12);
        *v = show;
    }

    // Bring up the cold veil for the storm's gloom (daynight.rs greys the sky, fog and sun).
    if let Ok((mut bg, mut vis)) = veil.single_mut() {
        bg.0 = Color::srgba(0.05, 0.07, 0.11, 0.20 * n);
        *vis = show;
    }
}

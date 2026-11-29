//! GTI Drive: cruise a black Golf 6 GTI through Timișoara and Moșnița Veche.
//! Map data © OpenStreetMap contributors (ODbL).

mod car;
mod map;
mod sound;
mod world;

use bevy::asset::RenderAssetUsages;
use bevy::camera::Exposure;
use bevy::light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, NotShadowCaster};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use bevy::window::{MonitorSelection, WindowMode, WindowResolution};
use car::{Car, Controls};
use map::Map;

#[derive(Resource)]
pub struct MapRes(pub Map);

#[derive(Resource, Default)]
pub struct Muted(pub bool);

#[derive(Resource)]
struct Ui {
    font: Handle<Font>,
    map_image: Handle<Image>,
    map_size: Vec2,
    show_map: bool,
    show_help: bool,
    /// The help shows by itself for the first seconds, until H takes over.
    help_auto: bool,
    camera: usize,
    spots: Vec<(String, Vec2, Vec2)>,
    frame: u32,
}

/// Metres per pixel of the map picture.
const MAP_SCALE: f32 = 6.0;
/// The map picture's top-left corner in world metres.
const MAP_ORIGIN: Vec2 = Vec2::new(-10_600.0, -6_700.0);
const MAP_PX: UVec2 = UVec2::new(3540, 2240);

// Light: a clear late afternoon.
/// Flat sky light, cd/m². Turn this down if something else (an environment map on the camera) starts lighting the shade.
const AMBIENT_BRIGHTNESS: f32 = 2900.0;
const SUN_LUX: f32 = 26_000.0;
const EXPOSURE_EV100: f32 = 12.7;
/// Towards the sun: west-south-west, about 30 degrees up.
const SUN_DIR: Vec3 = Vec3::new(-0.68, 0.50, 0.53);
/// The sky at the horizon. The fog is the same colour, so far streets melt into the sky.
const HORIZON: Color = Color::srgb(0.80, 0.82, 0.84);
const FOG_START: f32 = 350.0;
const FOG_END: f32 = 3800.0;

fn main() {
    let shot = std::env::var("GTI_SHOT").ok();
    App::new()
        .insert_resource(ClearColor(HORIZON))
        .insert_resource(GlobalAmbientLight { color: Color::srgb(0.82, 0.88, 1.0), brightness: AMBIENT_BRIGHTNESS, affects_lightmapped_meshes: true })
        .insert_resource(DirectionalLightShadowMap { size: 4096 })
        .insert_resource(Muted(shot.is_some()))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "GTI Drive — Timișoara".into(),
                resolution: WindowResolution::new(1600, 1000),
                ..default()
            }),
            ..default()
        }))
        .add_systems(Startup, (load_map, (world::build, setup, sound::setup)).chain())
        .add_systems(Update, (drive, car::update_model, follow_camera, sky_follow, hud, minimap, big_map, keys, sound::update, shots).chain())
        .run();
}

fn load_map(mut commands: Commands) {
    let bytes = std::fs::read(asset_path("map.bin")).expect("assets/map.bin: run tools/osm2map.py first");
    commands.insert_resource(MapRes(Map::load(&bytes)));
}

/// Next to the binary inside the .app, else the source tree's assets/.
fn asset_path(name: &str) -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("../Resources").join(name);
            if p.exists() {
                return p;
            }
        }
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(name)
}

const LANDMARKS: [(&str, f64, f64); 12] = [
    ("Moșnița Veche", 45.7345, 21.3303),
    ("Piața Victoriei", 45.7537, 21.2253),
    ("Piața Unirii", 45.7577, 21.2291),
    ("Iulius Town", 45.7664, 21.2276),
    ("Gara de Nord", 45.7503, 21.2083),
    ("Calea Buziașului", 45.7330, 21.2700),
    ("Moșnița Nouă", 45.7188, 21.3259),
    ("Ghiroda", 45.7682, 21.3017),
    ("Dumbrăvița", 45.8019, 21.2479),
    ("Parcul Rozelor", 45.7514, 21.2320),
    ("Serena", 45.7294, 21.3214),
    ("Calea Șagului", 45.7294, 21.2108),
];

fn home_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&home).join("Library/Application Support/GTI Drive/home.txt")
}

/// The saved start: "x z dx dz" in map metres.
fn load_home() -> Option<(Vec2, Vec2)> {
    let text = std::fs::read_to_string(home_path()).ok()?;
    let v: Vec<f32> = text.split_whitespace().filter_map(|t| t.parse().ok()).collect();
    (v.len() == 4).then(|| (Vec2::new(v[0], v[1]), Vec2::new(v[2], v[3])))
}

fn save_home(p: Vec2, d: Vec2) {
    let path = home_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, format!("{} {} {} {}\n", p.x, p.y, d.x, d.y));
}

fn proj(lat: f64, lon: f64) -> Vec2 {
    let (lat0, lon0) = (45.75f64, 21.265f64);
    let kx = lat0.to_radians().cos() * 111_320.0;
    Vec2::new(((lon - lon0) * kx) as f32, (-(lat - lat0) * 110_540.0) as f32)
}

fn setup(mut commands: Commands, map: Res<MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>, mut fonts: ResMut<Assets<Font>>) {
    let map = &map.0;
    // Spots on real roads.
    let spots: Vec<(String, Vec2, Vec2)> = LANDMARKS
        .iter()
        .filter_map(|(name, lat, lon)| {
            let p = proj(*lat, *lon);
            map.nearest_road(p, 500.0).map(|(q, d, _)| (name.to_string(), q, d))
        })
        .collect();
    // Home (0.0, 0.0): up the lane north of the
    // main street. The car starts there facing Strada Mare; G saves a different spot.
    let home = load_home().or_else(|| {
        let pin = proj(0.0, 0.0);
        let street = map
            .roads
            .iter()
            .filter(|r| r.name == "Strada Mare" && r.kind.drivable())
            .flat_map(|r| r.pts.windows(2).map(|s| map::closest_on_segment(pin, s[0], s[1])))
            .min_by(|a, b| a.distance(pin).total_cmp(&b.distance(pin)))?;
        Some((pin, (street - pin).normalize_or_zero()))
    });
    let mut spots = spots;
    if let Some((p, d)) = home {
        spots.insert(0, ("Acasă: Strada Mare".to_string(), p, d));
    }
    let start = std::env::var("GTI_AT").ok().and_then(|n| spots.iter().find(|s| s.0.to_lowercase().contains(&n.to_lowercase())).cloned()).unwrap_or_else(|| spots[0].clone());
    let heading = start.2.y.atan2(start.2.x);
    let mut c = Car::new(start.1, heading);
    if std::env::var("GTI_MANUAL").is_ok() {
        c.automatic = false;
    }
    car::spawn(&mut commands, &mut meshes, &mut mats, c);

    commands.spawn((
        DirectionalLight { illuminance: SUN_LUX, shadow_maps_enabled: true, color: Color::srgb(1.0, 0.90, 0.74), ..default() },
        Transform::from_translation(SUN_DIR).looking_at(Vec3::ZERO, Vec3::Y),
        // The first cascade just covers the car and the road round it, so its shadow is crisp.
        CascadeShadowConfigBuilder { num_cascades: 4, first_cascade_far_bound: 16.0, maximum_distance: 450.0, ..default() }.build(),
    ));
    commands.spawn((
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection { fov: 62f32.to_radians(), near: 0.3, far: 8000.0, ..default() }),
        Exposure { ev100: EXPOSURE_EV100 },
        DistanceFog {
            color: HORIZON,
            directional_light_color: Color::srgba(1.0, 0.84, 0.60, 0.45),
            directional_light_exponent: 16.0,
            falloff: FogFalloff::Linear { start: FOG_START, end: FOG_END },
        },
        Transform::from_xyz(start.1.x - 8.0, 3.0, start.1.y).looking_at(Vec3::new(start.1.x, 1.0, start.1.y), Vec3::Y),
    ));
    sky(&mut commands, &mut meshes, &mut mats);

    // HUD.
    let font = fonts.add(Font::from_bytes(include_bytes!("../assets/AlegreyaSans-Medium.ttf").to_vec()));
    let map_image = images.add(map_picture(map));
    commands.insert_resource(Ui { font: font.clone(), map_image: map_image.clone(), map_size: MAP_PX.as_vec2(), show_map: false, show_help: true, help_auto: true, camera: 0, spots, frame: 0 });
    let tf = |size: f32| TextFont { font: font.clone().into(), font_size: bevy::text::FontSize::Px(size), ..default() };
    let shadow = TextShadow { offset: Vec2::splat(1.5), color: Color::srgba(0.0, 0.0, 0.0, 0.7) };
    dial(&mut commands, &tf, shadow);
    // Street and district, top left.
    commands
        .spawn((StreetPanel, Node { position_type: PositionType::Absolute, top: Val::Px(18.0), left: Val::Px(24.0), flex_direction: FlexDirection::Column, padding: UiRect::axes(Val::Px(16.0), Val::Px(8.0)), border: UiRect::left(Val::Px(4.0)), border_radius: BorderRadius::all(Val::Px(8.0)), ..default() }, BackgroundColor(PANEL), BorderColor::all(GTI_RED)))
        .with_children(|p| {
            p.spawn((Street, Text::new(""), tf(30.0), TextColor(Color::WHITE), shadow));
            p.spawn((Area, Text::new(""), tf(19.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.75)), shadow));
        });
    commands.spawn((Help, Text::new(HELP), tf(18.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.92)), Node { position_type: PositionType::Absolute, bottom: Val::Px(24.0), left: Val::Px(24.0), padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)), border_radius: BorderRadius::all(Val::Px(8.0)), ..default() }, BackgroundColor(PANEL)));

    // Minimap: a window onto the big map picture, north up.
    let arrow = images.add(arrow_image());
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(24.0),
                top: Val::Px(20.0),
                width: Val::Px(MINI),
                height: Val::Px(MINI),
                overflow: Overflow::clip(),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(14.0)),
                ..default()
            },
            BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.7)),
            BackgroundColor(Color::srgb(0.4, 0.45, 0.3)),
        ))
        .with_children(|m| {
            m.spawn((MiniImage, ImageNode::new(map_image.clone()), Node { position_type: PositionType::Absolute, width: Val::Px(MAP_PX.x as f32 * MINI_ZOOM), height: Val::Px(MAP_PX.y as f32 * MINI_ZOOM), ..default() }));
            m.spawn((MiniArrow, ImageNode::new(arrow.clone()), Node { position_type: PositionType::Absolute, left: Val::Px(MINI / 2.0 - 12.0), top: Val::Px(MINI / 2.0 - 12.0), width: Val::Px(24.0), height: Val::Px(24.0), ..default() }, UiTransform::default()));
        });

    // The big map (M): hidden until asked for.
    commands
        .spawn((BigMap, Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.88)), Visibility::Hidden, GlobalZIndex(10)))
        .with_children(|b| {
            b.spawn((BigImage, ImageNode::new(map_image), Node { position_type: PositionType::Absolute, ..default() }));
            b.spawn((BigArrow, ImageNode::new(arrow), Node { position_type: PositionType::Absolute, width: Val::Px(26.0), height: Val::Px(26.0), ..default() }, UiTransform::default()));
            b.spawn((BigLabel, Text::new(""), tf(22.0), TextColor(Color::WHITE), shadow, Node { position_type: PositionType::Absolute, left: Val::Px(30.0), top: Val::Px(24.0), ..default() }));
        });
}

const MINI: f32 = 260.0;
const MINI_ZOOM: f32 = 1.4;
const HELP: &str = "W/S gas, brake · A/D steer · Space handbrake · C camera · M map · H help\nT manual (Q/E shift) · R back on road · 0 home · G set home · 1-9 places · N mute · F full screen";
/// How long the help stays up at the start, seconds.
const HELP_SECONDS: f32 = 8.0;

const PANEL: Color = Color::srgba(0.03, 0.04, 0.06, 0.55);
const GTI_RED: Color = Color::srgb(0.86, 0.07, 0.10);
const DIAL: f32 = 250.0;
/// The rev counter: this many bars round three quarters of a circle, up to `DIAL_RPM`.
const TICKS: usize = 42;
const DIAL_RPM: f32 = 7000.0;

/// Where `rpm` sits on the dial, radians clockwise from three o'clock.
fn dial_angle(rpm: f32) -> f32 {
    (135.0 + 270.0 * rpm / DIAL_RPM).to_radians()
}

/// The instrument, bottom right: rev bars and numbers round a digital speed, the gear below.
fn dial(commands: &mut Commands, tf: &impl Fn(f32) -> TextFont, shadow: TextShadow) {
    let centred = |left: f32, top: f32, w: f32, h: f32| Node { position_type: PositionType::Absolute, left: Val::Px(left - w / 2.0), top: Val::Px(top - h / 2.0), width: Val::Px(w), height: Val::Px(h), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() };
    let half = DIAL / 2.0;
    commands
        .spawn((Node { position_type: PositionType::Absolute, right: Val::Px(24.0), bottom: Val::Px(20.0), width: Val::Px(DIAL), height: Val::Px(DIAL), border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::MAX, ..default() }, BackgroundColor(PANEL), BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.18))))
        .with_children(|d| {
            // Children sit inside the border.
            let c = half - 2.0;
            for i in 0..TICKS {
                let rpm = (i as f32 + 0.5) / TICKS as f32 * DIAL_RPM;
                let a = dial_angle(rpm);
                let at = Vec2::new(a.cos(), a.sin()) * (half - 17.0) + Vec2::splat(c);
                d.spawn((RpmTick(rpm), centred(at.x, at.y, 4.5, 17.0), UiTransform::from_rotation(Rot2::radians(a + std::f32::consts::FRAC_PI_2)), BackgroundColor(Color::NONE)));
            }
            for k in 0..=7 {
                let a = dial_angle(k as f32 * 1000.0);
                let at = Vec2::new(a.cos(), a.sin()) * (half - 40.0) + Vec2::splat(c);
                let colour = if k as f32 * 1000.0 >= car::REDLINE - 100.0 { GTI_RED } else { Color::srgba(1.0, 1.0, 1.0, 0.65) };
                d.spawn(centred(at.x, at.y, 24.0, 22.0)).with_children(|n| {
                    n.spawn((Text::new(k.to_string()), tf(16.0), TextColor(colour)));
                });
            }
            d.spawn(centred(c, c - 6.0, 150.0, 84.0)).with_children(|n| {
                n.spawn((Speed, Text::new("0"), tf(76.0), TextColor(Color::WHITE), shadow));
            });
            d.spawn(centred(c, c + 38.0, 80.0, 22.0)).with_children(|n| {
                n.spawn((Text::new("km/h"), tf(18.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.65))));
            });
            d.spawn((centred(c, DIAL - 40.0, 62.0, 36.0), BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.5)))).with_children(|n| {
                n.spawn((Gear, Text::new("D1"), tf(28.0), TextColor(Color::srgb(1.0, 0.82, 0.45))));
            });
        });
}

#[derive(Component)]
struct Speed;
#[derive(Component)]
struct Gear;
/// One bar of the rev counter and the revs at which it lights.
#[derive(Component)]
struct RpmTick(f32);
#[derive(Component)]
struct StreetPanel;
#[derive(Component)]
struct Street;
#[derive(Component)]
struct Area;
#[derive(Component)]
struct Help;
#[derive(Component)]
struct MiniImage;
#[derive(Component)]
struct MiniArrow;
#[derive(Component)]
struct BigMap;
#[derive(Component)]
struct BigImage;
#[derive(Component)]
struct BigArrow;
#[derive(Component)]
struct BigLabel;
#[derive(Component)]
struct Sky;

/// The sky dome: haze at the horizon through pale blue to a deeper zenith, warm round the sun.
fn sky(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>) {
    let (rings, segs) = (48, 96);
    let r = 6000.0;
    let mut pos = Vec::new();
    let mut col = Vec::new();
    let mut idx = Vec::new();
    let horizon = HORIZON.to_linear();
    let middle = Color::srgb(0.55, 0.70, 0.87).to_linear();
    let zenith = Color::srgb(0.25, 0.44, 0.73).to_linear();
    let glow = Color::srgb(1.0, 0.83, 0.58).to_linear();
    let sun = SUN_DIR.normalize();
    for i in 0..=rings {
        let el = -0.15 + (i as f32 / rings as f32) * (std::f32::consts::FRAC_PI_2 + 0.15);
        for j in 0..=segs {
            let az = j as f32 / segs as f32 * std::f32::consts::TAU;
            let dir = Vec3::new(el.cos() * az.cos(), el.sin(), el.cos() * az.sin());
            pos.push((dir * r).to_array());
            let h = el.max(0.0) / std::f32::consts::FRAC_PI_2;
            let mut c = if h < 0.22 { horizon.mix(&middle, (h / 0.22).powf(0.8)) } else { middle.mix(&zenith, ((h - 0.22) / 0.78).powf(0.7)) };
            let near = dir.dot(sun).max(0.0);
            c = c.mix(&glow, (near.powi(6) * 0.35 + near.powi(60) * 0.55).min(1.0));
            col.push([c.red, c.green, c.blue, 1.0]);
        }
    }
    for i in 0..rings {
        for j in 0..segs {
            let a = i * (segs + 1) + j;
            let b = a + segs + 1;
            idx.extend_from_slice(&[a as u32, (a + 1) as u32, b as u32, (a + 1) as u32, (b + 1) as u32, b as u32]);
        }
    }
    let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    m.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    m.insert_indices(Indices::U32(idx));
    let mat = mats.add(StandardMaterial { base_color: Color::WHITE, unlit: true, fog_enabled: false, cull_mode: None, ..default() });
    commands.spawn((Sky, Mesh3d(meshes.add(m)), MeshMaterial3d(mat), NotShadowCaster, Transform::default()));
}

fn sky_follow(cam: Query<&Transform, (With<Camera3d>, Without<Sky>)>, mut sky: Query<&mut Transform, With<Sky>>) {
    if let (Ok(c), Ok(mut s)) = (cam.single(), sky.single_mut()) {
        s.translation = Vec3::new(c.translation.x, 0.0, c.translation.z);
    }
}

fn controls(keys: &ButtonInput<KeyCode>) -> Controls {
    let down = |k: &[KeyCode]| k.iter().any(|k| keys.pressed(*k));
    let mut c = Controls {
        throttle: if down(&[KeyCode::KeyW, KeyCode::ArrowUp]) { 1.0 } else { 0.0 },
        brake: if down(&[KeyCode::KeyS, KeyCode::ArrowDown]) { 1.0 } else { 0.0 },
        steer: 0.0,
        handbrake: down(&[KeyCode::Space]),
        shift_up: keys.just_pressed(KeyCode::KeyE),
        shift_down: keys.just_pressed(KeyCode::KeyQ),
    };
    if down(&[KeyCode::KeyA, KeyCode::ArrowLeft]) {
        c.steer -= 1.0;
    }
    if down(&[KeyCode::KeyD, KeyCode::ArrowRight]) {
        c.steer += 1.0;
    }
    if std::env::var("GTI_CRUISE").is_ok() {
        c.throttle = 0.6;
    }
    c
}

/// A scripted drive for testing: steps of "time:steer[:throttle[:brake[:handbrake]]]",
/// each held until the next one starts. Throttle is 0.6 when left out.
struct Script(Vec<(f32, Controls)>);

impl Script {
    fn parse(text: &str) -> Option<Script> {
        let steps = text
            .split(',')
            .map(|step| {
                let v: Vec<f32> = step.split(':').map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
                let get = |i: usize, or: f32| v.get(i).copied().unwrap_or(or);
                (v.len() >= 2).then(|| (v[0], Controls { steer: get(1, 0.0).clamp(-1.0, 1.0), throttle: get(2, 0.6), brake: get(3, 0.0), handbrake: get(4, 0.0) > 0.5, ..default() }))
            })
            .collect::<Option<Vec<_>>>()?;
        (!steps.is_empty()).then_some(Script(steps))
    }

    /// GTI_STEER=steps, or GTI_TEST=slalom | lock | handbrake.
    fn from_env() -> Option<Script> {
        if let Ok(text) = std::env::var("GTI_STEER") {
            let script = Script::parse(&text);
            if script.is_none() {
                warn!("GTI_STEER not understood: {text}");
            }
            return script;
        }
        let preset = match std::env::var("GTI_TEST").ok()?.as_str() {
            "slalom" => "0:0:1,3:-0.6,3.6:0.6,4.2:-0.6,4.8:0.6,5.4:-0.6,6:0.6,6.6:0",
            "lock" => "0:0:1,3:1:0.35",
            "handbrake" => "0:0:1,3:1:0:0:0,3.3:1:0:0:1,4.3:0:0.5",
            other => {
                warn!("unknown GTI_TEST: {other}");
                return None;
            }
        };
        Script::parse(preset)
    }

    fn at(&self, t: f32) -> Controls {
        self.0.iter().rev().find(|s| s.0 <= t).map(|s| s.1).unwrap_or_default()
    }
}

/// The running script and how far into it we are; prints a line of telemetry four times a second.
#[derive(Default)]
struct Scripted {
    script: Option<Option<Script>>,
    time: f32,
    printed: u32,
}

impl Scripted {
    fn controls(&mut self, dt: f32, car: &Car) -> Option<Controls> {
        let script = self.script.get_or_insert_with(Script::from_env).as_ref()?;
        // Wait for the first frames to settle, so the script starts on a steady clock.
        let c = script.at(self.time);
        self.time += dt;
        if (self.time * 4.0) as u32 > self.printed {
            self.printed = (self.time * 4.0) as u32;
            let drift = car.vel.dot(car.forward().perp()).atan2(car.speed().abs().max(0.5)).to_degrees();
            println!(
                "t={:5.2} steer={:+.2} wheel={:+.3} kmh={:6.1} gear={} rpm={:5.0} yaw={:+.2} drift={:+6.1} slip f/r={:+.1}/{:+.1} pos=({:.0},{:.0})",
                self.time, c.steer, car.steer, car.speed() * 3.6, car.gear, car.rpm, car.yaw_rate, drift, car.slip_front.to_degrees(), car.slip_rear.to_degrees(), car.pos.x, car.pos.y
            );
        }
        Some(c)
    }
}

fn drive(time: Res<Time>, keys: Res<ButtonInput<KeyCode>>, map: Res<MapRes>, ui: Res<Ui>, mut cars: Query<&mut Car>, mut scripted: Local<Scripted>) {
    let Ok(mut car) = cars.single_mut() else { return };
    let dt = time.delta_secs().min(0.05);
    let c = if ui.show_map { Controls::default() } else { scripted.controls(dt, &car).unwrap_or_else(|| controls(&keys)) };
    // The hardest knock of this frame, for the crash sound and the camera.
    car.impact = 0.0;
    // Small fixed steps keep the tyres stable.
    let n = (dt / 0.004).ceil().max(1.0) as usize;
    for i in 0..n {
        let mut ci = c;
        if i > 0 {
            ci.shift_up = false;
            ci.shift_down = false;
        }
        car.step(dt / n as f32, ci, &map.0);
    }
}

/// How far along the way from `from` to `to` (0..1) the view stays out of buildings.
fn clear_fraction(map: &Map, from: Vec3, to: Vec3) -> f32 {
    let (a, b) = (Vec2::new(from.x, from.z), Vec2::new(to.x, to.z));
    let ray = b - a;
    let samples = (ray.length() / 6.0).ceil().max(1.0) as usize;
    let mut clear = 1.0f32;
    for i in 0..=samples {
        for building in map.buildings_near(a + ray * (i as f32 / samples as f32)) {
            if building.min.x > a.x.max(b.x) || building.max.x < a.x.min(b.x) || building.min.y > a.y.max(b.y) || building.max.y < a.y.min(b.y) {
                continue;
            }
            let n = building.ring.len();
            for k in 0..n {
                let (p, edge) = (building.ring[k], building.ring[(k + 1) % n] - building.ring[k]);
                let cross = ray.perp_dot(edge);
                if cross.abs() < 1e-6 {
                    continue;
                }
                let t = (p - a).perp_dot(edge) / cross;
                let u = (p - a).perp_dot(ray) / cross;
                // Over the roof is fine; the half metre covers eaves.
                if (0.0..clear).contains(&t) && (0.0..=1.0).contains(&u) && from.y + (to.y - from.y) * t < building.height + 0.5 {
                    clear = t;
                }
            }
        }
    }
    clear
}

/// How much of the way to `eye` the camera may use: `hard` must never be exceeded (the lens
/// would be inside a wall), `soft` looks wider to start moving in before a corner arrives.
fn camera_room(map: &Map, anchor: Vec3, eye: Vec3) -> (f32, f32) {
    let way = eye - anchor;
    let length = way.length().max(0.01);
    let side = Vec3::new(-way.z, 0.0, way.x).normalize_or_zero();
    let room = |offset: f32| {
        let f = clear_fraction(map, anchor + side * offset, eye + side * offset);
        if f < 1.0 { (f - 0.4 / length).max(0.0) } else { 1.0 }
    };
    let hard = room(0.0).min(room(0.35)).min(room(-0.35));
    // The wide feelers start at the car, so a wall alongside it doesn't count.
    let wide = |offset: f32| {
        let f = clear_fraction(map, anchor, eye + side * offset);
        if f < 1.0 { (f - 0.4 / length).max(0.0) } else { 1.0 }
    };
    (hard, hard.min(wide(1.2)).min(wide(-1.2)))
}

/// What the chase camera remembers from frame to frame.
#[derive(Default)]
struct ChaseCam {
    ready: bool,
    pos: Vec2,
    yaw: f32,
    back: f32,
    height: f32,
    speed: f32,
    /// Extra distance: falls back under power, closes up under braking.
    lag: f32,
    /// Share of the full distance in use, less than 1 next to walls.
    reach: f32,
    shake: f32,
    time: f32,
}

fn follow_camera(time: Res<Time>, ui: Res<Ui>, map: Res<MapRes>, cars: Query<&Car>, mut cam: Query<(&mut Transform, &mut Projection), With<Camera3d>>, mut s: Local<ChaseCam>) {
    let (Ok(car), Ok((mut t, mut proj))) = (cars.single(), cam.single_mut()) else { return };
    let dt = time.delta_secs().clamp(0.001, 0.05);
    let ease = |rate: f32| 1.0 - (-rate * dt).exp();
    let speed = car.vel.length();
    // Distance behind, height, and the point looked at (ahead, height).
    let (back, height, ahead, look_y) = match ui.camera {
        0 => (6.2, 2.15, 4.0, 0.95),
        1 => (10.5, 3.9, 6.0, 0.6),
        _ => (30.0, 90.0, 10.0, 0.0),
    };
    // Start afresh after a jump across the map.
    if !s.ready || s.pos.distance(car.pos) > 15.0 {
        *s = ChaseCam { ready: true, yaw: car.heading, back, height, speed, reach: 1.0, time: s.time, ..default() };
    }
    s.pos = car.pos;
    s.time += dt;
    // In a slide, look partly where the car is going, so you can see it.
    let mut want = car.heading;
    if car.speed() > 4.0 {
        want += (car.vel.dot(car.forward().perp()).atan2(car.speed()) * 0.4).clamp(-0.4, 0.4);
    }
    let turn = (want - s.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    s.yaw += turn * ease(6.5);
    s.back += (back - s.back) * ease(5.0);
    s.height += (height - s.height) * ease(5.0);
    let accel = (car.speed() - s.speed) / dt;
    s.speed = car.speed();
    s.lag += ((accel * 0.07).clamp(-0.45, 0.55) - s.lag) * ease(3.0);
    s.shake = (s.shake * (-7.0 * dt).exp()).max((car.impact * 0.012).min(0.12));

    let base = Vec3::new(car.pos.x, car::layer_road_top(), car.pos.y);
    let fov;
    if ui.camera == 2 {
        // On the bonnet: bolted to the car.
        let fwd = car.forward();
        let f3 = Vec3::new(fwd.x, 0.0, fwd.y);
        let eye = base + f3 * 0.15 + Vec3::Y * 1.22 + Vec3::new(fwd.perp().x, 0.0, fwd.perp().y) * -0.36;
        *t = Transform::from_translation(eye).looking_at(base + f3 * 30.0 + Vec3::Y * 0.9, Vec3::Y);
        s.reach = 1.0;
        fov = 64.0 + speed * 0.2;
    } else {
        let f3 = Vec3::new(s.yaw.cos(), 0.0, s.yaw.sin());
        let anchor = base + Vec3::Y * 1.35;
        let mut eye = base - f3 * (s.back + s.lag) + Vec3::Y * s.height;
        if ui.camera < 2 {
            let (hard, soft) = camera_room(&map.0, anchor, eye);
            // In fast, out gently, and never past the wall.
            let rate = if soft < s.reach { 9.0 } else { 2.2 };
            s.reach += (soft - s.reach) * ease(rate);
            s.reach = s.reach.min(hard);
            eye = anchor.lerp(eye, s.reach);
            // Squeezed close, rise to look over the car instead of from inside it.
            let behind = Vec2::new(eye.x - base.x, eye.z - base.z).length();
            eye.y += (3.6 - behind).max(0.0) * 0.45;
        }
        eye.y = eye.y.max(0.55);
        let look = base + f3 * ahead + Vec3::Y * look_y;
        *t = Transform::from_translation(eye).looking_at(look, Vec3::Y);
        fov = 60.0 + speed * 0.2;
    }
    // A fine buzz that grows with speed, and a jolt on impact.
    let amp = (speed / 66.0).powi(2) * 0.012 + s.shake;
    let k = s.time;
    let jitter = t.rotation * Vec3::new((k * 47.0).sin() + (k * 71.0).sin(), (k * 59.0).sin() + (k * 83.0).sin(), 0.0) * (amp * 0.5);
    t.translation += jitter;
    if let Projection::Perspective(p) = proj.as_mut() {
        p.fov = fov.min(74.0).to_radians();
    }
}

fn hud(
    map: Res<MapRes>,
    ui: Res<Ui>,
    cars: Query<&Car>,
    mut speed: Query<&mut Text, (With<Speed>, Without<Gear>, Without<Street>, Without<Area>)>,
    mut gear: Query<&mut Text, (With<Gear>, Without<Speed>, Without<Street>, Without<Area>)>,
    mut street: Query<&mut Text, (With<Street>, Without<Speed>, Without<Gear>, Without<Area>)>,
    mut area: Query<&mut Text, (With<Area>, Without<Speed>, Without<Gear>, Without<Street>)>,
    mut ticks: Query<(&RpmTick, &mut BackgroundColor)>,
    mut panel: Query<&mut Visibility, (With<StreetPanel>, Without<Help>)>,
    mut help: Query<&mut Visibility, With<Help>>,
) {
    let Ok(car) = cars.single() else { return };
    let kmh = (car.speed().abs() * 3.6).round();
    if let Ok(mut t) = speed.single_mut() {
        t.0 = format!("{kmh}");
    }
    if let Ok(mut t) = gear.single_mut() {
        let g = match car.gear {
            -1 => "R".to_string(),
            0 => "N".to_string(),
            g => g.to_string(),
        };
        let mode = match car.gear {
            g if g < 1 => "",
            _ if car.automatic => "D",
            _ => "M",
        };
        t.0 = format!("{mode}{g}");
    }
    for (tick, mut colour) in &mut ticks {
        let red = tick.0 >= car::REDLINE - 300.0;
        colour.0 = match (tick.0 <= car.rpm, red) {
            (true, true) => Color::srgb(1.0, 0.12, 0.10),
            (true, false) if tick.0 > 5000.0 => Color::srgb(1.0, 0.70, 0.30),
            (true, false) => Color::srgb(0.95, 0.96, 1.0),
            (false, true) => Color::srgba(0.9, 0.1, 0.1, 0.35),
            (false, false) => Color::srgba(1.0, 1.0, 1.0, 0.14),
        };
    }
    if ui.frame % 10 == 0 {
        let m = &map.0;
        let name = m.road_at(car.pos).map(|r| r.name.clone()).filter(|n| !n.is_empty()).or_else(|| m.nearest_road(car.pos, 25.0).map(|r| r.2.name.clone()).filter(|n| !n.is_empty()));
        let place = m
            .places
            .iter()
            .filter(|p| matches!(p.kind.as_str(), "suburb" | "village" | "neighbourhood" | "quarter" | "hamlet"))
            .min_by(|a, b| a.pos.distance_squared(car.pos).total_cmp(&b.pos.distance_squared(car.pos)));
        let place = place.map(|p| p.name.clone()).unwrap_or_default();
        // Off the named roads, the district moves up into the big line.
        let (top, under) = match name {
            Some(name) => (name, place),
            None => (place, String::new()),
        };
        if let Ok(mut v) = panel.single_mut() {
            *v = if top.is_empty() { Visibility::Hidden } else { Visibility::Inherited };
        }
        if let Ok(mut t) = street.single_mut() {
            t.0 = top;
        }
        if let Ok(mut t) = area.single_mut() {
            t.0 = under;
        }
    }
    if let Ok(mut v) = help.single_mut() {
        *v = if ui.show_help { Visibility::Inherited } else { Visibility::Hidden };
    }
}

fn minimap(cars: Query<&Car>, mut img: Query<&mut Node, (With<MiniImage>, Without<MiniArrow>)>, mut arrow: Query<&mut UiTransform, With<MiniArrow>>) {
    let Ok(car) = cars.single() else { return };
    let px = (car.pos - MAP_ORIGIN) / MAP_SCALE * MINI_ZOOM;
    if let Ok(mut n) = img.single_mut() {
        n.left = Val::Px(MINI / 2.0 - px.x);
        n.top = Val::Px(MINI / 2.0 - px.y);
    }
    if let Ok(mut t) = arrow.single_mut() {
        t.rotation = Rot2::radians(car.heading + std::f32::consts::FRAC_PI_2);
    }
}

#[allow(clippy::too_many_arguments)]
fn big_map(
    mut ui: ResMut<Ui>,
    windows: Query<&Window>,
    buttons: Res<ButtonInput<MouseButton>>,
    map: Res<MapRes>,
    mut cars: Query<&mut Car>,
    mut root: Query<&mut Visibility, With<BigMap>>,
    mut img: Query<&mut Node, (With<BigImage>, Without<BigArrow>)>,
    mut arrow: Query<(&mut Node, &mut UiTransform), (With<BigArrow>, Without<BigImage>)>,
    mut label: Query<&mut Text, With<BigLabel>>,
) {
    if let Ok(mut v) = root.single_mut() {
        *v = if ui.show_map { Visibility::Inherited } else { Visibility::Hidden };
    }
    if !ui.show_map {
        return;
    }
    let Ok(win) = windows.single() else { return };
    let size = Vec2::new(win.width(), win.height());
    let scale = ((size.x - 80.0) / ui.map_size.x).min((size.y - 80.0) / ui.map_size.y);
    let shown = ui.map_size * scale;
    let at = (size - shown) / 2.0;
    if let Ok(mut n) = img.single_mut() {
        n.left = Val::Px(at.x);
        n.top = Val::Px(at.y);
        n.width = Val::Px(shown.x);
        n.height = Val::Px(shown.y);
    }
    let Ok(mut car) = cars.single_mut() else { return };
    let cp = at + (car.pos - MAP_ORIGIN) / MAP_SCALE * scale;
    if let Ok((mut n, mut t)) = arrow.single_mut() {
        n.left = Val::Px(cp.x - 13.0);
        n.top = Val::Px(cp.y - 13.0);
        t.rotation = Rot2::radians(car.heading + std::f32::consts::FRAC_PI_2);
    }
    if let Ok(mut t) = label.single_mut() {
        let list: Vec<String> = ui.spots.iter().enumerate().take(9).map(|(i, s)| format!("{}  {}", i + 1, s.0)).collect();
        t.0 = format!("Click anywhere to drive there\n\n{}\n\nM or Esc to close", list.join("\n"));
    }
    if buttons.just_pressed(MouseButton::Left) {
        if let Some(cur) = win.cursor_position() {
            let world = MAP_ORIGIN + (cur - at) / scale * MAP_SCALE;
            if let Some((p, d, _)) = map.0.nearest_road(world, 300.0) {
                car.place(p, d.y.atan2(d.x));
                ui.show_map = false;
            }
        }
    }
}

fn keys(time: Res<Time>, keys: Res<ButtonInput<KeyCode>>, mut ui: ResMut<Ui>, map: Res<MapRes>, mut cars: Query<&mut Car>, mut muted: ResMut<Muted>, mut windows: Query<&mut Window>) {
    ui.frame += 1;
    if ui.help_auto && time.elapsed_secs() > HELP_SECONDS {
        ui.help_auto = false;
        ui.show_help = false;
    }
    let Ok(mut car) = cars.single_mut() else { return };
    if keys.just_pressed(KeyCode::KeyM) {
        ui.show_map = !ui.show_map;
    }
    if keys.just_pressed(KeyCode::Escape) {
        ui.show_map = false;
    }
    if keys.just_pressed(KeyCode::KeyH) {
        ui.show_help = !ui.show_help;
        ui.help_auto = false;
    }
    if keys.just_pressed(KeyCode::KeyC) {
        ui.camera = (ui.camera + 1) % 4;
    }
    if keys.just_pressed(KeyCode::KeyN) {
        muted.0 = !muted.0;
    }
    if keys.just_pressed(KeyCode::KeyT) {
        car.automatic = !car.automatic;
        if car.gear == 0 {
            car.gear = 1;
        }
    }
    if keys.just_pressed(KeyCode::KeyF) {
        if let Ok(mut w) = windows.single_mut() {
            w.mode = if w.mode == WindowMode::Windowed { WindowMode::BorderlessFullscreen(MonitorSelection::Current) } else { WindowMode::Windowed };
        }
    }
    if keys.just_pressed(KeyCode::KeyG) {
        // Save this spot as home: the game starts here from now on.
        let d = car.forward();
        save_home(car.pos, d);
        if let Some(s) = ui.spots.get_mut(0).filter(|s| s.0.starts_with("Acasă")) {
            s.1 = car.pos;
            s.2 = d;
        }
    }
    if keys.just_pressed(KeyCode::Digit0) {
        if let Some(s) = ui.spots.first().cloned() {
            car.place(s.1, s.2.y.atan2(s.2.x));
            ui.show_map = false;
        }
    }
    if keys.just_pressed(KeyCode::KeyR) {
        if let Some((p, d, _)) = map.0.nearest_road(car.pos, 400.0) {
            let h = d.y.atan2(d.x);
            // Keep facing roughly the way we were going.
            let h = if (h - car.heading).cos() < 0.0 { h + std::f32::consts::PI } else { h };
            car.place(p, h);
        }
    }
    let digits = [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9];
    for (i, k) in digits.iter().enumerate() {
        if keys.just_pressed(*k) {
            if let Some(s) = ui.spots.get(i) {
                car.place(s.1, s.2.y.atan2(s.2.x));
                ui.show_map = false;
            }
        }
    }
}

/// Self-check hooks: GTI_SHOT=/path.png saves a frame (GTI_SHOT_FRAME, default 240) and quits.
/// GTI_AT=name starts at a landmark, GTI_CRUISE=1 holds the throttle, GTI_CAM=n picks the camera,
/// GTI_MAP=1 opens the big map. GTI_STEER or GTI_TEST runs a scripted drive (see `Script`).
fn shots(mut commands: Commands, mut ui: ResMut<Ui>, mut exit: MessageWriter<AppExit>) {
    let Ok(path) = std::env::var("GTI_SHOT") else { return };
    let frame: u32 = std::env::var("GTI_SHOT_FRAME").ok().and_then(|v| v.parse().ok()).unwrap_or(240);
    if ui.frame == 2 {
        if let Some(c) = std::env::var("GTI_CAM").ok().and_then(|v| v.parse().ok()) {
            ui.camera = c;
        }
        ui.show_map = std::env::var("GTI_MAP").is_ok();
    }
    if ui.frame == frame {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path));
    }
    if ui.frame == frame + 30 {
        exit.write(AppExit::Success);
    }
}

fn arrow_image() -> Image {
    let n = 32u32;
    let mut data = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / n as f32 * 2.0 - Vec2::ONE;
            // An arrowhead pointing up.
            let inside = p.y > -0.9 && p.y < 0.75 && p.x.abs() < (p.y + 0.9) * 0.55 && !(p.y > 0.35 && p.x.abs() < (p.y - 0.35) * 1.6);
            let edge = p.y > -1.0 && p.y < 0.85 && p.x.abs() < (p.y + 1.0) * 0.62 && !(p.y > 0.3 && p.x.abs() < (p.y - 0.42) * 1.6);
            let c: [u8; 4] = if inside { [255, 60, 40, 255] } else if edge { [255, 255, 255, 255] } else { [0, 0, 0, 0] };
            let i = ((y * n + x) * 4) as usize;
            data[i..i + 4].copy_from_slice(&c);
        }
    }
    Image::new(Extent3d { width: n, height: n, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD)
}

/// The map as a picture: fields, parks, water, buildings and roads, 6 m to the pixel.
fn map_picture(map: &Map) -> Image {
    let (w, h) = (MAP_PX.x as usize, MAP_PX.y as usize);
    let mut px = vec![[118u8, 128, 84]; w * h];
    let to_px = |p: Vec2| (p - MAP_ORIGIN) / MAP_SCALE;
    let fill = |px: &mut Vec<[u8; 3]>, ring: &[Vec2], c: [u8; 3]| {
        let pts: Vec<Vec2> = ring.iter().map(|p| to_px(*p)).collect();
        let (mut y0, mut y1) = (f32::MAX, f32::MIN);
        for p in &pts {
            y0 = y0.min(p.y);
            y1 = y1.max(p.y);
        }
        let (y0, y1) = (y0.max(0.0) as usize, (y1.min(h as f32 - 1.0)).max(0.0) as usize);
        let mut xs = Vec::new();
        for y in y0..=y1 {
            let fy = y as f32 + 0.5;
            xs.clear();
            let n = pts.len();
            for i in 0..n {
                let (a, b) = (pts[i], pts[(i + 1) % n]);
                if (a.y > fy) != (b.y > fy) {
                    xs.push(a.x + (fy - a.y) / (b.y - a.y) * (b.x - a.x));
                }
            }
            xs.sort_by(f32::total_cmp);
            for pair in xs.chunks(2) {
                if pair.len() < 2 {
                    break;
                }
                let (a, b) = (pair[0].max(0.0) as usize, (pair[1].min(w as f32 - 1.0)).max(0.0) as usize);
                for x in a..=b.min(w - 1) {
                    px[y * w + x] = c;
                }
            }
        }
    };
    let line = |px: &mut Vec<[u8; 3]>, pts: &[Vec2], width: f32, c: [u8; 3]| {
        let r = (width / MAP_SCALE / 2.0).max(0.5);
        for s in pts.windows(2) {
            let (a, b) = (to_px(s[0]), to_px(s[1]));
            let (lo, hi) = (a.min(b) - r - 1.0, a.max(b) + r + 1.0);
            for y in lo.y.max(0.0) as usize..=(hi.y.min(h as f32 - 1.0)).max(0.0) as usize {
                for x in lo.x.max(0.0) as usize..=(hi.x.min(w as f32 - 1.0)).max(0.0) as usize {
                    let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    if map::closest_on_segment(p, a, b).distance(p) <= r {
                        px[y * w + x] = c;
                    }
                }
            }
        }
    };
    for l in &map.land {
        let c = match l.kind {
            map::LandKind::Forest => [70, 104, 58],
            map::LandKind::Grass | map::LandKind::Cemetery | map::LandKind::Pitch => [104, 146, 76],
            map::LandKind::Residential => [150, 150, 128],
            map::LandKind::Industrial => [150, 140, 140],
            map::LandKind::Parking => [130, 130, 130],
            _ => [128, 138, 90],
        };
        fill(&mut px, &l.ring, c);
    }
    for r in &map.water {
        fill(&mut px, r, [70, 120, 170]);
    }
    for (wd, pts) in &map.rivers {
        line(&mut px, pts, wd.max(6.0), [70, 120, 170]);
    }
    for b in &map.buildings {
        fill(&mut px, &b.ring, [190, 176, 160]);
    }
    for r in &map.roads {
        use map::RoadKind::*;
        let (c, wd) = match r.kind {
            Motorway => ([250, 200, 90], 22.0),
            Primary => ([252, 226, 130], 18.0),
            Secondary | Tertiary => ([255, 250, 225], 14.0),
            Residential | Service => ([250, 250, 250], 9.0),
            Track => ([200, 180, 140], 5.0),
            _ => continue,
        };
        line(&mut px, &r.pts, wd, c);
    }
    let data: Vec<u8> = px.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect();
    Image::new(Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map holding one 10 m cube, from x 10 to 20 and z -5 to 5, `height` tall.
    fn one_building(height: f32) -> Map {
        let mut b = b"GTIMAP1\0".to_vec();
        b.extend(0u32.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b.extend(height.to_le_bytes());
        b.push(0);
        b.extend(4u32.to_le_bytes());
        for v in [10f32, -5.0, 20.0, -5.0, 20.0, 5.0, 10.0, 5.0] {
            b.extend(v.to_le_bytes());
        }
        for _ in 0..6 {
            b.extend(0u32.to_le_bytes());
        }
        Map::load(&b)
    }

    #[test]
    fn camera_stops_at_walls_and_looks_over_low_ones() {
        let car = Vec3::new(6.0, 1.35, 0.0);
        let eye = Vec3::new(14.0, 2.15, 0.0);
        let (hard, soft) = camera_room(&one_building(8.0), car, eye);
        // The wall is half way; the camera keeps 0.4 m clear of it.
        assert!((0.40..0.50).contains(&hard) && soft <= hard, "{hard} {soft}");
        assert_eq!(camera_room(&one_building(1.0), car, eye), (1.0, 1.0));
        assert_eq!(camera_room(&one_building(8.0), car, Vec3::new(-2.0, 2.15, 0.0)), (1.0, 1.0));
    }

    #[test]
    fn steering_scripts_hold_each_step() {
        let s = Script::parse("0:0:1, 2:-0.5, 3:1:0:0:1").unwrap();
        assert_eq!((s.at(1.0).steer, s.at(1.0).throttle), (0.0, 1.0));
        assert_eq!((s.at(2.5).steer, s.at(2.5).throttle), (-0.5, 0.6));
        assert!(s.at(9.0).handbrake);
        assert!(Script::parse("0:left").is_none() && Script::parse("").is_none());
    }
}

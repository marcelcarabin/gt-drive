//! GTI Drive: cruise a black Golf 6 GTI round Moșnița Veche.
//! Map data © OpenStreetMap contributors (ODbL).

mod car;
mod daynight;
mod fx;
mod game;
mod garage;
mod weather;
mod home;
mod map;
mod npc;
#[cfg(target_arch = "wasm32")]
mod perf;
mod props;
mod shops;
mod sound;
mod settings;
mod touch;
mod traffic;
mod world;

use bevy::asset::RenderAssetUsages;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::camera::Exposure;
use bevy::light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, NotShadowCaster};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::image::ImageSampler;
use bevy::camera::RenderTarget;
#[cfg(not(target_arch = "wasm32"))]
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use bevy::render::view::ColorGrading;
use bevy::window::{MonitorSelection, WindowMode, WindowResolution};
use car::{Car, Controls};
use map::Map;

#[derive(Resource)]
pub struct MapRes(pub Map);

#[derive(Resource, Default)]
pub struct Muted(pub bool);

/// Mouse-drag orbit: extra yaw/pitch the viewer adds by dragging, around the car.
#[derive(Resource, Default)]
struct Orbit {
    /// Yaw offset, radians, added to the chase yaw.
    yaw: f32,
    /// Pitch offset, radians, above the chase line.
    pitch: f32,
}

#[derive(Resource)]
pub struct Ui {
    pub font: Handle<Font>,
    map_image: Handle<Image>,
    view: MapView,
    pub show_map: bool,
    show_help: bool,
    /// The help shows by itself for the first seconds, until H takes over.
    help_auto: bool,
    camera: usize,
    spots: Vec<(String, Vec2, Vec2)>,
    frame: u32,
    /// Minimap zoom multiplier, 1 is the default; `[` and `]` change it.
    mini_zoom: f32,
}

/// How the map picture sits on the world.
#[derive(Clone, Copy)]
struct MapView {
    /// The picture's top-left corner, world metres.
    origin: Vec2,
    /// Metres per pixel.
    scale: f32,
    size: UVec2,
}

/// The finest the map picture is drawn, and the largest either side may grow.
const MAP_FINEST: f32 = 1.75;
const MAP_MAX_PX: f32 = 4096.0;

impl MapView {
    /// A picture covering the whole map with a little margin.
    fn of(min: Vec2, max: Vec2) -> MapView {
        let (min, max) = (min - 120.0, max + 120.0);
        // Phones: half the resolution. At 1.75 m a pixel the lite map picture is ~3.7k x 4k px:
        // ~105 MB of wasm heap to paint plus ~60 MB to upload, the largest item in a phone's heap.
        let finest = if touch::lite() { MAP_FINEST * 2.0 } else { MAP_FINEST };
        let scale = ((max - min).max_element() / MAP_MAX_PX).max(finest);
        MapView { origin: min, scale, size: ((max - min) / scale).ceil().as_uvec2() }
    }

    /// World metres to picture pixels.
    fn px(&self, world: Vec2) -> Vec2 {
        (world - self.origin) / self.scale
    }

    fn contains(&self, world: Vec2) -> bool {
        let p = self.px(world);
        p.cmpge(Vec2::ZERO).all() && p.cmple(self.size.as_vec2()).all()
    }
}

// Light: a clear late afternoon.
/// Flat sky light, cd/m². Turn this down if something else (an environment map on the camera) starts lighting the shade.
const AMBIENT_BRIGHTNESS: f32 = 1000.0;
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
    let mut app = App::new();
    app.insert_resource(ClearColor(HORIZON))
        .insert_resource(GlobalAmbientLight { color: Color::srgb(0.82, 0.88, 1.0), brightness: AMBIENT_BRIGHTNESS, affects_lightmapped_meshes: true })
        .insert_resource(DirectionalLightShadowMap {
            // Smaller shadow map on the web so a single cascade fits WebGL2's memory.
            #[cfg(target_arch = "wasm32")]
            size: 2048,
            #[cfg(not(target_arch = "wasm32"))]
            size: 4096,
        })
        // Start unmuted; the browser still blocks audio until the first gesture, after which
        // sound plays without pressing N. Muted only when taking a screenshot.
        .insert_resource(Muted(shot.is_some()))
        .init_resource::<Orbit>()
        // No .meta files: on the web a missing one comes back as the page's HTML and fails the load.
        .add_plugins(DefaultPlugins.set(AssetPlugin { meta_check: bevy::asset::AssetMetaCheck::Never, ..default() }).set(WindowPlugin {
            primary_window: Some(Window {
                title: "GTI Drive — Moșnița Veche".into(),
                resolution: WindowResolution::new(1600, 1000),
                // Browser: let the canvas track the page (body is 100vw x 100vh) so the game
                // fills the window instead of sitting at a fixed 1600x1000 box.
                #[cfg(target_arch = "wasm32")]
                fit_canvas_to_parent: true,
                ..default()
            }),
            ..default()
        }))
        // NPCs removed for now (user request 2026-12-02); traffic back on (2026-12-03).
        .add_plugins((car::plugin, sound::plugin, fx::plugin, game::plugin, traffic::plugin, daynight::plugin, garage::plugin, weather::plugin, settings::plugin, touch::plugin))
        .add_systems(Startup, (load_map, (world::build.run_if(|| !touch::lite()), home::build, shops::build, setup, sound::setup, traffic::setup), (game::build, daynight::setup, garage::build)).chain())
        // Props are built a few frames later, once the world's meshes have gone to the GPU and
        // left the wasm heap: building both in one frame ran the browser out of memory. Phones
        // build the world itself late too (see `WORLD_FRAME`).
        .add_systems(Update, (world::build.run_if(world_due), props::build.run_if(props_due)).chain())
        .add_systems(Update, touch_mode)
        .add_systems(Update, (drive, car::update_model, orbit_input, follow_camera, sky_follow, hud, minimap, big_map, keys, info_button, mute_button, sound::update, shots, debug_car).chain());
    // Web: every mesh gets its own index buffer. By default Bevy packs all index data into shared
    // slabs, and ANGLE's Metal backend (Chrome on macOS) then keeps a converted copy of the slab
    // per draw offset: the 354-part car model grew the GPU process from 4.7 to 13.8 GB and the game
    // fell to ~1 fps (Chrome memory-infra dump, 2026-12-03). Own buffers must be 4-byte sized, so
    // u16 index lists (odd lengths would be 2 bytes short) are widened to u32 first.
    #[cfg(target_arch = "wasm32")]
    {
        app.sub_app_mut(bevy::render::RenderApp).insert_resource(bevy::render::mesh::allocator::MeshAllocatorSettings {
            slab_allocator_settings: bevy::render::slab_allocator::SlabAllocatorSettings { large_threshold: 0, ..default() },
            ..default()
        });
        app.add_systems(PostUpdate, widen_u16_indices.after(bevy::asset::AssetEventSystems));
        app.add_systems(PostUpdate, world::report_load.after(bevy::asset::AssetEventSystems));
        // Phones: meshes go to the GPU a few MB a frame (world::MeshFeed). Bevy's own limit
        // (RenderAssetBytesPerFrame) is not used: it delays the meshes' render data but not
        // their upload, and the world drew nothing.
        if touch::lite() {
            app.init_resource::<world::MeshFeed>()
                .add_systems(Update, world::feed_meshes)
                .add_systems(PostUpdate, world::hold_meshes.after(bevy::asset::AssetEventSystems).before(widen_u16_indices));
        }
        perf::plugin(&mut app);
    }
    app.add_systems(Update, scale_scene_target);
    #[cfg(target_arch = "wasm32")]
    app.add_systems(Update, web_cull);
    // GTI_DIAG prints frame time / FPS to the log, for the performance pass.
    if std::env::var("GTI_DIAG").is_ok() {
        app.add_plugins((bevy::diagnostic::FrameTimeDiagnosticsPlugin::default(), bevy::diagnostic::LogDiagnosticsPlugin::default()));
    }
    app.run();
}

/// Web: turn u16 index lists into u32 before the mesh reaches the renderer (see `main`). Runs after
/// this frame's asset events and before extraction, and edits untracked so no new event fires.
#[cfg(target_arch = "wasm32")]
fn widen_u16_indices(mut events: MessageReader<AssetEvent<Mesh>>, mut meshes: ResMut<Assets<Mesh>>) {
    for ev in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id }) = *ev else { continue };
        let Some(mesh) = meshes.get_mut_untracked(id) else { continue };
        if let Some(Indices::U16(v)) = mesh.indices() {
            let wide: Vec<u32> = v.iter().map(|&i| i as u32).collect();
            mesh.insert_indices(Indices::U32(wide));
        }
    }
}

/// Phones: the frame the world is built in (elsewhere it is built at startup). By then the
/// pictures made at startup (~45 MB in tier 1: sky, map, textures) and the first frames' font
/// atlases and render set-up have gone to the GPU and their heap copies are free for the world's
/// meshes; built at startup, all of it was in the heap at once.
const WORLD_FRAME: u32 = 16;

fn world_due(mut n: Local<u32>) -> bool {
    *n += 1;
    touch::lite() && *n == WORLD_FRAME
}

/// When props are built: the third frame, or on phones once the world is built and its meshes
/// have gone to the GPU, so the world's vertex data is freed before the props' is made (one
/// after the other, not both in the heap at once).
fn props_due(mut n: Local<u32>, feed: Option<Res<world::MeshFeed>>, world: Option<Res<world::WorldInfo>>, built: Option<Res<props::PropsBuilt>>) -> bool {
    *n += 1;
    if !touch::lite() {
        return *n == 3;
    }
    world.is_some() && built.is_none() && feed.is_none_or(|f| f.len() == 0)
}

fn load_map(mut commands: Commands) {
    let map = Map::load(&map_bytes());
    // Phones: only Moșnița Veche (and Moșnița Nouă in tier 2, see touch::tier). The whole
    // 23 x 12 km map needs ~2.3 GB of wasm heap and 29M vertices on the GPU, more than a phone's
    // browser tab is given.
    let map = if touch::lite() { map.crop(map::in_lite_zone) } else { map };
    // Phone tier 0: the roads alone.
    let map = if touch::tier() == 0 { map.roads_only() } else { map };
    commands.insert_resource(MapRes(map));
}

/// The fraction of the window resolution the 3D scene is rendered at. winit-web locks the
/// framebuffer at 2x retina and ignores scale_factor_override, so the only way to spend fewer
/// GPU pixels is to render the scene into a smaller offscreen image and upscale it; the HUD
/// stays crisp on a second full-res camera. 1.0 on native (no fill-rate problem there).
#[cfg(target_arch = "wasm32")]
const RENDER_SCALE: f32 = 0.62;
#[cfg(not(target_arch = "wasm32"))]
const RENDER_SCALE: f32 = 1.0;

/// Handle to the offscreen image the 3D camera renders into (see RENDER_SCALE).
#[derive(Resource)]
pub struct SceneTarget(pub Handle<Image>);

/// Keep the offscreen scene image at window-physical-size * RENDER_SCALE. Runs every frame and
/// resizes only on an actual change, because on wasm (fit_canvas_to_parent) WindowResized is
/// unreliable and can miss the initial sizing.
fn scale_scene_target(windows: Query<&Window>, target: Res<SceneTarget>, mut images: ResMut<Assets<Image>>) {
    let Ok(win) = windows.single() else { return };
    let (pw, ph) = (win.physical_width(), win.physical_height());
    if pw == 0 || ph == 0 {
        return;
    }
    let w = ((pw as f32 * RENDER_SCALE) as u32).max(1);
    let h = ((ph as f32 * RENDER_SCALE) as u32).max(1);
    let Some(mut img) = images.get_mut(&target.0) else { return };
    let s = img.texture_descriptor.size;
    if s.width != w || s.height != h {
        img.resize(Extent3d { width: w, height: h, depth_or_array_layers: 1 });
    }
}

/// Web build only: the distance past which this mesh is hidden. Stands in for VisibilityRange,
/// whose GPU binding is broken on WebGL2 (bevyengine/bevy#21309).
#[cfg(target_arch = "wasm32")]
#[derive(Component)]
pub struct WebCull(pub f32);

/// Hide prop tiles beyond their cull distance from the camera, so far geometry stops drawing and
/// the web frame rate holds — the CPU-side equivalent of VisibilityRange.
#[cfg(target_arch = "wasm32")]
fn web_cull(
    cam: Query<&Transform, With<Camera3d>>,
    mut q: Query<(&WebCull, &bevy::camera::primitives::Aabb, &mut Visibility)>,
) {
    let Ok(cam) = cam.single() else { return };
    let eye = cam.translation;
    let mut shown = 0u32;
    let mut hidden = 0u32;
    for (cull, aabb, mut vis) in &mut q {
        let c = aabb.center;
        // Tiles are big; the AABB half-extent is added so a tile is kept while any of it is near.
        let reach = cull.0 * 0.55 + aabb.half_extents.length();
        let d = Vec3::new(c.x, c.y, c.z).distance(eye);
        let want = if d > reach { Visibility::Hidden } else { Visibility::Inherited };
        if want == Visibility::Hidden {
            hidden += 1;
        } else {
            shown += 1;
        }
        if *vis != want {
            *vis = want;
        }
    }
    if std::env::var("GTI_DIAG").is_ok() {
        info!("web_cull shown {shown} hidden {hidden}");
    }
}

/// Browser build: the map is baked into the wasm so there is no file to read.
#[cfg(target_arch = "wasm32")]
fn map_bytes() -> Vec<u8> {
    include_bytes!("../assets/map.bin").to_vec()
}
#[cfg(not(target_arch = "wasm32"))]
fn map_bytes() -> Vec<u8> {
    std::fs::read(asset_path("map.bin")).expect("assets/map.bin: run tools/osm2map.py first")
}

/// Next to the binary inside the .app, else the source tree's assets/.
#[cfg(not(target_arch = "wasm32"))]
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

/// Places round Moșnița Veche for the number keys, after home: name, latitude, longitude,
/// and the street to stand on if it matters.
pub const LANDMARKS: [(&str, f64, f64, Option<&str>); 14] = [
    ("Lidl, Drumul Boilor", 45.732853, 21.313679, None),
    ("La Mădău, Strada Mare", 45.735419, 21.321340, Some("Strada Mare")),
    ("Biserica, centrul Moșniței Vechi", 45.73367, 21.33418, None),
    ("Playland, Strada Mare", 45.73680, 21.32330, Some("Strada Mare")),
    ("Școala Generală", 45.73307, 21.33427, None),
    ("Cartier Tineret", 45.73947, 21.32668, None),
    ("Cartier Serena", 45.72940, 21.32137, None),
    ("Moșnița Nouă, la biserici", 45.72010, 21.32320, None),
    ("Spre câmp, capătul satului", 45.74000, 21.34500, None),
    ("Cartier Europa", 45.72843, 21.29584, None),
    ("Timișoara, Piața Victoriei", 45.75365, 21.22530, None),
    ("Bucovăț", 45.75536, 21.38142, None),
    ("Bazoșu Nou", 45.75064, 21.41969, None),
    ("Timișoara, Piața Traian", 45.757554, 21.248562, None),
];

/// The places on keys 1-9 (and in the big map's list), in this order; the other landmarks are
/// still on the map and in the time-trial lap.
const KEY_ORDER: [&str; 9] = ["Acasă", "Lidl", "La Mădău", "Biserica", "Playland", "Moșnița Nouă", "Timișoara", "Bucovăț", "Bazoșu Nou"];

/// The point nearest `pin` on the drivable street called `name`, with the street's direction.
fn on_street(map: &Map, pin: Vec2, name: &str) -> Option<(Vec2, Vec2)> {
    map.roads
        .iter()
        .filter(|r| r.name == name && r.kind.drivable())
        .flat_map(|r| r.pts.windows(2).map(|s| (map::closest_on_segment(pin, s[0], s[1]), (s[1] - s[0]).normalize_or_zero())))
        .min_by(|a, b| a.0.distance_squared(pin).total_cmp(&b.0.distance_squared(pin)))
}

#[cfg(not(target_arch = "wasm32"))]
fn home_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&home).join("Library/Application Support/GTI Drive/home.txt")
}

/// The saved start: "x z dx dz" in map metres.
#[cfg(not(target_arch = "wasm32"))]
fn load_home() -> Option<(Vec2, Vec2)> {
    let text = std::fs::read_to_string(home_path()).ok()?;
    let v: Vec<f32> = text.split_whitespace().filter_map(|t| t.parse().ok()).collect();
    (v.len() == 4).then(|| (Vec2::new(v[0], v[1]), Vec2::new(v[2], v[3])))
}

#[cfg(not(target_arch = "wasm32"))]
fn save_home(p: Vec2, d: Vec2) {
    let path = home_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, format!("{} {} {} {}\n", p.x, p.y, d.x, d.y));
}

// Browser build: no filesystem, so the custom start spot is not persisted.
#[cfg(target_arch = "wasm32")]
fn load_home() -> Option<(Vec2, Vec2)> {
    None
}
#[cfg(target_arch = "wasm32")]
fn save_home(_p: Vec2, _d: Vec2) {}

pub fn proj(lat: f64, lon: f64) -> Vec2 {
    let (lat0, lon0) = (45.75f64, 21.265f64);
    let kx = lat0.to_radians().cos() * 111_320.0;
    Vec2::new(((lon - lon0) * kx) as f32, (-(lat - lat0) * 110_540.0) as f32)
}

fn setup(mut commands: Commands, map: Res<MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>, mut fonts: ResMut<Assets<Font>>) {
    let map = &map.0;
    // Spots on real roads; places the map doesn't reach drop out.
    let spots: Vec<(String, Vec2, Vec2)> = LANDMARKS
        .iter()
        .filter_map(|(name, lat, lon, street)| {
            let pin = proj(*lat, *lon);
            let named = street.and_then(|n| on_street(map, pin, n)).filter(|s| s.0.distance(pin) < 500.0);
            let (p, d) = named.or_else(|| map.nearest_road(pin, 500.0).map(|(q, d, _)| (q, d)))?;
            // Phones: the cropped map keeps whole roads, so a far place can still snap to the end of
            // one; drop it rather than teleport into empty fields.
            if touch::lite() && !map::in_lite_zone(p) {
                return None;
            }
            Some((name.to_string(), p, d))
        })
        .collect();
    // Home: the Lidl on Drumul Boilor, until G saves a different spot. Where the Lidl is
    // off the map, home is the hand-built plot's lane.
    // A spot saved off this map (on a bigger one) is ignored.
    let lidl = spots.iter().find(|s| s.0.starts_with("Lidl")).map(|s| (s.1, s.2));
    let (p, d) = load_home().filter(|h| map.nearest_road(h.0, 500.0).is_some()).or(lidl).unwrap_or_else(home::start);
    let mut spots = spots;
    // Jump to the church on the main road (Strada Bistrei) with its front on the car's right.
    if let Some(s) = spots.iter_mut().find(|s| s.0.starts_with("Biserica")) {
        s.1 = Vec2::new(5366.0, 1869.0);
        s.2 = Vec2::new(-0.417, -0.909);
    }
    // Piața Traian: its edge streets are under construction in OpenStreetMap, so the road snap
    // lands a street away. Stand on the square's south side instead, facing the Serbian church.
    if let Some(s) = spots.iter_mut().find(|s| s.0.contains("Piața Traian")) {
        let (a, b) = (proj(45.757490, 21.249500), proj(45.757430, 21.250100));
        s.1 = a;
        s.2 = (b - a).normalize();
    }
    spots.insert(0, ("Acasă".to_string(), p, d));
    spots.sort_by_key(|s| KEY_ORDER.iter().position(|k| s.0.starts_with(k)).unwrap_or(KEY_ORDER.len()));
    let start = std::env::var("GTI_AT").ok().and_then(|n| spots.iter().find(|s| s.0.to_lowercase().contains(&n.to_lowercase())).cloned()).unwrap_or_else(|| {
        // Default start: home, the main street (user, 2026-12-05; it was the Lidl, which is still on
        // key 1 and in the big map's list).
        spots.iter().find(|s| s.0.starts_with("Acasă")).cloned().unwrap_or_else(|| spots[0].clone())
    });
    let heading = start.2.y.atan2(start.2.x);
    let mut c = Car::new(start.1, heading);
    if std::env::var("GTI_MANUAL").is_ok() {
        c.automatic = false;
    }
    // Parked with the engine off at start: press Enter to crank it. Automated modes auto-start.
    if ["GTI_SHOT", "GTI_CRUISE", "GTI_STEER", "GTI_TEST"].iter().any(|k| std::env::var(k).is_ok()) {
        c.engine_on = true;
        c.rpm = car::IDLE;
    }
    car::spawn(&mut commands, &mut meshes, &mut mats, c);

    commands.spawn((
        DirectionalLight { illuminance: SUN_LUX, shadow_maps_enabled: !touch::lite(), color: Color::srgb(1.0, 0.90, 0.74), ..default() },
        Transform::from_translation(SUN_DIR).looking_at(Vec3::ZERO, Vec3::Y),
        // The first cascade just covers the car and the road round it, so its shadow is crisp.
        // On the web one short cascade keeps the car and nearby road shadowed within WebGL2's
        // memory, instead of the native four that reach across the whole village.
        #[cfg(target_arch = "wasm32")]
        CascadeShadowConfigBuilder { num_cascades: 1, first_cascade_far_bound: 16.0, maximum_distance: 90.0, ..default() }.build(),
        #[cfg(not(target_arch = "wasm32"))]
        CascadeShadowConfigBuilder { num_cascades: 4, first_cascade_far_bound: 16.0, maximum_distance: 450.0, ..default() }.build(),
    ));
    // Offscreen image the 3D scene renders into, upscaled to the window for the HUD's sake.
    // Starts at a sane size; a system resizes it to window * RENDER_SCALE every frame.
    let mut scene_img = Image::new_fill(
        Extent3d { width: 1280, height: 800, depth_or_array_layers: 1 },
        TextureDimension::D2,
        &[0, 0, 0, 255],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    scene_img.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::RENDER_ATTACHMENT;
    scene_img.sampler = ImageSampler::linear();
    // Phones: no pixels kept on the CPU. The 3D camera draws every pixel each frame, and with them
    // the image (1984 x 1240 in the phone test) was ~10 MB of heap in each world, copied
    // again on every resize.
    if touch::lite() {
        scene_img.data = None;
    }
    let scene_target = images.add(scene_img);
    commands.insert_resource(SceneTarget(scene_target.clone()));

    commands.spawn((
        Camera3d::default(),
        // Render the 3D scene into the offscreen image, not the window; the Camera2d below puts it
        // on screen upscaled, with the HUD crisp on top. RenderTarget is its own component in 0.20.
        Camera { order: 0, ..default() },
        RenderTarget::Image(scene_target.clone().into()),
        // MSAA off: on the web the 2x fill is costly, and resolving multisampling into a sampled
        // offscreen texture is an extra WebGL2 path; native cost is trivial either way.
        bevy::render::view::Msaa::Off,
        Projection::Perspective(PerspectiveProjection { fov: 62f32.to_radians(), near: 0.3, far: 8000.0, ..default() }),
        Exposure { ev100: EXPOSURE_EV100 },
        // A faint glow round the sun and the lamps, and a touch more colour.
        Bloom { intensity: 0.06, ..Bloom::NATURAL },
        grading(),
        DistanceFog {
            color: HORIZON,
            directional_light_color: Color::srgba(1.0, 0.84, 0.60, 0.45),
            directional_light_exponent: 16.0,
            falloff: FogFalloff::Linear { start: FOG_START, end: FOG_END },
        },
        Transform::from_xyz(start.1.x - 8.0, 3.0, start.1.y).looking_at(Vec3::new(start.1.x, 1.0, start.1.y), Vec3::Y),
    ));
    // Full-res window camera: draws the upscaled scene image, then the HUD on top. IsDefaultUiCamera
    // routes every HUD node here (not into the low-res scene image), so the HUD stays crisp.
    commands.spawn((Camera2d, Camera { order: 1, ..default() }, IsDefaultUiCamera));
    // The scene image, stretched to fill the window behind the HUD. Percent sizing makes it
    // independent of the image's pixel count, so the upscale just follows the window.
    commands.spawn((
        ImageNode::new(scene_target),
        Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() },
        GlobalZIndex(i32::MIN),
    ));
    sky(&mut commands, &mut meshes, &mut mats, &mut images);

    // HUD.
    let font = fonts.add(Font::from_bytes(include_bytes!("../assets/AlegreyaSans-Medium.ttf").to_vec()));
    // Phones: the big map shows the phone world only (the cropped roads reach far past it).
    let view = if touch::tier() == 2 {
        MapView::of(proj(45.760, 21.290) - 800.0, proj(45.700, 21.370) + 800.0)
    } else if touch::lite() {
        let (a, b) = map::lite_bounds();
        MapView::of(a, b)
    } else {
        MapView::of(map.min, map.max)
    };
    let map_image = images.add(map_picture(map, view));
    commands.insert_resource(Ui { font: font.clone(), map_image: map_image.clone(), view, show_map: false, show_help: !touch::touch_ui(), help_auto: true, camera: 0, spots: spots.clone(), frame: 0, mini_zoom: 1.0 });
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
    commands.spawn((Help, Text::new(if touch::touch_ui() { TOUCH_HELP } else { HELP }), tf(18.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.92)), Node { position_type: PositionType::Absolute, bottom: Val::Px(24.0), left: Val::Px(72.0), padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)), border_radius: BorderRadius::all(Val::Px(8.0)), ..default() }, BackgroundColor(PANEL)));
    // Round "i" button, bottom left beside the help bar: shows or hides it, as the H key does.
    commands
        .spawn((
            InfoButton,
            Interaction::default(),
            Node { position_type: PositionType::Absolute, bottom: Val::Px(24.0), left: Val::Px(24.0), width: Val::Px(36.0), height: Val::Px(36.0), border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::all(Val::Px(18.0)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() },
            BackgroundColor(PANEL),
            BorderColor::all(GTI_RED),
        ))
        .with_children(|b| {
            b.spawn((Text::new("i"), tf(22.0), TextColor(Color::WHITE), shadow));
        });
    // Clickable mute toggle, top right. Mirrors the N key.
    commands
        .spawn((
            MuteButton,
            Interaction::default(),
            Node { position_type: PositionType::Absolute, top: Val::Px(18.0), right: Val::Px(24.0), padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)), border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::all(Val::Px(8.0)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() },
            BackgroundColor(PANEL),
            BorderColor::all(GTI_RED),
        ))
        .with_children(|b| {
            b.spawn((MuteGlyph, Text::new("SOUND"), tf(20.0), TextColor(Color::WHITE), shadow));
        });
    // Minimap: a window onto the big map picture, north up.
    let arrow = images.add(arrow_image());
    let mini_zoom = view.scale / MINI_METRES_PER_PX;
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(24.0),
                top: Val::Px(20.0),
                width: Val::Px(MINI),
                height: Val::Px(MINI),
                overflow: Overflow::clip(),
                border: UiRect::all(Val::Px(3.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BorderColor::all(Color::srgba(0.03, 0.04, 0.06, 0.85)),
            BackgroundColor(Color::srgb_u8(FIELD[0], FIELD[1], FIELD[2])),
        ))
        .with_children(|m| {
            m.spawn((MiniImage, ImageNode::new(map_image.clone()), Node { position_type: PositionType::Absolute, width: Val::Px(view.size.x as f32 * mini_zoom), height: Val::Px(view.size.y as f32 * mini_zoom), ..default() }));
            // The next time-trial gate: a green dot, held on the edge when it is off the map.
            m.spawn((MiniGate, Node { position_type: PositionType::Absolute, width: Val::Px(14.0), height: Val::Px(14.0), border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::MAX, ..default() }, BackgroundColor(Color::srgb(0.15, 0.85, 0.3)), BorderColor::all(Color::WHITE), Visibility::Hidden));
            m.spawn((MiniArrow, ImageNode::new(arrow.clone()), Node { position_type: PositionType::Absolute, left: Val::Px(MINI / 2.0 - 16.0), top: Val::Px(MINI / 2.0 - 16.0), width: Val::Px(26.0), height: Val::Px(26.0), ..default() }, UiTransform::default()));
            m.spawn((Node { position_type: PositionType::Absolute, left: Val::Px(6.0), top: Val::Px(6.0), width: Val::Px(22.0), height: Val::Px(22.0), justify_content: JustifyContent::Center, align_items: AlignItems::Center, border_radius: BorderRadius::MAX, ..default() }, BackgroundColor(PANEL))).with_children(|n| {
                n.spawn((Text::new("N"), tf(15.0), TextColor(Color::WHITE)));
            });
        });

    // The big map (M): hidden until asked for. The list of places sits left of the picture.
    commands
        .spawn((BigMap, Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, BackgroundColor(Color::srgb(0.035, 0.045, 0.065)), Visibility::Hidden, GlobalZIndex(10)))
        .with_children(|b| {
            b.spawn((BigImage, ImageNode::new(map_image), Node { position_type: PositionType::Absolute, ..default() }));
            // Village and district names on the picture.
            for place in map.places.iter().filter(|p| view.contains(p.pos) && matches!(p.kind.as_str(), "village" | "suburb" | "neighbourhood" | "quarter" | "hamlet")) {
                let village = place.kind == "village";
                // Names sit above their spot, clear of the pins. The two village names go below
                // instead: pins crowd the ground above them.
                let lift = match place.name.as_str() {
                    "Moșnița Veche" => -64.0,
                    "Moșnița Nouă" => -34.0,
                    _ => 24.0,
                };
                b.spawn((BigAt { world: place.pos, size: Vec2::new(200.0, 26.0 + lift * 2.0), pin: None }, Node { position_type: PositionType::Absolute, width: Val::Px(200.0), height: Val::Px(26.0), justify_content: JustifyContent::Center, ..default() })).with_children(|n| {
                    n.spawn((Text::new(place.name.clone()), tf(if village { 23.0 } else { 18.0 }), TextColor(if village { Color::srgb(0.12, 0.10, 0.08) } else { Color::srgb(0.28, 0.24, 0.20) }), TextShadow { offset: Vec2::splat(1.2), color: Color::srgba(1.0, 1.0, 0.96, 0.85) }));
                });
            }
            // A numbered pin for each key.
            for (i, spot) in spots.iter().enumerate().take(9) {
                b.spawn((BigAt { world: spot.1, size: Vec2::splat(24.0), pin: Some(i) }, Node { position_type: PositionType::Absolute, ..pin_node() }, BackgroundColor(GTI_RED), BorderColor::all(Color::WHITE))).with_children(|n| {
                    n.spawn((Text::new((i + 1).to_string()), tf(15.0), TextColor(Color::WHITE)));
                });
            }
            b.spawn((BigArrow, ImageNode::new(arrow), Node { position_type: PositionType::Absolute, width: Val::Px(30.0), height: Val::Px(30.0), ..default() }, UiTransform::default()));
            b.spawn(Node { position_type: PositionType::Absolute, left: Val::Px(28.0), top: Val::Px(26.0), width: Val::Px(BIG_SIDE - 52.0), flex_direction: FlexDirection::Column, row_gap: Val::Px(10.0), ..default() }).with_children(|side| {
                side.spawn((Text::new("Moșnița Veche"), tf(36.0), TextColor(Color::WHITE)));
                side.spawn((Text::new("Click on the map to drive there"), tf(18.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.65))));
                for (i, spot) in spots.iter().enumerate().take(9) {
                    side.spawn(Node { align_items: AlignItems::Center, column_gap: Val::Px(10.0), ..default() }).with_children(|row| {
                        row.spawn((pin_node(), BackgroundColor(GTI_RED), BorderColor::all(Color::WHITE))).with_children(|n| {
                            n.spawn((Text::new((i + 1).to_string()), tf(15.0), TextColor(Color::WHITE)));
                        });
                        row.spawn((Text::new(spot.0.clone()), tf(19.0), TextColor(Color::WHITE)));
                    });
                }
                side.spawn((Text::new("M or Esc to close"), tf(18.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.65))));
                side.spawn((Text::new("Map data © OpenStreetMap contributors"), tf(15.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.45))));
                side.spawn((Text::new(car_credit()), tf(15.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.45))));
            });
        });
}

/// A round numbered marker, as on the map and in its list.
fn pin_node() -> Node {
    Node { width: Val::Px(24.0), height: Val::Px(24.0), flex_shrink: 0.0, justify_content: JustifyContent::Center, align_items: AlignItems::Center, border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::MAX, ..default() }
}

const MINI: f32 = 260.0;
/// The minimap's zoom: metres to one point on screen.
const MINI_METRES_PER_PX: f32 = 2.2;
/// Width kept clear on the left of the big map for the list of places.
const BIG_SIDE: f32 = 360.0;
/// The help on a phone: the buttons, not keys.
const TOUCH_HELP: &str = "GAS starts the engine and drives · BRAKE stops, then reverses · slide the pad to steer · H/BRAKE for drifts\nCAM changes the camera, drag the picture to look round · BACK looks behind · MAP shows places, tap one to go\nROAD puts the car back on the road · CAR opens the garage · DAY changes the light · i hides this help";
const HELP: &str = "W or Enter starts the engine · Enter stops it · W/S gas, brake · A/D steer · Space handbrake\ndrag mouse to look · C camera · V look back · M map · [ ] minimap zoom · 1-9 places · 0 home · G set home\nT manual (Q/E shift) · R back on road · B time trial · K garage · L day/night · J rain · N mute · F full screen · O settings · H help";
/// CC BY 4.0 attribution for the car model (assets/local/golf.glb): title, author, source,
/// licence and that it was changed (GTI conversion: bumper, badges, plates, left-hand drive).
pub const CAR_CREDIT_LONG: &str = "Car: \"Volkswagen Golf R MK6\" by DR1KING100K\nsketchfab.com/3d-models/volkswagen-golf-r-mk6-463c9e0a7f1b49b3819c8dc454614345\nCC BY 4.0 (creativecommons.org/licenses/by/4.0), modified into a GTI";
/// The car credit to show: none in a build published without the model (`model: 'none'`), where
/// the code-built car is the only one.
pub fn car_credit() -> String {
    if car::url_param("model") == "none" { String::new() } else { CAR_CREDIT_LONG.to_string() }
}
/// The credits behind the CREDITS button: car model (when shipped), map data, font.
pub fn credits() -> String {
    let rest = "Map data © OpenStreetMap contributors (ODbL)\nFont: Alegreya Sans © The Alegreya Sans Project Authors (SIL OFL 1.1)";
    let car = car_credit();
    if car.is_empty() { rest.to_string() } else { format!("{car}\n\n{rest}") }
}
/// How long the help stays up at the start, seconds.
const HELP_SECONDS: f32 = 8.0;

pub const PANEL: Color = Color::srgba(0.03, 0.04, 0.06, 0.55);
pub const GTI_RED: Color = Color::srgb(0.86, 0.07, 0.10);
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
        .spawn((DialRoot, Node { position_type: PositionType::Absolute, right: Val::Px(24.0), bottom: Val::Px(20.0), width: Val::Px(DIAL), height: Val::Px(DIAL), border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::MAX, ..default() }, BackgroundColor(PANEL), BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.18))))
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
struct DialRoot;
#[derive(Component)]
struct InfoButton;
#[derive(Component)]
struct MuteButton;
#[derive(Component)]
struct MuteGlyph;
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
struct MiniGate;
#[derive(Component)]
struct BigMap;
#[derive(Component)]
struct BigImage;
#[derive(Component)]
struct BigArrow;
/// Something pinned to a place on the big map. Its top-left corner goes half of `size`
/// up and left of the place, so a taller `size` lifts it.
#[derive(Component)]
struct BigAt {
    world: Vec2,
    size: Vec2,
    /// A numbered pin, and which: later numbers make way for earlier ones.
    pin: Option<usize>,
}
#[derive(Component)]
pub struct Sky;

const SKY_PX: UVec2 = UVec2::new(2048, 640);
/// The dome reaches this far below the horizon, radians.
const SKY_DIP: f32 = 0.15;

/// Direction on the dome at picture coordinates 0..1: u goes round, v from zenith down.
fn sky_dir(u: f32, v: f32) -> Vec3 {
    let el = std::f32::consts::FRAC_PI_2 - v * (std::f32::consts::FRAC_PI_2 + SKY_DIP);
    let az = u * std::f32::consts::TAU;
    Vec3::new(el.cos() * az.cos(), el.sin(), el.cos() * az.sin())
}

/// Smooth noise in 0..1.
fn noise(p: Vec2) -> f32 {
    let cell = p.floor();
    let f = p - cell;
    let f = f * f * (Vec2::splat(3.0) - f * 2.0);
    let corner = |x: i32, y: i32| {
        let h = ((cell.x as i32 + x) as u32).wrapping_mul(0x8da6_b343) ^ ((cell.y as i32 + y) as u32).wrapping_mul(0xd816_3841);
        let h = (h ^ (h >> 13)).wrapping_mul(0x5bd1_e995);
        ((h ^ (h >> 15)) & 0xffff) as f32 / 65535.0
    };
    let top = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * f.x;
    let bottom = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * f.x;
    top + (bottom - top) * f.y
}

fn clouds(mut p: Vec2) -> f32 {
    let (mut sum, mut amp) = (0.0, 0.5);
    for _ in 0..5 {
        sum += noise(p) * amp;
        // Turn each octave so the grid doesn't show.
        p = Vec2::new(p.x * 1.6 + p.y * 1.2, p.y * 1.6 - p.x * 1.2) + Vec2::splat(7.3);
        amp *= 0.5;
    }
    sum
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The colour of the sky towards `dir`: haze at the horizon through pale blue to a deeper
/// zenith, warm round the sun, with a thin layer of fair-weather cloud.
/// The sky's fixed colours, converted to linear once (sky_colour runs per pixel of a 1.25 M-pixel
/// texture, and each sRGB-to-linear conversion is three powf calls).
struct SkyPalette {
    horizon: LinearRgba,
    middle: LinearRgba,
    zenith: LinearRgba,
    shade: LinearRgba,
    bright: LinearRgba,
    glow: LinearRgba,
}

fn sky_palette() -> &'static SkyPalette {
    static PAL: std::sync::OnceLock<SkyPalette> = std::sync::OnceLock::new();
    PAL.get_or_init(|| SkyPalette {
        horizon: HORIZON.to_linear(),
        middle: Color::srgb(0.55, 0.71, 0.89).to_linear(),
        zenith: Color::srgb(0.23, 0.43, 0.74).to_linear(),
        shade: Color::srgb(0.72, 0.74, 0.82).to_linear(),
        bright: Color::srgb(1.0, 0.95, 0.87).to_linear(),
        glow: Color::srgb(1.0, 0.83, 0.58).to_linear(),
    })
}

fn sky_colour(dir: Vec3) -> LinearRgba {
    let pal = sky_palette();
    let (horizon, middle, zenith) = (pal.horizon, pal.middle, pal.zenith);
    let sun = SUN_DIR.normalize();
    let h = dir.y.clamp(0.0, 1.0).asin() / std::f32::consts::FRAC_PI_2;
    let mut c = if h < 0.22 { horizon.mix(&middle, (h / 0.22).powf(0.8)) } else { middle.mix(&zenith, ((h - 0.22) / 0.78).powf(0.7)) };
    // Clouds on a flat layer overhead, so they crowd together towards the horizon.
    let fade = smooth(0.025, 0.22, dir.y);
    if fade > 0.0 {
        let plane = Vec2::new(dir.x, dir.z) / (dir.y + 0.16);
        // Stretched a little east to west.
        let at = Vec2::new(plane.x * 1.15, plane.y * 1.9) + Vec2::new(3.1, 11.7);
        let density = smooth(0.50, 0.76, clouds(at));
        if density > 0.0 {
            // Thinner towards the sun means this side is lit.
            let towards = Vec2::new(sun.x, sun.z).normalize_or_zero() * 0.22;
            let lit = (0.6 + (clouds(at) - clouds(at + towards)) * 3.0).clamp(0.0, 1.0);
            c = c.mix(&pal.shade.mix(&pal.bright, lit), density * fade * 0.88);
        }
    }
    let near = dir.dot(sun).max(0.0);
    c = c.mix(&pal.glow, (near.powi(6) * 0.30 + near.powi(60) * 0.55).min(1.0));
    // The sun itself.
    c.mix(&LinearRgba::rgb(1.0, 0.97, 0.88), smooth(0.99990, 0.99996, near))
}

/// One sRGB byte to linear 0..1, by table: the world and home builders colour millions of
/// vertices this way, and a powf per channel added up to a few hundred ms of startup.
pub fn srgb_u8_to_linear(v: u8) -> f32 {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| Color::srgb_u8(i as u8, 0, 0).to_linear().red))[v as usize]
}

/// Linear 0..1 to sRGB 0..1 by table (4096 steps: finer than the 8-bit output), instead of a powf
/// per channel per pixel.
fn linear_to_srgb(v: f32) -> f32 {
    static LUT: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    let lut = LUT.get_or_init(|| (0..4096).map(|i| Srgba::from(LinearRgba::rgb(i as f32 / 4095.0, 0.0, 0.0)).red).collect());
    lut[(v.clamp(0.0, 1.0) * 4095.0 + 0.5) as usize]
}

fn sky_texture() -> Image {
    let (w, h) = (SKY_PX.x as usize, SKY_PX.y as usize);
    let mut data = vec![0u8; w * h * 4];
    // Fill one band of rows, starting at absolute row `y0`.
    let fill = |chunk: &mut [u8], y0: usize| {
        for (i, px) in chunk.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % w, y0 + i / w);
            let lin = sky_colour(sky_dir((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32));
            let c = Srgba::new(linear_to_srgb(lin.red), linear_to_srgb(lin.green), linear_to_srgb(lin.blue), 1.0);
            // A speck of dither keeps the gradient from banding.
            let dither = ((x * 7919 + y * 6007) % 17) as f32 / 17.0 - 0.5;
            let byte = |v: f32| (v * 255.0 + dither + 0.5).clamp(0.0, 255.0) as u8;
            px.copy_from_slice(&[byte(c.red), byte(c.green), byte(c.blue), 255]);
        }
    };
    let rows = h.div_ceil(8);
    // Browser wasm has no threads; fill serially. Native splits it across a few threads.
    #[cfg(target_arch = "wasm32")]
    fill(&mut data, 0);
    #[cfg(not(target_arch = "wasm32"))]
    {
        // A few threads: this is a million and a quarter pixels of noise.
        std::thread::scope(|scope| {
            for (band, chunk) in data.chunks_mut(rows * w * 4).enumerate() {
                let fill = &fill;
                scope.spawn(move || fill(chunk, band * rows));
            }
        });
    }
    let _ = rows;
    Image::new(Extent3d { width: SKY_PX.x, height: SKY_PX.y, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD)
}

fn sky(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, images: &mut Assets<Image>) {
    let (rings, segs) = (32, 96);
    let r = 6000.0;
    let mut pos = Vec::new();
    let mut uv = Vec::new();
    let mut idx = Vec::new();
    for i in 0..=rings {
        for j in 0..=segs {
            let (u, v) = (j as f32 / segs as f32, i as f32 / rings as f32);
            pos.push((sky_dir(u, v) * r).to_array());
            uv.push([u, v]);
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
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    m.insert_indices(Indices::U32(idx));
    let mat = mats.add(StandardMaterial { base_color: Color::WHITE, base_color_texture: Some(images.add(sky_texture())), unlit: true, fog_enabled: false, cull_mode: None, ..default() });
    commands.spawn((Sky, Mesh3d(meshes.add(m)), MeshMaterial3d(mat), NotShadowCaster, Transform::default()));
}

/// A touch more colour on top of the tone mapping.
fn grading() -> ColorGrading {
    let mut g = ColorGrading::default();
    g.global.post_saturation = 1.1;
    g
}

fn sky_follow(cam: Query<&Transform, (With<Camera3d>, Without<Sky>)>, mut sky: Query<&mut Transform, With<Sky>>) {
    if let (Ok(c), Ok(mut s)) = (cam.single(), sky.single_mut()) {
        s.translation = Vec3::new(c.translation.x, 0.0, c.translation.z);
    }
}

/// Click the "i" button to show or hide the help bar.
fn info_button(inter: Query<&Interaction, (Changed<Interaction>, With<InfoButton>)>, mut ui: ResMut<Ui>) {
    for i in &inter {
        if *i == Interaction::Pressed {
            ui.show_help = !ui.show_help;
            ui.help_auto = false;
        }
    }
}

/// Click the top-right button to toggle mute, and keep its label in step with the state
/// (which the N key can also change).
fn mute_button(inter: Query<&Interaction, (Changed<Interaction>, With<MuteButton>)>, mut muted: ResMut<Muted>, mut glyph: Query<&mut Text, With<MuteGlyph>>) {
    for i in &inter {
        if *i == Interaction::Pressed {
            muted.0 = !muted.0;
        }
    }
    if let Ok(mut t) = glyph.single_mut() {
        let want = if muted.0 { "MUTED" } else { "SOUND" };
        if t.0 != want {
            t.0 = want.into();
        }
    }
}

fn controls(keys: &ButtonInput<KeyCode>, pad: &touch::TouchPad) -> Controls {
    let down = |k: &[KeyCode]| k.iter().any(|k| keys.pressed(*k));
    let mut c = Controls {
        throttle: if down(&[KeyCode::KeyW, KeyCode::ArrowUp]) { 1.0 } else { 0.0 },
        brake: if down(&[KeyCode::KeyS, KeyCode::ArrowDown]) { 1.0 } else { 0.0 },
        steer: 0.0,
        handbrake: down(&[KeyCode::Space]),
        shift_up: keys.just_pressed(KeyCode::KeyE),
        shift_down: keys.just_pressed(KeyCode::KeyQ),
        ignition: keys.just_pressed(KeyCode::Enter),
        wake: keys.any_just_pressed([KeyCode::KeyW, KeyCode::ArrowUp, KeyCode::KeyS, KeyCode::ArrowDown]),
    };
    if down(&[KeyCode::KeyA, KeyCode::ArrowLeft]) {
        c.steer -= 1.0;
    }
    if down(&[KeyCode::KeyD, KeyCode::ArrowRight]) {
        c.steer += 1.0;
    }
    c.steer = (c.steer + pad.steer).clamp(-1.0, 1.0);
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

#[allow(clippy::too_many_arguments)]
fn drive(time: Res<Time>, keys: Res<ButtonInput<KeyCode>>, pad: Res<touch::TouchPad>, map: Res<MapRes>, ui: Res<Ui>, garage: Res<garage::Garage>, settings: Res<settings::Settings>, weather: Option<Res<weather::Weather>>, mut cars: Query<&mut Car>, mut scripted: Local<Scripted>) {
    let Ok(mut car) = cars.single_mut() else { return };
    car.wet = weather.map_or(0.0, |w| w.now);
    car.solid_trees = settings.solid_trees;
    car.real_brakes = settings.real_brakes;
    let dt = time.delta_secs().min(0.05);
    let c = if ui.show_map || garage.open || settings.open { Controls::default() } else { scripted.controls(dt, &car).unwrap_or_else(|| controls(&keys, &pad)) };
    // The hardest knock of this frame, for the crash sound and the camera.
    car.impact = 0.0;
    // In the garage the car stands still on its spot in the room (it would coast out otherwise);
    // the engine keeps idling.
    let parked = garage.open.then_some((car.pos, car.heading));
    // Small fixed steps keep the tyres stable.
    let n = (dt / 0.004).ceil().max(1.0) as usize;
    for i in 0..n {
        let mut ci = c;
        if i > 0 {
            // One press acts once a frame, not once a substep (Enter would stop the engine in
            // substep 0 and crank it again in substep 1).
            ci.shift_up = false;
            ci.shift_down = false;
            ci.ignition = false;
            ci.wake = false;
        }
        car.step(dt / n as f32, ci, &map.0);
    }
    if let Some((pos, heading)) = parked {
        car.pos = pos;
        car.heading = heading;
        car.vel = Vec2::ZERO;
        car.yaw_rate = 0.0;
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
            if building.plant {
                continue;
            }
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
    /// Seconds the camera keeps looking back after reversing.
    reverse_latch: f32,
    /// The garage camera's current shot, easing towards the one asked for; None outside the garage.
    show: Option<garage::Shot>,
}

/// The garage camera: eases to the shot of the part last changed (plus any drag/keys orbit),
/// kept inside the room's walls, and framed to the right of the 360 px garage panel.
#[allow(clippy::too_many_arguments)]
fn showroom_camera(s: &mut ChaseCam, want: &garage::Shot, orbit: &Orbit, car: &Car, dt: f32, aspect: f32, panel: f32, t: &mut Transform, proj: &mut Projection) {
    use std::f32::consts::{PI, TAU};
    let ease = |rate: f32| 1.0 - (-rate * dt).exp();
    let mut goal = *want;
    goal.yaw += orbit.yaw;
    goal.pitch = (goal.pitch + orbit.pitch).clamp(-0.1, 1.3);
    // Arriving from the road: start where the chase camera was so the view swings round.
    let cur = s.show.get_or_insert(garage::Shot { yaw: s.yaw + orbit.yaw - car.heading, pitch: 0.25 + orbit.pitch, dist: s.back.max(4.0), fwd: 0.0, side: 0.0, up: 1.0 });
    let k = ease(4.5);
    let turn = (goal.yaw - cur.yaw + PI).rem_euclid(TAU) - PI;
    cur.yaw += turn * k;
    cur.pitch += (goal.pitch - cur.pitch) * k;
    cur.dist += (goal.dist - cur.dist) * k;
    cur.fwd += (goal.fwd - cur.fwd) * k;
    cur.side += (goal.side - cur.side) * k;
    cur.up += (goal.up - cur.up) * k;
    let cur = *cur;

    // Car frame on the ground: forward, right (the garage room's +X and +Z).
    let fwd = car.forward();
    let (f3, r3) = (Vec3::new(fwd.x, 0.0, fwd.y), Vec3::new(fwd.perp().x, 0.0, fwd.perp().y));
    let base = Vec3::new(car.pos.x, car::layer_road_top(), car.pos.y);
    let target = base + f3 * cur.fwd + r3 * cur.side + Vec3::Y * cur.up;
    // Direction from the target to the eye, in the car frame (x forward, z right).
    let yaw = cur.yaw;
    let (ps, pc) = cur.pitch.sin_cos();
    let u = Vec3::new(-yaw.cos() * pc, ps, -yaw.sin() * pc);
    // Stay inside the room (x -9..9, z -6..6, ceiling 4 m) with a little margin.
    let tl = Vec3::new(cur.fwd, cur.up, cur.side);
    let mut d = cur.dist;
    for (p, du, lim) in [(tl.x, u.x, 8.5), (tl.z, u.z, 5.5)] {
        if du.abs() > 1e-4 {
            d = d.min(((lim * du.signum()) - p) / du);
        }
    }
    if u.y > 1e-4 {
        d = d.min((3.6 - tl.y) / u.y);
    }
    let d = d.max(1.2);
    let mut eye = target + f3 * (u.x * d) + r3 * (u.z * d) + Vec3::Y * (u.y * d);
    eye.y = eye.y.max(0.18);
    // Look a little to the left of the target so the car sits in the middle of the free screen
    // to the right of the panel.
    let fov = 50f32.to_radians();
    let view = (target - eye).normalize_or_zero();
    let right = view.cross(Vec3::Y).normalize_or_zero();
    let shift = panel * (fov * 0.5).tan() * aspect * target.distance(eye);
    *t = Transform::from_translation(eye).looking_at(target - right * shift, Vec3::Y);
    if let Projection::Perspective(p) = proj {
        p.fov = fov;
    }
}

/// Drag with the left mouse button to orbit the camera around the car.
/// The offset eases back to behind the car once you drive on.
/// In the garage, picking an option drops the drag offset (the camera swings to that part's shot),
/// and A/D or the arrow keys spin the view as well.
#[allow(clippy::too_many_arguments)]
fn orbit_input(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    touches: Res<Touches>,
    ui_scale: Res<UiScale>,
    garage: Res<garage::Garage>,
    cars: Query<&Car>,
    windows: Query<&Window>,
    mut orbit: ResMut<Orbit>,
    mut shot_gen: Local<u32>,
    mut drag_ok: Local<bool>,
) {
    if garage.shot_gen != *shot_gen {
        *shot_gen = garage.shot_gen;
        *orbit = Orbit::default();
    }
    if garage.open {
        let dt = time.delta_secs().clamp(0.001, 0.05);
        let left = keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) as i32 as f32;
        let right = keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) as i32 as f32;
        let up = keys.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]) as i32 as f32;
        let down = keys.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]) as i32 as f32;
        orbit.yaw = (orbit.yaw + (left - right) * 1.6 * dt).rem_euclid(std::f32::consts::TAU);
        orbit.pitch = (orbit.pitch + (up - down) * 0.8 * dt).clamp(-0.25, 1.2);
    }
    // A press on the garage panel is a button click, not a drag. The press frame's motion is
    // the pointer travelling to the button, so it never counts either.
    let panel = windows.single().map(|w| garage::panel_width(w.width(), ui_scale.0)).unwrap_or(garage::PANEL_WIDTH * ui_scale.0);
    if buttons.just_pressed(MouseButton::Left) {
        let on_panel = garage.open && windows.single().ok().and_then(|w| w.cursor_position()).is_some_and(|c| c.x < panel);
        *drag_ok = !on_panel;
    }
    // A finger on the picture (not on the on-screen buttons, which the page keeps) drags the view
    // like the mouse. On the garage panel it scrolls through the options instead.
    let finger = touches.iter().find(|t| !(garage.open && t.start_position().x < panel));
    let dragging = (buttons.pressed(MouseButton::Left) && *drag_ok && !buttons.just_pressed(MouseButton::Left)) || finger.is_some();
    if dragging {
        let d = finger.map_or(motion.delta, |t| t.delta() * 1.4);
        orbit.yaw -= d.x * 0.006;
        orbit.pitch = (orbit.pitch - d.y * 0.006).clamp(-0.25, 1.2);
        orbit.yaw = orbit.yaw.rem_euclid(std::f32::consts::TAU);
    } else if let Ok(car) = cars.single() {
        // Recenter only while moving, so a parked view stays where you left it.
        if car.speed() > 3.0 {
            let dt = time.delta_secs().clamp(0.001, 0.05);
            let ease = 1.0 - (-1.5 * dt).exp();
            let turn = (-orbit.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            orbit.yaw += turn * ease;
            orbit.pitch += -orbit.pitch * ease;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn follow_camera(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    ui: Res<Ui>,
    map: Res<MapRes>,
    orbit: Res<Orbit>,
    garage: Res<garage::Garage>,
    windows: Query<&Window>,
    ui_scale: Res<UiScale>,
    cars: Query<&Car>,
    mut cam: Query<(&mut Transform, &mut Projection), With<Camera3d>>,
    mut s: Local<ChaseCam>,
) {
    let (Ok(car), Ok((mut t, mut proj))) = (cars.single(), cam.single_mut()) else { return };
    let dt = time.delta_secs().clamp(0.001, 0.05);
    let ease = |rate: f32| 1.0 - (-rate * dt).exp();
    if garage.open {
        let aspect = windows.single().map(|w| w.width() / w.height().max(1.0)).unwrap_or(1.6);
        let panel = windows.single().map(|w| garage::panel_width(w.width(), ui_scale.0) * 0.5 / (w.width() * 0.5).max(1.0)).unwrap_or(0.25);
        showroom_camera(&mut s, &garage.shot, &orbit, car, dt, aspect, panel, &mut t, &mut proj);
        return;
    }
    if s.show.take().is_some() {
        // Leaving the garage: pick the chase camera up again from behind the car.
        s.ready = false;
    }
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
    // Hold V to glance back over the car; reversing looks back too (latched a moment so it does
    // not flick as the car stops).
    if car.gear == -1 && car.speed() < -1.5 {
        s.reverse_latch = 0.6;
    } else {
        s.reverse_latch = (s.reverse_latch - dt).max(0.0);
    }
    let look_back = keys.pressed(KeyCode::KeyV) || (s.reverse_latch > 0.0 && car.gear == -1);
    // In a slide, look partly where the car is going, so you can see it.
    let mut want = car.heading;
    if look_back {
        want += std::f32::consts::PI;
    } else if car.speed() > 4.0 {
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
        let yaw = s.yaw + orbit.yaw;
        let f3 = Vec3::new(yaw.cos(), 0.0, yaw.sin());
        let anchor = base + Vec3::Y * 1.35;
        let dist = s.back + s.lag;
        let (ps, pc) = orbit.pitch.sin_cos();
        let mut eye = base - f3 * (dist * pc) + Vec3::Y * (s.height + dist * ps);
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

#[allow(clippy::too_many_arguments)]
fn hud(
    map: Res<MapRes>,
    ui: Res<Ui>,
    garage: Res<garage::Garage>,
    cars: Query<&Car>,
    mut speed: Query<&mut Text, (With<Speed>, Without<Gear>, Without<Street>, Without<Area>)>,
    mut gear: Query<&mut Text, (With<Gear>, Without<Speed>, Without<Street>, Without<Area>)>,
    mut street: Query<&mut Text, (With<Street>, Without<Speed>, Without<Gear>, Without<Area>)>,
    mut area: Query<&mut Text, (With<Area>, Without<Speed>, Without<Gear>, Without<Street>)>,
    mut ticks: Query<(&RpmTick, &mut BackgroundColor)>,
    mut panel: Query<&mut Visibility, (With<StreetPanel>, Without<Help>, Without<InfoButton>)>,
    mut help: Query<&mut Visibility, (With<Help>, Without<InfoButton>)>,
    mut info: Query<&mut Visibility, With<InfoButton>>,
) {
    let Ok(car) = cars.single() else { return };
    let kmh = (car.speed().abs() * 3.6).round();
    if let Ok(mut t) = speed.single_mut() {
        t.set_if_neq(Text::new(format!("{kmh}")));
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
        // Engine off (not cranking): say so, the clearest cue that W or Enter is needed.
        let label = if !car.engine_on && car.crank <= 0.0 { "OFF".to_string() } else { format!("{mode}{g}") };
        t.set_if_neq(Text::new(label));
    }
    for (tick, mut colour) in &mut ticks {
        let red = tick.0 >= car::REDLINE - 300.0;
        let c = match (tick.0 <= car.rpm, red) {
            (true, true) => Color::srgb(1.0, 0.12, 0.10),
            (true, false) if tick.0 > 5000.0 => Color::srgb(1.0, 0.70, 0.30),
            (true, false) => Color::srgb(0.95, 0.96, 1.0),
            (false, true) => Color::srgba(0.9, 0.1, 0.1, 0.35),
            (false, false) => Color::srgba(1.0, 1.0, 1.0, 0.14),
        };
        colour.set_if_neq(BackgroundColor(c));
    }
    if ui.frame % 10 == 0 {
        let m = &map.0;
        let name = if home::in_home_zone(car.pos) {
            Some("Strada Mare".to_string())
        } else {
            m.road_at(car.pos).map(|r| r.name.clone()).filter(|n| !n.is_empty()).or_else(|| m.nearest_road(car.pos, 25.0).map(|r| r.2.name.clone()).filter(|n| !n.is_empty()))
        };
        let place = m
            .places
            .iter()
            .filter(|p| matches!(p.kind.as_str(), "suburb" | "village" | "hamlet"))
            .min_by(|a, b| a.pos.distance_squared(car.pos).total_cmp(&b.pos.distance_squared(car.pos)));
        let place = place.map(|p| p.name.clone()).unwrap_or_default();
        // Off the named roads, the district moves up into the big line.
        let (top, under) = match name {
            Some(name) => (name, place),
            None => (place, String::new()),
        };
        if let Ok(mut v) = panel.single_mut() {
            v.set_if_neq(if top.is_empty() || garage.open { Visibility::Hidden } else { Visibility::Inherited });
        }
        if let Ok(mut t) = street.single_mut() {
            t.set_if_neq(Text::new(top));
        }
        if let Ok(mut t) = area.single_mut() {
            t.set_if_neq(Text::new(under));
        }
    }
    if let Ok(mut v) = help.single_mut() {
        // The garage hides the help bar and its button so they do not cover the car.
        v.set_if_neq(if ui.show_help && !garage.open { Visibility::Inherited } else { Visibility::Hidden });
    }
    if let Ok(mut v) = info.single_mut() {
        v.set_if_neq(if garage.open { Visibility::Hidden } else { Visibility::Inherited });
    }
}

fn minimap(
    ui: Res<Ui>,
    cars: Query<&Car>,
    trial: Res<game::Trial>,
    mut img: Query<&mut Node, (With<MiniImage>, Without<MiniArrow>, Without<MiniGate>)>,
    mut arrow: Query<&mut UiTransform, With<MiniArrow>>,
    mut gate: Query<(&mut Node, &mut Visibility), (With<MiniGate>, Without<MiniImage>)>,
) {
    let Ok(car) = cars.single() else { return };
    let full = ui.view.scale / MINI_METRES_PER_PX * ui.mini_zoom;
    let px = ui.view.px(car.pos) * full;
    // The border takes 3 points off each side of the window.
    let half = MINI / 2.0 - 3.0;
    if let Ok(mut n) = img.single_mut() {
        // Keep the map picture sized to the current zoom, then slide the car to the centre.
        n.width = Val::Px(ui.view.size.x as f32 * full);
        n.height = Val::Px(ui.view.size.y as f32 * full);
        n.left = Val::Px(half - px.x);
        n.top = Val::Px(half - px.y);
    }
    if let Ok(mut t) = arrow.single_mut() {
        t.rotation = Rot2::radians(car.heading + std::f32::consts::FRAC_PI_2);
    }
    if let Ok((mut n, mut vis)) = gate.single_mut() {
        let want = if let Some(g) = trial.next_gate() {
            // Offset from the car on the minimap, kept inside its edge.
            let d = ui.view.px(g) * full - px;
            let edge = half - 9.0;
            let d = d * (edge / d.abs().max_element().max(edge));
            let (left, top) = (Val::Px(half + d.x - 7.0), Val::Px(half + d.y - 7.0));
            if n.left != left || n.top != top {
                n.left = left;
                n.top = top;
            }
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        vis.set_if_neq(want);
    }
}

#[allow(clippy::too_many_arguments)]
fn big_map(
    mut ui: ResMut<Ui>,
    windows: Query<&Window>,
    buttons: Res<ButtonInput<MouseButton>>,
    touches: Res<Touches>,
    ui_scale: Res<UiScale>,
    map: Res<MapRes>,
    mut cars: Query<&mut Car>,
    mut root: Query<&mut Visibility, With<BigMap>>,
    mut img: Query<&mut Node, (With<BigImage>, Without<BigArrow>, Without<BigAt>)>,
    mut arrow: Query<(&mut Node, &mut UiTransform), (With<BigArrow>, Without<BigImage>, Without<BigAt>)>,
    mut pinned: Query<(&BigAt, &mut Node), (Without<BigImage>, Without<BigArrow>)>,
) {
    if let Ok(mut v) = root.single_mut() {
        *v = if ui.show_map { Visibility::Inherited } else { Visibility::Hidden };
    }
    if !ui.show_map {
        return;
    }
    let Ok(win) = windows.single() else { return };
    let view = ui.view;
    // In UI points: the window shrunk by the HUD scale (see touch::ui_scale).
    let k = ui_scale.0.max(0.1);
    let room = Vec2::new(win.width() / k - BIG_SIDE - 30.0, win.height() / k - 60.0);
    let picture = view.size.as_vec2();
    let scale = (room / picture).min_element();
    let shown = picture * scale;
    let at = Vec2::new(BIG_SIDE, 30.0) + (room - shown) / 2.0;
    // World metres to window points.
    let screen = |world: Vec2| at + view.px(world) * scale;
    // Pins first, in number order, so home stays put and neighbours slide until both can be read.
    let mut marks: Vec<_> = pinned.iter_mut().collect();
    marks.sort_by_key(|m| m.0.pin);
    let mut taken: Vec<Vec2> = Vec::new();
    for (mark, mut n) in marks {
        let mut centre = screen(mark.world);
        if mark.pin.is_some() {
            while let Some(other) = taken.iter().find(|o| o.distance(centre) < 22.0) {
                centre.x = other.x + 23.0;
            }
            taken.push(centre);
        }
        let p = centre - mark.size / 2.0;
        n.left = Val::Px(p.x);
        n.top = Val::Px(p.y);
    }
    if let Ok(mut n) = img.single_mut() {
        n.left = Val::Px(at.x);
        n.top = Val::Px(at.y);
        n.width = Val::Px(shown.x);
        n.height = Val::Px(shown.y);
    }
    let Ok(mut car) = cars.single_mut() else { return };
    let cp = screen(car.pos);
    if let Ok((mut n, mut t)) = arrow.single_mut() {
        n.left = Val::Px(cp.x - 15.0);
        n.top = Val::Px(cp.y - 15.0);
        t.rotation = Rot2::radians(car.heading + std::f32::consts::FRAC_PI_2);
    }
    let tap = touches.iter_just_pressed().next().map(|t| t.position());
    let click = if buttons.just_pressed(MouseButton::Left) { win.cursor_position() } else { tap };
    if let Some(cur) = click.map(|c| c / k) {
        let world = view.origin + (cur - at) / scale * view.scale;
        // Reach 40 UI points round the finger, at least 300 m: the whole-map picture is ~30 m per point.
        let reach = (40.0 * view.scale / scale).max(300.0);
        if let Some((p, d, _)) = map.0.nearest_road(world, reach) {
            car.place(p, d.y.atan2(d.x));
            ui.show_map = false;
        }
    }
}

/// Tell the page which screen is up, so its touch buttons match (see touch.rs).
fn touch_mode(ui: Res<Ui>, garage: Res<garage::Garage>, settings: Res<settings::Settings>, mut last: Local<String>) {
    let mode = if garage.open { "garage" } else if settings.open { "settings" } else if ui.show_map { "map" } else { "drive" };
    touch::report_mode(mode, &mut last);
}

#[allow(clippy::too_many_arguments)]
fn keys(time: Res<Time>, keys: Res<ButtonInput<KeyCode>>, mut ui: ResMut<Ui>, map: Res<MapRes>, garage: Res<garage::Garage>, settings: Res<settings::Settings>, mut cars: Query<&mut Car>, mut muted: ResMut<Muted>, mut windows: Query<&mut Window>) {
    ui.frame += 1;
    // Controls stay on screen at all times (user request); H still toggles them by hand.
    let Ok(mut car) = cars.single_mut() else { return };
    if keys.just_pressed(KeyCode::KeyN) {
        muted.0 = !muted.0;
    }
    if keys.just_pressed(KeyCode::KeyF) {
        if let Ok(mut w) = windows.single_mut() {
            w.mode = if w.mode == WindowMode::Windowed { WindowMode::BorderlessFullscreen(MonitorSelection::Current) } else { WindowMode::Windowed };
        }
    }
    // The garage has its own keys (K/Esc, A/D spin): the driving ones wait until it closes, so a
    // stray G cannot overwrite home and 1-9 cannot teleport the car out of the room.
    if garage.open || settings.open {
        return;
    }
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
    // Minimap zoom: `]` zooms in, `[` zooms out.
    if keys.just_pressed(KeyCode::BracketRight) {
        ui.mini_zoom = (ui.mini_zoom * 1.3).min(4.0);
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        ui.mini_zoom = (ui.mini_zoom / 1.3).max(0.4);
    }
    if keys.just_pressed(KeyCode::KeyT) {
        car.automatic = !car.automatic;
        if car.gear == 0 {
            car.gear = 1;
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
fn debug_car(ui: Res<Ui>, cars: Query<&Car>) {
    if std::env::var("GTI_DEBUG").is_err() {
        return;
    }
    if ui.frame % 20 == 0 {
        if let Ok(c) = cars.single() {
            eprintln!("f{} pos=({:.1},{:.1}) vx={:.2} gear={} on_road={} eng={}", ui.frame, c.pos.x, c.pos.y, c.speed(), c.gear, c.on_road, c.engine_on);
        }
    }
}

// Browser build has no off-screen save or process exit; the shot harness is desktop-only.
#[cfg(target_arch = "wasm32")]
fn shots() {}

#[cfg(not(target_arch = "wasm32"))]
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

/// Open ground on the map picture.
const FIELD: [u8; 3] = [176, 186, 136];

/// A canvas for the map picture with soft-edged drawing.
struct Paint {
    w: usize,
    h: usize,
    px: Vec<[u8; 3]>,
}

impl Paint {
    fn blend(&mut self, x: usize, y: usize, c: [u8; 3], a: f32) {
        let p = &mut self.px[y * self.w + x];
        for i in 0..3 {
            p[i] = (p[i] as f32 + (c[i] as f32 - p[i] as f32) * a.min(1.0) + 0.5) as u8;
        }
    }

    /// Fills a ring given in pixels, with anti-aliased edges.
    fn fill(&mut self, ring: &[Vec2], c: [u8; 3]) {
        const SUB: usize = 3;
        let (lo, hi) = ring.iter().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        if hi.x < 0.0 || hi.y < 0.0 || lo.x >= self.w as f32 || lo.y >= self.h as f32 {
            return;
        }
        let x0 = lo.x.max(0.0) as usize;
        let x1 = (hi.x.ceil() as usize).min(self.w);
        let mut cover = vec![0.0f32; x1.saturating_sub(x0)];
        let mut xs = Vec::new();
        for y in lo.y.max(0.0) as usize..(hi.y.ceil() as usize).min(self.h) {
            cover.fill(0.0);
            for sub in 0..SUB {
                let fy = y as f32 + (sub as f32 + 0.5) / SUB as f32;
                xs.clear();
                for i in 0..ring.len() {
                    let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                    if (a.y > fy) != (b.y > fy) {
                        xs.push(a.x + (fy - a.y) / (b.y - a.y) * (b.x - a.x));
                    }
                }
                xs.sort_by(f32::total_cmp);
                for pair in xs.chunks_exact(2) {
                    let (a, b) = (pair[0].max(x0 as f32), pair[1].min(x1 as f32));
                    for x in a as usize..(b.ceil() as usize).min(x1) {
                        cover[x - x0] += (b.min(x as f32 + 1.0) - a.max(x as f32)).max(0.0) / SUB as f32;
                    }
                }
            }
            for (i, k) in cover.iter().enumerate() {
                if *k > 0.0 {
                    self.blend(x0 + i, y, c, *k);
                }
            }
        }
    }

    /// A round-ended line `width` pixels wide along points given in pixels.
    fn line(&mut self, pts: &[Vec2], width: f32, c: [u8; 3]) {
        let r = (width / 2.0).max(0.5);
        for s in pts.windows(2) {
            let (a, b) = (s[0], s[1]);
            let (lo, hi) = (a.min(b) - r - 1.0, a.max(b) + r + 1.0);
            if hi.x < 0.0 || hi.y < 0.0 || lo.x >= self.w as f32 || lo.y >= self.h as f32 {
                continue;
            }
            for y in lo.y.max(0.0) as usize..(hi.y.ceil() as usize).min(self.h) {
                for x in lo.x.max(0.0) as usize..(hi.x.ceil() as usize).min(self.w) {
                    let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let k = r + 0.5 - map::closest_on_segment(p, a, b).distance(p);
                    // The joint between two segments is drawn twice, so keep the edge firm.
                    if k > 0.0 {
                        self.blend(x, y, c, k);
                    }
                }
            }
        }
    }
}

/// The map as a picture: fields, parks, water, buildings and roads with dark edges.
fn map_picture(map: &Map, view: MapView) -> Image {
    let (w, h) = (view.size.x as usize, view.size.y as usize);
    let mut paint = Paint { w, h, px: vec![FIELD; w * h] };
    let to_px = |pts: &[Vec2]| pts.iter().map(|p| view.px(*p)).collect::<Vec<_>>();
    for l in &map.land {
        let c = match l.kind {
            map::LandKind::Forest => [124, 160, 104],
            map::LandKind::Grass | map::LandKind::Cemetery | map::LandKind::Pitch => [158, 192, 124],
            map::LandKind::Residential => [222, 214, 196],
            map::LandKind::Industrial => [206, 196, 198],
            map::LandKind::Parking => [200, 198, 192],
            map::LandKind::Farmland => [192, 190, 138],
            _ => [170, 188, 126],
        };
        paint.fill(&to_px(&l.ring), c);
    }
    for r in &map.water {
        paint.fill(&to_px(r), [112, 164, 204]);
    }
    for (width, pts) in &map.rivers {
        paint.line(&to_px(pts), width.max(5.0) / view.scale, [112, 164, 204]);
    }
    for b in &map.buildings {
        let ring = to_px(&b.ring);
        let colour = if b.kind == map::BuildingKind::Church { [150, 92, 80] } else { [176, 150, 130] };
        paint.fill(&ring, colour);
        let mut edge = ring.clone();
        edge.extend(ring.first().copied());
        paint.line(&edge, 1.0, [150, 128, 112]);
    }
    // Colour, width in metres, and how important: dark edges go under all the fills,
    // and bigger roads are painted over smaller ones.
    let style = |kind: map::RoadKind| {
        use map::RoadKind::*;
        match kind {
            Motorway => Some(([240, 168, 72], 20.0, 6)),
            Primary => Some(([250, 208, 98], 15.0, 5)),
            Secondary => Some(([252, 224, 130], 13.0, 4)),
            Tertiary => Some(([255, 240, 180], 11.0, 3)),
            Residential => Some(([255, 255, 255], 7.5, 2)),
            Service => Some(([250, 250, 246], 4.5, 1)),
            Track => Some(([152, 122, 86], 2.6, 0)),
            _ => None,
        }
    };
    for r in &map.roads {
        if let Some((_, width, rank)) = style(r.kind) {
            if rank > 0 {
                paint.line(&to_px(&r.pts), width / view.scale + 2.4, [132, 122, 108]);
            }
        }
    }
    for pass in 0..=6 {
        for r in &map.roads {
            if let Some((c, width, rank)) = style(r.kind) {
                if rank == pass {
                    paint.line(&to_px(&r.pts), width / view.scale, c);
                }
            }
        }
    }
    let data: Vec<u8> = paint.px.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect();
    Image::new(Extent3d { width: view.size.x, height: view.size.y, depth_or_array_layers: 1 }, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map holding one 10 m cube, from x 10 to 20 and z -5 to 5, `height` tall.
    fn one_building(height: f32) -> Map {
        let mut b = b"GTIMAP2\0".to_vec();
        b.extend(0u32.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b.extend(height.to_le_bytes());
        b.push(0);
        b.extend(4u32.to_le_bytes());
        for v in [10f32, -5.0, 20.0, -5.0, 20.0, 5.0, 10.0, 5.0] {
            b.extend(v.to_le_bytes());
        }
        // Water, rivers, land, trees, signals, places, traffic calming: none.
        for _ in 0..7 {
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
    fn map_picture_covers_the_map_finely() {
        let v = MapView::of(Vec2::new(1900.0, -1100.0), Vec2::new(8200.0, 3900.0));
        assert_eq!(v.scale, MAP_FINEST);
        assert!(v.contains(Vec2::new(1900.0, -1100.0)) && v.contains(Vec2::new(8200.0, 3900.0)));
        let big = MapView::of(Vec2::splat(-12_000.0), Vec2::splat(12_000.0));
        assert!(big.size.max_element() <= MAP_MAX_PX as u32 + 1);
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

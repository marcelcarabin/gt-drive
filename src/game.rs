//! The game loop: a time-trial round Moșnița Veche. Press B to start; drive through the
//! glowing gates in order; the clock runs until the last one. The best lap is kept for the
//! session, and the top speed you reach is shown as a speed trap.

use crate::car::Car;
use crate::{MapRes, Ui, GTI_RED, PANEL};
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use std::f32::consts::FRAC_PI_2;

/// How close the car's centre must come to a gate's centre to clip it, metres.
const GATE_R: f32 = 8.0;
/// The gate ring: major radius (the hole) and tube thickness, metres.
const RING_R: f32 = 4.2;
const TUBE_R: f32 = 0.28;
/// The gate's centre sits this high, so the ring arches over the road.
const GATE_Y: f32 = 2.6;

/// The landmarks that make the lap, as indices into `crate::LANDMARKS`. A loop that stays on
/// real streets: Lidl, La Mădău, Playland, Cartier Tineret, the church, the school, back west.
const ROUTE: [usize; 6] = [0, 1, 3, 5, 2, 4];

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    /// Running since the clock started, at the given checkpoint index.
    Running,
    /// Showing the result for a short while.
    Finished(f32),
}

#[derive(Resource)]
pub struct Trial {
    phase: Phase,
    gates: Vec<Vec2>,
    next: usize,
    clock: f32,
    best: Option<f32>,
    /// Fastest speed seen this session, km/h: the speed trap.
    top_kmh: f32,
    /// Seconds left to show a finished result.
    banner: f32,
}

impl Trial {
    /// Where the next gate stands while a trial runs, for the minimap.
    pub fn next_gate(&self) -> Option<Vec2> {
        if self.phase == Phase::Running { self.gates.get(self.next).copied() } else { None }
    }
}

impl Default for Trial {
    fn default() -> Trial {
        Trial { phase: Phase::Idle, gates: Vec::new(), next: 0, clock: 0.0, best: None, top_kmh: 0.0, banner: 0.0 }
    }
}

/// A gate in the world and its order on the lap.
#[derive(Component)]
struct Gate(usize);

/// HUD lines, built once.
#[derive(Component)]
struct TrialClock;
#[derive(Component)]
struct TrialInfo;
#[derive(Component)]
struct TrialPanel;

#[derive(Resource)]
struct GateAssets {
    ring: Handle<Mesh>,
    next: Handle<StandardMaterial>,
    later: Handle<StandardMaterial>,
    done: Handle<StandardMaterial>,
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Trial>().add_systems(Update, (start_stop, run_trial).chain());
}

/// Built at startup, after the HUD exists, so the font and the map are ready.
pub fn build(mut commands: Commands, ui: Res<Ui>, map: Res<MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut trial: ResMut<Trial>) {
    // Snap each route landmark to the nearest drivable road.
    trial.gates = ROUTE
        .iter()
        .filter_map(|&i| {
            let (_, lat, lon, _) = crate::LANDMARKS[i];
            let pin = crate::proj(lat, lon);
            // Phones: skip checkpoints outside the cropped map (see touch::lite).
            map.0.nearest_road(pin, 600.0).map(|(p, _, _)| p).filter(|p| !crate::touch::lite() || crate::map::in_lite_zone(*p))
        })
        .collect();

    let mut emissive = |r: f32, g: f32, b: f32| {
        mats.add(StandardMaterial { base_color: Color::srgb(r * 0.1, g * 0.1, b * 0.1), emissive: LinearRgba::rgb(r, g, b), ..default() })
    };
    commands.insert_resource(GateAssets {
        ring: meshes.add(Torus { minor_radius: TUBE_R, major_radius: RING_R }),
        next: emissive(0.3, 6.0, 1.2),  // the one to aim for: bright green
        later: emissive(5.0, 3.2, 0.3), // the rest: amber
        done: emissive(1.2, 0.15, 0.15),
    });

    // HUD panel, top centre, hidden until a trial runs.
    let tf = |size: f32| TextFont { font: ui.font.clone().into(), font_size: bevy::text::FontSize::Px(size), ..default() };
    let shadow = TextShadow { offset: Vec2::splat(1.5), color: Color::srgba(0.0, 0.0, 0.0, 0.7) };
    commands
        .spawn((
            TrialPanel,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(18.0),
                left: Val::Percent(50.0),
                margin: UiRect::left(Val::Px(-130.0)),
                width: Val::Px(260.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(2.0),
                padding: UiRect::axes(Val::Px(16.0), Val::Px(8.0)),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(10.0)),
                ..default()
            },
            BackgroundColor(PANEL),
            BorderColor::all(GTI_RED),
            Visibility::Hidden,
        ))
        .with_children(|p| {
            p.spawn((TrialClock, Text::new("0.0"), tf(40.0), TextColor(Color::WHITE), shadow));
            p.spawn((TrialInfo, Text::new(""), tf(17.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.8)), shadow));
        });

    // Self-check: GTI_TRIAL starts a trial at once, so a screenshot can show the gates.
    if std::env::var("GTI_TRIAL").is_ok() {
        trial.phase = Phase::Running;
        let gate_list: Vec<(usize, Vec2)> = trial.gates.iter().copied().enumerate().collect();
        let assets = GateAssets {
            ring: meshes.add(Torus { minor_radius: TUBE_R, major_radius: RING_R }),
            next: mats.add(StandardMaterial { emissive: LinearRgba::rgb(0.3, 6.0, 1.2), ..default() }),
            later: mats.add(StandardMaterial { emissive: LinearRgba::rgb(5.0, 3.2, 0.3), ..default() }),
            done: mats.add(StandardMaterial { emissive: LinearRgba::rgb(1.2, 0.15, 0.15), ..default() }),
        };
        spawn_gates(&mut commands, &assets, &gate_list);
    }
}

/// B starts a trial (or restarts one); it also cancels a running one.
fn start_stop(keys: Res<ButtonInput<KeyCode>>, ui: Res<Ui>, garage: Res<crate::garage::Garage>, mut trial: ResMut<Trial>, gate_assets: Option<Res<GateAssets>>, gates: Query<Entity, With<Gate>>, mut commands: Commands) {
    if ui.show_map || garage.open || !keys.just_pressed(KeyCode::KeyB) {
        return;
    }
    let Some(assets) = gate_assets else { return };
    // Clear any gates still standing.
    for e in &gates {
        commands.entity(e).despawn();
    }
    if trial.phase == Phase::Running {
        // B while running cancels.
        trial.phase = Phase::Idle;
        return;
    }
    trial.phase = Phase::Running;
    trial.next = 0;
    trial.clock = 0.0;
    trial.banner = 0.0;
    // Spawn every gate; the first is green, the rest amber.
    let gate_list: Vec<(usize, Vec2)> = trial.gates.iter().copied().enumerate().collect();
    spawn_gates(&mut commands, &assets, &gate_list);
}

fn spawn_gates(commands: &mut Commands, assets: &GateAssets, gates: &[(usize, Vec2)]) {
    for &(i, p) in gates {
        // Face the ring across the lap direction (towards the next gate, or the previous one
        // for the last gate), so the hole opens to the driver.
        let other = if i + 1 < gates.len() { gates[i + 1].1 } else if i > 0 { gates[i - 1].1 } else { p + Vec2::X };
        let dir = (other - p).normalize_or_zero();
        let heading = dir.y.atan2(dir.x);
        let mat = if i == 0 { assets.next.clone() } else { assets.later.clone() };
        commands.spawn((
            Gate(i),
            Mesh3d(assets.ring.clone()),
            MeshMaterial3d(mat),
            NotShadowCaster,
            NotShadowReceiver,
            Transform::from_xyz(p.x, GATE_Y, p.y).with_rotation(Quat::from_rotation_y(heading) * Quat::from_rotation_x(FRAC_PI_2)),
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn run_trial(
    time: Res<Time>,
    cars: Query<&Car>,
    assets: Option<Res<GateAssets>>,
    mut trial: ResMut<Trial>,
    mut gates: Query<(Entity, &Gate, &mut MeshMaterial3d<StandardMaterial>)>,
    mut commands: Commands,
    mut panel: Query<&mut Visibility, With<TrialPanel>>,
    mut clock_txt: Query<&mut Text, (With<TrialClock>, Without<TrialInfo>)>,
    mut info_txt: Query<&mut Text, (With<TrialInfo>, Without<TrialClock>)>,
) {
    let Ok(car) = cars.single() else { return };
    let dt = time.delta_secs().min(0.05);
    // Speed trap: remember the fastest we go, any time.
    trial.top_kmh = trial.top_kmh.max(car.speed().abs() * 3.6);

    if trial.phase == Phase::Running {
        // The clock starts at the first gate, so every run has the same start.
        if trial.next > 0 {
            trial.clock += dt;
        }
        // Clip the next gate?
        if let Some(&target) = trial.gates.get(trial.next) {
            if car.pos.distance(target) < GATE_R {
                trial.next += 1;
                // Recolour: the cleared gate goes red, the new next goes green.
                if let Some(assets) = &assets {
                    for (_, g, mut m) in &mut gates {
                        if g.0 < trial.next {
                            m.0 = assets.done.clone();
                        } else if g.0 == trial.next {
                            m.0 = assets.next.clone();
                        }
                    }
                }
                if trial.next >= trial.gates.len() {
                    let t = trial.clock;
                    trial.best = Some(trial.best.map_or(t, |b| b.min(t)));
                    trial.phase = Phase::Finished(t);
                    trial.banner = 6.0;
                    for (e, _, _) in &gates {
                        commands.entity(e).despawn();
                    }
                }
            }
        }
    } else if let Phase::Finished(_) = trial.phase {
        trial.banner -= dt;
        if trial.banner <= 0.0 {
            trial.phase = Phase::Idle;
        }
    }

    // HUD.
    let show = !matches!(trial.phase, Phase::Idle);
    if let Ok(mut v) = panel.single_mut() {
        v.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
    }
    if let Ok(mut t) = clock_txt.single_mut() {
        // Written only when it changes: each write re-lays the text out.
        t.set_if_neq(Text::new(match trial.phase {
            Phase::Finished(f) => fmt_time(f),
            _ => fmt_time(trial.clock),
        }));
    }
    if let Ok(mut t) = info_txt.single_mut() {
        let best = trial.best.map(|b| format!("best {}", fmt_time(b))).unwrap_or_default();
        t.set_if_neq(Text::new(match trial.phase {
            Phase::Running if trial.next == 0 => format!("drive through the green gate to start (green dot on the minimap)   {best}"),
            Phase::Running => format!("gate {}/{}   trap {:.0} km/h   {best}", trial.next, trial.gates.len(), trial.top_kmh),
            Phase::Finished(_) => format!("FINISHED   {best}   B to run again"),
            Phase::Idle => String::new(),
        }));
    }
}

fn fmt_time(t: f32) -> String {
    let m = (t / 60.0) as u32;
    let s = t - m as f32 * 60.0;
    if m > 0 {
        format!("{m}:{s:04.1}")
    } else {
        format!("{s:.1}")
    }
}

//! The garage: press K to open a panel and customise the car — paint colour and finish, rim
//! colour, window tint, neon underglow, and engine/grip tuning. Changes apply live.

use crate::car::Car;
use crate::Ui;
use bevy::prelude::*;

mod room;

/// Material handles the garage recolours, inserted by the car's spawn.
#[derive(Resource)]
pub struct CarMats {
    pub paint: Handle<StandardMaterial>,
    pub rims: Handle<StandardMaterial>,
    pub glass: Handle<StandardMaterial>,
    pub neon: Handle<StandardMaterial>,
}

/// Tags the underglow strip so its visibility can be toggled.
#[derive(Component)]
pub struct Neon;

/// The alloy designs' meshes, inserted by the car's spawn, one per ALLOYS entry: the rim face
/// (painted the rim colour) and its pockets (gloss black on two-tone designs).
#[derive(Resource)]
pub struct RimMeshes {
    pub faces: Vec<Handle<Mesh>>,
    pub pockets: Vec<Handle<Mesh>>,
}

/// Tags each wheel's silver rim face so the garage can swap its mesh.
#[derive(Component)]
pub struct RimFace;

/// Tags each wheel's rim pockets, swapped along with the face.
#[derive(Component)]
pub struct RimPocket;

/// Tags each code-built wheel's dark barrel and hub, shown on the model's wheels only under a
/// garage alloy.
#[derive(Component)]
pub struct RimBarrel;

/// Tags the parts of the model's own alloys (the stock choice), hidden under any other design.
#[derive(Component)]
pub struct ModelRim;

/// Alloy designs, in the order of `model::alloy_designs`. Stock is the model's own wheel (on
/// the code-built car, its plain five-spoke).
const ALLOYS: [&str; 4] = ["Stock", "Detroit 18\"", "Denver 17\"", "Ten-spoke"];

/// Tags the body-kit mesh (skirts, splitter, diffuser) so the garage can show or hide it.
#[derive(Component)]
pub struct BodyKit;

/// Paint colours: name and sRGB. The first is the stock near-black.
const PAINTS: [(&str, u8, u8, u8); 9] = [
    ("Deep Black", 5, 5, 6),
    ("Pure White", 232, 234, 238),
    ("Tornado Red", 190, 20, 24),
    ("Reflex Silver", 150, 154, 160),
    ("Shadow Blue", 28, 52, 110),
    ("Sunflower", 232, 184, 30),
    ("Viper Green", 70, 150, 40),
    ("Lava Orange", 232, 96, 20),
    ("Ultraviolet", 120, 48, 170),
];
/// Finish: name, metallic, roughness.
const FINISHES: [(&str, f32, f32); 3] = [("Gloss", 0.0, 0.15), ("Metallic", 0.75, 0.35), ("Matte", 0.0, 0.78)];
const RIMS: [(&str, u8, u8, u8); 5] = [("Silver", 154, 156, 160), ("Black", 20, 20, 22), ("Gold", 190, 150, 50), ("White", 220, 220, 224), ("Bronze", 130, 90, 50)];
/// Tint: name and glass alpha (0.74 stock, higher is darker).
const TINTS: [(&str, f32); 4] = [("None", 0.74), ("Light", 0.84), ("Medium", 0.92), ("Limo", 0.97)];
/// Neon colours as emissive rgb.
const NEONS: [(&str, f32, f32, f32); 6] = [("Cyan", 0.0, 1.6, 2.4), ("Pink", 2.4, 0.2, 1.4), ("Green", 0.2, 2.4, 0.3), ("Red", 2.6, 0.1, 0.1), ("Blue", 0.2, 0.4, 2.8), ("White", 1.8, 1.8, 2.0)];

/// A showroom camera shot in the car's frame: the target point (`fwd` along the heading, `side` to the
/// car's right, `up`), and the eye's `yaw` off the heading (0 behind, PI/2 on the left, PI in front),
/// `pitch` above the target and `dist` from it. The garage camera swings to the shot of whatever
/// was last changed, so the part being changed is in view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub fwd: f32,
    pub side: f32,
    pub up: f32,
}

/// Front-left three-quarter: the whole car, for paint and finish.
const SHOT_PAINT: Shot = Shot { yaw: 2.35, pitch: 0.2, dist: 6.4, fwd: -0.25, side: 0.0, up: 0.65 };
/// Close on the front-left wheel, a little ahead of it so the rim face shows.
const SHOT_WHEEL: Shot = Shot { yaw: 1.95, pitch: 0.1, dist: 2.7, fwd: 1.02, side: -0.77, up: 0.32 };
/// Low front-left: splitter and side skirt.
const SHOT_KIT: Shot = Shot { yaw: 2.2, pitch: 0.06, dist: 5.6, fwd: -0.1, side: 0.0, up: 0.35 };
/// Left side at window height.
const SHOT_GLASS: Shot = Shot { yaw: 1.85, pitch: 0.16, dist: 5.2, fwd: -0.4, side: 0.0, up: 1.1 };
/// Floor level, to see the glow under the car.
const SHOT_NEON: Shot = Shot { yaw: 2.05, pitch: -0.02, dist: 5.0, fwd: -0.27, side: 0.0, up: 0.2 };
/// Rear-left three-quarter: exhausts, for tuning.
const SHOT_TUNE: Shot = Shot { yaw: 0.75, pitch: 0.18, dist: 6.0, fwd: -0.4, side: 0.0, up: 0.6 };

#[derive(Resource)]
pub struct Garage {
    pub open: bool,
    /// The camera shot for what was changed last.
    pub shot: Shot,
    /// Bumped whenever a button picks a shot, so the camera drops any mouse-drag offset.
    pub shot_gen: u32,
    paint: usize,
    finish: usize,
    rim: usize,
    rim_style: usize,
    kit: bool,
    tint: usize,
    neon_on: bool,
    neon: usize,
    power: f32,
    grip: f32,
}

impl Default for Garage {
    fn default() -> Garage {
        Garage { open: false, shot: SHOT_PAINT, shot_gen: 0, paint: 0, finish: 0, rim: 0, rim_style: 0, kit: false, tint: 0, neon_on: false, neon: 0, power: 1.0, grip: 1.0 }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Paint(usize),
    Finish(usize),
    Rim(usize),
    RimStyle(usize),
    Kit,
    Tint(usize),
    NeonToggle,
    Neon(usize),
    Power(f32),
    Grip(f32),
    Reset,
}

#[derive(Component)]
struct GButton(Action);
#[derive(Component)]
struct GaragePanel;
#[derive(Component)]
struct TuneText;

/// Width of the garage panel down the left edge, logical px (laptop layout).
pub const PANEL_WIDTH: f32 = 360.0;

/// The garage panel's width in window pixels: the laptop panel scales with the UI scale; on a
/// phone it is 46% of the window, so 40 css px swatches fit seven to a row.
pub fn panel_width(window_width: f32, ui_scale: f32) -> f32 {
    if crate::touch::touch_ui() {
        window_width * 0.46
    } else {
        PANEL_WIDTH * ui_scale
    }
}

/// A length that is `px` logical pixels on a laptop and `vh` percent of the window height on a
/// phone. The phone UI scale is 0.5 (touch.rs), which would halve every pixel size, so phone
/// sizes follow the screen instead: 11 vh is 43 css px on a 390 px tall phone.
pub fn len(px: f32, vh: f32) -> Val {
    if crate::touch::touch_ui() {
        Val::Vh(vh)
    } else {
        Val::Px(px)
    }
}

/// Font size likewise: `px` on a laptop, `vh` percent of the window height on a phone.
pub fn font(px: f32, vh: f32) -> bevy::text::FontSize {
    if crate::touch::touch_ui() {
        bevy::text::FontSize::Vh(vh)
    } else {
        bevy::text::FontSize::Px(px)
    }
}

/// Marks a panel that scrolls under a dragging finger (the options do not fit a phone's height).
#[derive(Component)]
pub struct TouchScroll;

/// Set while a finger that started on a scroll panel has moved far enough to be a scroll and not
/// a tap; buttons then ignore the release.
#[derive(Resource, Default)]
pub struct TouchDrag {
    pub moved: bool,
    /// The touch id and its start position (window px) while one is held on a panel.
    held: Option<(u64, Vec2)>,
}

/// Drags the scroll panels with a finger. Bevy has no touch scrolling of its own.
pub fn touch_scroll(
    touches: Res<Touches>,
    windows: Query<&Window>,
    ui_scale: Res<UiScale>,
    mut drag: ResMut<TouchDrag>,
    mut panels: Query<(&mut ScrollPosition, &ComputedNode, &UiGlobalTransform, &InheritedVisibility), With<TouchScroll>>,
) {
    let Ok(win) = windows.single() else { return };
    let phys = win.scale_factor();
    if let Some((id, start)) = drag.held {
        let Some(t) = touches.get_pressed(id) else {
            drag.held = None;
            return;
        };
        if !drag.moved && (t.position() - start).length() > 10.0 {
            drag.moved = true;
        }
        if drag.moved {
            let dy = t.delta().y / ui_scale.0.max(0.1);
            for (mut sp, node, tf, vis) in &mut panels {
                if vis.get() && node.contains_point(*tf, start * phys) {
                    sp.y = (sp.y - dy).max(0.0);
                }
            }
        }
        return;
    }
    for t in touches.iter_just_pressed() {
        if panels.iter().any(|(_, node, tf, vis)| vis.get() && node.contains_point(*tf, t.position() * phys)) {
            drag.held = Some((t.id(), t.position()));
            drag.moved = false;
        }
    }
}
const PANEL: Color = Color::srgba(0.03, 0.04, 0.06, 0.92);
const RED: Color = Color::srgb(0.86, 0.07, 0.10);

pub fn plugin(app: &mut App) {
    app.init_resource::<Garage>().init_resource::<TouchDrag>().add_systems(Startup, room::build).add_systems(Update, (touch_scroll, (toggle, click, apply).chain(), room::update.after(toggle)))
        .add_systems(PostUpdate, room::hide_world.before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate));
}

pub fn build(mut commands: Commands, ui: Res<Ui>, mut garage: ResMut<Garage>) {
    // Self-check: GTI_GARAGE opens the panel with a loud preset so a screenshot shows it.
    if std::env::var("GTI_GARAGE").is_ok() {
        *garage = Garage { open: true, shot: SHOT_PAINT, shot_gen: 0, paint: 2, finish: 1, rim: 2, rim_style: 2, kit: true, tint: 2, neon_on: true, neon: 1, power: 1.25, grip: 1.15 };
    }
    let touch = crate::touch::touch_ui();
    // Sizes: (laptop px, phone vh).
    let tf = |s: f32| TextFont { font: ui.font.clone().into(), font_size: font(s, (s * 0.26).max(3.7)), ..default() };
    let root = commands
        .spawn((
            GaragePanel,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: if touch { Val::Percent(46.0) } else { Val::Px(PANEL_WIDTH) },
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: len(8.0, 1.5),
                padding: if touch { UiRect::axes(Val::Vh(2.5), Val::Vh(2.0)) } else { UiRect::all(Val::Px(22.0)) },
                overflow: if touch { Overflow::scroll_y() } else { Overflow::DEFAULT },
                ..default()
            },
            ScrollPosition::default(),
            BackgroundColor(PANEL),
            Visibility::Hidden,
            GlobalZIndex(20),
        ))
        .id();
    if touch {
        commands.entity(root).insert(TouchScroll);
    }
    commands.entity(root).with_children(|p| {
        p.spawn((Text::new("GARAGE"), tf(32.0), TextColor(Color::WHITE)));
        p.spawn((Text::new(if touch { "Tap to choose · drag here to scroll · drag the car to spin" } else { "K or Esc to close · drag mouse or A/D to spin" }), tf(14.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.6))));

        row(p, &tf, "Paint", PAINTS.iter().enumerate().map(|(i, &(n, r, g, b))| (Action::Paint(i), Color::srgb_u8(r, g, b), n)).collect());
        row(p, &tf, "Finish", FINISHES.iter().enumerate().map(|(i, &(n, ..))| (Action::Finish(i), Color::srgb(0.3, 0.3, 0.34), n)).collect());
        row(p, &tf, "Rims", RIMS.iter().enumerate().map(|(i, &(n, r, g, b))| (Action::Rim(i), Color::srgb_u8(r, g, b), n)).collect());
        row(p, &tf, &if touch { "Alloy".to_string() } else { format!("Alloy ({})", ALLOYS.join(" / ")) }, (0..ALLOYS.len()).map(|i| (Action::RimStyle(i), Color::srgb(0.55, 0.56, 0.58), ALLOYS[i])).collect());
        row(p, &tf, "Window tint", TINTS.iter().enumerate().map(|(i, &(n, a))| (Action::Tint(i), Color::srgba(0.1, 0.12, 0.14, a), n)).collect());
        row(p, &tf, "Neon", std::iter::once((Action::NeonToggle, Color::srgb(0.4, 0.4, 0.4), "On/off")).chain(NEONS.iter().enumerate().map(|(i, &(n, r, g, b))| (Action::Neon(i), Color::srgb(r.min(1.0), g.min(1.0), b.min(1.0)), n))).collect());

        p.spawn(Node { margin: UiRect::top(len(6.0, 1.0)), ..default() }).with_children(|r| {
            step_button(r, &tf, "Body kit on/off", Action::Kit);
        });

        // Finish labels, since the swatches all look alike (on a phone the buttons carry their names).
        if !touch {
            p.spawn((Text::new("Finish: Gloss / Metallic / Matte"), tf(13.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.5))));
        }

        p.spawn((Text::new("Tuning"), tf(20.0), TextColor(Color::WHITE), Node { margin: UiRect::top(len(10.0, 1.5)), ..default() }));
        p.spawn(Node { column_gap: len(8.0, 1.5), row_gap: len(8.0, 1.5), flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Center, ..default() }).with_children(|r| {
            step_button(r, &tf, "Power -", Action::Power(-0.05));
            step_button(r, &tf, "Power +", Action::Power(0.05));
            step_button(r, &tf, "Grip -", Action::Grip(-0.05));
            step_button(r, &tf, "Grip +", Action::Grip(0.05));
        });
        p.spawn((TuneText, Text::new(""), tf(16.0), TextColor(Color::srgb(1.0, 0.82, 0.45))));

        p.spawn(Node { margin: UiRect::top(len(10.0, 1.5)), ..default() }).with_children(|r| {
            step_button(r, &tf, "Reset to stock", Action::Reset);
        });
        if touch {
            // Room under the last button, so it can be scrolled clear of the screen edge.
            p.spawn(Node { height: Val::Vh(6.0), flex_shrink: 0.0, ..default() });
        }
    });
}

/// A labelled row of clickable swatches. On a phone each is a 11 vh (43 css px) tap target, and the
/// choices that look alike carry their names.
fn row(p: &mut ChildSpawnerCommands, tf: &impl Fn(f32) -> TextFont, label: &str, items: Vec<(Action, Color, &str)>) {
    let touch = crate::touch::touch_ui();
    p.spawn((Text::new(label), tf(16.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.85)), Node { margin: UiRect::top(len(6.0, 1.0)), flex_shrink: 0.0, ..default() }));
    p.spawn(Node { column_gap: len(6.0, 1.5), flex_wrap: FlexWrap::Wrap, row_gap: len(6.0, 1.5), flex_shrink: 0.0, ..default() }).with_children(|rowp| {
        for (action, col, name) in items {
            // Names go on the labelled kinds only (paint and rim colours are plain swatches).
            let named = touch && !matches!(action, Action::Paint(_) | Action::Rim(_) | Action::Neon(_));
            let mut node = Node { width: len(30.0, 11.0), height: len(26.0, 11.0), border: UiRect::all(len(2.0, 0.5)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() };
            if named {
                node.width = Val::Auto;
                node.min_width = Val::Vh(11.0);
                node.padding = UiRect::axes(Val::Vh(2.0), Val::Px(0.0));
            }
            let mut e = rowp.spawn((GButton(action), Interaction::default(), node, BackgroundColor(col), BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.35))));
            if named {
                e.with_children(|b| {
                    b.spawn((Text::new(name), tf(14.0), TextColor(Color::WHITE)));
                });
            }
        }
    });
}

fn step_button(r: &mut ChildSpawnerCommands, tf: &impl Fn(f32) -> TextFont, label: &str, action: Action) {
    let node = Node { padding: UiRect::axes(len(10.0, 2.0), len(6.0, 0.0)), min_height: len(0.0, 11.0), border: UiRect::all(len(1.0, 0.4)), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() };
    r.spawn((GButton(action), Interaction::default(), node, BackgroundColor(Color::srgba(0.15, 0.17, 0.2, 1.0)), BorderColor::all(RED))).with_children(|b| {
        b.spawn((Text::new(label), tf(14.0), TextColor(Color::WHITE)));
    });
}

fn toggle(keys: Res<ButtonInput<KeyCode>>, mut garage: ResMut<Garage>) {
    if keys.just_pressed(KeyCode::KeyK) {
        garage.open = !garage.open;
        if garage.open {
            garage.shot = SHOT_PAINT;
            garage.shot_gen += 1;
        }
    }
    if keys.just_pressed(KeyCode::Escape) {
        garage.open = false;
    }
}

/// True when a button counts as clicked this frame. On a laptop that is the press. On a phone the
/// finger may be starting a scroll, so it is the release, unless the finger moved.
pub fn clicked(i: Interaction, e: Entity, held: &mut Option<Entity>, drag: &TouchDrag) -> bool {
    if !crate::touch::touch_ui() {
        return i == Interaction::Pressed;
    }
    if i == Interaction::Pressed {
        *held = Some(e);
        return false;
    }
    *held == Some(e) && {
        *held = None;
        !drag.moved
    }
}

fn click(inter: Query<(Entity, &Interaction, &GButton), Changed<Interaction>>, mut garage: ResMut<Garage>, drag: Res<TouchDrag>, mut held: Local<Option<Entity>>) {
    for (e, i, b) in &inter {
        if !clicked(*i, e, &mut held, &drag) {
            continue;
        }
        match b.0 {
            Action::Paint(n) => garage.paint = n,
            Action::Finish(n) => garage.finish = n,
            Action::Rim(n) => garage.rim = n,
            Action::RimStyle(n) => garage.rim_style = n,
            Action::Kit => garage.kit = !garage.kit,
            Action::Tint(n) => garage.tint = n,
            Action::NeonToggle => garage.neon_on = !garage.neon_on,
            Action::Neon(n) => {
                garage.neon = n;
                garage.neon_on = true;
            }
            Action::Power(d) => garage.power = (garage.power + d).clamp(0.75, 1.4),
            Action::Grip(d) => garage.grip = (garage.grip + d).clamp(0.8, 1.3),
            Action::Reset => *garage = Garage { open: garage.open, shot_gen: garage.shot_gen, ..Garage::default() },
        }
        garage.shot = match b.0 {
            Action::Paint(_) | Action::Finish(_) | Action::Reset => SHOT_PAINT,
            Action::Rim(_) | Action::RimStyle(_) => SHOT_WHEEL,
            Action::Kit => SHOT_KIT,
            Action::Tint(_) => SHOT_GLASS,
            Action::NeonToggle | Action::Neon(_) => SHOT_NEON,
            Action::Power(_) | Action::Grip(_) => SHOT_TUNE,
        };
        garage.shot_gen += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn apply(
    garage: Res<Garage>,
    mats_res: Option<Res<CarMats>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut cars: Query<&mut Car>,
    mut neon: Query<&mut Visibility, With<Neon>>,
    mut panel: Query<&mut Visibility, (With<GaragePanel>, Without<Neon>)>,
    mut tune: Query<&mut Text, With<TuneText>>,
    rim_meshes: Option<Res<RimMeshes>>,
    mut rim_meshes_q: Query<(&mut Mesh3d, Has<RimPocket>), Or<(With<RimFace>, With<RimPocket>)>>,
    mut rim_parts: Query<(&mut Visibility, Has<ModelRim>), (Or<(With<RimFace>, With<RimPocket>, With<RimBarrel>, With<ModelRim>)>, Without<Neon>, Without<GaragePanel>, Without<BodyKit>)>,
    mut kit: Query<&mut Visibility, (With<BodyKit>, Without<Neon>, Without<GaragePanel>)>,
) {
    for mut v in &mut kit {
        v.set_if_neq(if garage.kit { Visibility::Inherited } else { Visibility::Hidden });
    }
    // Swap every wheel's rim face and pockets to the chosen alloy design.
    if let Some(rm) = &rim_meshes {
        for (mut mesh, pocket) in &mut rim_meshes_q {
            if let Some(h) = (if pocket { &rm.pockets } else { &rm.faces }).get(garage.rim_style) {
                if mesh.0 != *h {
                    mesh.0 = h.clone();
                }
            }
        }
    }
    // With the model loaded, its own alloy is the stock choice and ours stand in for the rest.
    if rim_parts.iter().any(|(_, model)| model) {
        let stock = garage.rim_style == 0;
        for (mut v, model) in &mut rim_parts {
            v.set_if_neq(if model == stock { Visibility::Inherited } else { Visibility::Hidden });
        }
    }
    if let Ok(mut v) = panel.single_mut() {
        v.set_if_neq(if garage.open { Visibility::Inherited } else { Visibility::Hidden });
    }
    // The garage washes the car; out on the road the dirt builds back up (car.rs).
    let mut grime = 0.0;
    if let Ok(mut car) = cars.single_mut() {
        if garage.open {
            car.grime *= 0.90;
        }
        // Self-check: GTI_GRIME forces a filthy car so a screenshot can show the dirt.
        if std::env::var("GTI_GRIME").is_ok() {
            car.grime = 0.9;
        }
        // Quantised to 1/128 steps: the paint material only changes when the visible step does
        // (grime creeps up every frame while driving, which re-prepared the material each frame).
        grime = (car.grime * 128.0).round() / 128.0;
    }
    // get_mut marks the asset changed and Bevy re-prepares the material + bind group, so only
    // touch a material when the value really differs (this ran every frame before).
    if let Some(cm) = mats_res {
        let (_, r, g, b) = PAINTS[garage.paint];
        let (_, metallic, rough) = FINISHES[garage.finish];
        // Dirt darkens the colour towards brown, dulls the shine, kills metallic flake.
        let clean = Color::srgb_u8(r, g, b).to_linear();
        let dirt = Color::srgb(0.12, 0.10, 0.07).to_linear();
        let paint_col = Color::from(clean * (1.0 - grime * 0.7) + dirt * (grime * 0.7));
        let paint_met = metallic * (1.0 - grime * 0.8);
        let paint_rough = (rough + grime * 0.5).min(1.0);
        if mats.get(&cm.paint).is_some_and(|m| m.base_color != paint_col || m.metallic != paint_met || m.perceptual_roughness != paint_rough) {
            if let Some(mut m) = mats.get_mut(&cm.paint) {
                m.base_color = paint_col;
                m.metallic = paint_met;
                m.perceptual_roughness = paint_rough;
            }
        }
        let (_, r, g, b) = RIMS[garage.rim];
        let rim_col = Color::srgb_u8(r, g, b);
        if mats.get(&cm.rims).is_some_and(|m| m.base_color != rim_col) {
            if let Some(mut m) = mats.get_mut(&cm.rims) {
                m.base_color = rim_col;
            }
        }
        let glass_col = Color::srgba(0.006, 0.009, 0.010, TINTS[garage.tint].1);
        if mats.get(&cm.glass).is_some_and(|m| m.base_color != glass_col) {
            if let Some(mut m) = mats.get_mut(&cm.glass) {
                m.base_color = glass_col;
            }
        }
        let (_, r, g, b) = NEONS[garage.neon];
        let neon_col = LinearRgba::rgb(r, g, b);
        if mats.get(&cm.neon).is_some_and(|m| m.emissive != neon_col) {
            if let Some(mut m) = mats.get_mut(&cm.neon) {
                m.emissive = neon_col;
            }
        }
    }
    if let Ok(mut v) = neon.single_mut() {
        v.set_if_neq(if garage.neon_on { Visibility::Inherited } else { Visibility::Hidden });
    }
    if let Ok(mut car) = cars.single_mut() {
        if car.power != garage.power {
            car.power = garage.power;
        }
        if car.grip != garage.grip {
            car.grip = garage.grip;
        }
    }
    if let Ok(mut t) = tune.single_mut() {
        let txt = format!("Power {:.0}%   Grip {:.0}%", garage.power * 100.0, garage.grip * 100.0);
        if t.0 != txt {
            t.0 = txt;
        }
    }
}

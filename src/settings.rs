//! Game settings: switches for the optional realism (traffic, solid trees and poles, tyre
//! squeal, tyre-limited brakes). O or the SETTINGS button opens the panel; each switch is a
//! click. Choices are kept in the browser's localStorage when it is allowed.

use crate::garage::{clicked, font, len, TouchDrag, TouchScroll};
use crate::{Ui, GTI_RED, PANEL};
use bevy::prelude::*;

#[derive(Resource, Clone, Copy, PartialEq)]
pub struct Settings {
    /// AI cars on the streets.
    pub traffic: bool,
    /// Tree trunks and utility poles are obstacles.
    pub solid_trees: bool,
    /// A tyre scrub when sliding or braking hard.
    pub squeal: bool,
    /// Brakes limited by tyre grip (about 1.5 g), sharing grip with cornering.
    pub real_brakes: bool,
    /// The panel is up.
    pub open: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { traffic: true, solid_trees: true, squeal: true, real_brakes: true, open: false }
    }
}

/// The switches, in panel order: storage key, label, and access to the flag.
const ROWS: [(&str, &str); 4] = [
    ("traffic", "Traffic"),
    ("solid_trees", "Solid trees and poles"),
    ("squeal", "Tyre squeal"),
    ("real_brakes", "Grip-limited brakes"),
];

fn flag(s: &mut Settings, i: usize) -> &mut bool {
    match i {
        0 => &mut s.traffic,
        1 => &mut s.solid_trees,
        2 => &mut s.squeal,
        _ => &mut s.real_brakes,
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = "
export function gti_setting_get(k) { try { return window.localStorage.getItem('gti.' + k) ?? ''; } catch (e) { return ''; } }
export function gti_setting_set(k, v) { try { window.localStorage.setItem('gti.' + k, v); } catch (e) {} }")]
extern "C" {
    fn gti_setting_get(key: &str) -> String;
    fn gti_setting_set(key: &str, value: &str);
}

fn load(key: &str) -> Option<bool> {
    #[cfg(target_arch = "wasm32")]
    return match gti_setting_get(key).as_str() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
        None
    }
}

fn save(key: &str, on: bool) {
    #[cfg(target_arch = "wasm32")]
    gti_setting_set(key, if on { "1" } else { "0" });
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (key, on);
}

#[derive(Component)]
struct SettingsPanel;
#[derive(Component)]
pub struct SettingsButton;
#[derive(Component)]
struct Toggle(usize);
#[derive(Component)]
struct ToggleText(usize);
/// The CREDITS button in the panel, and the credits it shows or hides.
#[derive(Component)]
struct CreditsButton;
#[derive(Component)]
struct CreditsText;
#[derive(Resource, Default)]
struct CreditsOpen(bool);

pub fn plugin(app: &mut App) {
    let mut s = Settings::default();
    for (i, (key, _)) in ROWS.iter().enumerate() {
        if let Some(v) = load(key) {
            *flag(&mut s, i) = v;
        }
    }
    app.insert_resource(s).init_resource::<CreditsOpen>().add_systems(Update, (build, input, show).chain());
}

/// Builds the panel and its top-right button once the HUD font exists.
fn build(mut commands: Commands, ui: Option<Res<Ui>>, mut done: Local<bool>) {
    let Some(ui) = ui else { return };
    if *done {
        return;
    }
    *done = true;
    let tf = |size: f32| TextFont { font: ui.font.clone().into(), font_size: font(size, (size * 0.26).max(3.7)), ..default() };
    let touch = crate::touch::touch_ui();
    let button = |right: f32| Node {
        position_type: PositionType::Absolute,
        top: Val::Px(18.0),
        right: Val::Px(right),
        padding: UiRect::axes(len(14.0, 3.0), len(8.0, 0.0)),
        min_height: len(0.0, 11.0),
        border: UiRect::all(Val::Px(2.0)),
        border_radius: BorderRadius::all(Val::Px(8.0)),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        ..default()
    };
    // Under the minimap (260 px square, 20 px from the top).
    let mut node = button(24.0);
    node.top = Val::Px(20.0 + 260.0 + 10.0);
    commands.spawn((SettingsButton, Interaction::default(), node, BackgroundColor(PANEL), BorderColor::all(GTI_RED), GlobalZIndex(5))).with_children(|b| {
        b.spawn((Text::new("SETTINGS"), tf(16.0), TextColor(Color::WHITE)));
    });
    // On a phone the panel hangs below the page's CLOSE button (top middle, 52 css px) and scrolls
    // when its rows are taller than what is left.
    let panel = if touch {
        Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(8.0),
            top: Val::Vh(15.0),
            width: Val::Percent(70.0),
            max_height: Val::Vh(82.0),
            padding: UiRect::axes(Val::Vh(3.0), Val::Vh(2.0)),
            row_gap: Val::Vh(2.0),
            flex_direction: FlexDirection::Column,
            border: UiRect::all(Val::Px(2.0)),
            border_radius: BorderRadius::all(Val::Px(12.0)),
            overflow: Overflow::scroll_y(),
            ..default()
        }
    } else {
        Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            top: Val::Percent(50.0),
            width: Val::Px(440.0),
            margin: UiRect { left: Val::Px(-220.0), top: Val::Px(-230.0), ..default() },
            padding: UiRect::all(Val::Px(22.0)),
            row_gap: Val::Px(12.0),
            flex_direction: FlexDirection::Column,
            border: UiRect::all(Val::Px(2.0)),
            border_radius: BorderRadius::all(Val::Px(12.0)),
            ..default()
        }
    };
    let mut panel_cmd = commands.spawn((
            SettingsPanel,
            panel,
            ScrollPosition::default(),
            BackgroundColor(Color::srgba(0.03, 0.04, 0.06, 0.92)),
            BorderColor::all(GTI_RED),
            GlobalZIndex(20),
            Visibility::Hidden,
        ));
    if touch {
        panel_cmd.insert(TouchScroll);
    }
    panel_cmd.with_children(|p| {
            p.spawn((Text::new("Settings"), tf(28.0), TextColor(Color::WHITE)));
            for (i, (_, label)) in ROWS.iter().enumerate() {
                p.spawn(Node { flex_direction: FlexDirection::Row, align_items: AlignItems::Center, column_gap: Val::Px(16.0), flex_shrink: 0.0, ..default() }).with_children(|row| {
                    row.spawn((Text::new(*label), tf(20.0), TextColor(Color::WHITE), Node { flex_grow: 1.0, ..default() }));
                    row.spawn((
                        Toggle(i),
                        Interaction::default(),
                        Node { width: len(76.0, 22.0), min_height: len(0.0, 11.0), align_items: AlignItems::Center, padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)), border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::all(Val::Px(8.0)), justify_content: JustifyContent::Center, ..default() },
                        BackgroundColor(GTI_RED),
                        BorderColor::all(Color::WHITE),
                    ))
                    .with_children(|b| {
                        b.spawn((ToggleText(i), Text::new("ON"), tf(18.0), TextColor(Color::WHITE)));
                    });
                });
            }
            p.spawn((Text::new(if touch { "Tap to switch · remembered in this browser" } else { "Click to switch · O or Esc closes · remembered in this browser" }), tf(14.0), TextColor(Color::srgba(1.0, 1.0, 1.0, 0.6))));
            p.spawn((
                CreditsButton,
                Interaction::default(),
                Node { align_self: AlignSelf::FlexStart, flex_shrink: 0.0, min_height: len(0.0, 11.0), align_items: AlignItems::Center, padding: UiRect::axes(len(14.0, 3.0), Val::Px(6.0)), border: UiRect::all(Val::Px(2.0)), border_radius: BorderRadius::all(Val::Px(8.0)), ..default() },
                BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.12)),
                BorderColor::all(GTI_RED),
            ))
            .with_children(|b| {
                b.spawn((Text::new("CREDITS"), tf(16.0), TextColor(Color::WHITE)));
            });
            p.spawn((
                CreditsText,
                Text::new(format!("{}\n\nMap data © OpenStreetMap contributors (ODbL)", crate::CAR_CREDIT_LONG)),
                tf(14.0),
                TextColor(Color::srgba(1.0, 1.0, 1.0, 0.85)),
                Node { display: Display::None, flex_shrink: 0.0, ..default() },
            ));
        });
}

fn input(
    keys: Res<ButtonInput<KeyCode>>,
    garage: Res<crate::garage::Garage>,
    mut settings: ResMut<Settings>,
    open_button: Query<(Entity, &Interaction), (Changed<Interaction>, With<SettingsButton>)>,
    toggles: Query<(Entity, &Interaction, &Toggle), Changed<Interaction>>,
    credits_button: Query<(Entity, &Interaction), (Changed<Interaction>, With<CreditsButton>)>,
    mut credits: ResMut<CreditsOpen>,
    drag: Res<TouchDrag>,
    mut held: Local<[Option<Entity>; 3]>,
) {
    let [h_open, h_cred, h_tog] = &mut *held;
    if (keys.just_pressed(KeyCode::KeyO) && !garage.open) || open_button.iter().any(|(e, i)| clicked(*i, e, h_open, &drag)) {
        settings.open = !settings.open;
    }
    if settings.open && keys.just_pressed(KeyCode::Escape) {
        settings.open = false;
    }
    if !settings.open {
        credits.0 = false;
        return;
    }
    if credits_button.iter().any(|(e, i)| clicked(*i, e, h_cred, &drag)) {
        credits.0 = !credits.0;
    }
    for (e, i, t) in &toggles {
        if clicked(*i, e, h_tog, &drag) {
            let f = flag(&mut settings, t.0);
            *f = !*f;
            let v = *f;
            save(ROWS[t.0].0, v);
        }
    }
}

fn show(
    mut settings: ResMut<Settings>,
    garage: Res<crate::garage::Garage>,
    mut panel: Query<&mut Visibility, (With<SettingsPanel>, Without<SettingsButton>)>,
    mut button: Query<&mut Visibility, (With<SettingsButton>, Without<SettingsPanel>)>,
    mut texts: Query<(&ToggleText, &mut Text)>,
    mut fills: Query<(&Toggle, &mut BackgroundColor)>,
    credits: Res<CreditsOpen>,
    mut credits_text: Query<&mut Node, With<CreditsText>>,
) {
    if let Ok(mut n) = credits_text.single_mut() {
        let d = if credits.0 { Display::Flex } else { Display::None };
        if n.display != d {
            n.display = d;
        }
    }
    if garage.open && settings.open {
        settings.open = false;
    }
    let s = *settings;
    if let Ok(mut v) = panel.single_mut() {
        v.set_if_neq(if s.open { Visibility::Inherited } else { Visibility::Hidden });
    }
    if let Ok(mut v) = button.single_mut() {
        v.set_if_neq(if garage.open { Visibility::Hidden } else { Visibility::Inherited });
    }
    let mut copy = s;
    for (t, mut text) in &mut texts {
        let on = *flag(&mut copy, t.0);
        text.set_if_neq(Text::new(if on { "ON" } else { "OFF" }));
    }
    for (t, mut bg) in &mut fills {
        let on = *flag(&mut copy, t.0);
        bg.set_if_neq(BackgroundColor(if on { GTI_RED } else { Color::srgba(1.0, 1.0, 1.0, 0.12) }));
    }
}

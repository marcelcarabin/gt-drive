//! Phones and tablets. The page (index.html) draws the on-screen controls in HTML and keeps their
//! state in `window.gtiTouch`; each frame this module copies it into Bevy: held buttons and taps
//! become key presses (so every keyboard feature works from a button), and the steering pad gives
//! an analog steer. It also shrinks the HUD on small screens and says when the lighter phone
//! world ("lite") is wanted.

use bevy::prelude::*;
use std::sync::OnceLock;

/// The page's touch state, as `steer,held keys,tapped keys` (key lists space separated).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = "export function gti_touch() { const t = window.gtiTouch; if (!t) return ''; const taps = t.taps.splice(0).join(' '); return `${t.steer || 0},${[...t.hold].join(' ')},${taps}`; }
export function gti_mode(m) { if (window.gtiTouch) window.gtiTouch.setMode(m); }
export function gti_crumb(s) { if (window.gtiCrumbsOff) return; try { localStorage.setItem('gtiCrumb', s); } catch (e) {} }")]
extern "C" {
    fn gti_touch() -> String;
    fn gti_mode(mode: &str);
    fn gti_crumb(s: &str);
}

/// Note how far loading got, so if the phone's browser kills the tab (out of memory) the
/// reloaded page can say where it died (index.html shows it). Stops once the game is ready.
pub fn crumb(what: &str) {
    #[cfg(target_arch = "wasm32")]
    gti_crumb(&format!("{what} · heap {} MB", crate::world::heap_mb()));
    #[cfg(not(target_arch = "wasm32"))]
    let _ = what;
}

/// Breadcrumbs for the first frames, where the world's meshes go to the GPU.
fn frame_crumbs(mut n: Local<u32>, feed: Option<Res<crate::world::MeshFeed>>) {
    *n += 1;
    if *n <= 1200 && (*n < 10 || *n % 10 == 0) {
        let left = feed.map_or(0, |f| f.len());
        crumb(&format!("frame {} ({left} meshes to upload)", *n));
    }
}

/// Phones get a smaller world (Moșnița Veche and Moșnița Nouă only) and no shadows, so the game
/// fits a phone's memory and GPU. The page sets `lite: '1'` on touch devices; `?lite=1|0` overrides.
pub fn lite() -> bool {
    static LITE: OnceLock<bool> = OnceLock::new();
    *LITE.get_or_init(|| crate::car::url_param("lite") == "1")
}

/// The on-screen controls are up (a touch device, or `?touch=1`).
pub fn touch_ui() -> bool {
    static TOUCH: OnceLock<bool> = OnceLock::new();
    *TOUCH.get_or_init(|| crate::car::url_param("touch") == "1")
}

/// The steering pad's analog value, -1 (full left) to 1 (full right).
#[derive(Resource, Default)]
pub struct TouchPad {
    pub steer: f32,
    held: Vec<KeyCode>,
    tapped: Vec<KeyCode>,
}

fn key(name: &str) -> Option<KeyCode> {
    Some(match name {
        "KeyW" => KeyCode::KeyW,
        "KeyS" => KeyCode::KeyS,
        "Space" => KeyCode::Space,
        "KeyV" => KeyCode::KeyV,
        "KeyC" => KeyCode::KeyC,
        "KeyM" => KeyCode::KeyM,
        "KeyR" => KeyCode::KeyR,
        "KeyK" => KeyCode::KeyK,
        "KeyL" => KeyCode::KeyL,
        "KeyJ" => KeyCode::KeyJ,
        "KeyN" => KeyCode::KeyN,
        "KeyB" => KeyCode::KeyB,
        "KeyT" => KeyCode::KeyT,
        "KeyQ" => KeyCode::KeyQ,
        "KeyE" => KeyCode::KeyE,
        "KeyO" => KeyCode::KeyO,
        "Enter" => KeyCode::Enter,
        "Escape" => KeyCode::Escape,
        "Digit0" => KeyCode::Digit0,
        _ => return None,
    })
}

/// Copy the page's touch state into the keyboard input: runs right after Bevy reads the real
/// keyboard, so a tapped button is `just_pressed` for exactly one frame like a key.
pub fn bridge(mut keys: ResMut<ButtonInput<KeyCode>>, mut pad: ResMut<TouchPad>) {
    #[cfg(target_arch = "wasm32")]
    let state = gti_touch();
    #[cfg(not(target_arch = "wasm32"))]
    let state = String::new();
    for k in std::mem::take(&mut pad.tapped) {
        keys.release(k);
    }
    let mut parts = state.splitn(3, ',');
    pad.steer = parts.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0).clamp(-1.0, 1.0);
    let held: Vec<KeyCode> = parts.next().unwrap_or("").split(' ').filter_map(key).collect();
    for k in pad.held.iter().filter(|k| !held.contains(k)) {
        keys.release(*k);
    }
    // Pressed again every frame: Bevy lets go of every key when the window loses focus.
    for k in &held {
        keys.press(*k);
    }
    pad.held = held;
    for k in parts.next().unwrap_or("").split(' ').filter_map(key) {
        if !pad.held.contains(&k) {
            keys.press(k);
            pad.tapped.push(k);
        }
    }
}

/// Tell the page what is on screen (drive, map, garage, settings), so it shows the right buttons.
pub fn report_mode(mode: &str, last: &mut String) {
    if last != mode {
        *last = mode.to_string();
        #[cfg(target_arch = "wasm32")]
        gti_mode(mode);
    }
}

/// The HUD was laid out for a laptop window; on a phone it would cover the road. Scale it down
/// with the window, to no less than half size.
fn ui_scale(windows: Query<&Window>, mut scale: ResMut<UiScale>) {
    let Ok(w) = windows.single() else { return };
    let s = (w.width() / 1280.0).min(w.height() / 760.0).clamp(0.5, 1.0);
    if (scale.0 - s).abs() > 0.01 {
        scale.0 = s;
    }
}

/// The HUD for a phone: every size below is in CSS pixels (what the finger sees) and divided by
/// the UI scale to get UI points, so the pieces keep clear of the page's controls (steer pad
/// bottom left, pedals bottom right, button row top middle; see index.html) at any phone size.
/// Runs every frame but only writes a node when it changed.
#[allow(clippy::too_many_arguments)]
fn hud_layout(
    windows: Query<&Window>,
    scale: Res<UiScale>,
    mut nodes: Query<
        (Entity, &mut Node, Option<&crate::StreetPanel>, Option<&crate::Help>, Option<&crate::InfoButton>, Option<&crate::MuteButton>, Option<&crate::DialRoot>, Option<&crate::settings::SettingsButton>, Option<&Children>),
        Or<(With<crate::StreetPanel>, With<crate::Help>, With<crate::InfoButton>, With<crate::MuteButton>, With<crate::DialRoot>, With<crate::settings::SettingsButton>)>,
    >,
    mut fonts: Query<(&mut TextFont, Option<&crate::Street>), Or<(With<crate::Street>, With<crate::Area>, With<crate::Help>)>>,
    mut kids: Query<&mut TextFont, (Without<crate::Street>, Without<crate::Area>, Without<crate::Help>)>,
    mut dial_tf: Query<&mut UiTransform, With<crate::DialRoot>>,
) {
    let Ok(win) = windows.single() else { return };
    let s = scale.0.max(0.1);
    let (w, h) = (win.width(), win.height());
    let u = |css: f32| Val::Px(css / s);
    let m = 12.0; // margin from the screen edge
    let mini = crate::MINI * s; // minimap size on screen
    let btn_w = (mini - 6.0) / 2.0;
    let btn_top = 8.0 + mini + 5.0;
    // Where the page's pedals and steer pad end (index.html): the gauge sits in the gap between.
    let steer_w = (w * 0.42).min(300.0);
    let steer_h = (h * 0.30).min(120.0);
    let brake_left = w - (26.0 + (w * 0.17).min(104.0)) - (w * 0.15).min(92.0);
    let dial_css = crate::DIAL * s * 0.7;
    let gap_mid = (14.0 + steer_w + brake_left) / 2.0;
    let above_pad = 14.0 + steer_h + 8.0;
    for (e, mut n, street, help, info, mute, dial, settings, children) in &mut nodes {
        let mut new = n.clone();
        if street.is_some() {
            new.top = u(8.0);
            new.left = u(m);
            new.max_width = u(135.0);
        } else if help.is_some() {
            new.left = u(m + 40.0 + 8.0);
            new.bottom = u(above_pad);
            // Wrap before the pedals.
            new.max_width = u((brake_left - (m + 48.0) - 8.0).max(120.0));
        } else if info.is_some() {
            new.left = u(m);
            new.bottom = u(above_pad);
            new.width = u(40.0);
            new.height = u(40.0);
            new.border_radius = BorderRadius::MAX;
        } else if mute.is_some() || settings.is_some() {
            // SOUND and SETTINGS side by side under the minimap.
            new.top = u(btn_top);
            new.right = if mute.is_some() { u(m + btn_w + 6.0) } else { u(m) };
            new.width = u(btn_w);
            new.height = u(40.0);
            new.padding = UiRect::all(Val::Px(2.0));
            if let Some(ch) = children {
                for c in ch.iter() {
                    if let Ok(mut tf) = kids.get_mut(c) {
                        tf.font_size = bevy::text::FontSize::Px(10.5 / s);
                    }
                }
            }
        } else if dial.is_some() {
            // Shrunk to 70 % about its centre, which sits half a gauge up from the bottom edge.
            new.right = Val::Auto;
            new.left = Val::Px((gap_mid - crate::DIAL * s / 2.0) / s);
            new.bottom = u(8.0 + dial_css / 2.0 - crate::DIAL * s / 2.0);
            if let Ok(mut t) = dial_tf.get_mut(e) {
                let want = Vec2::splat(0.7);
                if t.scale != want {
                    t.scale = want;
                }
            }
        } else {
            continue;
        }
        if *n != new {
            *n = new;
        }
    }
    for (mut tf, street) in &mut fonts {
        // Street name 16 css px, district and help 12: readable on a phone, small enough to leave the road clear.
        let want = bevy::text::FontSize::Px(if street.is_some() { 16.0 } else { 12.0 } / s);
        if tf.font_size != want {
            tf.font_size = want;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<TouchPad>()
        .add_systems(PreUpdate, bridge.after(bevy::input::InputSystems))
        .add_systems(Update, (ui_scale, frame_crumbs));
    if touch_ui() {
        app.add_systems(Update, hud_layout.after(ui_scale));
    }
}

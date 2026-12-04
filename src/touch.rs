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
export function gti_mode(m) { if (window.gtiTouch) window.gtiTouch.setMode(m); }")]
extern "C" {
    fn gti_touch() -> String;
    fn gti_mode(mode: &str);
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

pub fn plugin(app: &mut App) {
    app.init_resource::<TouchPad>()
        .add_systems(PreUpdate, bridge.after(bevy::input::InputSystems))
        .add_systems(Update, ui_scale);
}

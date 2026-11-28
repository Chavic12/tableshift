use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;
use tableshift::store::ThemePreference;

use crate::app_store;

/// Set once the user has picked a mode (now or in a past session); system changes are then ignored.
static MANUAL: AtomicBool = AtomicBool::new(false);

/// Apply the saved preference, or match the OS appearance when there is none.
pub fn init(window: &mut Window, cx: &mut App) {
    let saved = app_store::get(cx)
        .and_then(|store| store.config().ok())
        .and_then(|config| config.theme);
    match saved {
        Some(preference) => {
            MANUAL.store(true, Ordering::Relaxed);
            Theme::change(mode_for(preference), Some(window), cx);
        }
        None => follow_system(window, cx),
    }
}

/// Match the OS light/dark appearance unless the user chose a mode.
pub fn follow_system(window: &mut Window, cx: &mut App) {
    if !MANUAL.load(Ordering::Relaxed) {
        Theme::sync_system_appearance(Some(window), cx);
    }
}

/// Flip the mode and remember the choice for the next launch.
pub fn toggle(window: &mut Window, cx: &mut App) {
    MANUAL.store(true, Ordering::Relaxed);
    let preference = if cx.theme().is_dark() {
        ThemePreference::Light
    } else {
        ThemePreference::Dark
    };
    Theme::change(mode_for(preference), Some(window), cx);
    if let Some(store) = app_store::get(cx) {
        // Not being able to remember the theme is not worth interrupting the user.
        if let Err(err) = store.set_theme(Some(preference)) {
            eprintln!("tableshift: could not save theme: {err}");
        }
    }
}

/// Button text describing the mode a click switches to.
pub fn toggle_label(cx: &App) -> &'static str {
    if cx.theme().is_dark() {
        "Light mode"
    } else {
        "Dark mode"
    }
}

fn mode_for(preference: ThemePreference) -> ThemeMode {
    match preference {
        ThemePreference::Light => ThemeMode::Light,
        ThemePreference::Dark => ThemeMode::Dark,
    }
}

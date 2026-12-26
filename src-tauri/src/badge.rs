//! How many messages are not read, on the icon of the app: the number that the Inbox has
//! in the sidebar.

use std::sync::{Mutex, PoisonError};

#[cfg(not(feature = "e2e"))]
use tauri::WebviewWindow;
use tauri::{AppHandle, Manager, Runtime};
use tauri_specta::Event as _;

use crate::ipc::events::{InboxChanged, RecordsChanged};
use crate::state::AppState;

/// Keep the number on the icon current until the app ends.
pub fn follow<R: Runtime>(app: &AppHandle<R>) {
    let of_inbox = app.clone();
    InboxChanged::listen_any(app, move |_| refresh(&of_inbox));
    let of_records = app.clone();
    RecordsChanged::listen_any(app, move |_| refresh(&of_records));
    refresh(app);
}

/// Count, and put the number on the icon. Whoever changed the messages does not wait.
fn refresh<R: Runtime>(app: &AppHandle<R>) {
    /// What the icon has. It is held from counting until the icon has the number, so that
    /// a count is never followed by an older one.
    static SHOWN: Mutex<u32> = Mutex::new(0);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let state = app.try_state::<AppState>();
        let count = state.and_then(|state| state.unread_count().ok());
        let window = app.get_webview_window("main");
        if let (Some(count), Some(window)) = (count, window) {
            if count != *shown && put(&window, count).is_ok() {
                *shown = count;
            }
        }
    });
}

#[cfg(feature = "e2e")]
use crate::remote::put_badge as put;

#[cfg(not(any(windows, feature = "e2e")))]
fn put<R: Runtime>(window: &WebviewWindow<R>, count: u32) -> tauri::Result<()> {
    window.set_badge_count((count > 0).then(|| i64::from(count)))
}

/// Windows has no numbers on icons, so there is a dot when anything is not read.
#[cfg(all(windows, not(feature = "e2e")))]
fn put<R: Runtime>(window: &WebviewWindow<R>, count: u32) -> tauri::Result<()> {
    let dot = || tauri::image::Image::new_owned(dot(DOT_SIZE), DOT_SIZE, DOT_SIZE);
    window.set_overlay_icon((count > 0).then(dot))
}

/// The side of the picture with the dot, in pixels: what Windows shows on a screen of
/// twice the usual density.
#[cfg(any(all(windows, not(feature = "e2e")), test))]
const DOT_SIZE: u32 = 32;

/// A blue dot on nothing, `size` pixels wide and high, four bytes to a pixel.
#[cfg(any(all(windows, not(feature = "e2e")), test))]
fn dot(size: u32) -> Vec<u8> {
    const BLUE: [u8; 3] = [0x3b, 0x82, 0xf6];
    let radius = f64::from(size) / 2.0;
    let from_center = |at: u32| f64::from(at) + 0.5 - radius;
    (0..size)
        .flat_map(|y| (0..size).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            // The edge is as faint as little of its pixels is in the circle.
            let inside = radius - from_center(x).hypot(from_center(y)) + 0.5;
            let alpha = (inside.clamp(0.0, 1.0) * 255.0).round();
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let alpha = alpha as u8;
            [BLUE[0], BLUE[1], BLUE[2], alpha]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{dot, DOT_SIZE};

    #[test]
    fn the_dot_is_round_and_fills_its_picture() {
        let picture = dot(DOT_SIZE);
        assert_eq!(picture.len(), (DOT_SIZE * DOT_SIZE * 4) as usize);
        let alpha = |x: u32, y: u32| picture[((y * DOT_SIZE + x) * 4 + 3) as usize];
        let (middle, last) = (DOT_SIZE / 2, DOT_SIZE - 1);
        assert_eq!(alpha(middle, middle), 255);
        for corner in [(0, 0), (last, 0), (0, last), (last, last)] {
            assert_eq!(alpha(corner.0, corner.1), 0);
        }
        for side in [(middle, 0), (middle, last), (0, middle), (last, middle)] {
            assert!(alpha(side.0, side.1) > 127);
        }
    }
}

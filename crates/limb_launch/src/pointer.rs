//! Where the pointer is while another program drags files over a window. The
//! window gets no pointer events then, so the system has to be asked.

use winit::window::Window;

/// The pointer in physical pixels from the top left corner of the contents of
/// the window. Linux does not tell it.
#[cfg(windows)]
pub fn pointer_in_window(window: &Window) -> Option<(f64, f64)> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

    let mut pointer = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos writes one POINT, and `pointer` outlives the call.
    if unsafe { GetCursorPos(&mut pointer) } == 0 {
        return None;
    }
    // Both are in the physical pixels of the whole desktop.
    let corner = window.inner_position().ok()?;
    Some((
        f64::from(pointer.x) - f64::from(corner.x),
        f64::from(pointer.y) - f64::from(corner.y),
    ))
}

#[cfg(target_os = "macos")]
pub fn pointer_in_window(window: &Window) -> Option<(f64, f64)> {
    let pointer = objc2_app_kit::NSEvent::mouseLocation();
    let main = window.primary_monitor()?;
    let corner = window.inner_position().ok()?;
    Some(from_screen_points(
        (pointer.x, pointer.y),
        f64::from(main.size().height) / main.scale_factor(),
        (f64::from(corner.x), f64::from(corner.y)),
        window.scale_factor(),
    ))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn pointer_in_window(_window: &Window) -> Option<(f64, f64)> {
    None
}

/// macOS counts points up from the bottom left corner of the main display.
/// winit gives the corner of a window from the top left one, in the pixels of
/// the display that the window is on.
#[cfg(any(target_os = "macos", test))]
fn from_screen_points(
    pointer: (f64, f64),
    main_height: f64,
    corner: (f64, f64),
    scale: f64,
) -> (f64, f64) {
    (
        pointer.0 * scale - corner.0,
        (main_height - pointer.1) * scale - corner.1,
    )
}

#[cfg(test)]
mod tests {
    use super::from_screen_points;

    #[test]
    fn a_pointer_on_a_mac_is_measured_from_the_window() {
        // The main display is 900 points high. The contents of the window
        // begin 100 points from its left edge and 200 points from its top.
        for scale in [1.0, 2.0] {
            let corner = (100.0 * scale, 200.0 * scale);
            assert_eq!(
                from_screen_points((130.0, 660.0), 900.0, corner, scale),
                (30.0 * scale, 40.0 * scale)
            );
        }
        // A display above the main one: its points are over 900.
        assert_eq!(
            from_screen_points((10.0, 1000.0), 900.0, (0.0, -240.0), 2.0),
            (20.0, 40.0)
        );
    }
}

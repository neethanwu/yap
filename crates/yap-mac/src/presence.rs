//! Whether this is a good moment to put something on the screen. Nothing here needs a
//! permission: it asks macOS how long ago there was any input and how large
//! windows are, never what was typed or what a window shows.
#![allow(unsafe_code)]

use objc2::rc::Retained;
use objc2_app_kit::{NSScreen, NSStatusBarButton, NSWindowOcclusionState, NSWorkspace};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSDictionary, NSNumber, NSObject, NSSize, NSString,
};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    fn CGSessionCopyCurrentDictionary() -> *mut Info;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *mut NSArray<Info>;
}

/// Input from real devices, not events an app or agent makes up.
const HARDWARE: i32 = 1;
const ANY_INPUT: u32 = u32::MAX;
/// Only windows on the screen now.
const ON_SCREEN: u32 = 1;
/// Someone who touched the Mac this recently is still looking at it.
const RECENT_SECS: f64 = 30.0;

/// Someone is using the Mac, and nothing fills the screen. `icon` is ours in the menu bar.
pub fn good_moment(icon: &NSStatusBarButton, mtm: MainThreadMarker) -> bool {
    let idle = unsafe { CGEventSourceSecondsSinceLastEventType(HARDWARE, ANY_INPUT) };
    idle < RECENT_SECS && unlocked() && !full_screen(icon, mtm)
}

/// This user's session is on the screen, past the lock screen.
fn unlocked() -> bool {
    // SAFETY: a "Copy" function: it returns an owned dictionary, or null without a session.
    let Some(session) = (unsafe { Retained::from_raw(CGSessionCopyCurrentDictionary()) }) else {
        return false;
    };
    let flag = |key: &str| {
        session
            .objectForKey(&NSString::from_str(key))
            .and_then(|v| v.downcast_ref::<NSNumber>().map(|n| n.as_bool()))
    };
    flag("CGSSessionScreenIsLocked") != Some(true) && flag("kCGSSessionOnConsoleKey") != Some(false)
}

/// The app in front is full screen. macOS has no direct answer for a background app
/// (`currentSystemPresentationOptions` stays empty here), so: the menu bar icon is out of
/// sight, and a window of the app in front fills a screen. The icon alone isn't enough,
/// since a crowded menu bar hides it too.
fn full_screen(icon: &NSStatusBarButton, mtm: MainThreadMarker) -> bool {
    let in_sight = icon
        .window()
        .is_some_and(|w| w.occlusionState().contains(NSWindowOcclusionState::Visible));
    if in_sight {
        return false;
    }
    let Some(front) = NSWorkspace::sharedWorkspace().frontmostApplication() else {
        return false;
    };
    // SAFETY: a "Copy" function: it returns an owned array, or null.
    let windows = unsafe { Retained::from_raw(CGWindowListCopyWindowInfo(ON_SCREEN, 0)) };
    let screens: Vec<NSSize> = NSScreen::screens(mtm)
        .iter()
        .map(|s| s.frame().size)
        .collect();
    windows.is_some_and(|windows| {
        windows.iter().any(|w| {
            number(&w, "kCGWindowOwnerPID") == Some(f64::from(front.processIdentifier()))
                && size(&w).is_some_and(|w| screens.iter().any(|s| fills(w, *s)))
        })
    })
}

type Info = NSDictionary<NSString, NSObject>;

fn number(info: &Info, key: &str) -> Option<f64> {
    let value = info.objectForKey(&NSString::from_str(key))?;
    value.downcast_ref::<NSNumber>().map(NSNumber::as_f64)
}

fn size(window: &Info) -> Option<NSSize> {
    let bounds = window.objectForKey(&NSString::from_str("kCGWindowBounds"))?;
    // SAFETY: documented as a dictionary of numbers by name.
    let bounds: Retained<Info> = unsafe { Retained::cast_unchecked(bounds) };
    Some(NSSize::new(
        number(&bounds, "Width")?,
        number(&bounds, "Height")?,
    ))
}

/// Edge to edge, but for the strip beside the camera, which full-screen apps leave clear.
fn fills(window: NSSize, screen: NSSize) -> bool {
    const CAMERA: f64 = 45.0;
    window.width >= screen.width && window.height >= screen.height - CAMERA
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_screen_reaches_every_edge_but_the_camera() {
        let screen = NSSize::new(1728.0, 1117.0);
        assert!(fills(NSSize::new(1728.0, 1084.0), screen));
        assert!(fills(screen, screen));
        assert!(
            !fills(NSSize::new(1678.0, 1084.0), screen),
            "a Dock beside it"
        );
        assert!(!fills(NSSize::new(1728.0, 1000.0), screen));
    }
}

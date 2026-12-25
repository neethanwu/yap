//! The note yap leaves after an update: the mark drops out of the menu bar icon and says
//! what changed. The page draws and moves it; this side gives it a see-through window that
//! never takes the keyboard, blurs what is behind the bubble, and watches the pointer.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSImage, NSImageResizingMode, NSPanel,
    NSResponder, NSScreen, NSStatusBarButton, NSStatusWindowLevel, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSData, NSEdgeInsets, NSObject, NSPoint, NSRect, NSSize, NSString, NSTimer,
};
use objc2_web_kit::WKWebView;
use serde_json::Value;

use crate::icon;

/// The window: the note, and room around it for its shadow and for the bubble to open.
pub const SIZE: NSSize = NSSize::new(LEFT + WIDTH + 44.0, 260.0);
/// Where the note starts in the window; the page has the same numbers.
const LEFT: f64 = 24.0;
const WIDTH: f64 = 367.0;
/// From the note's left edge to the middle of the ball.
const BALL: f64 = 27.8;
/// Kept clear at the edges of the screen.
const MARGIN: f64 = 12.0;

/// What a click on the note does.
type OnClick = Box<dyn Fn(NSPoint)>;

define_class!(
    // SAFETY: NSView may be subclassed; Glass has no Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = OnClick]
    struct Glass;

    impl Glass {
        /// Top left, as in the page.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// The first click counts, though yap is never the active app here. The web view
        /// would swallow it.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            (self.ivars())(self.convertPoint_fromView(event.locationInWindow(), None));
        }
    }
);

pub struct Note {
    panel: Retained<NSPanel>,
    pub web: Retained<WKWebView>,
    blur: Retained<NSVisualEffectView>,
    /// The bubble's outline, closed and open.
    masks: [Retained<NSImage>; 2],
    /// The mark, the bubble and its close button, in the window, from the top left.
    parts: RefCell<Vec<NSRect>>,
    over: Cell<bool>,
    /// Watches for clicks in other apps, which put an open note away.
    monitor: RefCell<Option<Retained<AnyObject>>>,
    /// Watches the pointer while the note shows.
    pub timer: RefCell<Option<Retained<NSTimer>>>,
}

impl Note {
    pub fn new(
        web: Retained<WKWebView>,
        on_click: impl Fn(NSPoint) + 'static,
        mtm: MainThreadMarker,
    ) -> Self {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), SIZE);
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setLevel(NSStatusWindowLevel);
        panel.setHidesOnDeactivate(false);
        panel.setIgnoresMouseEvents(true);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        // On every desktop, but not over a full-screen app.
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle,
        );

        let on_click: OnClick = Box::new(on_click);
        let glass: Retained<Glass> = unsafe {
            let this = Glass::alloc(mtm).set_ivars(on_click);
            msg_send![super(this), initWithFrame: frame]
        };
        let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let blur = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
        blur.setMaterial(NSVisualEffectMaterial::Popover);
        blur.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        // The window is never the active one; the glass shouldn't look asleep.
        blur.setState(NSVisualEffectState::Active);
        blur.setAlphaValue(0.0);
        content.addSubview(&blur);
        content.addSubview(&web);
        content.addSubview(&glass);
        panel.setContentView(Some(&content));

        Self {
            panel,
            web,
            blur,
            masks: [mask([18.0, 18.0, 18.0, 6.0]), mask([6.0, 18.0, 18.0, 18.0])],
            parts: RefCell::default(),
            over: Cell::new(false),
            monitor: RefCell::default(),
            timer: RefCell::default(),
        }
    }

    /// Bring the window up with its ball under the icon's, moved left if the note
    /// wouldn't fit. Nothing is drawn in it yet.
    pub fn show(
        &self,
        icon: &NSStatusBarButton,
        on_outside_click: impl Fn() + 'static,
        mtm: MainThreadMarker,
    ) {
        let bar = icon.window();
        let hung = bar.as_ref().and_then(|bar| {
            let frame = bar.frame();
            let screen = bar.screen()?;
            // Pushed out of a crowded menu bar, the icon's window is off the screen.
            let whole = screen.frame();
            let on_screen = frame.origin.x >= whole.origin.x
                && frame.origin.x + frame.size.width <= whole.origin.x + whole.size.width
                && frame.origin.y < whole.origin.y + whole.size.height;
            let width = icon.image().map_or(0.0, |i| i.size().width);
            let ball = frame.origin.x + (frame.size.width - width) / 2.0 + icon::BALL_X;
            on_screen.then(|| (screen.visibleFrame(), ball, frame.origin.y))
        });
        let (visible, ball, top) = match hung {
            Some(found) => found,
            None => {
                let Some(screen) = NSScreen::mainScreen(mtm) else {
                    return;
                };
                let v = screen.visibleFrame();
                (v, v.origin.x + v.size.width, v.origin.y + v.size.height)
            }
        };
        let x = left_edge(
            ball,
            visible.origin.x,
            visible.origin.x + visible.size.width,
        );
        self.panel.setFrameOrigin(NSPoint::new(
            (x - LEFT).round(),
            (top - SIZE.height).round(),
        ));
        self.panel.orderFrontRegardless();
        let block = RcBlock::new(move |_e: NonNull<NSEvent>| on_outside_click());
        *self.monitor.borrow_mut() = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown,
            &block,
        );
    }

    /// The page moved the bubble: keep the blur under it.
    pub fn shape(&self, message: &Value) {
        let Some(bubble) = rect(&message["bubble"]) else {
            return;
        };
        let opacity = message["opacity"].as_f64().unwrap_or(0.0);
        let mut below = bubble;
        below.origin.y = SIZE.height - bubble.origin.y - bubble.size.height;
        self.blur.setFrame(below);
        self.blur.setAlphaValue(opacity);
        self.blur
            .setMaskImage(Some(&self.masks[usize::from(message["open"] == true)]));
        let parts = message["parts"].as_array();
        *self.parts.borrow_mut() = parts.into_iter().flatten().filter_map(rect).collect();
    }

    /// Where the pointer is now. Returns whether it is on the note, when that changed.
    /// Everywhere else in the window, clicks go to what is behind it.
    pub fn pointer(&self) -> Option<bool> {
        let at = NSEvent::mouseLocation();
        let frame = self.panel.frame();
        let at = NSPoint::new(
            at.x - frame.origin.x,
            frame.origin.y + frame.size.height - at.y,
        );
        let over = self.parts.borrow().iter().any(|r| holds(r, at));
        if self.over.replace(over) == over {
            return None;
        }
        self.panel.setIgnoresMouseEvents(!over);
        Some(over)
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.invalidate();
        }
        if let Some(m) = self.monitor.borrow_mut().take() {
            unsafe { NSEvent::removeMonitor(&m) };
        }
        self.panel.orderOut(None);
    }
}

/// The note's left edge: its ball under `ball`, all of it on the screen.
fn left_edge(ball: f64, screen_left: f64, screen_right: f64) -> f64 {
    (ball - BALL)
        .min(screen_right - MARGIN - WIDTH)
        .max(screen_left + MARGIN)
}

/// Whether `at` is on `r`, or in the small gap beside it.
fn holds(r: &NSRect, at: NSPoint) -> bool {
    const GAP: f64 = 3.0;
    at.x >= r.origin.x - GAP
        && at.x <= r.origin.x + r.size.width + GAP
        && at.y >= r.origin.y
        && at.y <= r.origin.y + r.size.height
}

fn rect(v: &Value) -> Option<NSRect> {
    let n = |i: usize| v[i].as_f64().filter(|n| n.is_finite());
    Some(NSRect::new(
        NSPoint::new(n(0)?, n(1)?),
        NSSize::new(n(2)?.max(0.0), n(3)?.max(0.0)),
    ))
}

/// A shape with these corners (top left, top right, bottom right, bottom left) that
/// stretches in the middle.
fn mask([tl, tr, br, bl]: [f64; 4]) -> Retained<NSImage> {
    const S: f64 = 40.0;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{S}" height="{S}"><path d="M{tl} 0H{a}A{tr} {tr} 0 0 1 {S} {tr}V{b}A{br} {br} 0 0 1 {b} {S}H{bl}A{bl} {bl} 0 0 1 0 {c}V{tl}A{tl} {tl} 0 0 1 {tl} 0Z"/></svg>"#,
        a = S - tr,
        b = S - br,
        c = S - bl,
    );
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg.as_bytes()))
        .unwrap_or_default();
    image.setCapInsets(NSEdgeInsets {
        top: 18.0,
        left: 18.0,
        bottom: 18.0,
        right: 18.0,
    });
    image.setResizingMode(NSImageResizingMode::Stretch);
    image
}

/// Run a line of script in the page.
pub fn run(web: &WKWebView, script: &str) {
    unsafe { web.evaluateJavaScript_completionHandler(&NSString::from_str(script), None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ball_hangs_under_the_icon_unless_the_note_would_leave_the_screen() {
        assert_eq!(left_edge(900.0, 0.0, 1728.0), 900.0 - BALL);
        assert_eq!(left_edge(1600.0, 0.0, 1728.0), 1728.0 - MARGIN - WIDTH);
        assert_eq!(left_edge(-1720.0, -1728.0, 0.0), -1728.0 + MARGIN);
    }
}

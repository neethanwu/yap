//! The panels under the menu bar icon: the menu and the first-run checklist. Our own
//! glass instead of NSMenu or NSPopover, so they can carry the brand: a borderless
//! panel holding a glass view, with one of our pages on top.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSAutoresizingMaskOptions,
    NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSGlassEffectView, NSPanel,
    NSPopUpMenuWindowLevel, NSResponder, NSStatusBarButton, NSView, NSWindow,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize};
use objc2_quartz_core::CAMediaTimingFunction;

pub const WIDTH: f64 = 300.0;
const RADIUS: f64 = 22.0;
/// Gap between the menu bar and the panel.
const DROP: f64 = 6.0;

define_class!(
    // SAFETY: NSPanel may be subclassed; KeyPanel adds no state and has no Drop.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    struct KeyPanel;

    impl KeyPanel {
        /// Borderless panels can't take keys by default; ours needs Esc and ⌘, .
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

pub struct Panel {
    panel: Retained<KeyPanel>,
    /// Watches for clicks in other apps, which close the panel.
    monitor: RefCell<Option<Retained<AnyObject>>>,
    /// When it last closed: a click on the icon that closed it shouldn't open it again.
    closed_at: Cell<Option<Instant>>,
    /// The menu bar icon it hangs from, lit while the panel shows.
    icon: RefCell<Option<Retained<NSStatusBarButton>>>,
}

impl Panel {
    pub fn new(
        content: &NSView,
        size: NSSize,
        delegate: &ProtocolObject<dyn NSWindowDelegate>,
        mtm: MainThreadMarker,
    ) -> Self {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
        let panel: Retained<KeyPanel> = unsafe {
            msg_send![
                KeyPanel::alloc(mtm),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        // The glass draws its own shadow, rounded; the window's would be square.
        panel.setHasShadow(false);
        panel.setLevel(NSPopUpMenuWindowLevel);
        panel.setHidesOnDeactivate(false);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::UtilityWindow);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setDelegate(Some(delegate));

        let glass = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
        glass.setCornerRadius(RADIUS);
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;
        glass.setAutoresizingMask(fill);
        content.setFrame(frame);
        content.setAutoresizingMask(fill);
        glass.setContentView(Some(content));
        panel.setContentView(Some(&glass));
        Self {
            panel,
            monitor: RefCell::default(),
            closed_at: Cell::new(None),
            icon: RefCell::default(),
        }
    }

    /// Whether `window` is this panel.
    pub fn is(&self, window: *const AnyObject) -> bool {
        std::ptr::eq(
            (&*self.panel as *const KeyPanel).cast::<AnyObject>(),
            window,
        )
    }

    pub fn is_shown(&self) -> bool {
        self.panel.isVisible()
    }

    /// Closed a moment ago, most likely by the same click that is now asking to open it.
    pub fn just_closed(&self) -> bool {
        self.closed_at
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
    }

    /// Change the height, keeping the top edge where it is.
    pub fn set_height(&self, height: f64) {
        let mut frame = self.panel.frame();
        if (frame.size.height - height).abs() < 0.5 {
            return;
        }
        let top = frame.origin.y + frame.size.height;
        frame.size.height = height;
        frame.origin.y = top - height;
        if !self.is_shown() {
            self.panel.setFrame_display(frame, true);
            return;
        }
        // In step with the page's own move: the moderate tier, 160 ms, landing exactly.
        NSAnimationContext::beginGrouping();
        let context = NSAnimationContext::currentContext();
        context.setDuration(0.16);
        context.setTimingFunction(Some(&CAMediaTimingFunction::functionWithControlPoints(
            0.2, 0.0, 0.0, 1.0,
        )));
        self.panel.animator().setFrame_display(frame, true);
        NSAnimationContext::endGrouping();
    }

    /// Show the panel under the icon, kept on screen, and take keys.
    pub fn show(&self, under: &NSStatusBarButton, on_outside_click: impl Fn() + 'static) {
        let Some(bar) = under.window() else {
            return;
        };
        let icon = bar.frame();
        let size = self.panel.frame().size;
        let mut x = icon.origin.x + icon.size.width / 2.0 - size.width / 2.0;
        if let Some(screen) = bar.screen() {
            let visible = screen.visibleFrame();
            let right = visible.origin.x + visible.size.width - 8.0;
            x = x.min(right - size.width).max(visible.origin.x + 8.0);
        }
        let y = icon.origin.y - DROP - size.height;
        self.panel
            .setFrameOrigin(NSPoint::new(x.round(), y.round()));
        self.panel.makeKeyAndOrderFront(None);
        under.highlight(true);
        *self.icon.borrow_mut() = Some(Retained::from(under));
        // The shadow follows the glass's rounded corners, not the square window.
        self.panel.invalidateShadow();

        if self.monitor.borrow().is_none() {
            let block = RcBlock::new(move |_e: NonNull<NSEvent>| on_outside_click());
            let monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
                NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown,
                &block,
            );
            *self.monitor.borrow_mut() = monitor;
        }
    }

    /// Light the icon again. The button drops its own highlight when the click that
    /// opened the panel ends, so this runs once more right after.
    pub fn relight(&self) {
        if self.panel.isVisible()
            && let Some(icon) = self.icon.borrow().as_ref()
        {
            icon.highlight(true);
        }
    }

    /// Hide it. Returns whether it was showing.
    pub fn close(&self) -> bool {
        if let Some(m) = self.monitor.borrow_mut().take() {
            unsafe { NSEvent::removeMonitor(&m) };
        }
        if let Some(icon) = self.icon.borrow_mut().take() {
            icon.highlight(false);
        }
        let shown = self.panel.isVisible();
        if shown {
            self.closed_at.set(Some(Instant::now()));
            self.panel.orderOut(None);
        }
        shown
    }
}

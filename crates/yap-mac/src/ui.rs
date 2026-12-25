//! The menu bar app: the status item, the menu and first-run panels, and the settings
//! window. The panels and the window show our own pages; this side places them, talks to
//! them, and animates the icon.
#![allow(unsafe_code)]

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, AnyProtocol, Bool, ProtocolObject, Sel};
use objc2::{AnyThread, ClassType, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSApplication,
    NSApplicationActivationPolicy, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSEvent,
    NSEventModifierFlags, NSImage, NSMenu, NSMenuItem, NSResponder, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask,
    NSWindowTitleVisibility, NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSData, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect,
    NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWindowFeatures,
};
use serde_json::{Value, json};

use crate::client::{Client, Msg};
use crate::note::{self, Note};
use crate::panel::{self, Panel};
use crate::{Options, Show, icon, presence};

thread_local! {
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
}

fn with_app(f: impl FnOnce(&Rc<App>)) {
    if let Some(app) = APP.with(|c| c.get().cloned()) {
        f(&app);
    }
}

/// Run `f` on the main thread, with the app.
fn on_main(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    DispatchQueue::main().exec_async(move || with_app(f));
}

/// Run `f` on the main thread after `seconds`.
fn after(seconds: f64, f: impl FnOnce(&Rc<App>) + 'static) {
    let f = std::cell::Cell::new(Some(f));
    let block = RcBlock::new(move |_t: NonNull<NSTimer>| {
        if let Some(f) = f.take() {
            with_app(f);
        }
    });
    let _ =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(seconds, false, &block) };
}

pub fn run(options: Options, mut shows: tokio::sync::mpsc::UnboundedReceiver<Show>) {
    let Some(mtm) = MainThreadMarker::new() else {
        tracing::error!("the menu bar must run on the main thread");
        return;
    };
    let ns_app = NSApplication::sharedApplication(mtm);
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    ns_app.setMainMenu(Some(&main_menu(mtm)));

    let client = Client::new(options.base_url, options.runtime.clone());
    let app = App::new(mtm, client, options.login_item, options.on_quit);
    APP.with(|c| {
        let _ = c.set(app.clone());
    });
    app.client.listen(|msg| on_main(move |app| app.on_msg(msg)));
    options.runtime.spawn(async move {
        while let Some(show) = shows.recv().await {
            on_main(move |app| app.show(show));
        }
    });
    ns_app.run();
}

pub fn quit() {
    DispatchQueue::main().exec_async(|| {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    });
}

/// The menu a menu bar app never shows, but whose shortcuts still work in its windows:
/// without it, ⌘V can't paste a key into settings.
fn main_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let bar = NSMenu::new(mtm);
    let submenu = |title: &str, items: &[(&str, Sel, &str)]| {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        for (name, action, key) in items {
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(name),
                    Some(*action),
                    &NSString::from_str(key),
                )
            };
            if key.chars().any(char::is_uppercase) {
                item.setKeyEquivalentModifierMask(
                    NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
                );
            }
            menu.addItem(&item);
        }
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&menu));
        bar.addItem(&holder);
    };
    // No ⌘Q: yap lives in the menu bar, and a habit meant for another app shouldn't
    // stop every agent's voice. Quit is in the menu. ⌘W closes the settings window.
    submenu("yap", &[("Close Window", sel!(performClose:), "w")]);
    submenu(
        "Edit",
        &[
            ("Undo", sel!(undo:), "z"),
            ("Redo", sel!(redo:), "Z"),
            ("Cut", sel!(cut:), "x"),
            ("Copy", sel!(copy:), "c"),
            ("Paste", sel!(paste:), "v"),
            ("Select All", sel!(selectAll:), "a"),
        ],
    );
    submenu(
        "Window",
        &[
            ("Close", sel!(performClose:), "w"),
            ("Minimize", sel!(performMiniaturize:), "m"),
        ],
    );
    bar
}

// ---- The Objective-C side: actions and delegates ---------------------------------------

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Target has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(statusClicked:))]
        fn status_clicked(&self, _sender: Option<&AnyObject>) {
            with_app(|a| a.status_clicked());
        }

        // NSStatusItemExpandedInterfaceDelegate, macOS 27: the icon was clicked (or
        // reached from the keyboard) and the menu bar now shows it as open.
        #[unsafe(method(statusItem:didBeginExpandedInterfaceSession:))]
        fn session_began(&self, _item: &NSStatusItem, _session: &AnyObject) {
            with_app(|a| a.open_panel());
        }

        // The menu bar ended it: the icon clicked again, another menu opened, or our
        // own cancel. Closing calls cancel again, so let this call return first.
        #[unsafe(method(statusItemDidEndExpandedInterfaceSession:animated:))]
        fn session_ended(&self, _item: &NSStatusItem, _animated: Bool) {
            on_main(|a| {
                a.close_menu();
                a.close_welcome();
            });
        }
    }

    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _n: &NSNotification) {
            // Only the settings window closes; panels hide. Back to the menu bar only.
            with_app(|a| {
                NSApplication::sharedApplication(a.mtm)
                    .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            });
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, n: &NSNotification) {
            // A panel that loses the keyboard was left: close it, like a menu.
            let window = n.object().map_or(std::ptr::null(), |o| Retained::as_ptr(&o));
            with_app(|a| a.panel_left(window));
        }
    }

    unsafe impl WKScriptMessageHandler for Target {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            let body = unsafe { message.body() };
            let Some(text) = body.downcast_ref::<NSString>().map(|s| s.to_string()) else {
                return;
            };
            let Ok(message) = serde_json::from_str::<Value>(&text) else {
                return;
            };
            with_app(|a| a.page_said(&message));
        }
    }

    unsafe impl WKNavigationDelegate for Target {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _web_view: &WKWebView,
            action: &WKNavigationAction,
            handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { action.request() }.URL();
            let allow = match &url {
                Some(url) => with_url(url),
                None => true,
            };
            handler.call((if allow {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }
    }

    unsafe impl WKUIDelegate for Target {
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create(
            &self,
            _web_view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> *mut WKWebView {
            // Links that open a new window ("Get a key ↗") go to the browser.
            if let Some(url) = unsafe { action.request() }.URL() {
                with_url(&url);
            }
            std::ptr::null_mut()
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    // SAFETY: NSView may be subclassed; DragStrip adds no state and has no Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    struct DragStrip;

    impl DragStrip {
        /// The settings page runs under the title bar; this strip over it still moves
        /// the window, and a double click zooms it, as a title bar does.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() {
                if event.clickCount() == 2 {
                    window.performZoom(None);
                } else {
                    window.performWindowDragWithEvent(event);
                }
            }
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> bool {
            true
        }
    }
);

/// Where a page in our windows may go. Our own pages load in place; `yap:` links are
/// commands from the welcome page; everything else opens in the browser.
/// Returns whether the web view should load it.
fn with_url(url: &NSURL) -> bool {
    let text = url
        .absoluteString()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let mut allow = false;
    with_app(|a| {
        let base = a.client.base();
        if text.starts_with(&format!("{base}/")) || text == base || text == "about:blank" {
            allow = true;
        } else if let Some(command) = text.strip_prefix("yap://") {
            a.welcome_command(command);
        } else if text.starts_with("https://") || text.starts_with("http://") {
            NSWorkspace::sharedWorkspace().openURL(url);
        }
    });
    allow
}

// ---- The app ----------------------------------------------------------------------------

/// Places in settings the shell may open; nothing else reaches the page's script.
const PLACES: [&str; 6] = [
    "agents",
    "key",
    "voices",
    "key-elevenlabs",
    "key-fish",
    "key-openrouter",
];

/// What the icon needs to know. The menu page keeps its own copy of the rest.
#[derive(Default)]
struct Ui {
    state: Option<Value>,
    speaking: bool,
    /// The last line failed to play. Cleared by the next one that starts.
    failed: bool,
    /// The event stream is down.
    lost: bool,
    frame: usize,
}

impl Ui {
    fn state(&self) -> &Value {
        self.state.as_ref().unwrap_or(&Value::Null)
    }

    fn sound(&self) -> bool {
        self.state()["sound"].as_bool().unwrap_or(true)
    }

    fn service(&self) -> &Value {
        let p = self.state()["provider"].as_str().unwrap_or("elevenlabs");
        &self.state()["services"][p]
    }

    fn agents_on(&self) -> usize {
        self.state()["agents"].as_array().map_or(0, |a| {
            a.iter()
                .filter(|a| a["installed"] == true && a["connected"] == true)
                .count()
        })
    }

    /// A key for the service in use, and an agent that can speak.
    fn set_up(&self) -> bool {
        self.state.is_some() && self.service()["key"]["saved"] == true && self.agents_on() > 0
    }

    fn trouble(&self) -> bool {
        self.failed
            || self.lost
            || !self.state()["settings_error"].is_null()
            || self.service()["key"]["check"]["works"] == false
    }
}

struct App {
    mtm: MainThreadMarker,
    client: Client,
    login_item: bool,
    on_quit: Box<dyn Fn()>,
    target: Retained<Target>,
    item: Retained<NSStatusItem>,
    icons: Icons,
    ui: RefCell<Ui>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    welcome: RefCell<Option<Panel>>,
    menu: RefCell<Option<(Panel, Retained<WKWebView>)>>,
    window: RefCell<Option<(Retained<NSWindow>, Retained<WKWebView>)>>,
    note: RefCell<Option<Note>>,
    /// Looking for a good moment to show the note.
    note_waits: Cell<bool>,
    /// The version of a note that came and went without the user pointing at it.
    missed: RefCell<Option<String>>,
}

struct Icons {
    ready: Retained<NSImage>,
    speaking: Vec<Retained<NSImage>>,
    off: Retained<NSImage>,
    trouble: Retained<NSImage>,
}

fn image(svg: icon::Svg) -> Retained<NSImage> {
    let data = NSData::with_bytes(svg.text.as_bytes());
    let img = NSImage::initWithData(NSImage::alloc(), &data).unwrap_or_default();
    img.setSize(NSSize::new(icon::points(svg.width), icon::HEIGHT));
    img.setTemplate(true);
    img
}

impl App {
    fn new(
        mtm: MainThreadMarker,
        client: Client,
        login_item: bool,
        on_quit: Box<dyn Fn()>,
    ) -> Rc<Self> {
        let target = Target::new(mtm);
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let icons = Icons {
            ready: image(icon::ready()),
            speaking: (0..icon::FRAMES)
                .map(|f| image(icon::speaking(f)))
                .collect(),
            off: image(icon::off()),
            trouble: image(icon::trouble()),
        };
        if let Some(button) = item.button(mtm) {
            button.setImage(Some(&icons.ready));
            button.setToolTip(Some(&NSString::from_str("yap")));
            // From macOS 27 the menu bar opens and closes our panels itself, as it does
            // a menu, and only then lights the icon: `highlight(true)` no longer shows.
            // Before 27, the click is ours.
            if !expanded_interface(&item, &target) {
                unsafe {
                    button.setTarget(Some(&target));
                    button.setAction(Some(sel!(statusClicked:)));
                }
            }
        }
        Rc::new(Self {
            mtm,
            client,
            login_item,
            on_quit,
            target,
            item,
            icons,
            ui: RefCell::default(),
            timer: RefCell::default(),
            welcome: RefCell::default(),
            menu: RefCell::default(),
            window: RefCell::default(),
            note: RefCell::default(),
            note_waits: Cell::new(false),
            missed: RefCell::default(),
        })
    }

    fn on_msg(self: &Rc<Self>, msg: Msg) {
        match msg {
            Msg::State(state) => {
                let first;
                {
                    let mut ui = self.ui.borrow_mut();
                    first = ui.state.is_none();
                    ui.speaking = state["speaking"].is_string();
                    ui.lost = false;
                    ui.state = Some(state);
                }
                if first {
                    self.first_state();
                }
                self.note_soon();
            }
            Msg::Speaker(e) => {
                let mut ui = self.ui.borrow_mut();
                match e["event"].as_str() {
                    Some("speaking") => {
                        ui.speaking = true;
                        ui.failed = false;
                    }
                    Some("idle") => ui.speaking = false,
                    Some("finished") if e["outcome"]["kind"] == "failed" => ui.failed = true,
                    _ => {}
                }
            }
            Msg::Lost => self.ui.borrow_mut().lost = true,
        }
        self.update_icon();
    }

    fn first_state(self: &Rc<Self>) {
        let (welcomed, set_up, login_added) = {
            let ui = self.ui.borrow();
            (
                ui.state()["welcomed"] == true,
                ui.set_up(),
                ui.state()["login_item_added"] == true,
            )
        };
        if self.login_item && !login_added {
            add_login_item();
            self.client
                .post("/api/settings", json!({ "login_item_added": true }));
        }
        if !welcomed && !set_up {
            // Right after install: show where yap lives, once.
            // Give the status item a moment to take its place in the menu bar first.
            after(0.8, |app| app.show(Show::Welcome));
            // Setting up comes first; news about a yap they never used can go.
            self.noted();
        }
        // Load the menu now, so the first click opens it at once.
        self.menu_panel();
    }

    fn update_icon(&self) {
        let (speaking, sound, trouble) = {
            let ui = self.ui.borrow();
            (ui.speaking, ui.sound(), ui.trouble())
        };
        if speaking {
            if self.timer.borrow().is_none() {
                self.ui.borrow_mut().frame = 0;
                let block = RcBlock::new(|_t: NonNull<NSTimer>| with_app(|a| a.tick()));
                let timer = unsafe {
                    NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                        icon::FRAME_SECS,
                        true,
                        &block,
                    )
                };
                // Keep playing while the menu is open.
                unsafe {
                    NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes)
                };
                *self.timer.borrow_mut() = Some(timer);
                self.tick();
            }
            return;
        }
        if let Some(t) = self.timer.borrow_mut().take() {
            t.invalidate();
        }
        let img = if !sound {
            &self.icons.off
        } else if trouble {
            &self.icons.trouble
        } else {
            &self.icons.ready
        };
        if let Some(button) = self.item.button(self.mtm) {
            button.setImage(Some(img));
        }
    }

    fn tick(&self) {
        let frame = {
            let mut ui = self.ui.borrow_mut();
            let f = ui.frame;
            ui.frame = (f + 1) % icon::FRAMES;
            f
        };
        if let Some(button) = self.item.button(self.mtm) {
            button.setImage(Some(&self.icons.speaking[frame]));
        }
    }

    // ---- Panels ------------------------------------------------------------------------

    /// The icon opens the menu once yap is set up, and the checklist until then.
    /// The menu bar opened the icon (macOS 27): the menu once set up, else the checklist.
    fn open_panel(self: &Rc<Self>) {
        if self.ui.borrow().set_up() {
            self.close_welcome();
            if !self.menu_shown() {
                self.toggle_menu();
            }
        } else {
            self.close_menu();
            if !self.welcome.borrow().as_ref().is_some_and(Panel::is_shown) {
                self.toggle_welcome();
            }
        }
    }

    fn menu_shown(&self) -> bool {
        self.menu
            .borrow()
            .as_ref()
            .is_some_and(|(p, _)| p.is_shown())
    }

    /// A panel closed some other way: tell the menu bar, so the icon goes dark.
    fn end_session(&self) {
        if self.item.respondsToSelector(sel!(expandedInterfaceSession)) {
            let session: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*self.item, expandedInterfaceSession] };
            if let Some(session) = session {
                let _: () = unsafe { msg_send![&*session, cancel] };
            }
        }
    }

    fn status_clicked(self: &Rc<Self>) {
        if self.ui.borrow().set_up() {
            self.close_welcome();
            self.toggle_menu();
        } else {
            self.close_menu();
            self.toggle_welcome();
        }
    }

    fn panel_left(&self, window: *const AnyObject) {
        if self
            .menu
            .borrow()
            .as_ref()
            .is_some_and(|(p, _)| p.is(window))
        {
            self.close_menu();
        } else if self.welcome.borrow().as_ref().is_some_and(|p| p.is(window)) {
            self.close_welcome();
        }
    }

    fn menu_panel(&self) {
        if self.menu.borrow().is_some() {
            return;
        }
        let size = NSSize::new(panel::WIDTH, 420.0);
        let web = self.web_view(size, "/menu", false);
        let delegate = ProtocolObject::from_ref(&*self.target);
        let p = Panel::new(&web, size, delegate, self.mtm);
        *self.menu.borrow_mut() = Some((p, web));
    }

    fn toggle_menu(self: &Rc<Self>) {
        self.menu_panel();
        let Some(button) = self.item.button(self.mtm) else {
            return;
        };
        let menu = self.menu.borrow();
        let Some((p, web)) = menu.as_ref() else {
            return;
        };
        if p.is_shown() {
            p.close();
        } else if !p.just_closed() {
            // Back to the top level each time it opens.
            self.dismiss_note();
            let missed = json!(self.missed.take());
            let js = NSString::from_str(&format!("window.yapShown && yapShown({missed})"));
            unsafe { web.evaluateJavaScript_completionHandler(&js, None) };
            p.show(&button, || on_main(|app| app.close_menu()));
            // The button drops its highlight as the click ends, and again as the
            // panel takes the keyboard; light it after both.
            on_main(|app| app.relight());
            after(0.1, |app| app.relight());
        }
    }

    /// Keep the icon lit while one of its panels shows.
    fn relight(&self) {
        if let Some((p, _)) = self.menu.borrow().as_ref() {
            p.relight();
        }
        if let Some(p) = self.welcome.borrow().as_ref() {
            p.relight();
        }
    }

    fn close_menu(&self) {
        let closed = self.menu.borrow().as_ref().is_some_and(|(p, _)| p.close());
        if closed {
            self.end_session();
        }
    }

    /// A message from the menu page.
    fn page_said(self: &Rc<Self>, message: &Value) {
        if let Some(what) = message["note"].as_str() {
            self.note_said(what, message);
        } else if let Some(h) = message["size"].as_f64() {
            if let Some((p, _)) = self.menu.borrow().as_ref() {
                p.set_height(h.clamp(80.0, 640.0));
            }
        } else if message["close"] == true {
            self.close_menu();
        } else if message["quit"] == true {
            (self.on_quit)();
            quit();
        } else if let Some(at) = message["settings"].as_str() {
            let at = (!at.is_empty()).then(|| at.to_string());
            on_main(move |app| {
                app.close_menu();
                app.show_settings(at.as_deref());
            });
        }
    }

    fn show(self: &Rc<Self>, what: Show) {
        match what {
            Show::Settings(at) => self.show_settings(at.as_deref()),
            Show::Welcome => {
                self.close_menu();
                self.show_welcome();
            }
        }
    }

    fn toggle_welcome(self: &Rc<Self>) {
        let just_closed = self
            .welcome
            .borrow()
            .as_ref()
            .is_some_and(Panel::just_closed);
        if !self.close_welcome() && !just_closed {
            self.show_welcome();
        }
    }

    /// Returns whether the panel was showing.
    fn close_welcome(&self) -> bool {
        let closed = self.welcome.borrow().as_ref().is_some_and(Panel::close);
        if closed {
            self.end_session();
            self.client
                .post("/api/settings", json!({ "welcomed": true }));
        }
        closed
    }

    fn show_welcome(self: &Rc<Self>) {
        let Some(button) = self.item.button(self.mtm) else {
            return;
        };
        if self.welcome.borrow().is_none() {
            // From the Paper design: 264 wide; the page paints the ultramarine.
            let size = NSSize::new(264.0, 298.0);
            let web = self.web_view(size, "/welcome", false);
            let delegate = ProtocolObject::from_ref(&*self.target);
            *self.welcome.borrow_mut() = Some(Panel::new(&web, size, delegate, self.mtm));
        }
        self.dismiss_note();
        if let Some(p) = self.welcome.borrow().as_ref() {
            p.show(&button, || {
                on_main(|app| {
                    app.close_welcome();
                });
            });
        }
        on_main(|app| app.relight());
        after(0.1, |app| app.relight());
    }

    /// A command from the welcome page: `settings`, `settings?at=key`, `close`.
    fn welcome_command(self: &Rc<Self>, command: &str) {
        let command = command.to_string();
        // Not while WebKit is still deciding about the click.
        on_main(move |app| {
            app.close_welcome();
            match command.split_once("?at=") {
                Some(("settings", at)) => app.show_settings(Some(at)),
                None if command == "settings" => app.show_settings(None),
                _ => {}
            }
        });
    }

    // ---- The note after an update --------------------------------------------------------

    /// An update has something to say: show it at a good moment, once per version.
    fn note_soon(&self) {
        if !self.ui.borrow().state()["note"].is_null() && !self.note_waits.replace(true) {
            after(3.0, |app| app.try_note());
        }
    }

    fn try_note(self: &Rc<Self>) {
        let pending = !self.ui.borrow().state()["note"].is_null();
        if !pending || self.note.borrow().is_some() {
            self.note_waits.set(false);
            return;
        }
        let welcome = self.welcome.borrow().as_ref().is_some_and(Panel::is_shown);
        let busy = self.ui.borrow().speaking || self.menu_shown() || welcome;
        let good = self
            .item
            .button(self.mtm)
            .is_some_and(|icon| presence::good_moment(&icon, self.mtm));
        if busy || !good {
            after(5.0, |app| app.try_note());
            return;
        }
        let web = self.web_view(note::SIZE, "/note", false);
        let clicked = |at: NSPoint| {
            with_app(|app| app.tell_note(&format!("yapNote.click({}, {})", at.x, at.y)));
        };
        // The page says when it is ready.
        *self.note.borrow_mut() = Some(Note::new(web, clicked, self.mtm));
    }

    /// Don't show this version's note again.
    fn noted(&self) {
        let version = self.ui.borrow().state()["version"].clone();
        self.client
            .post("/api/settings", json!({ "noted": version }));
    }

    fn tell_note(&self, script: &str) {
        if let Some(n) = self.note.borrow().as_ref() {
            note::run(&n.web, script);
        }
    }

    /// The menu opens where the note is.
    fn dismiss_note(&self) {
        self.tell_note("yapNote.leave()");
    }

    /// A message from the note's page.
    fn note_said(self: &Rc<Self>, what: &str, message: &Value) {
        match what {
            "ready" => {
                let words = self.ui.borrow().state()["note"].clone();
                let button = self.item.button(self.mtm);
                if let (Some(n), Some(button), false) =
                    (self.note.borrow().as_ref(), button, words.is_null())
                {
                    let outside = || on_main(|app| app.tell_note("yapNote.outside()"));
                    n.show(&button, outside, self.mtm);
                    note::run(&n.web, &format!("yapNote.show({words})"));
                    let watch = RcBlock::new(|_t: NonNull<NSTimer>| with_app(|a| a.watch_note()));
                    *n.timer.borrow_mut() = Some(unsafe {
                        NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                            1.0 / 30.0,
                            true,
                            &watch,
                        )
                    });
                }
                self.noted();
            }
            "shape" => {
                if let Some(n) = self.note.borrow().as_ref() {
                    n.shape(message);
                }
            }
            "icon" => self.nudge_icon(if message["does"] == "drop" {
                icon::letting_go()
            } else {
                icon::taking_back()
            }),
            "gone" => {
                if message["seen"] != true {
                    *self.missed.borrow_mut() =
                        self.ui.borrow().state()["version"].as_str().map(Into::into);
                }
                // Not while its page is still calling.
                on_main(|app| {
                    app.note.take();
                    app.note_waits.set(false);
                });
            }
            _ => {}
        }
    }

    fn watch_note(&self) {
        let moved = self.note.borrow().as_ref().and_then(Note::pointer);
        if let Some(over) = moved {
            self.tell_note(&format!("yapNote.over({over})"));
        }
    }

    /// Play a short run of icon frames, if the icon is at rest.
    fn nudge_icon(&self, frames: Vec<icon::Svg>) {
        let at_rest = {
            let ui = self.ui.borrow();
            !ui.speaking && ui.sound() && !ui.trouble()
        };
        if !at_rest {
            return;
        }
        for (i, frame) in frames.into_iter().enumerate() {
            let frame = image(frame);
            after(icon::GIVE_SECS * i as f64, move |app| {
                if app.timer.borrow().is_none()
                    && let Some(button) = app.item.button(app.mtm)
                {
                    button.setImage(Some(&frame));
                }
            });
        }
        // Whatever happened meanwhile, end on the right icon.
        after(0.4, |app| app.update_icon());
    }

    // ---- The settings window -------------------------------------------------------------

    fn show_settings(&self, at: Option<&str>) {
        self.close_welcome();
        self.close_menu();
        let at = at.filter(|a| PLACES.contains(a));
        let ns_app = NSApplication::sharedApplication(self.mtm);
        if let Some((window, web)) = self.window.borrow().as_ref() {
            if let Some(at) = at {
                let js = NSString::from_str(&format!("location.hash = '#{at}'"));
                unsafe { web.evaluateJavaScript_completionHandler(&js, None) };
            }
            bring_forward(&ns_app, window);
            return;
        }
        let size = NSSize::new(1200.0, 820.0);
        let path = match at {
            Some(at) => format!("/#{at}"),
            None => "/".to_string(),
        };
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(self.mtm),
                frame,
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable
                    | NSWindowStyleMask::FullSizeContentView,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str("yap"));
        // One surface: the page runs under a clear title bar, so whatever the page does
        // (dimming behind the voice panel) the title bar does too.
        window.setTitlebarAppearsTransparent(true);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setAppearance(
            NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }).as_deref(),
        );
        window.setDelegate(Some(ProtocolObject::from_ref(&*self.target)));
        // The page's own floor colour, so nothing flashes white while it loads.
        window.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
            0xf5 as f64 / 255.0,
            0xf7 as f64 / 255.0,
            0xfb as f64 / 255.0,
            1.0,
        )));
        window.setContentMinSize(NSSize::new(720.0, 560.0));

        let content = NSView::initWithFrame(NSView::alloc(self.mtm), frame);
        let web = self.web_view(size, &path, true);
        web.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        content.addSubview(&web);
        let strip: Retained<DragStrip> = unsafe {
            msg_send![
                DragStrip::alloc(self.mtm),
                initWithFrame: NSRect::new(
                    NSPoint::new(0.0, size.height - TITLE_BAR),
                    NSSize::new(size.width, TITLE_BAR),
                ),
            ]
        };
        strip.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        content.addSubview(&strip);
        window.setContentView(Some(&content));
        window.center();
        window.setFrameAutosaveName(&NSString::from_str("yap settings"));
        bring_forward(&ns_app, &window);
        *self.window.borrow_mut() = Some((window, web));
    }

    /// A page of ours. `in_app` tells the page it runs under the settings window's
    /// title bar.
    fn web_view(&self, size: NSSize, path: &str, in_app: bool) -> Retained<WKWebView> {
        let config = unsafe { WKWebViewConfiguration::new(self.mtm) };
        unsafe {
            let content = config.userContentController();
            content.addScriptMessageHandler_name(
                ProtocolObject::from_ref(&*self.target),
                &NSString::from_str("yap"),
            );
            if in_app {
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(self.mtm),
                    &NSString::from_str("document.documentElement.classList.add('in-app')"),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                );
                content.addUserScript(&script);
            }
        }
        let web = unsafe {
            WKWebView::initWithFrame_configuration(
                WKWebView::alloc(self.mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), size),
                &config,
            )
        };
        unsafe {
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*self.target)));
            web.setUIDelegate(Some(ProtocolObject::from_ref(&*self.target)));
            // Let the window (or the panel's glass) show through until the page paints.
            let no = objc2_foundation::NSNumber::new_bool(false);
            let object: &NSObject = &web;
            objc2_foundation::NSObjectNSKeyValueCoding::setValue_forKey(
                object,
                Some(&no),
                &NSString::from_str("drawsBackground"),
            );
        }
        let url = format!("{}{path}", self.client.base());
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(&url)) {
            let req = NSURLRequest::requestWithURL(&url);
            unsafe { web.loadRequest(&req) };
        }
        web
    }
}

/// Height of the settings window's title bar, which the page leaves clear.
const TITLE_BAR: f64 = 28.0;

/// A menu bar app is never the active app when its menu is used, and macOS only lets an
/// app take focus when asked politely: bring the window up even if focus is refused.
/// Closing the window (see `windowWillClose:`) puts yap back in the menu bar only.
fn bring_forward(ns_app: &NSApplication, window: &NSWindow) {
    // While settings are open yap is an ordinary app: in the Dock and in ⌘-Tab.
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    #[allow(deprecated)]
    ns_app.activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
    window.orderFrontRegardless();
}

fn add_login_item() {
    use objc2_service_management::SMAppService;
    let service = unsafe { SMAppService::mainAppService() };
    match unsafe { service.registerAndReturnError() } {
        Ok(()) => tracing::info!("added yap to Login Items"),
        Err(e) => tracing::warn!("couldn't add yap to Login Items: {e}"),
    }
}

/// On macOS 27 and later, hand the icon's clicks to the menu bar's expanded interface
/// sessions, with `target` as their delegate. Returns whether it could.
fn expanded_interface(item: &NSStatusItem, target: &Target) -> bool {
    if !item.respondsToSelector(sel!(setExpandedInterfaceDelegate:)) {
        return false;
    }
    let Some(protocol) = AnyProtocol::get(c"NSStatusItemExpandedInterfaceDelegate") else {
        return false;
    };
    // Target answers both of the protocol's methods (see `define_class!` above); say so,
    // since AppKit may check before calling.
    unsafe {
        objc2::ffi::class_addProtocol(
            std::ptr::from_ref(Target::class()).cast_mut(),
            std::ptr::from_ref(protocol),
        );
        let _: () = msg_send![item, setExpandedInterfaceDelegate: target];
    }
    true
}

#[cfg(test)]
mod tests {
    use objc2_app_kit::NSBitmapImageRep;

    use super::*;

    /// How strongly macOS draws an icon at a point given in its view box, 0 to 1.
    fn ink(svg: icon::Svg, x: f64, y: f64) -> f64 {
        let img = image(svg);
        let size = img.size();
        let data = img.TIFFRepresentation().expect("the icon draws");
        let bitmap = NSBitmapImageRep::imageRepWithData(&data).expect("a bitmap");
        let scale = bitmap.pixelsWide() as f64 / size.width * icon::points(1.0);
        bitmap
            .colorAtX_y(((x - 4.0) * scale) as isize, ((y - 14.0) * scale) as isize)
            .expect("a pixel inside the icon")
            .alphaComponent()
    }

    #[test]
    fn the_arcs_breathe_as_macos_draws_them() {
        for (arc, x, low, high) in [("inner", 45.5, 0.45, 0.8), ("outer", 56.5, 0.3, 0.38)] {
            let inks: Vec<f64> = (0..icon::FRAMES)
                .map(|f| ink(icon::speaking(f), x, 32.0))
                .collect();
            let min = inks.iter().copied().fold(1.0, f64::min);
            let max = inks.iter().copied().fold(0.0, f64::max);
            assert!(min < low && max > high, "{arc} arc: {inks:.2?}");
        }
        assert!(ink(icon::ready(), 21.0, 24.0) > 0.9);
        assert!(ink(icon::off(), 21.0, 24.0) < 0.5, "sound off is dimmed");
    }
}

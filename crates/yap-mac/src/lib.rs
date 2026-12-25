//! The macOS shell: menu bar icon, menu and first-run panels, settings window and login item.
//!
//! It runs in the same process as the server and talks to it the way every other client
//! does, over the local HTTP API and its event stream. AppKit lives on the main thread;
//! everything that waits on the network runs on the Tokio runtime it is given.

#[cfg(target_os = "macos")]
mod client;
#[cfg(target_os = "macos")]
mod icon;
#[cfg(target_os = "macos")]
mod note;
#[cfg(target_os = "macos")]
mod panel;
#[cfg(target_os = "macos")]
mod presence;
#[cfg(target_os = "macos")]
mod ui;

/// How the shell reaches the server it lives with.
pub struct Options {
    /// `http://127.0.0.1:<port>`.
    pub base_url: String,
    pub runtime: tokio::runtime::Handle,
    /// yap.app may add itself to Login Items: true only for an installed app, never for
    /// a development build.
    pub login_item: bool,
    /// The user chose Quit in the menu, and yap is about to end.
    pub on_quit: Box<dyn Fn()>,
}

/// A window to bring up, asked for by `yap open` and friends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Show {
    /// Settings, optionally at `key` or `voices`.
    Settings(Option<String>),
    /// The first-run checklist under the icon.
    Welcome,
}

/// Run the menu bar app on this thread, which must be the main thread. Returns only if
/// AppKit can't start; quitting ends the process.
#[cfg(target_os = "macos")]
pub fn run(options: Options, shows: tokio::sync::mpsc::UnboundedReceiver<Show>) {
    ui::run(options, shows);
}

/// Quit the app from any thread, e.g. when the server has been asked to shut down.
#[cfg(target_os = "macos")]
pub fn quit() {
    ui::quit();
}

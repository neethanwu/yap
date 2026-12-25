//! The parts of yap that don't depend on a platform or a UI.

pub mod agents;
pub mod audio;
pub mod catalog;
pub mod chunk;
pub mod duck;
pub mod error;
pub mod guide;
pub mod keys;
pub mod migrate;
pub mod notes;
pub mod pace;
pub mod paths;
pub mod providers;
pub mod quit;
pub mod settings;
pub mod skill;
pub mod speaker;
pub mod update;

pub use error::{Error, Result};

/// yap's version, shared by every crate in the workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

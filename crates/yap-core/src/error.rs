//! Errors are written for the person reading them: the menu bar, the settings page and
//! the agent all show them as they are.

use crate::settings::ProviderId;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("No {} key yet. Add one in yap settings.", .0.name())]
    MissingKey(ProviderId),

    #[error("No {} voice chosen yet. Pick one in yap settings.", .0.name())]
    MissingVoice(ProviderId),

    /// The service answered with an error.
    #[error("{service} said {status}: {message}")]
    Service {
        service: &'static str,
        status: u16,
        message: String,
    },

    #[error("Couldn't reach {service}: {message}")]
    Network {
        service: &'static str,
        message: String,
    },

    #[error("Couldn't play the audio: {0}")]
    Audio(String),

    #[error("Couldn't read {path}: {message}")]
    Settings { path: String, message: String },

    #[error("Couldn't use the keychain: {0}")]
    Keys(String),

    /// A request that asks for something impossible.
    #[error("{0}")]
    Invalid(String),

    /// Connecting to or disconnecting from an agent.
    #[error("{0}")]
    Agent(String),
}

impl Error {
    pub(crate) fn network(service: &'static str, e: impl std::fmt::Display) -> Self {
        Error::Network {
            service,
            message: e.to_string(),
        }
    }
}

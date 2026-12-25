//! Whether the user quit yap. Agents start yap when it isn't running, which is right after
//! a crash or a restart, but not when the user has just closed it. The mark lasts until yap
//! is opened again, or the Mac restarts.

use std::process::Command;

use crate::paths::Paths;

/// The user chose Quit: agents leave yap closed.
pub fn mark(paths: &Paths) {
    if let Some(boot) = boot()
        && let Err(e) = std::fs::write(paths.quit(), boot)
    {
        tracing::warn!("couldn't note that the user quit yap: {e}");
    }
}

/// yap is running again.
pub fn clear(paths: &Paths) {
    let _ = std::fs::remove_file(paths.quit());
}

pub fn by_user(paths: &Paths) -> bool {
    std::fs::read_to_string(paths.quit()).is_ok_and(|at| Some(at) == boot())
}

/// Different each time the Mac starts.
fn boot() -> Option<String> {
    let out = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.bootsessionuuid"])
        .output()
        .ok()?;
    let id = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!id.is_empty()).then_some(id)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_quit_lasts_until_yap_opens_or_the_mac_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            home: dir.path().into(),
            agent_home: dir.path().into(),
            port: 1,
        };
        assert!(!by_user(&paths));
        mark(&paths);
        assert!(by_user(&paths));
        clear(&paths);
        assert!(!by_user(&paths));

        std::fs::write(paths.quit(), "an earlier start").unwrap();
        assert!(!by_user(&paths));
    }
}

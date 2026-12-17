//! API keys. On macOS they live in the login keychain (service "yap", one item per
//! service). `YAP_KEYCHAIN=file` keeps them in `$YAP_HOME/keys.toml` instead, so tests
//! and development builds never touch the real keychain.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;

use crate::error::{Error, Result};
use crate::paths::Paths;
use crate::settings::ProviderId;

pub trait KeyStore: Send + Sync {
    fn get(&self, p: ProviderId) -> Result<Option<String>>;
    fn set(&self, p: ProviderId, key: &str) -> Result<()>;
    fn remove(&self, p: ProviderId) -> Result<()>;

    /// Whether a key is saved, without reading the secret. In the keychain this
    /// never asks the user for permission.
    fn has(&self, p: ProviderId) -> Result<bool> {
        Ok(self.get(p)?.is_some())
    }

    /// Drop anything remembered, because another process changed the keys.
    fn forget(&self) {}
}

/// Remembers keys once read, so the keychain is asked once per process instead of
/// once per line. Missing keys are not remembered: one added later is found at once.
pub struct Remembered<S> {
    inner: S,
    known: Mutex<HashMap<ProviderId, String>>,
}

impl<S: KeyStore> Remembered<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            known: Mutex::default(),
        }
    }

    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<ProviderId, String>> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<S: KeyStore> KeyStore for Remembered<S> {
    fn get(&self, p: ProviderId) -> Result<Option<String>> {
        if let Some(k) = self.known().get(&p) {
            return Ok(Some(k.clone()));
        }
        let key = self.inner.get(p)?;
        if let Some(k) = &key {
            self.known().insert(p, k.clone());
        }
        Ok(key)
    }

    fn set(&self, p: ProviderId, key: &str) -> Result<()> {
        self.inner.set(p, key)?;
        self.known().insert(p, key.to_string());
        Ok(())
    }

    fn remove(&self, p: ProviderId) -> Result<()> {
        self.known().remove(&p);
        self.inner.remove(p)
    }

    fn has(&self, p: ProviderId) -> Result<bool> {
        if self.known().contains_key(&p) {
            return Ok(true);
        }
        self.inner.has(p)
    }

    fn forget(&self) {
        self.known().clear();
    }
}

impl KeyStore for Box<dyn KeyStore> {
    fn get(&self, p: ProviderId) -> Result<Option<String>> {
        (**self).get(p)
    }
    fn set(&self, p: ProviderId, key: &str) -> Result<()> {
        (**self).set(p, key)
    }
    fn remove(&self, p: ProviderId) -> Result<()> {
        (**self).remove(p)
    }
    fn has(&self, p: ProviderId) -> Result<bool> {
        (**self).has(p)
    }
    fn forget(&self) {
        (**self).forget()
    }
}

/// The store this process should use.
/// A key as the settings page shows it: its prefix and last four characters, e.g.
/// `sk_••••••••••••4f2a`. Short keys show nothing but dots.
pub fn masked(key: &str) -> String {
    let key = key.trim();
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 12 {
        return "•".repeat(12);
    }
    let prefix: String = chars
        .iter()
        .take(4)
        .position(|c| *c == '_' || *c == '-')
        .map(|i| chars[..=i].iter().collect())
        .unwrap_or_default();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}{}{tail}", "•".repeat(12))
}

pub fn open(paths: &Paths) -> Box<dyn KeyStore> {
    let file = std::env::var("YAP_KEYCHAIN").is_ok_and(|v| v == "file");
    if file || !cfg!(target_os = "macos") {
        return Box::new(FileKeys::new(paths.home.join("keys.toml")));
    }
    #[cfg(target_os = "macos")]
    return Box::new(Keychain);
    #[cfg(not(target_os = "macos"))]
    unreachable!()
}

/// Copy keys from the environment for services that don't have one yet.
/// Returns the services that got a key.
pub fn import_env(
    store: &dyn KeyStore,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Vec<ProviderId>> {
    let mut imported = Vec::new();
    for p in ProviderId::ALL {
        let Some(key) = var(p.env_var()).filter(|k| !k.trim().is_empty()) else {
            continue;
        };
        if !store.has(p)? {
            store.set(p, key.trim())?;
            imported.push(p);
        }
    }
    Ok(imported)
}

#[cfg(target_os = "macos")]
pub struct Keychain;

#[cfg(target_os = "macos")]
impl Keychain {
    const SERVICE: &'static str = "yap";
    const NOT_FOUND: i32 = -25300; // errSecItemNotFound
}

#[cfg(target_os = "macos")]
impl KeyStore for Keychain {
    fn get(&self, p: ProviderId) -> Result<Option<String>> {
        use security_framework::passwords::get_generic_password;
        match get_generic_password(Self::SERVICE, p.id()) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| Error::Keys(e.to_string())),
            Err(e) if e.code() == Self::NOT_FOUND => Ok(None),
            Err(e) => Err(Error::Keys(e.to_string())),
        }
    }

    fn set(&self, p: ProviderId, key: &str) -> Result<()> {
        security_framework::passwords::set_generic_password(Self::SERVICE, p.id(), key.as_bytes())
            .map_err(|e| Error::Keys(e.to_string()))
    }

    fn has(&self, p: ProviderId) -> Result<bool> {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        // Attributes only: reading them needs no permission, so no prompt.
        match ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(Self::SERVICE)
            .account(p.id())
            .load_attributes(true)
            .search()
        {
            Ok(found) => Ok(!found.is_empty()),
            Err(e) if e.code() == Self::NOT_FOUND => Ok(false),
            Err(e) => Err(Error::Keys(e.to_string())),
        }
    }

    fn remove(&self, p: ProviderId) -> Result<()> {
        match security_framework::passwords::delete_generic_password(Self::SERVICE, p.id()) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == Self::NOT_FOUND => Ok(()),
            Err(e) => Err(Error::Keys(e.to_string())),
        }
    }
}

/// Keys in a 0600 TOML file.
pub struct FileKeys {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileKeys {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<BTreeMap<String, String>> {
        match std::fs::read_to_string(&self.path) {
            Ok(t) => toml::from_str(&t).map_err(|e| Error::Keys(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(Error::Keys(e.to_string())),
        }
    }

    fn write(&self, map: &BTreeMap<String, String>) -> Result<()> {
        let err = |e: std::io::Error| Error::Keys(e.to_string());
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let text = toml::to_string(map).map_err(|e| Error::Keys(e.to_string()))?;
        let tmp = self.path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(err)?;
        }
        std::fs::rename(&tmp, &self.path).map_err(err)
    }
}

impl KeyStore for FileKeys {
    fn get(&self, p: ProviderId) -> Result<Option<String>> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        Ok(self.read()?.remove(p.id()))
    }

    fn set(&self, p: ProviderId, key: &str) -> Result<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read()?;
        map.insert(p.id().into(), key.into());
        self.write(&map)
    }

    fn remove(&self, p: ProviderId) -> Result<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read()?;
        if map.remove(p.id()).is_some() {
            self.write(&map)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masked_keys_show_only_their_ends() {
        assert_eq!(masked("sk_0123456789abcdef4f2a"), "sk_••••••••••••4f2a");
        assert_eq!(masked("0123456789abcdef9876"), "••••••••••••9876");
        assert_eq!(masked("short"), "••••••••••••");
    }

    #[test]
    fn file_keys_round_trip_with_private_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileKeys::new(dir.path().join("keys.toml"));
        assert_eq!(store.get(ProviderId::Fish).unwrap(), None);
        store.set(ProviderId::Fish, "fk-1").unwrap();
        store.set(ProviderId::Openrouter, "or-1").unwrap();
        assert_eq!(
            store.get(ProviderId::Fish).unwrap().as_deref(),
            Some("fk-1")
        );
        store.remove(ProviderId::Fish).unwrap();
        assert_eq!(store.get(ProviderId::Fish).unwrap(), None);
        assert_eq!(
            store.get(ProviderId::Openrouter).unwrap().as_deref(),
            Some("or-1")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("keys.toml"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    /// Counts reads of the store underneath.
    struct Counting(FileKeys, std::sync::atomic::AtomicUsize);

    impl KeyStore for Counting {
        fn get(&self, p: ProviderId) -> Result<Option<String>> {
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.0.get(p)
        }
        fn set(&self, p: ProviderId, key: &str) -> Result<()> {
            self.0.set(p, key)
        }
        fn remove(&self, p: ProviderId) -> Result<()> {
            self.0.remove(p)
        }
    }

    #[test]
    fn remembered_keys_are_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = || FileKeys::new(dir.path().join("keys.toml"));
        let store = Remembered::new(Counting(file(), Default::default()));
        let reads = || store.inner.1.load(std::sync::atomic::Ordering::SeqCst);
        // Missing keys aren't remembered, so one added elsewhere shows up.
        assert_eq!(store.get(ProviderId::Fish).unwrap(), None);
        file().set(ProviderId::Fish, "fk").unwrap();
        assert_eq!(store.get(ProviderId::Fish).unwrap().as_deref(), Some("fk"));
        assert_eq!(store.get(ProviderId::Fish).unwrap().as_deref(), Some("fk"));
        assert_eq!(reads(), 2);
        // Changed elsewhere: stale until told to forget.
        file().set(ProviderId::Fish, "fk-2").unwrap();
        assert_eq!(store.get(ProviderId::Fish).unwrap().as_deref(), Some("fk"));
        store.forget();
        assert_eq!(
            store.get(ProviderId::Fish).unwrap().as_deref(),
            Some("fk-2")
        );
        store.remove(ProviderId::Fish).unwrap();
        assert!(!store.has(ProviderId::Fish).unwrap());
    }

    #[test]
    fn env_import_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileKeys::new(dir.path().join("keys.toml"));
        store.set(ProviderId::Elevenlabs, "mine").unwrap();
        let env = |k: &str| match k {
            "ELEVENLABS_API_KEY" => Some("from-env".to_string()),
            "FISH_API_KEY" => Some(" fish-env ".to_string()),
            "OPENROUTER_API_KEY" => Some("".to_string()),
            _ => None,
        };
        let imported = import_env(&store, env).unwrap();
        assert_eq!(imported, [ProviderId::Fish]);
        assert_eq!(
            store.get(ProviderId::Elevenlabs).unwrap().as_deref(),
            Some("mine")
        );
        assert_eq!(
            store.get(ProviderId::Fish).unwrap().as_deref(),
            Some("fish-env")
        );
        assert_eq!(store.get(ProviderId::Openrouter).unwrap(), None);
    }
}

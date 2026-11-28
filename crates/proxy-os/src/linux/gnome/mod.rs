mod journal;
mod keys;

use std::num::NonZeroU16;
use std::path::Path;

use gio::glib::Variant;
use gio::prelude::{ObjectExt, SettingsExt};
use gio::{Settings, SettingsBackend, SettingsSchema, SettingsSchemaSource};

use crate::OsProxyError;

use journal::{Change, SessionStore};
use keys::Key;

const SCHEMA: &str = "org.gnome.system.proxy";
const DCONF_BACKEND: &str = "DConfSettingsBackend";
const LOCAL_BYPASS: [&str; 3] = ["localhost", "127.0.0.0/8", "::1"];

/// GNOME settings transaction for the unprivileged desktop session.
/// The caller serializes all operations on a blocking thread and calls
/// `restore` before accepting a new connection lease.
pub struct GnomeProxySession {
    schema: SettingsSchema,
    store: SessionStore,
}

impl GnomeProxySession {
    /// Opens the desktop backend and takes exclusive ownership of this state directory.
    pub fn open(state_dir: &Path) -> Result<Self, OsProxyError> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            || SettingsBackend::default().type_().name() != DCONF_BACKEND
        {
            return Err(OsProxyError::UnsupportedPlatform);
        }
        gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .map_err(|_| OsProxyError::ReadFailed("GNOME session bus unavailable".into()))?;
        let schema = SettingsSchemaSource::default()
            .and_then(|source| source.lookup(SCHEMA, true))
            .ok_or(OsProxyError::UnsupportedPlatform)?;
        Ok(Self {
            schema,
            store: SessionStore::open(state_dir)?,
        })
    }

    /// Checks policy for a new Proxy connection without changing user settings.
    pub fn check_writable(&self) -> Result<(), OsProxyError> {
        let root = self.settings();
        for key in Key::ALL {
            ensure_writable(&root, key)?;
        }
        Ok(())
    }

    /// Captures the baseline, then applies the loopback proxy as one dconf change set.
    pub fn apply(&mut self, port: NonZeroU16, bypass: &[String]) -> Result<(), OsProxyError> {
        if self.store.load()?.is_some() {
            return Err(OsProxyError::OperationFailed(
                "GNOME proxy snapshot needs recovery".into(),
            ));
        }
        if bypass.iter().any(|entry| entry.contains('\0')) {
            return Err(OsProxyError::InvalidInput(
                "invalid GNOME proxy bypass entry".into(),
            ));
        }
        self.check_writable()?;
        let mut ignored = LOCAL_BYPASS.to_vec();
        for rule in bypass {
            if !ignored.contains(&rule.as_str()) {
                ignored.push(rule);
            }
        }
        let root = self.settings();
        let changes: Vec<_> = Key::ALL
            .into_iter()
            .map(|key| (key, key.target(port.get(), &ignored)))
            .collect();
        self.store.save(
            changes
                .iter()
                .map(|(key, target)| Change {
                    key: *key,
                    before: key.user_value(&root).map(|value| value.print(true).into()),
                    applied: target.print(true).into(),
                })
                .collect(),
        )?;

        let targets: Vec<_> = changes
            .into_iter()
            .map(|(key, target)| (key, Some(target)))
            .collect();
        let write = self.write_settings(&targets);
        if write.is_err() {
            self.restore()?;
        }
        write
    }

    /// Restores owned settings from a previous apply, including after a restart.
    /// A newer value written by the user remains in place.
    pub fn restore(&mut self) -> Result<bool, OsProxyError> {
        let Some(changes) = self.store.load()? else {
            return Ok(false);
        };
        let root = self.settings();
        let mut restore = Vec::new();
        for change in changes {
            let key = change.key;
            let applied = key.parse(&root, &change.applied)?;
            let before = change
                .before
                .as_deref()
                .map(|value| key.parse(&root, value))
                .transpose()?;
            if key.user_value(&root).as_ref() == Some(&applied) && before.as_ref() != Some(&applied)
            {
                restore.push((key, before));
            }
        }
        self.write_settings(&restore)?;
        self.store.clear()?;
        Ok(true)
    }

    fn settings(&self) -> Settings {
        Settings::new_full(&self.schema, SettingsBackend::NONE, None)
    }

    fn write_settings(&self, changes: &[(Key, Option<Variant>)]) -> Result<(), OsProxyError> {
        let root = self.settings();
        root.delay();
        for (key, target) in changes {
            ensure_writable(&root, *key)?;
            let (settings, name) = key.settings(&root);
            if let Some(value) = target {
                settings.set_value(name, value).map_err(|_| {
                    OsProxyError::OperationFailed(format!(
                        "cannot stage GNOME proxy setting {key:?}"
                    ))
                })?;
            } else {
                settings.reset(name);
            }
        }
        root.apply();
        Settings::sync();
        let current = self.settings();
        if changes.iter().any(|(key, expected)| {
            let (settings, name) = key.settings(&current);
            settings.user_value(name).as_ref() != expected.as_ref()
                || expected
                    .as_ref()
                    .is_some_and(|value| settings.value(name) != *value)
        }) {
            return Err(OsProxyError::OperationFailed(
                "GNOME settings did not persist".into(),
            ));
        }
        Ok(())
    }
}

fn ensure_writable(root: &Settings, key: Key) -> Result<(), OsProxyError> {
    let (settings, name) = key.settings(root);
    if !settings.is_writable(name) {
        return Err(OsProxyError::OperationFailed(format!(
            "GNOME proxy setting {key:?} is locked"
        )));
    }
    Ok(())
}

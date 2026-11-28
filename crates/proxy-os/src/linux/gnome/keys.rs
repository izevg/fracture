use gio::glib::{variant::ToVariant, Variant};
use gio::prelude::SettingsExt;
use gio::Settings;
use proxy_core::consts::net::LOOPBACK_HOST;
use serde::{Deserialize, Serialize};

use crate::OsProxyError;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Key {
    Mode,
    IgnoreHosts,
    HttpHost,
    HttpPort,
    HttpAuthentication,
    HttpsHost,
    HttpsPort,
    SocksHost,
    SocksPort,
}

impl Key {
    pub(super) const ALL: [Self; 9] = [
        Self::Mode,
        Self::IgnoreHosts,
        Self::HttpHost,
        Self::HttpPort,
        Self::HttpAuthentication,
        Self::HttpsHost,
        Self::HttpsPort,
        Self::SocksHost,
        Self::SocksPort,
    ];

    pub(super) fn settings(self, root: &Settings) -> (Settings, &'static str) {
        match self {
            Self::Mode => (root.clone(), "mode"),
            Self::IgnoreHosts => (root.clone(), "ignore-hosts"),
            Self::HttpHost => (root.child("http"), "host"),
            Self::HttpPort => (root.child("http"), "port"),
            Self::HttpAuthentication => (root.child("http"), "use-authentication"),
            Self::HttpsHost => (root.child("https"), "host"),
            Self::HttpsPort => (root.child("https"), "port"),
            Self::SocksHost => (root.child("socks"), "host"),
            Self::SocksPort => (root.child("socks"), "port"),
        }
    }

    pub(super) fn target(self, port: u16, bypass: &[&str]) -> Variant {
        match self {
            Self::Mode => "manual".to_variant(),
            Self::IgnoreHosts => bypass.to_variant(),
            Self::HttpHost | Self::HttpsHost | Self::SocksHost => LOOPBACK_HOST.to_variant(),
            Self::HttpPort | Self::HttpsPort | Self::SocksPort => i32::from(port).to_variant(),
            Self::HttpAuthentication => false.to_variant(),
        }
    }

    pub(super) fn parse(self, root: &Settings, text: &str) -> Result<Variant, OsProxyError> {
        let invalid =
            || OsProxyError::RestoreFailed(format!("invalid GNOME snapshot value for {self:?}"));
        let (settings, name) = self.settings(root);
        let schema = settings.settings_schema().ok_or_else(invalid)?;
        let schema_key = schema.key(name);
        let default = schema_key.default_value();
        let value = Variant::parse(Some(default.type_()), text).map_err(|_| invalid())?;
        schema_key
            .range_check(&value)
            .then_some(value)
            .ok_or_else(invalid)
    }

    pub(super) fn user_value(self, root: &Settings) -> Option<Variant> {
        let (settings, name) = self.settings(root);
        settings.user_value(name)
    }
}

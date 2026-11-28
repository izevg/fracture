use std::ptr;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{Boolean, CFType, CFTypeRef, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{
    CFDictionary, CFDictionaryCreateMutableCopy, CFDictionaryRef, CFMutableDictionary,
};
use core_foundation::propertylist::{
    create_data, create_with_data, kCFPropertyListBinaryFormat_v1_0,
};
use core_foundation::string::{CFString, CFStringRef};

use crate::{error::OsProxyError, model::snapshot::MacOsProxySettings};

type Properties = CFDictionary<CFString, CFType>;
type MutableProperties = CFMutableDictionary<CFString, CFType>;

const PROXY_KEYS: [&str; 10] = [
    "HTTPEnable",
    "HTTPProxy",
    "HTTPPort",
    "HTTPSEnable",
    "HTTPSProxy",
    "HTTPSPort",
    "SOCKSEnable",
    "SOCKSProxy",
    "SOCKSPort",
    "ExceptionsList",
];

#[link(name = "SystemConfiguration", kind = "framework")]
extern "C" {
    fn SCPreferencesCreate(allocator: CFTypeRef, name: CFStringRef, id: CFStringRef) -> CFTypeRef;
    fn SCPreferencesLock(prefs: CFTypeRef, wait: Boolean) -> Boolean;
    fn SCPreferencesUnlock(prefs: CFTypeRef) -> Boolean;
    fn SCPreferencesCommitChanges(prefs: CFTypeRef) -> Boolean;
    fn SCPreferencesApplyChanges(prefs: CFTypeRef) -> Boolean;
    fn SCNetworkSetCopyCurrent(prefs: CFTypeRef) -> CFTypeRef;
    fn SCNetworkSetCopyServices(set: CFTypeRef) -> CFArrayRef;
    fn SCNetworkServiceGetName(service: CFTypeRef) -> CFStringRef;
    fn SCNetworkServiceGetServiceID(service: CFTypeRef) -> CFStringRef;
    fn SCNetworkServiceCopy(prefs: CFTypeRef, service_id: CFStringRef) -> CFTypeRef;
    fn SCNetworkServiceCopyProtocol(service: CFTypeRef, protocol_type: CFStringRef) -> CFTypeRef;
    fn SCNetworkProtocolGetConfiguration(protocol: CFTypeRef) -> CFDictionaryRef;
    fn SCNetworkProtocolSetConfiguration(
        protocol: CFTypeRef,
        configuration: CFDictionaryRef,
    ) -> Boolean;
}

pub(in crate::macos) fn capture(service_name: &str) -> Result<MacOsProxySettings, OsProxyError> {
    capture_settings(service_name).map_err(|detail| OsProxyError::ReadFailed(detail.into()))
}

fn capture_settings(service_name: &str) -> Result<MacOsProxySettings, &'static str> {
    let prefs = open_preferences()?;
    // Copy functions return an owned reference. All borrowed values below stay within its lifetime.
    let set = unsafe { SCNetworkSetCopyCurrent(prefs.as_CFTypeRef()) };
    let set = owned(set).ok_or("no current macOS network location")?;
    let services = unsafe { SCNetworkSetCopyServices(set.as_CFTypeRef()) };
    if services.is_null() {
        return Err("could not enumerate macOS network services");
    }
    let services = unsafe { CFArray::<CFType>::wrap_under_create_rule(services) };
    let service_name = CFString::new(service_name);
    let service = services
        .iter()
        .find(|service| {
            borrowed_string(unsafe { SCNetworkServiceGetName(service.as_CFTypeRef()) })
                .is_some_and(|name| name == service_name)
        })
        .ok_or("macOS network service was not found in the current location")?;
    let service_id =
        borrowed_string(unsafe { SCNetworkServiceGetServiceID(service.as_CFTypeRef()) })
            .ok_or("macOS network service has no identifier")?;
    let protocol = proxy_protocol(&service)?;
    let properties = configuration(&protocol);
    let mut saved = MutableProperties::new();
    restore_managed(&properties, &mut saved);
    let data = create_data(saved.as_CFTypeRef(), kCFPropertyListBinaryFormat_v1_0)
        .map_err(|_| "could not encode macOS proxy settings")?;
    Ok(MacOsProxySettings {
        service_id: service_id.to_string(),
        properties: data.bytes().to_vec(),
    })
}

pub(in crate::macos) fn restore(settings: &MacOsProxySettings) -> Result<(), OsProxyError> {
    restore_settings(settings).map_err(|detail| OsProxyError::RestoreFailed(detail.into()))
}

fn restore_settings(settings: &MacOsProxySettings) -> Result<(), &'static str> {
    let saved = decode_properties(&settings.properties)?;
    let prefs = open_preferences()?;
    let prefs = LockedPreferences::lock(prefs)?;
    let service_id = CFString::new(&settings.service_id);
    let service = unsafe { SCNetworkServiceCopy(prefs.as_ref(), service_id.as_concrete_TypeRef()) };
    let service = owned(service).ok_or("could not reopen the original macOS network service")?;
    let protocol = proxy_protocol(&service)?;
    let current = configuration(&protocol);
    let updated =
        unsafe { CFDictionaryCreateMutableCopy(ptr::null(), 0, current.as_concrete_TypeRef()) };
    if updated.is_null() {
        return Err("could not copy the current macOS proxy settings");
    }
    let mut updated = unsafe { MutableProperties::wrap_under_create_rule(updated) };
    restore_managed(&saved, &mut updated);
    if unsafe {
        SCNetworkProtocolSetConfiguration(protocol.as_CFTypeRef(), updated.as_concrete_TypeRef())
    } == 0
    {
        return Err("could not restore macOS proxy settings");
    }
    if unsafe { SCPreferencesCommitChanges(prefs.as_ref()) } == 0 {
        return Err("could not commit the restored macOS proxy settings");
    }
    if unsafe { SCPreferencesApplyChanges(prefs.as_ref()) } == 0 {
        return Err("could not apply the restored macOS proxy settings");
    }
    Ok(())
}

fn restore_managed(saved: &Properties, target: &mut MutableProperties) {
    for key in PROXY_KEYS.map(CFString::new) {
        match saved.find(&key) {
            Some(value) => target.set(key, value.as_CFType()),
            None => target.remove(key),
        }
    }
}

fn decode_properties(data: &[u8]) -> Result<Properties, &'static str> {
    let (decoded, _) = create_with_data(CFData::from_buffer(data), 0)
        .map_err(|_| "could not decode the saved macOS proxy settings")?;
    let dictionary = owned(decoded)
        .and_then(CFType::downcast_into::<CFDictionary>)
        .ok_or("saved macOS proxy settings are not a dictionary")?;
    // A property-list dictionary has string keys and Core Foundation objects as values.
    Ok(unsafe { Properties::wrap_under_get_rule(dictionary.as_concrete_TypeRef()) })
}

fn open_preferences() -> Result<CFType, &'static str> {
    let name = CFString::new("Fracture");
    let prefs =
        unsafe { SCPreferencesCreate(ptr::null(), name.as_concrete_TypeRef(), ptr::null()) };
    owned(prefs).ok_or("could not open macOS network preferences")
}

fn proxy_protocol(service: &CFType) -> Result<CFType, &'static str> {
    let kind = CFString::new("Proxies");
    let protocol =
        unsafe { SCNetworkServiceCopyProtocol(service.as_CFTypeRef(), kind.as_concrete_TypeRef()) };
    owned(protocol).ok_or("macOS network service has no proxy protocol")
}

fn configuration(protocol: &CFType) -> Properties {
    let dictionary = unsafe { SCNetworkProtocolGetConfiguration(protocol.as_CFTypeRef()) };
    if dictionary.is_null() {
        Properties::from_CFType_pairs(&[])
    } else {
        // Get returns a borrowed reference. Retain it for the lifetime of the Rust value.
        unsafe { Properties::wrap_under_get_rule(dictionary) }
    }
}

fn owned(reference: CFTypeRef) -> Option<CFType> {
    (!reference.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(reference) })
}

fn borrowed_string(reference: CFStringRef) -> Option<CFString> {
    (!reference.is_null()).then(|| unsafe { CFString::wrap_under_get_rule(reference) })
}

struct LockedPreferences(CFType);

impl LockedPreferences {
    fn lock(prefs: CFType) -> Result<Self, &'static str> {
        // Fail quickly if another writer is active. The service keeps the saved snapshot for retry.
        if unsafe { SCPreferencesLock(prefs.as_CFTypeRef(), 0) } == 0 {
            return Err("could not lock macOS network preferences");
        }
        Ok(Self(prefs))
    }

    fn as_ref(&self) -> CFTypeRef {
        self.0.as_CFTypeRef()
    }
}

impl Drop for LockedPreferences {
    fn drop(&mut self) {
        unsafe { SCPreferencesUnlock(self.as_ref()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_foundation::number::CFNumber;

    #[test]
    fn restores_absent_and_present_keys_without_overwriting_other_settings() {
        let mut original = MutableProperties::new();
        original.set(CFString::new("HTTPEnable"), CFNumber::from(0).as_CFType());
        original.set(CFString::new("HTTPPort"), CFNumber::from(8443).as_CFType());
        let data = create_data(original.as_CFTypeRef(), kCFPropertyListBinaryFormat_v1_0).unwrap();
        let saved = decode_properties(data.bytes()).unwrap();

        let mut current = MutableProperties::new();
        current.set(CFString::new("HTTPEnable"), CFNumber::from(1).as_CFType());
        current.set(CFString::new("HTTPPort"), CFNumber::from(12334).as_CFType());
        current.set(
            CFString::new("HTTPProxy"),
            CFString::new("127.0.0.1").as_CFType(),
        );
        current.set(CFString::new("SOCKSEnable"), CFNumber::from(1).as_CFType());
        current.set(
            CFString::new("ProxyAutoConfigEnable"),
            CFNumber::from(1).as_CFType(),
        );

        restore_managed(&saved, &mut current);

        let expected = Properties::from_CFType_pairs(&[
            (CFString::new("HTTPEnable"), CFNumber::from(0).as_CFType()),
            (CFString::new("HTTPPort"), CFNumber::from(8443).as_CFType()),
            (
                CFString::new("ProxyAutoConfigEnable"),
                CFNumber::from(1).as_CFType(),
            ),
        ]);
        assert_eq!(current.to_immutable(), expected);
    }
}

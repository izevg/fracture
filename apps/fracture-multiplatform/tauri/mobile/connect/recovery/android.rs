use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jni::objects::{JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use proxy_core::relay::{BindingPreparer, BindingV1, PreparedBinding, RelayProvider};
use proxy_core::{IpcErrorKind, ProxyError};
use zeroize::Zeroizing;

use crate::mobile::discovery::keystore::{RelaySecretBox, SealedManifestEnvelope};
use crate::mobile::discovery::{load_recovery_state_at, plan::boottime_ms};
use crate::mobile::persistence::{self, RelayRecoveryGrant};

use super::{recovery_candidate, tracked, RecoveryCandidate};

struct ServiceSecretBox<'env, 'local> {
    env: RefCell<&'env mut JNIEnv<'local>>,
    owner: &'env JObject<'local>,
}

impl RelaySecretBox for ServiceSecretBox<'_, '_> {
    fn seal(&self, _plaintext_json: &str) -> Result<SealedManifestEnvelope, String> {
        Err("Recovery discovery is read-only".to_owned())
    }

    fn unseal(&self, envelope: &SealedManifestEnvelope) -> Result<String, String> {
        let mut env = self.env.borrow_mut();
        let unsealed = (|| {
            let format = env.new_string(&envelope.format)?;
            let iv = env.new_string(&envelope.iv_b64)?;
            let ciphertext = env.new_string(&envelope.ciphertext_b64)?;
            let result = env
                .call_method(
                    self.owner,
                    "unseal",
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[
                        JValue::Object(&format),
                        JValue::Object(&iv),
                        JValue::Object(&ciphertext),
                    ],
                )?
                .l()?;
            if result.is_null() {
                return Ok(None);
            }
            let plaintext = JString::from(result);
            let value: String = env.get_string(&plaintext)?.into();
            Ok::<_, jni::errors::Error>(Some(value))
        })();
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        unsealed
            .ok()
            .flatten()
            .ok_or_else(|| "Recovery discovery cannot be authenticated".to_owned())
    }
}

fn read_string(env: &mut JNIEnv<'_>, value: &JString<'_>) -> Option<String> {
    Some(env.get_string(value).ok()?.into())
}

fn authorize<'local>(
    env: &mut JNIEnv<'local>,
    owner: &JObject<'local>,
    data_dir: &JString<'local>,
    grant: &JString<'local>,
) -> Option<(PathBuf, RelayRecoveryGrant, RecoveryCandidate, u64)> {
    let data_dir = PathBuf::from(read_string(env, data_dir)?);
    if !data_dir.is_absolute() || !data_dir.is_dir() {
        return None;
    }
    let grant: RelayRecoveryGrant = serde_json::from_str(&read_string(env, grant)?).ok()?;
    let snapshot = {
        let secrets = ServiceSecretBox {
            env: RefCell::new(env),
            owner,
        };
        load_recovery_state_at(&data_dir, &secrets).ok()?
    };
    let routing = persistence::load_routing_at(&data_dir).ok()?;
    let wall_unix_ms = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
    .ok()?;
    let boot_ms = boottime_ms();
    let candidate = recovery_candidate(&snapshot, &grant, &routing, wall_unix_ms, boot_ms)?;
    Some((data_dir, grant, candidate, boot_ms))
}

fn to_java(env: &JNIEnv<'_>, value: Option<&str>) -> jstring {
    value
        .and_then(|value| env.new_string(value).ok())
        .map_or(ptr::null_mut(), JString::into_raw)
}

fn prepare_recovery_binding(
    binding: &BindingV1,
    vk_token: Option<Zeroizing<String>>,
    budget_ms: u64,
) -> Result<PreparedBinding, ProxyError> {
    if binding.provider != RelayProvider::VkTurn {
        return Ok(PreparedBinding {
            binding: binding.clone(),
            resource: None,
        });
    }
    let preparer = relay_auth::VkTurnPreparer::new(vk_token);
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_millis(budget_ms), preparer.prepare(binding))
            .await
            .map_err(|_| {
                ProxyError::new(
                    IpcErrorKind::EgressUnreachable,
                    "relay.deadline_exceeded",
                    "ICE signaling credential issuance timed out",
                )
            })?
    })
}

#[no_mangle]
extern "system" fn Java_io_fracture_client_vpn_relay_recovery_RelayRecoveryNative_plan<'local>(
    mut env: JNIEnv<'local>,
    owner: JObject<'local>,
    data_dir: JString<'local>,
    grant: JString<'local>,
    generation: jlong,
) -> jstring {
    let result = (|| {
        let (resolved_dir, consent, candidate, boot) =
            authorize(&mut env, &owner, &data_dir, &grant)?;
        let vk_token = if candidate.binding.provider == RelayProvider::VkTurn {
            let secrets = ServiceSecretBox {
                env: RefCell::new(&mut env),
                owner: &owner,
            };
            crate::relay_auth::mobile::load_sealed_token_at(&resolved_dir, &secrets)
                .ok()
                .flatten()
        } else {
            None
        };
        let prepared =
            candidate.prepare_with(generation.try_into().ok()?, boot, |binding, budget_ms| {
                prepare_recovery_binding(binding, vk_token, budget_ms)
            })?;
        let json = match serde_json::to_string(&prepared.plan) {
            Ok(json) => json,
            Err(_) => {
                tracked::release_resource(prepared.resource);
                return None;
            }
        };
        let payload = match env.new_string(json) {
            Ok(payload) => payload,
            Err(_) => {
                tracked::release_resource(prepared.resource);
                return None;
            }
        };
        tracked::track(
            prepared.plan.session_id.clone(),
            generation,
            consent,
            prepared.resource,
        );
        // A discovery commit that finished just before tracking must also veto this plan.
        if !still_authorized(
            &mut env,
            &owner,
            &data_dir,
            &grant,
            &prepared.plan.session_id,
        ) {
            tracked::release(&prepared.plan.session_id);
            return None;
        }
        Some(payload)
    })();
    result.map_or(ptr::null_mut(), JString::into_raw)
}

#[no_mangle]
extern "system" fn Java_io_fracture_client_vpn_relay_recovery_RelayRecoveryNative_stage<'local>(
    mut env: JNIEnv<'local>,
    owner: JObject<'local>,
    data_dir: JString<'local>,
    grant: JString<'local>,
    session_id: JString<'local>,
    generation: jlong,
    loopback_port: jint,
    lease: jlong,
    attempt_id: jlong,
) -> jstring {
    let path = (|| {
        let session_id = read_string(&mut env, &session_id)?;
        let (data_dir, grant, candidate, _) = authorize(&mut env, &owner, &data_dir, &grant)?;
        if !tracked::is_tracked(&session_id, generation, &grant) {
            return None;
        }
        let (spec, intent) = candidate.patch(
            grant,
            session_id,
            generation,
            loopback_port.try_into().ok()?,
            lease,
            attempt_id,
        )?;
        persistence::stage_recovery_session_spec(&data_dir, &spec, &intent).ok()
    })();
    to_java(&env, path.as_deref().and_then(Path::to_str))
}

fn still_authorized<'local>(
    env: &mut JNIEnv<'local>,
    owner: &JObject<'local>,
    data_dir: &JString<'local>,
    grant: &JString<'local>,
    session_id: &str,
) -> bool {
    authorize(env, owner, data_dir, grant)
        .is_some_and(|(_, consent, _, _)| tracked::owns_grant(session_id, &consent))
}

#[no_mangle]
extern "system" fn Java_io_fracture_client_vpn_relay_recovery_RelayRecoveryNative_validate<
    'local,
>(
    mut env: JNIEnv<'local>,
    owner: JObject<'local>,
    data_dir: JString<'local>,
    grant: JString<'local>,
    session_id: JString<'local>,
) -> jboolean {
    if read_string(&mut env, &session_id).is_some_and(|session_id| {
        still_authorized(&mut env, &owner, &data_dir, &grant, &session_id)
    }) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
extern "system" fn Java_io_fracture_client_vpn_relay_recovery_RelayRecoveryNative_owns<'local>(
    mut env: JNIEnv<'local>,
    _owner: JObject<'local>,
    session_id: JString<'local>,
    generation: jlong,
) -> jboolean {
    if read_string(&mut env, &session_id)
        .is_some_and(|session_id| tracked::owns_attempt(&session_id, generation))
    {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
extern "system" fn Java_io_fracture_client_vpn_relay_recovery_RelayRecoveryNative_release<
    'local,
>(
    mut env: JNIEnv<'local>,
    _owner: JObject<'local>,
    session_id: JString<'local>,
) {
    if let Some(session_id) = read_string(&mut env, &session_id) {
        tracked::release(&session_id);
    }
}

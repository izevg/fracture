use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

use jni::objects::{JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;

use crate::mobile::discovery::keystore::{RelaySecretBox, SealedManifestEnvelope};
use crate::mobile::discovery::{load_recovery_state_at, plan::boottime_ms};
use crate::mobile::persistence::{self, RelayRecoveryGrant};

use super::{
    issue_live_vk_turn, plan_and_register_recovery_with_unseal, recovery_candidate, tracked,
    RecoveryCandidate, RecoveryPlanRequest,
};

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
        let now = chrono::Utc::now().timestamp();
        let plan = plan_and_register_recovery_with_unseal(
            &mut env,
            RecoveryPlanRequest {
                data_dir: &resolved_dir,
                candidate: &candidate,
                generation,
                consent,
                now,
                boot_ms: boot,
            },
            |env, envelope| {
                ServiceSecretBox {
                    env: RefCell::new(env),
                    owner: &owner,
                }
                .unseal(envelope)
            },
            |token| issue_live_vk_turn(token, now),
            |env, session_id| still_authorized(env, &owner, &data_dir, &grant, session_id),
        )?;
        let json = match serde_json::to_string(&plan) {
            Ok(json) => json,
            Err(_) => {
                tracked::release(&plan.session_id);
                return None;
            }
        };
        match env.new_string(json) {
            Ok(payload) => Some(payload),
            Err(_) => {
                tracked::release(&plan.session_id);
                None
            }
        }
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

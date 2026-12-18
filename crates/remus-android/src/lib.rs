use jni::objects::{JByteArray, JClass};
use jni::sys::{jboolean, jbyteArray, jlong, JNI_TRUE};
use jni::JNIEnv;
use remus_core::{offline, Handshake, Identity, Session};
use std::collections::HashMap;
use std::ptr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};
use zeroize::Zeroizing;

struct Peer {
    identity: Identity,
    handshake: Option<Handshake>,
    session: Option<Session>,
}

static PEERS: OnceLock<Mutex<HashMap<i64, Peer>>> = OnceLock::new();
static NEXT_ID: AtomicI64 = AtomicI64::new(1);

fn peers() -> &'static Mutex<HashMap<i64, Peer>> {
    PEERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_peer<T>(
    id: jlong,
    action: impl FnOnce(&mut Peer) -> Result<T, String>,
) -> Result<T, String> {
    let mut peers = peers().lock().map_err(|_| "Native state is unavailable")?;
    let peer = peers.get_mut(&id).ok_or("Identity has been closed")?;
    action(peer)
}

fn fail(env: &mut JNIEnv<'_>, error: impl ToString) {
    let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
}

fn as_array(env: &mut JNIEnv<'_>, result: Result<Vec<u8>, String>) -> jbyteArray {
    match result {
        Ok(bytes) => match env.byte_array_from_slice(&bytes) {
            Ok(array) => array.into_raw(),
            Err(error) => {
                fail(env, error);
                ptr::null_mut()
            }
        },
        Err(error) => {
            fail(env, error);
            ptr::null_mut()
        }
    }
}

fn as_sensitive_array(
    env: &mut JNIEnv<'_>,
    result: Result<Zeroizing<Vec<u8>>, String>,
) -> jbyteArray {
    match result {
        Ok(bytes) => match env.byte_array_from_slice(&bytes) {
            Ok(array) => array.into_raw(),
            Err(error) => {
                fail(env, error);
                ptr::null_mut()
            }
        },
        Err(error) => {
            fail(env, error);
            ptr::null_mut()
        }
    }
}

fn input(env: &mut JNIEnv<'_>, bytes: &JByteArray<'_>) -> Result<Vec<u8>, String> {
    env.convert_byte_array(bytes)
        .map_err(|error| error.to_string())
}

fn register(identity: Identity) -> Result<jlong, String> {
    let id = NEXT_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| "Identity handle space exhausted")?;
    peers()
        .lock()
        .map_err(|_| "Native state is unavailable")?
        .insert(
            id,
            Peer {
                identity,
                handshake: None,
                session: None,
            },
        );
    Ok(id)
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_create(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jlong {
    let result = (|| {
        let identity = Identity::generate().map_err(|error| error.to_string())?;
        register(identity)
    })();
    match result {
        Ok(id) => id,
        Err(error) => {
            fail(&mut env, error);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_createFromPrivate(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    private: JByteArray<'_>,
) -> jlong {
    let result = input(&mut env, &private)
        .and_then(|bytes| Identity::from_private_key(bytes).map_err(|error| error.to_string()))
        .and_then(register);
    match result {
        Ok(id) => id,
        Err(error) => {
            fail(&mut env, error);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_destroy(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
) {
    match peers().lock() {
        Ok(mut peers) => {
            peers.remove(&id);
        }
        Err(_) => fail(&mut env, "Native state is unavailable"),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_publicKey(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jbyteArray {
    as_array(
        &mut env,
        with_peer(id, |peer| Ok(peer.identity.public_key().to_vec())),
    )
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_relayAuthProof(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    ephemeral: JByteArray<'_>,
    nonce: JByteArray<'_>,
    target: JByteArray<'_>,
) -> jbyteArray {
    let result = (|| {
        let ephemeral: [u8; 32] = input(&mut env, &ephemeral)?
            .try_into()
            .map_err(|_| "Relay key must be 32 bytes")?;
        let nonce: [u8; 32] = input(&mut env, &nonce)?
            .try_into()
            .map_err(|_| "Relay nonce must be 32 bytes")?;
        let target: [u8; 32] = input(&mut env, &target)?
            .try_into()
            .map_err(|_| "Target identity must be 32 bytes")?;
        with_peer(id, |peer| {
            peer.identity
                .relay_auth_proof(ephemeral, nonce, target)
                .map(|proof| proof.to_vec())
                .map_err(|error| error.to_string())
        })
    })();
    as_array(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_callAlertToken(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    contact: JByteArray<'_>,
    salt: JByteArray<'_>,
    caller: jboolean,
) -> jbyteArray {
    let result = (|| {
        let contact: [u8; 32] = input(&mut env, &contact)?
            .try_into()
            .map_err(|_| "Contact key must be 32 bytes")?;
        let salt: [u8; 32] = input(&mut env, &salt)?
            .try_into()
            .map_err(|_| "Call token salt must be 32 bytes")?;
        with_peer(id, |peer| {
            peer.identity
                .call_alert_token(contact, salt, caller == JNI_TRUE)
                .map(|token| token.to_vec())
                .map_err(|error| error.to_string())
        })
    })();
    as_array(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_sealOffline(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    recipient: JByteArray<'_>,
    plaintext: JByteArray<'_>,
) -> jbyteArray {
    let result = (|| {
        let recipient: [u8; 32] = input(&mut env, &recipient)?
            .try_into()
            .map_err(|_| "Recipient key must be 32 bytes")?;
        if env
            .get_array_length(&plaintext)
            .map_err(|error| error.to_string())? as usize
            > offline::MAX_PLAINTEXT
        {
            return Err("Offline message is too large".into());
        }
        let plaintext = Zeroizing::new(input(&mut env, &plaintext)?);
        with_peer(id, |peer| {
            offline::seal(&peer.identity, recipient, &plaintext).map_err(|error| error.to_string())
        })
    })();
    as_array(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_openOffline(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    sender: JByteArray<'_>,
    ciphertext: JByteArray<'_>,
) -> jbyteArray {
    let result = (|| {
        let sender: [u8; 32] = input(&mut env, &sender)?
            .try_into()
            .map_err(|_| "Sender key must be 32 bytes")?;
        if env
            .get_array_length(&ciphertext)
            .map_err(|error| error.to_string())? as usize
            > offline::MAX_CIPHERTEXT
        {
            return Err("Offline message is too large".into());
        }
        let ciphertext = input(&mut env, &ciphertext)?;
        with_peer(id, |peer| {
            offline::open(&peer.identity, sender, &ciphertext)
                .map(Zeroizing::new)
                .map_err(|error| error.to_string())
        })
    })();
    as_sensitive_array(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_start(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    key: JByteArray<'_>,
    initiator: jboolean,
) {
    let result = input(&mut env, &key).and_then(|bytes| {
        let key: [u8; 32] = bytes.try_into().map_err(|_| "Peer key must be 32 bytes")?;
        with_peer(id, |peer| {
            peer.session = None;
            peer.handshake = None;
            let handshake = if initiator == JNI_TRUE {
                Handshake::initiator(&peer.identity, key)
            } else {
                Handshake::responder(&peer.identity, key)
            };
            peer.handshake = Some(handshake.map_err(|error| error.to_string())?);
            Ok(())
        })
    });
    if let Err(error) = result {
        fail(&mut env, error);
    }
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_writeHandshake(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jbyteArray {
    as_array(
        &mut env,
        with_peer(id, |peer| {
            peer.handshake
                .as_mut()
                .ok_or("Handshake is unavailable")?
                .write()
                .map_err(|error| error.to_string())
        }),
    )
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_readHandshake(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    bytes: JByteArray<'_>,
) {
    let result = input(&mut env, &bytes).and_then(|bytes| {
        with_peer(id, |peer| {
            peer.handshake
                .as_mut()
                .ok_or("Handshake is unavailable")?
                .read(&bytes)
                .map_err(|error| error.to_string())
        })
    });
    if let Err(error) = result {
        fail(&mut env, error);
    }
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_finish(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
) {
    let result = with_peer(id, |peer| {
        let handshake = peer.handshake.take().ok_or("Handshake is unavailable")?;
        peer.session = Some(handshake.finish().map_err(|error| error.to_string())?);
        Ok(())
    });
    if let Err(error) = result {
        fail(&mut env, error);
    }
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_encrypt(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    bytes: JByteArray<'_>,
) -> jbyteArray {
    let result = input(&mut env, &bytes).and_then(|bytes| {
        with_peer(id, |peer| {
            peer.session
                .as_mut()
                .ok_or("Session is unavailable")?
                .encrypt(&bytes)
                .map_err(|error| error.to_string())
        })
    });
    as_array(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_org_tabula_remus_NativeBridge_decrypt(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    id: jlong,
    bytes: JByteArray<'_>,
) -> jbyteArray {
    let result = input(&mut env, &bytes).and_then(|bytes| {
        with_peer(id, |peer| {
            peer.session
                .as_mut()
                .ok_or("Session is unavailable")?
                .decrypt(&bytes)
                .map_err(|error| error.to_string())
        })
    });
    as_array(&mut env, result)
}

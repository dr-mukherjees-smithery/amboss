//! Android's half of the generic Bluetooth layer (`ch.smithery.amboss.ble`):
//! the GATT server (`BleServer`), advertising (`BleAdvertiser`) and the
//! sighting scan (`BleSighting`), reached by class lookup ([`init`]). The
//! server's callbacks and what the radio observed come back through the
//! `BleJni` natives below: the callbacks to the app's events
//! ([`crate::events`]), the observations into the platform event registry
//! ([`crate::platform_events`]). The client half (`BleClient`, on
//! `GattSession`) blocks per operation; a link's pushes and its drop come back
//! through the natives too.

use std::sync::OnceLock;

use amboss_ffi_android::jni::{
    JniError, cache_class, call_static_java_method, jbytearray_from_slice, jvalue_to_unit,
    jvalue_to_vec_u8, with_class,
};
use jni::JNIEnv;
use jni::objects::{
    GlobalRef, JByteArray, JClass, JIntArray, JObject, JObjectArray, JString, JValue, JValueGen,
};
use jni::sys::{jboolean, jbyteArray, jint, jlong};

use crate::server_layout::ServerLayout;
use crate::{
    BleEvent, BleFailure, CharacteristicIndex, GattLimits, GattPlatform, GattServerSpec, LinkId,
    LinkInfo, Subscription, codes, events, platform_events,
};

static SERVER_CLASS: OnceLock<GlobalRef> = OnceLock::new();
static ADVERTISER_CLASS: OnceLock<GlobalRef> = OnceLock::new();
static SIGHTING_CLASS: OnceLock<GlobalRef> = OnceLock::new();
static CLIENT_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// Caches the Kotlin classes; `AmbossJni.nativeInit` calls it.
pub fn init(env: &mut JNIEnv) {
    cache_class(env, &SERVER_CLASS, "ch/smithery/amboss/ble/BleServer");
    cache_class(
        env,
        &ADVERTISER_CLASS,
        "ch/smithery/amboss/ble/BleAdvertiser",
    );
    cache_class(env, &SIGHTING_CLASS, "ch/smithery/amboss/ble/BleSighting");
    cache_class(env, &CLIENT_CLASS, "ch/smithery/amboss/ble/BleClient");
}

/// The Android Bluetooth primitives an app's transport calls: the server
/// half, the client half, advertising, the scans.
#[derive(Debug, Default, Clone, Copy)]
pub struct AndroidGatt {
    limits: GattLimits,
}

impl AndroidGatt {
    pub fn new(limits: GattLimits) -> Self {
        Self { limits }
    }
}

impl GattPlatform for AndroidGatt {
    fn open_server(&self, spec: &GattServerSpec) -> Result<(), BleFailure> {
        let layout = ServerLayout::of(spec);
        with_class(&SERVER_CLASS, |env, class| {
            let service = java_string(env, layout.service)?;
            let uuids = java_strings(env, &layout.uuids)?;
            let properties = java_ints(env, &layout.properties)?;
            let values = java_byte_arrays(env, &layout.values)?;
            call_static_java_method(
                env,
                class,
                "openServer",
                "(Ljava/lang/String;[Ljava/lang/String;[I[[B)V",
                &[
                    JValue::Object(&service),
                    JValue::Object(&uuids),
                    JValue::Object(&properties),
                    JValue::Object(&values),
                ],
                jvalue_to_unit,
            )
        })
        .map_err(failed("openServer"))?;
        events::serve(Some(spec.clone()));
        Ok(())
    }

    fn close_server(&self) -> Result<(), BleFailure> {
        events::serve(None);
        with_class(&SERVER_CLASS, |env, class| {
            call_static_java_method(env, class, "closeServer", "()V", &[], jvalue_to_unit)
        })
        .map_err(failed("closeServer"))
    }

    fn kick_push(&self, link: LinkId, characteristic: CharacteristicIndex) {
        if !events::is_served(characteristic) {
            log::warn!(
                target: crate::LOG_TARGET,
                "server: kickPush({}) of characteristic {} outside the served spec, refused",
                link.0,
                characteristic.get()
            );
            return;
        }
        let Ok(id) = jint::try_from(link.0) else {
            return;
        };
        let kicked = with_class(&SERVER_CLASS, |env, class| {
            call_static_java_method(
                env,
                class,
                "kickPush",
                "(II)V",
                &[
                    JValue::Int(id),
                    JValue::Int(jint::from(characteristic.get())),
                ],
                jvalue_to_unit,
            )
        });
        if let Err(error) = kicked {
            log::warn!(target: crate::LOG_TARGET, "server: kickPush({id}) failed: {error}");
        }
    }

    fn connect(
        &self,
        address: &str,
        spec: &GattServerSpec,
        timeout_ms: u64,
    ) -> Result<LinkInfo, BleFailure> {
        let uuids: Vec<&str> = spec
            .characteristics()
            .map(|(_, characteristic)| characteristic.uuid())
            .collect();
        let mtu = jint::from(self.limits.mtu.get());
        let facts = with_class(&CLIENT_CLASS, |env, class| {
            let address = java_string(env, address)?;
            let service = java_string(env, spec.service())?;
            let uuids = java_strings(env, &uuids)?;
            call_static_java_method(
                env,
                class,
                "connect",
                "(Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;JI)[I",
                &[
                    JValue::Object(&address),
                    JValue::Object(&service),
                    JValue::Object(&uuids),
                    JValue::Long(millis(timeout_ms)),
                    JValue::Int(mtu),
                ],
                jvalue_to_ints,
            )
        })
        .map_err(failed("connect"))?;
        let info = link_info(&facts, spec).ok_or(BleFailure::Refused)?;
        events::link_opened(info.link, spec.clone());
        Ok(info)
    }

    fn read(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, BleFailure> {
        let id = link_arg(link)?;
        with_class(&CLIENT_CLASS, |env, class| {
            call_static_java_method(
                env,
                class,
                "read",
                "(IIJ)[B",
                &[
                    JValue::Int(id),
                    JValue::Int(jint::from(characteristic.get())),
                    JValue::Long(millis(timeout_ms)),
                ],
                jvalue_to_vec_u8,
            )
        })
        .map_err(failed("read"))
    }

    fn write(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        value: &[u8],
        with_response: bool,
        timeout_ms: u64,
    ) -> Result<(), BleFailure> {
        let id = link_arg(link)?;
        with_class(&CLIENT_CLASS, |env, class| {
            let value = jbytearray_from_slice(env, value)?;
            call_static_java_method(
                env,
                class,
                "write",
                "(II[BZJ)V",
                &[
                    JValue::Int(id),
                    JValue::Int(jint::from(characteristic.get())),
                    JValue::Object(&value),
                    JValue::Bool(jboolean::from(with_response)),
                    JValue::Long(millis(timeout_ms)),
                ],
                jvalue_to_unit,
            )
        })
        .map_err(failed("write"))
    }

    fn subscribe(
        &self,
        link: LinkId,
        characteristic: CharacteristicIndex,
        timeout_ms: u64,
    ) -> Result<Subscription, BleFailure> {
        let id = link_arg(link)?;
        with_class(&CLIENT_CLASS, |env, class| {
            call_static_java_method(
                env,
                class,
                "subscribe",
                "(IIJ)I",
                &[
                    JValue::Int(id),
                    JValue::Int(jint::from(characteristic.get())),
                    JValue::Long(millis(timeout_ms)),
                ],
                jvalue_to_int,
            )
        })
        .map(codes::subscription)
        .map_err(failed("subscribe"))
    }

    fn disconnect(&self, link: LinkId) {
        events::link_closed(link);
        let Ok(id) = link_arg(link) else {
            return;
        };
        let closed = with_class(&CLIENT_CLASS, |env, class| {
            call_static_java_method(
                env,
                class,
                "disconnect",
                "(I)V",
                &[JValue::Int(id)],
                jvalue_to_unit,
            )
        });
        if let Err(error) = closed {
            log::warn!(target: crate::LOG_TARGET, "client: disconnect({id}) failed: {error}");
        }
    }

    fn scan_window(&self, service: &str, window_ms: u64) -> Result<(), BleFailure> {
        let limits = self.limits;
        with_class(&CLIENT_CLASS, |env, class| {
            let service = java_string(env, service)?;
            call_static_java_method(
                env,
                class,
                "scanWindow",
                "(Ljava/lang/String;JIJJ)V",
                &[
                    JValue::Object(&service),
                    JValue::Long(millis(window_ms)),
                    JValue::Int(
                        jint::try_from(limits.scan_starts_per_window.get()).unwrap_or(jint::MAX),
                    ),
                    JValue::Long(millis(limits.scan_start_window_ms.get())),
                    JValue::Long(millis(limits.scan_window_grace_ms)),
                ],
                jvalue_to_unit,
            )
        })
        .map_err(failed("scanWindow"))
    }

    fn advertise(&self, service: &str, uuids16: &[u16]) -> Result<(), BleFailure> {
        let uuids16: Vec<jint> = uuids16.iter().copied().map(jint::from).collect();
        with_class(&ADVERTISER_CLASS, |env, class| {
            let service = java_string(env, service)?;
            let uuids16 = java_ints(env, &uuids16)?;
            call_static_java_method(
                env,
                class,
                "startAdvertising",
                "(Ljava/lang/String;[IJ)V",
                &[
                    JValue::Object(&service),
                    JValue::Object(&uuids16),
                    JValue::Long(millis(self.limits.start_timeout_ms.get())),
                ],
                jvalue_to_unit,
            )
        })
        .map_err(failed("startAdvertising"))
    }

    fn stop_advertising(&self) -> Result<(), BleFailure> {
        with_class(&ADVERTISER_CLASS, |env, class| {
            call_static_java_method(env, class, "stopAdvertising", "()V", &[], jvalue_to_unit)
        })
        .map_err(failed("stopAdvertising"))
    }

    fn start_sighting(&self, service: &str) -> Result<(), BleFailure> {
        let limits = self.limits;
        with_class(&SIGHTING_CLASS, |env, class| {
            let service = java_string(env, service)?;
            call_static_java_method(
                env,
                class,
                "startSighting",
                "(Ljava/lang/String;IJJJJ)V",
                &[
                    JValue::Object(&service),
                    JValue::Int(
                        jint::try_from(limits.scan_starts_per_window.get()).unwrap_or(jint::MAX),
                    ),
                    JValue::Long(millis(limits.scan_start_window_ms.get())),
                    JValue::Long(millis(limits.filter_check_after_ms.get())),
                    JValue::Long(millis(limits.filter_check_ms.get())),
                    JValue::Long(millis(limits.sighting_deaf_ms.get())),
                ],
                jvalue_to_unit,
            )
        })
        .map_err(failed("startSighting"))
    }

    fn stop_sighting(&self) -> Result<(), BleFailure> {
        with_class(&SIGHTING_CLASS, |env, class| {
            call_static_java_method(env, class, "stopSighting", "()V", &[], jvalue_to_unit)
        })
        .map_err(failed("stopSighting"))
    }
}

/// A down-call that did not reach Kotlin, or threw there: the typed
/// failure an `AmbossFailure` names, else a refusal.
fn failed(call: &'static str) -> impl Fn(JniError) -> BleFailure {
    move |error| {
        log::warn!(target: crate::LOG_TARGET, "{call} failed: {error}");
        match error {
            JniError::Failure { code, .. } => codes::failure(i64::from(code)),
            _ => BleFailure::Refused,
        }
    }
}

fn millis(value: u64) -> jlong {
    jlong::try_from(value).unwrap_or(jlong::MAX)
}

/// A link id as Kotlin takes it; one past `int` names no link Kotlin made.
fn link_arg(link: LinkId) -> Result<jint, BleFailure> {
    jint::try_from(link.0).map_err(|_| BleFailure::LinkDropped)
}

/// What `BleClient.connect` answered — `[link, mtu, present…, indicating…]`,
/// one flag per characteristic of `spec` in its order — as a [`LinkInfo`];
/// none for an answer of another shape.
fn link_info(facts: &[jint], spec: &GattServerSpec) -> Option<LinkInfo> {
    let count = spec.characteristics().count();
    let (&[link, mtu], flags) = facts.split_first_chunk::<2>()?;
    if flags.len() != 2 * count {
        return None;
    }
    let (present, indicating) = flags.split_at(count);
    let link = codes::link_id(link)?;
    let flagged = |flags: &[jint]| -> Vec<CharacteristicIndex> {
        spec.characteristics()
            .zip(flags)
            .filter(|(_, flag)| **flag != 0)
            .map(|((index, _), _)| index)
            .collect()
    };
    Some(LinkInfo {
        link,
        max_write: usize::try_from(mtu).unwrap_or(0).saturating_sub(3),
        present: flagged(present),
        indicating: flagged(indicating),
    })
}

/// A Java `int` result.
fn jvalue_to_int(_: &mut JNIEnv<'_>, value: JValueGen<JObject<'_>>) -> Result<jint, JniError> {
    value.i().map_err(|e| JniError::JniCall(e.to_string()))
}

/// A Java `int[]` result.
fn jvalue_to_ints(
    env: &mut JNIEnv<'_>,
    value: JValueGen<JObject<'_>>,
) -> Result<Vec<jint>, JniError> {
    let object = value.l().map_err(|e| JniError::JniCall(e.to_string()))?;
    let array = JIntArray::from(object);
    let length = env
        .get_array_length(&array)
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    let mut values = vec![0; usize::try_from(length).unwrap_or(0)];
    env.get_int_array_region(&array, 0, &mut values)
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    Ok(values)
}

fn java_string<'a>(env: &mut JNIEnv<'a>, text: &str) -> Result<JString<'a>, JniError> {
    env.new_string(text)
        .map_err(|e| JniError::JniCall(e.to_string()))
}

fn java_ints<'a>(env: &mut JNIEnv<'a>, values: &[jint]) -> Result<JIntArray<'a>, JniError> {
    let length = jint::try_from(values.len()).map_err(|e| JniError::JniCall(e.to_string()))?;
    let array = env
        .new_int_array(length)
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    env.set_int_array_region(&array, 0, values)
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    Ok(array)
}

fn java_strings<'a>(env: &mut JNIEnv<'a>, texts: &[&str]) -> Result<JObjectArray<'a>, JniError> {
    let length = jint::try_from(texts.len()).map_err(|e| JniError::JniCall(e.to_string()))?;
    let array = env
        .new_object_array(length, "java/lang/String", JObject::null())
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    for (index, text) in (0..length).zip(texts) {
        let text = java_string(env, text)?;
        env.set_object_array_element(&array, index, text)
            .map_err(|e| JniError::JniCall(e.to_string()))?;
    }
    Ok(array)
}

/// A Java `byte[][]`; `null` where there are no bytes.
fn java_byte_arrays<'a>(
    env: &mut JNIEnv<'a>,
    values: &[Option<&[u8]>],
) -> Result<JObjectArray<'a>, JniError> {
    let length = jint::try_from(values.len()).map_err(|e| JniError::JniCall(e.to_string()))?;
    let array = env
        .new_object_array(length, "[B", JObject::null())
        .map_err(|e| JniError::JniCall(e.to_string()))?;
    for (index, value) in (0..length).zip(values) {
        if let Some(bytes) = value {
            let bytes = jbytearray_from_slice(env, bytes)?;
            env.set_object_array_element(&array, index, bytes)
                .map_err(|e| JniError::JniCall(e.to_string()))?;
        }
    }
    Ok(array)
}

/// `bytes` as a new Java array; null for none (or when the JVM refused one).
fn java_bytes(env: &mut JNIEnv<'_>, bytes: Option<Vec<u8>>) -> jbyteArray {
    bytes
        .and_then(|bytes| jbytearray_from_slice(env, &bytes).ok())
        .map_or(std::ptr::null_mut(), JByteArray::into_raw)
}

// `BleJni.nativeConnected(int)`: a central connected; `link` is the id
// `BleServer` gave the connection.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeConnected(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
) {
    if let Some(link) = codes::link_id(link) {
        events::deliver((), |events| events.connected(link));
    }
}

// `BleJni.nativeDisconnected(int)`: the central's link went.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeDisconnected(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
) {
    if let Some(link) = codes::link_id(link) {
        events::deliver((), |events| events.disconnected(link));
    }
}

// `BleJni.nativeMtu(int, int)`: the link agreed on an MTU.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeMtu(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    mtu: jint,
) {
    if let (Some(link), Ok(mtu)) = (codes::link_id(link), u16::try_from(mtu)) {
        events::deliver((), |events| events.mtu(link, mtu));
    }
}

// `BleJni.nativeSubscribe(int, int, int)`: the central wrote a
// characteristic's CCCD — off (0), notifications (1) or indications (2).
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeSubscribe(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    characteristic: jint,
    mode: jint,
) {
    if let (Some(link), Some(characteristic)) =
        (codes::link_id(link), events::served(characteristic))
    {
        events::deliver((), |events| {
            events.subscribe(link, characteristic, codes::subscription(mode))
        });
    }
}

// `BleJni.nativeWrite(int, int, byte[])`: a complete write to a writable
// characteristic.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeWrite(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    characteristic: jint,
    value: JByteArray<'_>,
) {
    let (Some(link), Some(characteristic), Ok(value)) = (
        codes::link_id(link),
        events::served(characteristic),
        env.convert_byte_array(&value),
    ) else {
        return;
    };
    events::deliver((), |events| events.write(link, characteristic, &value));
}

// `BleJni.nativePrepare(int, int, int, byte[])`: one chunk of a long
// (prepared) write at `offset`.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativePrepare(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    characteristic: jint,
    offset: jint,
    value: JByteArray<'_>,
) {
    let (Some(link), Some(characteristic), Ok(offset), Ok(value)) = (
        codes::link_id(link),
        events::served(characteristic),
        u16::try_from(offset),
        env.convert_byte_array(&value),
    ) else {
        return;
    };
    events::deliver((), |events| {
        events.prepare(link, characteristic, offset, &value)
    });
}

// `BleJni.nativeExecute(int, boolean)`: the central executes (or cancels)
// its prepared writes.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeExecute(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    commit: jboolean,
) {
    if let Some(link) = codes::link_id(link) {
        events::deliver((), |events| events.execute(link, commit != 0));
    }
}

// `BleJni.nativeRead(int, int): byte[]`: the value a read of the
// characteristic answers with; null when there is none to give (a failed
// read).
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeRead(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    characteristic: jint,
) -> jbyteArray {
    let value = codes::link_id(link)
        .zip(events::served(characteristic))
        .and_then(|(link, characteristic)| {
            events::deliver(None, |events| {
                events::read_value(events, link, characteristic)
            })
        });
    java_bytes(&mut env, value)
}

// `BleJni.nativePushNext(int, int): byte[]`: the next chunk of the link's
// push of the characteristic; null ends the push.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativePushNext(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    characteristic: jint,
) -> jbyteArray {
    let chunk = codes::link_id(link)
        .zip(events::served(characteristic))
        .and_then(|(link, characteristic)| {
            events::deliver(None, |events| {
                events::push_value(events, link, characteristic)
            })
        });
    java_bytes(&mut env, chunk)
}

// `BleJni.nativePushDone(int, int, boolean)`: the pushed chunk was
// confirmed or not.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativePushDone(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    characteristic: jint,
    confirmed: jboolean,
) {
    if let (Some(link), Some(characteristic)) =
        (codes::link_id(link), events::served(characteristic))
    {
        events::deliver((), |events| {
            events.push_done(link, characteristic, codes::push_result(confirmed != 0))
        });
    }
}

// `BleJni.nativeBluetoothDown()`: the system's Bluetooth went down; every
// central's link went with it.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeBluetoothDown(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    events::deliver((), |events| events.bluetooth_down());
}

// `BleJni.nativeNotified(int, int, byte[])`: the peer pushed a value for
// a characteristic on a link this phone opened.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeNotified(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
    characteristic: jint,
    value: JByteArray<'_>,
) {
    let Some(link) = codes::link_id(link) else {
        return;
    };
    let (Some(characteristic), Ok(value)) = (
        events::opened(link, characteristic),
        env.convert_byte_array(&value),
    ) else {
        return;
    };
    events::deliver((), |events| events.notified(link, characteristic, &value));
}

// `BleJni.nativeLinkDown(int)`: a link this phone opened went.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeLinkDown(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    link: jint,
) {
    let Some(link) = codes::link_id(link) else {
        return;
    };
    if !events::is_opened(link) {
        return;
    }
    events::link_closed(link);
    events::deliver((), |events| events.link_down(link));
}

// `BleJni.nativeAdvertSeen(String, int, int[])`: a scan window saw a phone
// advertising the service at `address`, at `rssi`, with these 16-bit
// service UUIDs.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeAdvertSeen(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    address: JString<'_>,
    rssi: jint,
    uuids16: JIntArray<'_>,
) {
    let Ok(address) = env.get_string(&address) else {
        return;
    };
    let Some(uuids16) = int_array(&mut env, &uuids16) else {
        return;
    };
    let address: String = address.into();
    events::deliver((), |events| events.advert_seen(&address, rssi, &uuids16));
}

// `BleJni.nativeReportSeen(String, int[])`: the sighting scan saw a phone
// advertising the service at `address`, with these 16-bit service UUIDs.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeReportSeen(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    address: JString<'_>,
    uuids16: JIntArray<'_>,
) {
    let Ok(address) = env.get_string(&address) else {
        return;
    };
    let Some(uuids16) = int_array(&mut env, &uuids16) else {
        return;
    };
    platform_events::report(BleEvent::Seen {
        address: address.into(),
        uuids16,
    });
}

/// A Java `int[]` of 16-bit UUIDs; none the JVM would not hand over.
fn int_array(env: &mut JNIEnv<'_>, array: &JIntArray<'_>) -> Option<Vec<u16>> {
    let length = env.get_array_length(array).ok()?;
    let mut raw = vec![0; usize::try_from(length).unwrap_or(0)];
    env.get_int_array_region(array, 0, &mut raw).ok()?;
    Some(
        raw.into_iter()
            .filter_map(|uuid| u16::try_from(uuid).ok())
            .collect(),
    )
}

// `BleJni.nativeReportBluetoothBack()`: the system's Bluetooth came back
// on; the old stack's handles are dropped.
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeReportBluetoothBack(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    platform_events::report(BleEvent::BluetoothBack);
}

// `BleJni.nativeReportScanDeaf(int)`: the sighting scan is deaf — `0` its
// hardware filter (an unfiltered scan saw what the filtered one did not),
// `1` the scanner itself (silent, a restart did not help).
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_ble_BleJni_nativeReportScanDeaf(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    what: jint,
) {
    if let Some(what) = codes::scan_deafness(what) {
        platform_events::report(BleEvent::ScanDeaf(what));
    }
}

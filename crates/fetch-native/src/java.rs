//! `HttpsURLConnection`, the client of Android, which keeps a copy only where an application installs a cache.

use std::ffi::c_int;
use std::ptr::null_mut;

use jni::objects::{JObject, JString, JValue};
use jni::sys::{JNI_OK, jint, jsize};
use jni::{JNIEnv, JavaVM};

use crate::waiting::{Arrived, Sent};

/// The most bytes of one piece.
const PIECE: usize = 1 << 16;
/// How long a connection may take and stay silent, in milliseconds. The limits of the download are shorter, so this only ends a call that nobody waits for any more.
const LATEST: jint = 120_000;

/// The virtual machine of this process, of which Android has one.
#[allow(unsafe_code)]
fn machine() -> Result<JavaVM, String> {
    type Created = unsafe extern "C" fn(*mut *mut jni::sys::JavaVM, jsize, *mut jsize) -> c_int;
    let told = |error: libloading::Error| error.to_string();
    let mut found = null_mut();
    let mut count = 0;
    // SAFETY: the system's own library is loaded in every application, and declares the function with this signature. It writes no more than one pointer.
    unsafe {
        let library = libloading::Library::new("libnativehelper.so").map_err(told)?;
        let created = library.get::<Created>(b"JNI_GetCreatedJavaVMs\0");
        let code = created.map_err(told)?(&raw mut found, 1, &raw mut count);
        if code != JNI_OK || count != 1 {
            return Err("the process has no virtual machine".to_owned());
        }
        JavaVM::from_raw(found).map_err(|error| error.to_string())
    }
}

/// Whether the one who waits for the download still takes what arrives.
type Wanted = bool;

fn hand_on(sent: &Sent, arrived: Arrived) -> Wanted {
    sent.send(Ok(arrived)).is_ok()
}

fn text<'a>(java: &mut JNIEnv<'a>, value: JObject<'a>) -> jni::errors::Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    let value = JString::from(value);
    let held = java.get_string(&value)?;
    Ok(Some(held.into()))
}

/// Asks for the address and hands on what arrives.
fn receive(
    java: &mut JNIEnv<'_>,
    connection: &JObject<'_>,
    sent: &Sent,
) -> jni::errors::Result<()> {
    let property = "(Ljava/lang/String;Ljava/lang/String;)V";
    for (name, value) in [
        ("User-Agent", "weight-client"),
        ("Cache-Control", "no-cache, no-store"),
    ] {
        let (name, value) = (java.new_string(name)?, java.new_string(value)?);
        let given = [JValue::Object(&name), JValue::Object(&value)];
        java.call_method(connection, "setRequestProperty", property, &given)?;
    }
    java.call_method(connection, "setUseCaches", "(Z)V", &[JValue::Bool(0)])?;
    for limit in ["setConnectTimeout", "setReadTimeout"] {
        java.call_method(connection, limit, "(I)V", &[JValue::Int(LATEST)])?;
    }
    // A redirection to an address that is not secure is not followed, and has its own status.
    let status = java.call_method(connection, "getResponseCode", "()I", &[])?;
    let status = u16::try_from(status.i()?).unwrap_or_default();
    let kind = java.call_method(connection, "getContentType", "()Ljava/lang/String;", &[])?;
    let media_type = text(java, kind.l()?)?;
    let is_content = (200..300).contains(&status);
    if !hand_on(sent, Arrived::Answer { status, media_type }) || !is_content {
        return Ok(());
    }
    let stream = "()Ljava/io/InputStream;";
    let stream = java.call_method(connection, "getInputStream", stream, &[])?;
    let stream = stream.l()?;
    let buffer = java.new_byte_array(PIECE as jsize)?;
    loop {
        let given = [JValue::Object(&buffer)];
        let read = java.call_method(&stream, "read", "([B)I", &given)?.i()?;
        // The stream gives a negative number at its end.
        let Ok(read) = usize::try_from(read) else {
            hand_on(sent, Arrived::End);
            return Ok(());
        };
        let mut piece = vec![0; read];
        java.get_byte_array_region(&buffer, 0, &mut piece)?;
        let piece = piece.into_iter().map(i8::cast_unsigned).collect();
        if !hand_on(sent, Arrived::Piece(piece)) {
            return Ok(());
        }
    }
}

/// What a failed call says. An exception that stays pending would end the next call.
fn reason(java: &mut JNIEnv<'_>, error: &jni::errors::Error) -> String {
    let told = java.exception_occurred().and_then(|thrown| {
        java.exception_clear()?;
        if thrown.is_null() {
            return Ok(None);
        }
        let words = java.call_method(&thrown, "toString", "()Ljava/lang/String;", &[])?;
        text(java, words.l()?)
    });
    told.ok().flatten().unwrap_or_else(|| error.to_string())
}

/// Fetches an address, and hands on what arrives.
pub fn fetch(address: &str, sent: &Sent) -> Result<(), String> {
    let machine = machine()?;
    let attached = machine.attach_current_thread();
    let mut java = attached.map_err(|error| error.to_string())?;
    let opened = |java: &mut JNIEnv<'_>| -> jni::errors::Result<()> {
        let address = java.new_string(address)?;
        let given = [JValue::Object(&address)];
        let url = java.new_object("java/net/URL", "(Ljava/lang/String;)V", &given)?;
        let connection = "()Ljava/net/URLConnection;";
        let connection = java.call_method(&url, "openConnection", connection, &[])?;
        let connection = connection.l()?;
        let received = receive(java, &connection, sent);
        if received.is_ok() {
            java.call_method(&connection, "disconnect", "()V", &[])?;
        }
        received
    };
    opened(&mut java).map_err(|error| reason(&mut java, &error))
}

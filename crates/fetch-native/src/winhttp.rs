//! `WinHTTP`, the client of Windows for programs, which keeps no copy of what it fetches.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_REFRESH, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest,
};

use crate::waiting::{Arrived, Sent};

/// The port of a secure address that names none.
const PORT: u16 = 443;
/// The most bytes of one piece.
const PIECE: usize = 1 << 16;
/// The most characters that are read of a content type.
const KIND: usize = 256;

/// A handle of the library, which is closed with it.
struct Handle(*mut c_void);

impl Drop for Handle {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the library gave the handle, and nothing closed it before.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Why the last call of this thread failed.
#[allow(unsafe_code)]
fn refused(call: &str) -> String {
    // SAFETY: the call takes nothing.
    let code = unsafe { GetLastError() };
    format!("{call} failed with the error {code} of Windows")
}

fn opened(handle: *mut c_void, call: &str) -> Result<Handle, String> {
    if handle.is_null() {
        return Err(refused(call));
    }
    Ok(Handle(handle))
}

fn done(result: i32, call: &str) -> Result<(), String> {
    if result == 0 {
        return Err(refused(call));
    }
    Ok(())
}

/// A text as Windows reads it.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The host, the port, and the path of a secure address.
fn parts(address: &str) -> Result<(&str, u16, &str), String> {
    let rest = address.strip_prefix("https://");
    let rest = rest.ok_or("the registry has no secure address")?;
    let (place, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    match place.split_once(':') {
        Some((host, port)) => {
            let port = port.parse().map_err(|_| "the address has no port")?;
            Ok((host, port, path))
        }
        None => Ok((place, PORT, path)),
    }
}

/// Fetches an address, and hands on what arrives. The library follows no redirection to an address that is not secure.
#[allow(unsafe_code)]
pub fn fetch(address: &str, sent: &Sent) -> Result<(), String> {
    let (host, port, path) = parts(address)?;
    let (agent, host, path, verb) = (wide("weight-client"), wide(host), wide(path), wide("GET"));
    let header: Vec<u16> = "Cache-Control: no-cache, no-store".encode_utf16().collect();
    // SAFETY: every text ends with a zero and outlives the calls, and each handle is open until the end of this function. They are closed in the reverse order, the request first.
    let (_session, _connection, request) = unsafe {
        let way = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
        let session = WinHttpOpen(agent.as_ptr(), way, null(), null(), 0);
        let session = opened(session, "WinHttpOpen")?;
        let connection = WinHttpConnect(session.0, host.as_ptr(), port, 0);
        let connection = opened(connection, "WinHttpConnect")?;
        let request = WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
        );
        (session, connection, opened(request, "WinHttpOpenRequest")?)
    };
    let mut status = 0_u32;
    let mut size = size_of::<u32>() as u32;
    let mut kind = [0_u16; KIND];
    let mut length = size_of_val(&kind) as u32;
    // SAFETY: the request is open, the header has the length that is given, and each buffer the size that is given in bytes.
    let typed = unsafe {
        let count = header.len() as u32;
        let asked = WinHttpSendRequest(request.0, header.as_ptr(), count, null(), 0, 0, 0);
        done(asked, "WinHttpSendRequest")?;
        done(
            WinHttpReceiveResponse(request.0, null_mut()),
            "WinHttpReceiveResponse",
        )?;
        let number = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        let told = WinHttpQueryHeaders(
            request.0,
            number,
            null(),
            (&raw mut status).cast(),
            &raw mut size,
            null_mut(),
        );
        done(told, "WinHttpQueryHeaders")?;
        // An answer need not say what it holds.
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_TYPE,
            null(),
            kind.as_mut_ptr().cast(),
            &raw mut length,
            null_mut(),
        ) != 0
    };
    let kind = kind.get(..length as usize / size_of::<u16>());
    let answer = Arrived::Answer {
        status: u16::try_from(status).map_err(|_| "the answer has no status")?,
        media_type: kind.filter(|_| typed).map(String::from_utf16_lossy),
    };
    if sent.send(Ok(answer)).is_err() {
        return Ok(());
    }
    // A connection that is cut after what has arrived was read ends the content without an error, so the length that the answer names is compared.
    let mut told = [0_u16; KIND];
    let mut told_length = size_of_val(&told) as u32;
    // SAFETY: the request is open, and the buffer has the size that is given in bytes.
    let has_length = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH,
            null(),
            told.as_mut_ptr().cast(),
            &raw mut told_length,
            null_mut(),
        ) != 0
    };
    let named = told.get(..told_length as usize / size_of::<u16>());
    let named = named.filter(|_| has_length).map(String::from_utf16_lossy);
    let named: Option<u64> = named.and_then(|named| named.parse().ok());
    let mut received = 0_u64;
    loop {
        // `WinHttpReadData` waits until its buffer is full, so it is asked for no more than has arrived: a slow download would otherwise tell of no byte for a whole piece.
        let mut waiting = 0_u32;
        // SAFETY: the request is open, and the number is written to a place of its size.
        let asked = unsafe { WinHttpQueryDataAvailable(request.0, &raw mut waiting) };
        done(asked, "WinHttpQueryDataAvailable")?;
        // Where nothing is left, a read of the whole size returns nothing and ends the content.
        let size = match waiting {
            0 => PIECE,
            waiting => PIECE.min(waiting as usize),
        };
        let mut piece = vec![0_u8; size];
        let mut read = 0_u32;
        // SAFETY: the request is open, and the buffer has the size that is given.
        let got = unsafe {
            let size = size as u32;
            WinHttpReadData(request.0, piece.as_mut_ptr().cast(), size, &raw mut read)
        };
        done(got, "WinHttpReadData")?;
        piece.truncate(read as usize);
        let end = piece.is_empty();
        received += piece.len() as u64;
        if end && named.is_some_and(|named| received < named) {
            return Err(format!("the connection ended after {received} bytes"));
        }
        let arrived = if end {
            Arrived::End
        } else {
            Arrived::Piece(piece)
        };
        if sent.send(Ok(arrived)).is_err() || end {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_a_host_a_port_and_a_path() {
        assert_eq!(parts("https://host/a/b"), Ok(("host", 443, "/a/b")));
        assert_eq!(parts("https://host:8443"), Ok(("host", 8443, "")));
        assert!(parts("http://host/a").is_err());
    }
}

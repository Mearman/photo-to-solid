//! `libcurl` through its C interface. The library belongs to the system and is loaded when the first download starts.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_void};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::Instant;

use core_contracts::LocalFuture;
use libloading::Library;
use orchestrator::registry::{Body, DownloadError, DownloadLimits, Pace};

type Handle = *mut c_void;

/// The names under which the systems have the library.
const NAMES: &[&str] = if cfg!(target_os = "macos") {
    &["/usr/lib/libcurl.4.dylib"]
} else {
    // The second is the same library, built on another library for secure connections.
    &["libcurl.so.4", "libcurl-gnutls.so.4"]
};

/// The options of `curl/curl.h` that a download sets, by their numbers, which never change.
mod option {
    use std::ffi::c_int;

    pub const WRITE_DATA: c_int = 10_001;
    pub const URL: c_int = 10_002;
    pub const USER_AGENT: c_int = 10_018;
    pub const HTTP_HEADER: c_int = 10_023;
    pub const FOLLOW: c_int = 52;
    pub const AUTHORITIES: c_int = 10_065;
    pub const REDIRECTS: c_int = 68;
    pub const NO_SIGNAL: c_int = 99;
    pub const PROTOCOLS: c_int = 181;
    pub const REDIRECT_PROTOCOLS: c_int = 182;
    pub const WRITE: c_int = 20_011;
}

/// `CURLPROTO_HTTPS`, the only protocol that is spoken, also after a redirection.
const SECURE: c_long = 2;
/// `CURLINFO_RESPONSE_CODE` and `CURLINFO_CONTENT_TYPE`.
const STATUS: c_int = 0x20_0002;
const CONTENT_TYPE: c_int = 0x10_0012;
/// `CURLMSG_DONE`.
const DONE: c_int = 1;

#[repr(C)]
struct Message {
    kind: c_int,
    transfer: Handle,
    /// A union of a pointer and the result of the transfer, whose first bytes are the result.
    result: c_int,
}

macro_rules! library {
    ($($field:ident = $symbol:literal: $kind:ty,)+) => {
        struct Curl {
            $($field: $kind,)+
            /// Keeps the code of the functions loaded.
            _library: Library,
        }

        impl Curl {
            #[allow(unsafe_code)]
            fn load(name: &str) -> Result<Self, libloading::Error> {
                // SAFETY: the system's own library runs only its initialisers.
                let library = unsafe { Library::new(name) }?;
                Ok(Self {
                    $(
                        // SAFETY: the library's header declares the symbol with this signature.
                        $field: *unsafe { library.get::<$kind>($symbol) }?,
                    )+
                    _library: library,
                })
            }
        }
    };
}

library! {
    start = b"curl_global_init\0": unsafe extern "C" fn(c_long) -> c_int,
    make = b"curl_easy_init\0": unsafe extern "C" fn() -> Handle,
    set = b"curl_easy_setopt\0": unsafe extern "C" fn(Handle, c_int, ...) -> c_int,
    tell = b"curl_easy_getinfo\0": unsafe extern "C" fn(Handle, c_int, ...) -> c_int,
    reason = b"curl_easy_strerror\0": unsafe extern "C" fn(c_int) -> *const c_char,
    free = b"curl_easy_cleanup\0": unsafe extern "C" fn(Handle),
    append = b"curl_slist_append\0": unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    free_list = b"curl_slist_free_all\0": unsafe extern "C" fn(Handle),
    make_set = b"curl_multi_init\0": unsafe extern "C" fn() -> Handle,
    add = b"curl_multi_add_handle\0": unsafe extern "C" fn(Handle, Handle) -> c_int,
    remove = b"curl_multi_remove_handle\0": unsafe extern "C" fn(Handle, Handle) -> c_int,
    perform = b"curl_multi_perform\0": unsafe extern "C" fn(Handle, *mut c_int) -> c_int,
    wait = b"curl_multi_wait\0": unsafe extern "C" fn(Handle, *mut c_void, u32, c_int, *mut c_int) -> c_int,
    read = b"curl_multi_info_read\0": unsafe extern "C" fn(Handle, *mut c_int) -> *const Message,
    free_set = b"curl_multi_cleanup\0": unsafe extern "C" fn(Handle) -> c_int,
}

fn broken(reason: impl Into<String>) -> DownloadError {
    DownloadError::Connection(reason.into())
}

/// The library, which is loaded and started once for the process.
#[allow(unsafe_code)]
fn library() -> Result<&'static Curl, DownloadError> {
    static LOADED: OnceLock<Result<Curl, String>> = OnceLock::new();
    let loaded = LOADED.get_or_init(|| {
        let mut refused = Vec::new();
        for name in NAMES {
            match Curl::load(name) {
                Ok(curl) => {
                    // SAFETY: the lock lets one thread at a time run this, as the library asks. 3 starts everything.
                    let code = unsafe { (curl.start)(3) };
                    if code == 0 {
                        return Ok(curl);
                    }
                    refused.push(format!("curl_global_init returned {code}"));
                }
                Err(error) => refused.push(error.to_string()),
            }
        }
        Err(format!("the system has no libcurl: {}", refused.join("; ")))
    });
    loaded.as_ref().map_err(|reason| broken(reason.as_str()))
}

/// One download. Dropping it closes the connection.
pub struct Transfer {
    curl: &'static Curl,
    set: Handle,
    easy: Handle,
    headers: Handle,
    /// What has arrived and was not handed on yet. The library writes to it while [`Transfer::turn`] runs.
    arrived: Box<RefCell<Vec<u8>>>,
    pace: Pace,
    began: Instant,
    /// The result of the transfer, once it has ended.
    ended: Option<c_int>,
    media_type: Option<String>,
}

#[allow(unsafe_code)]
extern "C" fn write(bytes: *const u8, size: usize, count: usize, target: *mut c_void) -> usize {
    let length = size * count;
    if length > 0 {
        // SAFETY: the library passes the pointer that `Transfer::open` gave it, whose value lives as long as the transfer, and bytes of this length. Nothing else borrows the value while the library runs.
        let (target, bytes) = unsafe {
            (
                &*target.cast::<RefCell<Vec<u8>>>(),
                std::slice::from_raw_parts(bytes, length),
            )
        };
        target.borrow_mut().extend_from_slice(bytes);
    }
    length
}

impl Transfer {
    /// Asks for an address, and waits until the answer has begun.
    #[allow(unsafe_code)]
    pub fn open(
        address: &str,
        authorities: Option<&Path>,
        limits: DownloadLimits,
    ) -> Result<Self, DownloadError> {
        let curl = library()?;
        // SAFETY: the library was started.
        let (set, easy) = unsafe { ((curl.make_set)(), (curl.make)()) };
        let mut own = Self {
            curl,
            set,
            easy,
            headers: null_mut(),
            arrived: Box::default(),
            pace: Pace::new(limits, 0.0),
            began: Instant::now(),
            ended: None,
            media_type: None,
        };
        if set.is_null() || easy.is_null() {
            return Err(broken("libcurl gave no transfer"));
        }
        own.text(option::URL, address)?;
        own.text(option::USER_AGENT, "weight-client")?;
        if let Some(file) = authorities {
            own.text(option::AUTHORITIES, &file.to_string_lossy())?;
        }
        for (which, value) in [
            (option::FOLLOW, 1),
            (option::REDIRECTS, 5),
            (option::NO_SIGNAL, 1),
            (option::PROTOCOLS, SECURE),
            (option::REDIRECT_PROTOCOLS, SECURE),
        ] {
            // SAFETY: the transfer is open, and these options take a long.
            own.accepted(unsafe { (curl.set)(easy, which, value as c_long) })?;
        }
        // Nothing between here and the registry may answer from a copy, or keep one.
        // SAFETY: the text ends with a zero, and the library copies it.
        own.headers =
            unsafe { (curl.append)(null_mut(), c"Cache-Control: no-cache, no-store".as_ptr()) };
        let target: *const RefCell<Vec<u8>> = &raw const *own.arrived;
        let writer: extern "C" fn(*const u8, usize, usize, *mut c_void) -> usize = write;
        // SAFETY: the list and the buffer live as long as the transfer, and the function has the signature that the option asks for.
        unsafe {
            own.accepted((curl.set)(easy, option::HTTP_HEADER, own.headers))?;
            own.accepted((curl.set)(easy, option::WRITE, writer))?;
            own.accepted((curl.set)(easy, option::WRITE_DATA, target))?;
            own.accepted((curl.add)(set, easy))?;
        }
        while own.ended.is_none() && own.arrived.borrow().is_empty() {
            own.turn()?;
        }
        own.finished()?;
        let mut status: c_long = 0;
        let mut kind: *const c_char = std::ptr::null();
        // SAFETY: the pointers are to locals of the types that these values have. The text belongs to the transfer.
        unsafe {
            own.accepted((curl.tell)(easy, STATUS, &raw mut status))?;
            own.accepted((curl.tell)(easy, CONTENT_TYPE, &raw mut kind))?;
            if !kind.is_null() {
                own.media_type = Some(CStr::from_ptr(kind).to_string_lossy().into_owned());
            }
        }
        if !(200..300).contains(&status) {
            return Err(DownloadError::Status(status as u16));
        }
        Ok(own)
    }

    #[allow(unsafe_code)]
    fn text(&self, option: c_int, value: &str) -> Result<(), DownloadError> {
        let value = CString::new(value).map_err(|_| broken("an address holds a zero"))?;
        // SAFETY: the transfer is open, the text ends with a zero, and the library copies it.
        self.accepted(unsafe { (self.curl.set)(self.easy, option, value.as_ptr()) })
    }

    fn accepted(&self, code: c_int) -> Result<(), DownloadError> {
        if code == 0 {
            return Ok(());
        }
        Err(broken(format!("libcurl refused a call with {code}")))
    }

    fn now(&self) -> f64 {
        self.began.elapsed().as_secs_f64() * 1000.0
    }

    /// Lets the library work until something has arrived, the transfer has ended, or a limit has passed.
    #[allow(unsafe_code)]
    fn turn(&mut self) -> Result<(), DownloadError> {
        let left = self.pace.left(self.now())?;
        let before = self.arrived.borrow().len();
        let mut running = 0;
        // SAFETY: the set is open, and the pointer is to a local.
        self.accepted(unsafe { (self.curl.perform)(self.set, &raw mut running) })?;
        let more = self.arrived.borrow().len() - before;
        if more > 0 {
            let now = self.now();
            self.pace.received(more, now);
        }
        let mut others = 0;
        loop {
            // SAFETY: as above. The message lives until the next call for this set.
            let message = unsafe { (self.curl.read)(self.set, &raw mut others).as_ref() };
            let Some(message) = message else { break };
            if message.kind == DONE && message.transfer == self.easy {
                self.ended = Some(message.result);
            }
        }
        if more == 0 && self.ended.is_none() {
            // A wait without a socket returns at once in old versions, so that it is short changes nothing.
            let wait = left.ceil().min(50.0) as c_int;
            // SAFETY: the set is open, and no further sockets are given.
            let waited = unsafe { (self.curl.wait)(self.set, null_mut(), 0, wait, null_mut()) };
            self.accepted(waited)?;
        }
        Ok(())
    }

    /// Fails if the transfer ended in any way but whole.
    #[allow(unsafe_code)]
    fn finished(&self) -> Result<(), DownloadError> {
        let Some(code) = self.ended.filter(|code| *code != 0) else {
            return Ok(());
        };
        // SAFETY: the library gives a constant text for every number.
        let reason = unsafe { CStr::from_ptr((self.curl.reason)(code)) };
        Err(broken(reason.to_string_lossy()))
    }
}

impl Body for Transfer {
    fn media_type(&self) -> Option<String> {
        self.media_type.clone()
    }

    fn next(&mut self) -> LocalFuture<'_, Result<Option<Vec<u8>>, DownloadError>> {
        let next = loop {
            let arrived = self.arrived.take();
            if !arrived.is_empty() {
                break Ok(Some(arrived));
            }
            if self.ended.is_some() {
                break self.finished().map(|()| None);
            }
            if let Err(error) = self.turn() {
                break Err(error);
            }
        };
        Box::pin(std::future::ready(next))
    }
}

impl Drop for Transfer {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: each handle came from the library and is freed once, the transfer after it has left the set and the list after the transfer.
        unsafe {
            if !self.easy.is_null() {
                if !self.set.is_null() {
                    (self.curl.remove)(self.set, self.easy);
                }
                (self.curl.free)(self.easy);
            }
            if !self.headers.is_null() {
                (self.curl.free_list)(self.headers);
            }
            if !self.set.is_null() {
                (self.curl.free_set)(self.set);
            }
        }
    }
}

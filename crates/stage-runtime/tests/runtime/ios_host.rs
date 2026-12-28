//! The application in which the iOS Simulator runs the test that needs one. scripts/native_stage_runtime.sh packs it, and names the test program in `PHOTO_TO_SOLID_PROGRAM`: installing an application takes the right to run from every other file in it, while the Simulator can run a file of the computer.

#![cfg_attr(target_os = "ios", allow(unsafe_code, clippy::unwrap_used))]

#[cfg(target_os = "ios")]
mod hosted;

#[cfg(target_os = "ios")]
mod application {
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::ptr::{null, null_mut};

    use super::hosted;

    type Callback =
        extern "C" fn(*mut c_void, *mut c_void, *const c_void, *const c_void, *const c_void);
    /// `CFNotificationSuspensionBehaviorDeliverImmediately`.
    const AT_ONCE: isize = 4;
    /// `kCFStringEncodingUTF8`.
    const UTF8: u32 = 0x0800_0100;
    /// The class of the application's delegate and of its scene's, which Info.plist names too. UIKit runs no application without them.
    const DELEGATE: &CStr = c"RuntimeDelegate";

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            allocator: *const c_void,
            text: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFNotificationCenterGetLocalCenter() -> *mut c_void;
        fn CFNotificationCenterAddObserver(
            center: *mut c_void,
            observer: *const c_void,
            callback: Callback,
            name: *const c_void,
            object: *const c_void,
            behaviour: isize,
        );
    }

    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {
        static UIApplicationDidEnterBackgroundNotification: *const c_void;
        static UIApplicationWillEnterForegroundNotification: *const c_void;
        fn UIApplicationMain(
            count: c_int,
            arguments: *mut *mut c_char,
            principal: *const c_void,
            delegate: *const c_void,
        ) -> c_int;
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn objc_getProtocol(name: *const c_char) -> *mut c_void;
        fn objc_allocateProtocol(name: *const c_char) -> *mut c_void;
        fn objc_registerProtocol(protocol: *mut c_void);
        fn objc_allocateClassPair(
            parent: *mut c_void,
            name: *const c_char,
            extra: usize,
        ) -> *mut c_void;
        fn class_addProtocol(class: *mut c_void, protocol: *mut c_void) -> bool;
        fn objc_registerClassPair(class: *mut c_void);
    }

    extern "C" fn hidden(
        _: *mut c_void,
        _: *mut c_void,
        _: *const c_void,
        _: *const c_void,
        _: *const c_void,
    ) {
        hosted::notice(true);
    }

    extern "C" fn shown(
        _: *mut c_void,
        _: *mut c_void,
        _: *const c_void,
        _: *const c_void,
        _: *const c_void,
    ) {
        hosted::notice(false);
    }

    pub fn run() {
        let program = std::env::var_os("PHOTO_TO_SOLID_PROGRAM").unwrap();
        hosted::run(program.into(), std::env::temp_dir());
        // SAFETY: UIKit is loaded, so its class exists, and a class, or a protocol that the runtime does not know, may be registered once. Both names are constants of UIKit, the local center lives as long as the process, and an observer without an object needs none to outlive it. UIKit accepts an application without a principal class, and this is the first thread.
        unsafe {
            let center = CFNotificationCenterGetLocalCenter();
            for (name, callback) in [
                (
                    UIApplicationDidEnterBackgroundNotification,
                    hidden as Callback,
                ),
                (
                    UIApplicationWillEnterForegroundNotification,
                    shown as Callback,
                ),
            ] {
                CFNotificationCenterAddObserver(center, null(), callback, name, null(), AT_ONCE);
            }
            let class = objc_allocateClassPair(
                objc_getClass(c"UIResponder".as_ptr()),
                DELEGATE.as_ptr(),
                0,
            );
            for protocol in [c"UIApplicationDelegate", c"UIWindowSceneDelegate"] {
                // The Objective-C runtime knows a protocol of UIKit only when a loaded library carries its description, and it compares protocols by name.
                let mut known = objc_getProtocol(protocol.as_ptr());
                if known.is_null() {
                    known = objc_allocateProtocol(protocol.as_ptr());
                    objc_registerProtocol(known);
                }
                class_addProtocol(class, known);
            }
            objc_registerClassPair(class);
            let delegate = CFStringCreateWithCString(null(), DELEGATE.as_ptr(), UTF8);
            UIApplicationMain(0, null_mut(), null(), delegate);
        }
    }
}

fn main() {
    #[cfg(target_os = "ios")]
    application::run();
}

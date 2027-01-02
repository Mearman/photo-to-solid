//! The host probe of a browser (`A-003`).
#![cfg(target_family = "wasm")]

use std::rc::Rc;

use core_contracts::LocalFuture;
use orchestrator::compute::Clock;
use orchestrator::governor::HostProbe;
use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::WorkerGlobalScope;

/// The clock of this worker.
#[derive(Clone, Copy, Debug, Default)]
pub struct WebClock;

impl Clock for WebClock {
    fn milliseconds(&self) -> f64 {
        let scope: WorkerGlobalScope = js_sys::global().unchecked_into();
        // Every browser has it in every worker, and without it no duration can be told.
        scope.performance().map_or(0.0, |clock| clock.now())
    }
}

/// What a browser tells about its host. Only a page knows the number of touch points and passes it on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostSigns {
    /// `navigator.userAgentData.platform`, where the browser has it.
    pub platform_hint: Option<String>,
    /// `navigator.userAgentData.mobile`, where the browser has it.
    pub mobile_hint: Option<bool>,
    /// `navigator.platform`, which a request for desktop sites does not change.
    pub platform: String,
    /// `navigator.maxTouchPoints`.
    pub touch_points: u32,
}

impl HostSigns {
    /// Reads the signs in this worker, with the number of touch points that the page has seen.
    #[must_use]
    pub fn read(touch_points: u32) -> Self {
        let scope: WorkerGlobalScope = js_sys::global().unchecked_into();
        let navigator = scope.navigator();
        let get = |object: &JsValue, name: &str| js_sys::Reflect::get(object, &name.into()).ok();
        let hints = get(&navigator, "userAgentData").filter(|hints| hints.is_object());
        let hint = |name: &str| hints.as_ref().and_then(|hints| get(hints, name));
        Self {
            platform_hint: hint("platform").and_then(|platform| platform.as_string()),
            mobile_hint: hint("mobile").and_then(|mobile| mobile.as_bool()),
            platform: navigator.platform().unwrap_or_default(),
            touch_points,
        }
    }

    /// Whether the host counts as mobile (`A-126`): one that runs iOS, iPadOS, or Android, and any whose class the signs leave open. The user agent is not asked, since it may claim to be a desktop's.
    #[must_use]
    pub fn is_mobile(&self) -> bool {
        const DESKTOPS: [&str; 3] = ["Win", "Linux x86_64", "Linux i686"];
        if self.mobile_hint == Some(true) {
            return true;
        }
        if let Some(platform) = &self.platform_hint {
            let known = ["Windows", "Linux", "macOS", "Chrome OS", "Chromium OS"];
            return !known.contains(&platform.as_str());
        }
        // A Mac has no touch screen, and an iPad can call itself a Mac.
        if self.platform.starts_with("Mac") {
            return self.touch_points > 1;
        }
        !DESKTOPS
            .iter()
            .any(|desktop| self.platform.starts_with(desktop))
    }
}

/// Measures the throughput of a backend in multiply-accumulate operations per second.
pub type Throughput = Rc<dyn Fn() -> LocalFuture<'static, Option<u64>>>;

/// The probes of a browser.
#[derive(Clone)]
pub struct WebProbe {
    signs: HostSigns,
    throughput: Throughput,
}

impl WebProbe {
    /// Judges the host by `signs`, and measures with `throughput`.
    #[must_use]
    pub const fn new(signs: HostSigns, throughput: Throughput) -> Self {
        Self { signs, throughput }
    }
}

impl HostProbe for WebProbe {
    /// No browser reports free memory.
    fn free_memory(&self) -> Option<u64> {
        None
    }

    fn throughput(&self) -> LocalFuture<'_, Option<u64>> {
        (self.throughput)()
    }

    fn is_mobile(&self) -> bool {
        self.signs.is_mobile()
    }
}

//! What only the page itself can do for the application.

use store_web::reason;
use wasm_bindgen_futures::JsFuture;

/// Whether the browser exempts the origin from eviction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Persistence {
    /// It does.
    Granted,
    /// It does not, or cannot be asked. The shell tells the user, and the application relies on recovery from eviction (`A-045`).
    Refused,
}

/// Asks the browser for persistent storage. The shell calls this before the first job (`A-027`).
///
/// # Errors
/// Returns the browser's error if it cannot answer.
pub async fn request_persistence() -> Result<Persistence, String> {
    let window = web_sys::window().ok_or("only a page can ask for persistent storage")?;
    let manager = window.navigator().storage();
    let offered = js_sys::Reflect::has(&manager, &"persist".into());
    if !offered.map_err(|error| reason(&error))? {
        return Ok(Persistence::Refused);
    }
    let asked = manager.persist().map_err(|error| reason(&error))?;
    let agreed = JsFuture::from(asked)
        .await
        .map_err(|error| reason(&error))?;
    Ok(if agreed.is_truthy() {
        Persistence::Granted
    } else {
        Persistence::Refused
    })
}

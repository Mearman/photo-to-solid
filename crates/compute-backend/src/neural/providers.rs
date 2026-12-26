//! Which hardware providers the Windows ML path registers (`A-129`). The rule names no Windows type, so that every host can test it.

use core_contracts::component::BackendError;

/// Whether a provider can be used, as the catalogue of Windows ML tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    /// It is installed, and this process can load it.
    Ready,
    /// It is installed, and this process has yet to join its package.
    NotReady,
    /// It is not installed. Making it ready would download it.
    NotPresent,
}

/// A hardware provider for this host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    /// Its name in the runtime.
    pub name: String,
    /// Its version, where the catalogue gives one.
    pub version: Option<String>,
    /// Whether it can be used.
    pub readiness: Readiness,
}

/// The list of hardware providers that the system keeps.
pub trait Catalogue {
    /// The providers for this host, installed or not.
    ///
    /// # Errors
    /// Returns why the list cannot be read.
    fn providers(&self) -> Result<Vec<Provider>, BackendError>;

    /// Makes a provider usable in this process and returns the path of its library. For one that is not installed this would start a download.
    ///
    /// # Errors
    /// Returns why the provider cannot be used.
    fn library(&self, provider: &Provider) -> Result<String, BackendError>;
}

/// What became of the providers of a catalogue.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registered {
    /// Those that the runtime has now.
    pub present: Vec<Provider>,
    /// The name of each other one, with the reason.
    pub missing: Vec<(String, String)>,
}

/// Registers each installed provider with the runtime through `add`, which takes the provider's name and the path of its library. One that is not installed is never asked for, and one that fails does not keep the others away.
///
/// # Errors
/// Returns why the catalogue cannot be read.
pub fn register(
    catalogue: &dyn Catalogue,
    add: &mut dyn FnMut(&str, &str) -> Result<(), BackendError>,
) -> Result<Registered, BackendError> {
    let mut registered = Registered::default();
    for provider in catalogue.providers()? {
        if provider.readiness == Readiness::NotPresent {
            let reason = "it is not installed".to_owned();
            registered.missing.push((provider.name, reason));
            continue;
        }
        let library = catalogue.library(&provider);
        match library.and_then(|path| add(&provider.name, &path)) {
            Ok(()) => registered.present.push(provider),
            Err(error) => registered.missing.push((provider.name, error.to_string())),
        }
    }
    Ok(registered)
}

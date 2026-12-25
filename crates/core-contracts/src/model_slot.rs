//! The slot that keeps two models from being resident together (`A-081`).

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

/// One entry of a slot's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotEvent {
    /// The named model was granted the slot.
    Loaded(String),
    /// The named model gave the slot back.
    Released(String),
}

#[derive(Debug, Default)]
struct SlotState {
    held: Option<String>,
    log: Vec<SlotEvent>,
}

/// A slot for one model. Clones share the same slot.
#[derive(Clone, Debug, Default)]
pub struct ModelSlot {
    state: Rc<RefCell<SlotState>>,
}

impl ModelSlot {
    /// An empty slot with an empty log.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Grants the slot to `model` until the returned lease is dropped, and logs the load.
    ///
    /// # Errors
    /// Returns [`SlotOccupied`] while another lease is alive, and logs nothing.
    pub fn acquire(&self, model: &str) -> Result<ModelLease, SlotOccupied> {
        let mut state = self.state.borrow_mut();
        if let Some(held) = &state.held {
            return Err(SlotOccupied {
                held: held.clone(),
                requested: model.to_owned(),
            });
        }
        state.held = Some(model.to_owned());
        state.log.push(SlotEvent::Loaded(model.to_owned()));
        Ok(ModelLease {
            model: model.to_owned(),
            slot: self.clone(),
        })
    }

    /// Every load and release so far, in order.
    #[must_use]
    pub fn log(&self) -> Vec<SlotEvent> {
        self.state.borrow().log.clone()
    }
}

/// The right to hold one model in memory. Only [`ModelSlot::acquire`] makes one, and dropping it logs the release.
#[derive(Debug)]
pub struct ModelLease {
    model: String,
    slot: ModelSlot,
}

impl ModelLease {
    /// The identifier of the model that the lease is for.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }
}

impl Drop for ModelLease {
    fn drop(&mut self) {
        let mut state = self.slot.state.borrow_mut();
        state.held = None;
        state.log.push(SlotEvent::Released(self.model.clone()));
    }
}

/// A model was requested while another was still loaded.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SlotOccupied {
    /// The model that holds the slot.
    pub held: String,
    /// The model that was refused.
    pub requested: String,
}

impl fmt::Display for SlotOccupied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cannot load {} while {} is loaded",
            self.requested, self.held
        )
    }
}

impl std::error::Error for SlotOccupied {}

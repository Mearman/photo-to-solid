//! A host that lets an interruption meet a stage's last message at the moment that a test asks for (`A-052`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use artefact_store::digest::Digest;
use artefact_store::lock::LockProvider;
use artefact_store::storage::{AreaId, StorageHost};
use core_contracts::LocalFuture;
use core_contracts::artefact::ContentAddress;
use orchestrator::host::{
    Answer, Assignment, BoundaryId, Ending, Event, Host, Isolation, Message, Work,
};

use crate::mocks::Edge;
use crate::scenario::{Fate, Interruption, Twist};

/// How long the end of a boundary is held back so that the stage can finish meanwhile, in milliseconds. The stage has a fraction of a second of work, and a loaded computer needs many times that.
const HELD_BACK: u64 = 10_000;

pub(crate) struct Twisted {
    inner: Rc<dyn Host>,
    edge: Rc<dyn Edge>,
    twist: Twist,
    /// The boundary of the stage that is interrupted.
    target: Cell<Option<BoundaryId>>,
    interrupted: Cell<bool>,
    kept: RefCell<Vec<Message>>,
}

impl Twisted {
    pub(crate) fn new(inner: Rc<dyn Host>, edge: Rc<dyn Edge>, twist: Twist) -> Self {
        Self {
            inner,
            edge,
            twist,
            target: Cell::new(None),
            interrupted: Cell::new(false),
            kept: RefCell::default(),
        }
    }

    fn interruption(&self) -> Event {
        self.interrupted.set(true);
        match self.twist.event {
            Interruption::Cancel => Event::Cancel,
            // The watchdog counts at most one tick of any gap, so the test gives a tick longer than its limit.
            Interruption::Timeout => Event::Tick(u64::MAX),
        }
    }

    /// The message as the test wants the orchestrator to find it.
    fn changed(&self, message: Message) -> Option<Message> {
        match (self.twist.message, message) {
            (Fate::Lost, _) => None,
            (
                Fate::NamesMissing,
                Message::Finished {
                    mut payloads,
                    output,
                },
            ) => {
                for payload in &mut payloads {
                    let nowhere = ContentAddress::from_digest([1; 32]);
                    payload
                        .record
                        .chunks
                        .iter_mut()
                        .for_each(|chunk| *chunk = nowhere);
                }
                Some(Message::Finished { payloads, output })
            }
            (_, message) => Some(message),
        }
    }

    async fn next(&self) -> Event {
        let event = self.inner.event().await;
        let Event::Message(sender, message) = event else {
            return event;
        };
        if self.interrupted.get() || Some(sender) != self.target.get() {
            return Event::Message(sender, message);
        }
        match (self.twist.message, message) {
            (Fate::ArrivesLate, Message::Progress(_)) => {
                self.edge.reached("interrupted before the message").await;
                self.interruption()
            }
            (fate, message @ Message::Finished { .. }) if fate != Fate::ArrivesLate => {
                self.edge.reached("interrupted after the message").await;
                let kept = self.changed(message);
                self.kept.borrow_mut().extend(kept);
                self.interruption()
            }
            (_, message) => Event::Message(sender, message),
        }
    }
}

impl Host for Twisted {
    fn isolation(&self) -> Isolation {
        self.inner.isolation()
    }

    fn decoder_isolation(&self) -> Isolation {
        self.inner.decoder_isolation()
    }

    fn storage(&self) -> &dyn StorageHost {
        self.inner.storage()
    }

    fn digest(&self) -> Rc<dyn Digest> {
        self.inner.digest()
    }

    fn locks(&self) -> Option<&dyn LockProvider> {
        self.inner.locks()
    }

    fn instance(&self) -> &AreaId {
        self.inner.instance()
    }

    fn launch<'a>(
        &'a self,
        assignment: &'a Assignment,
    ) -> LocalFuture<'a, Result<BoundaryId, String>> {
        Box::pin(async move {
            let id = self.inner.launch(assignment).await?;
            let stage = match &assignment.work {
                Work::Stage(input) => Some(input.kind()),
                Work::Decode(_) => None,
            };
            if stage == Some(self.twist.stage) && self.target.get().is_none() {
                self.target.set(Some(id));
            }
            Ok(id)
        })
    }

    fn answer(&self, boundary: BoundaryId, answer: Answer) {
        self.inner.answer(boundary, answer);
    }

    fn event(&self) -> LocalFuture<'_, Event> {
        Box::pin(self.next())
    }

    fn end(&self, boundary: BoundaryId) -> LocalFuture<'_, Ending> {
        Box::pin(async move {
            let is_target = Some(boundary) == self.target.get() && self.interrupted.get();
            if is_target && self.twist.message == Fate::ArrivesLate {
                self.edge.wait(HELD_BACK).await;
            }
            self.inner.end(boundary).await
        })
    }

    fn late(&self, boundary: BoundaryId) -> Vec<Message> {
        let mut late = self.inner.late(boundary);
        if Some(boundary) == self.target.get() {
            late.append(&mut self.kept.borrow_mut());
        }
        late
    }

    fn end_orphans(&self) -> LocalFuture<'_, Result<(), String>> {
        self.inner.end_orphans()
    }

    fn unreclaimed(&self) -> u64 {
        self.inner.unreclaimed()
    }
}

//! A transfer through a client that waits for the network itself. It works on a thread of its own, so that the limits of a download hold however long one of its calls takes.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use core_contracts::LocalFuture;
use orchestrator::registry::{Body, DownloadError, DownloadLimits, Pace};

/// How many pieces may wait to be taken, so that a slow store holds the network up and not the memory.
const WAITING: usize = 16;

/// What a client hands on, in this order: the answer, its pieces, and the end.
pub enum Arrived {
    /// The answer has begun.
    Answer {
        /// Its status in HTTP.
        status: u16,
        /// What it says its content is.
        media_type: Option<String>,
    },
    /// The next bytes of the content.
    Piece(Vec<u8>),
    /// The content is whole.
    End,
}

/// Where a client hands it on, or says why it can not. Once nobody takes it any more the client must stop.
pub type Sent = SyncSender<Result<Arrived, String>>;

/// One download. Dropping it lets the client stop.
pub struct Transfer {
    arriving: Receiver<Result<Arrived, String>>,
    pace: Pace,
    began: Instant,
    media_type: Option<String>,
}

impl Transfer {
    /// Lets `start` set a client to work, and waits until the answer has begun.
    pub fn open(
        limits: DownloadLimits,
        start: impl FnOnce(Sent) -> Result<(), String>,
    ) -> Result<Self, DownloadError> {
        let (sent, arriving) = sync_channel(WAITING);
        let mut own = Self {
            arriving,
            pace: Pace::new(limits, 0.0),
            began: Instant::now(),
            media_type: None,
        };
        start(sent).map_err(DownloadError::Connection)?;
        let Arrived::Answer { status, media_type } = own.take()? else {
            return Err(DownloadError::Connection(
                "content came before the answer".to_owned(),
            ));
        };
        if !(200..300).contains(&status) {
            return Err(DownloadError::Status(status));
        }
        own.media_type = media_type;
        Ok(own)
    }

    fn now(&self) -> f64 {
        self.began.elapsed().as_secs_f64() * 1000.0
    }

    /// Waits for what the client hands on as long as the limits let it.
    fn take(&mut self) -> Result<Arrived, DownloadError> {
        loop {
            let left = self.pace.left(self.now())?;
            // At least one, since the clock could otherwise stand still.
            let wait = Duration::from_millis(left.ceil().max(1.0) as u64);
            match self.arriving.recv_timeout(wait) {
                Ok(arrived) => return arrived.map_err(DownloadError::Connection),
                // The limit that has passed names itself in the next turn.
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let reason = "the client of the system ended without a word".to_owned();
                    return Err(DownloadError::Connection(reason));
                }
            }
        }
    }
}

impl Body for Transfer {
    fn media_type(&self) -> Option<String> {
        self.media_type.clone()
    }

    fn next(&mut self) -> LocalFuture<'_, Result<Option<Vec<u8>>, DownloadError>> {
        let next = loop {
            match self.take() {
                Ok(Arrived::Piece(bytes)) if !bytes.is_empty() => {
                    let now = self.now();
                    self.pace.received(bytes.len(), now);
                    break Ok(Some(bytes));
                }
                Ok(Arrived::Piece(_) | Arrived::Answer { .. }) => {}
                Ok(Arrived::End) => break Ok(None),
                Err(error) => break Err(error),
            }
        };
        Box::pin(std::future::ready(next))
    }
}

/// Starts a client that blocks its thread on every call. It ends early, without an error, once `Sent` takes nothing more.
#[cfg(any(windows, target_os = "android"))]
pub fn on_a_thread(
    address: &str,
    client: fn(&str, &Sent) -> Result<(), String>,
) -> impl FnOnce(Sent) -> Result<(), String> {
    let address = address.to_owned();
    move |sent| {
        let work = move || {
            if let Err(reason) = client(&address, &sent) {
                // Nobody waits for the reason of a download that was given up.
                drop(sent.send(Err(reason)));
            }
        };
        let named = std::thread::Builder::new().name("weight download".to_owned());
        named.spawn(work).map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const LIMITS: DownloadLimits = DownloadLimits {
        chunk: 10_000,
        stall: 50,
        chunk_bytes: 4,
    };

    fn sends(arrived: Vec<Result<Arrived, String>>) -> Result<Transfer, DownloadError> {
        Transfer::open(LIMITS, |sent| {
            for one in arrived {
                sent.send(one).map_err(|error| error.to_string())?;
            }
            Ok(())
        })
    }

    const fn answer(status: u16) -> Result<Arrived, String> {
        Ok(Arrived::Answer {
            status,
            media_type: None,
        })
    }

    #[test]
    fn the_pieces_come_in_their_order_until_the_end() {
        let pieces = [vec![1, 2], Vec::new(), vec![3]].map(|piece| Ok(Arrived::Piece(piece)));
        let all = std::iter::once(answer(200)).chain(pieces);
        let mut transfer = sends(all.chain([Ok(Arrived::End)]).collect()).unwrap();
        let mut next = || pollster::block_on(transfer.next()).unwrap();
        assert_eq!(next(), Some(vec![1, 2]));
        assert_eq!(next(), Some(vec![3]));
        assert_eq!(next(), None);
    }

    #[test]
    fn a_refusal_a_reason_and_a_client_that_vanishes_are_told_apart() {
        assert!(matches!(
            sends(vec![answer(404)]),
            Err(DownloadError::Status(404))
        ));
        let failed = sends(vec![Err("no route".to_owned())]);
        assert!(matches!(failed, Err(DownloadError::Connection(reason)) if reason == "no route"));
        assert!(matches!(
            sends(Vec::new()),
            Err(DownloadError::Connection(_))
        ));
        // A content that breaks off is not whole.
        let mut cut = sends(vec![answer(200), Ok(Arrived::Piece(vec![1]))]).unwrap();
        assert_eq!(pollster::block_on(cut.next()).unwrap(), Some(vec![1]));
        assert!(pollster::block_on(cut.next()).is_err());
    }

    #[test]
    fn a_client_that_says_nothing_has_stalled() {
        let mut kept = None;
        let opened = Transfer::open(LIMITS, |sent| {
            kept = Some(sent);
            Ok(())
        });
        assert!(matches!(opened, Err(DownloadError::Stalled)));
        // The client learns that nobody waits any more.
        assert!(kept.unwrap().send(Ok(Arrived::End)).is_err());
    }
}

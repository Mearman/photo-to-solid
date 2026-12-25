//! The conformance suite on the in-memory host, under both ways of publishing.

use std::rc::Rc;

use artefact_store::conformance::{self, Outcome};
use artefact_store::digest::{Digest, Sha256};
use artefact_store::memory::{MemoryHost, MemoryLocks};
use artefact_store::storage::Publication;

const PUBLICATIONS: [Publication; 2] = [Publication::Rename, Publication::Transaction];

fn sha256() -> Rc<dyn Digest> {
    Rc::new(Sha256)
}

fn on_both(case: impl AsyncFn(&MemoryHost) -> Outcome) {
    for publication in PUBLICATIONS {
        let outcome = pollster::block_on(case(&MemoryHost::new(publication)));
        assert_eq!(outcome, Ok(()), "{publication:?}");
    }
}

#[test]
fn interrupted_publish() {
    for publication in PUBLICATIONS {
        let fresh = || MemoryHost::new(publication);
        let outcome = pollster::block_on(conformance::interrupted_publish(fresh, sha256()));
        assert_eq!(outcome, Ok(()), "{publication:?}");
    }
}

#[test]
fn sha256_vectors() {
    on_both(async |host| conformance::sha256_vectors(host, sha256()).await);
}

#[test]
fn bit_flip_read() {
    on_both(async |host| conformance::bit_flip_read(host, sha256()).await);
}

#[test]
fn no_overwrite() {
    on_both(async |host| conformance::no_overwrite(host, sha256()).await);
}

#[test]
fn bit_flip_commit() {
    on_both(async |host| conformance::bit_flip_commit(host, sha256()).await);
}

#[test]
fn chunk_bound() {
    on_both(async |host| conformance::chunk_bound(host, sha256()).await);
}

#[test]
fn lock_trait() {
    let outcome = pollster::block_on(conformance::lock_trait(&MemoryLocks::default()));
    assert_eq!(outcome, Ok(()));
}

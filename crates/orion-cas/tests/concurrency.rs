//! Exercise locks through independent store handles and concurrent threads.
#![cfg(unix)]

mod common;
use common::*;
use orion_artifacts::Store;
use orion_cas::{Cas, Limits};
use orion_domain::{OrganizationId, ProjectId, Scope};
use orion_errors::Code;
use std::{
    io::{self, Read},
    sync::Barrier,
    thread,
};

#[test]
fn competing_writers_publish_one_blob() {
    let root = root();
    let limits = Limits {
        max_bytes: 1024,
        max_objects: 16,
        reserve_bytes: 0,
    };
    let start = Barrier::new(8);
    thread::scope(|threads| {
        for _ in 0..8 {
            threads.spawn(|| {
                start.wait();
                let store = Cas::open(root.path(), tenant(), limits).unwrap();
                check(store.put(&descriptor(A), &mut &A[..]).unwrap(), A);
            });
        }
    });
    let store = Cas::open(root.path(), tenant(), limits).unwrap();
    let usage = store.usage().unwrap();
    assert_eq!((usage.objects, usage.bytes), (1, 64));
    check(store.get(&descriptor(A)).unwrap(), A);
}

#[test]
fn equal_digests_do_not_share_visibility_pins_or_eviction_across_scopes() {
    let root = root();
    let owner = Cas::open(root.path(), tenant(), ONE).unwrap();
    let a = descriptor(A);
    let pin = owner.put(&a, &mut &A[..]).unwrap();
    for scope in [
        Scope {
            org: OrganizationId::generate(),
            ..tenant()
        },
        Scope {
            project: ProjectId::generate(),
            ..tenant()
        },
    ] {
        let other = Cas::open(root.path(), scope, ONE).unwrap();
        assert_eq!(other.scope(), scope);
        assert_eq!(other.get(&a).err(), Some(Code::NotFound));
        assert_eq!(other.usage().unwrap().objects, 0);
        check(other.put(&a, &mut &A[..]).unwrap(), A);
        assert_eq!(other.evict_to(0).unwrap().bytes, 0);
        check(owner.get(&a).unwrap(), A);
    }
    check(pin, A);
}

#[test]
fn last_pin_outlives_store_and_blocks_competing_eviction_and_admission() {
    let root = root();
    let store = Cas::open(root.path(), tenant(), ONE).unwrap();
    let a = descriptor(A);
    let writer = store.put(&a, &mut &A[..]).unwrap();
    let reader = store.get(&a).unwrap();
    drop(store);
    drop(writer);
    thread::scope(|threads| {
        threads.spawn(|| {
            let peer = Cas::open(root.path(), tenant(), ONE).unwrap();
            assert_eq!(peer.evict_to(0).unwrap().objects, 1);
            assert_eq!(
                peer.put(&descriptor(B), &mut &B[..]).err(),
                Some(Code::ResourceExhausted)
            );
            check(peer.get(&a).unwrap(), A);
        });
    });
    check(reader, A);
    let peer = Cas::open(root.path(), tenant(), ONE).unwrap();
    assert_eq!(peer.evict_to(0).unwrap().objects, 0);
    assert_eq!(peer.get(&a).err(), Some(Code::NotFound));
    check(peer.put(&descriptor(B), &mut &B[..]).unwrap(), B);
}

#[test]
fn collection_respects_marks_and_live_pins_across_handles() {
    let root = root();
    let limits = Limits {
        max_bytes: 192,
        max_objects: 3,
        ..ONE
    };
    let cache = Cas::open(root.path(), tenant(), limits).unwrap();
    let peer = Cas::open(root.path(), tenant(), limits).unwrap();
    let a = descriptor(A);
    let b = descriptor(B);
    let c = descriptor(&[3; 64]);
    drop(cache.put(&a, &mut &A[..]).unwrap());
    let active = cache.put(&b, &mut &B[..]).unwrap();
    drop(cache.put(&c, &mut &[3; 64][..]).unwrap());
    let marks = [a.digest()].into_iter().collect();
    assert_eq!(peer.collect(&marks).unwrap().objects, 2);
    assert_eq!(peer.get(&c).err(), Some(Code::NotFound));
    check(active, B);
    assert_eq!(peer.collect(&marks).unwrap().bytes, 64);
    check(cache.get(&a).unwrap(), A);
    assert_eq!(peer.collect(&Default::default()).unwrap().objects, 0);
}

#[test]
fn reentrant_reader_cannot_oversubscribe_or_lose_a_live_stage() {
    struct Upload<'a>(&'a Cas);
    impl Read for Upload<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let usage = self.0.scrub().unwrap();
            assert_eq!((usage.staged_objects, usage.staged_bytes), (1, 64));
            assert_eq!(self.0.get(&descriptor(A)).err(), Some(Code::NotFound));
            assert_eq!(
                self.0.put(&descriptor(B), &mut &B[..]).err(),
                Some(Code::ResourceExhausted)
            );
            assert_eq!(self.0.evict_to(0).unwrap().staged_objects, 1);
            buf[..32].copy_from_slice(&A[32..]);
            Ok(32)
        }
    }
    let root = root();
    let store = Cas::open(root.path(), tenant(), ONE).unwrap();
    let mut input = A[..32].chain(Upload(&store).take(32));
    check(store.put(&descriptor(A), &mut input).unwrap(), A);
    assert_eq!(store.usage().unwrap().staged_objects, 0);
}

#[test]
fn admission_evicts_only_after_successful_verification() {
    for limits in [
        Limits {
            max_objects: 2,
            ..ONE
        },
        Limits {
            max_bytes: 128,
            ..ONE
        },
    ] {
        let root = root();
        let store = Cas::open(root.path(), tenant(), limits).unwrap();
        drop(store.put(&descriptor(A), &mut &A[..]).unwrap());
        assert_eq!(
            store.put(&descriptor(B), &mut &A[..]).err(),
            Some(Code::IncompatibleTemplate)
        );
        check(store.get(&descriptor(A)).unwrap(), A);
        check(store.put(&descriptor(B), &mut &B[..]).unwrap(), B);
        assert_eq!(store.get(&descriptor(A)).err(), Some(Code::NotFound));
        assert_eq!(store.usage().unwrap().bytes, 64);
    }
}

#[test]
fn origin_never_auto_evicts_and_is_separate_from_cache() {
    let root = root();
    let store = Cas::open_store(root.path(), tenant(), ONE).unwrap();
    check(store.put(&descriptor(A), &mut &A[..]).unwrap(), A);
    drop(store);
    let origin = Cas::open_store(root.path(), tenant(), ONE).unwrap();
    let replica = Cas::open(root.path(), tenant(), ONE).unwrap();
    assert_eq!(replica.get(&descriptor(A)).err(), Some(Code::NotFound));
    check(replica.put(&descriptor(B), &mut &B[..]).unwrap(), B);
    assert_eq!(
        origin.put(&descriptor(B), &mut &B[..]).err(),
        Some(Code::ResourceExhausted)
    );
    check(origin.get(&descriptor(A)).unwrap(), A);
}

#[test]
fn unavoidable_capacity_failure_leaves_other_objects_intact() {
    let root = root();
    let store = Cas::open(
        root.path(),
        tenant(),
        Limits {
            max_bytes: 128,
            max_objects: 2,
            ..ONE
        },
    )
    .unwrap();
    let pinned = store.put(&descriptor(A), &mut &A[..]).unwrap();
    check(store.put(&descriptor(B), &mut &B[..]).unwrap(), B);
    let large = [3; 100];
    assert_eq!(
        store.put(&descriptor(&large), &mut &large[..]).err(),
        Some(Code::ResourceExhausted)
    );
    check(store.get(&descriptor(B)).unwrap(), B);
    check(pinned, A);
}

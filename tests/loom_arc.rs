//! Loom models for the `Arc`/`Weak` reference-count protocol.
//!
//! Run with:
//! `cargo test --features loom --test loom_arc`
//!
//! Loom explores thread interleavings of clone/drop/upgrade, which Miri only
//! samples.

#![cfg(feature = "loom")]

use fallible_collections2::{Alloc, Arc};

#[test]
fn arc_clone_drop_race() {
    loom::model(|| {
        let a = Arc::new_in(1u32, Alloc::SYSTEM).unwrap();
        let b = Arc::clone(&a);
        let t = loom::thread::spawn(move || drop(b));
        drop(a);
        t.join().unwrap();
    });
}

#[test]
fn arc_weak_upgrade_drop_race() {
    loom::model(|| {
        let a = Arc::new_in(7u32, Alloc::SYSTEM).unwrap();
        let w = Arc::downgrade(&a);
        let t = loom::thread::spawn(move || {
            let _ = w.upgrade();
        });
        drop(a);
        t.join().unwrap();
    });
}

#[test]
fn arc_downgrade_clone_drop_race() {
    loom::model(|| {
        let a = Arc::new_in(9u32, Alloc::SYSTEM).unwrap();
        let w1 = Arc::downgrade(&a);
        let w2 = w1.clone();
        let t1 = loom::thread::spawn(move || drop(w1));
        let t2 = loom::thread::spawn(move || drop(w2));
        drop(a);
        t1.join().unwrap();
        t2.join().unwrap();
    });
}

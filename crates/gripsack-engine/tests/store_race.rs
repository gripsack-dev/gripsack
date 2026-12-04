//! Spec: docs/spec/store.md
//!
//! Fetches of one digest at the same time.

mod support;

use gripsack_engine::port::{MemFs, MemNet};
use std::sync::Barrier;
use support::{URL, fetch_in, finished, home, objects, staged};

// claim: STORE-6
#[test]
fn same_digest() {
    let body = support::tool();
    let lock = support::request(&body);
    for round in 0..50 {
        let fs = MemFs::new();
        let home = home(&fs).unwrap();
        let net = MemNet::new().serve(URL, body.as_slice());
        let start = Barrier::new(4);
        let fetch = || {
            start.wait();
            fetch_in(&fs, &net, &home, &lock, None)
        };
        let results = std::thread::scope(|scope| {
            let running: Vec<_> = (0..4).map(|_| scope.spawn(fetch)).collect();
            let joined = running.into_iter().map(|thread| thread.join().unwrap());
            joined.collect::<Vec<_>>()
        });
        let digest = *results[0].as_ref().unwrap();
        for result in &results {
            assert_eq!(*result.as_ref().unwrap(), digest, "round {round}");
        }
        assert_eq!(objects(&fs), [digest.to_string()], "round {round}");
        assert!(staged(&fs).is_empty(), "round {round}");
        finished(&fs).unwrap();
    }
}

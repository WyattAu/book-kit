//! Fuzz target: replay input streams (spec §Gate plan — feed-facing
//! ingress deserves fuzz discipline; full wire-matrix fuzzing remains
//! wire-kit's burden).
//!
//! The stream encodes (seq, Command) events with adversarial sequence
//! numbers (gaps, duplicates, wraps) and adversarial command fields
//! (zero quantities, non-positive prices, unknown/duplicate ids). The
//! invariants: replay never panics, every failure is a typed
//! `ReplayError`, and identical input replays to an identical
//! checksum / identical failure (determinism).
//!
//! Books are constructed once and reused across inputs: the library's
//! `alloc` storage is deliberately process-lifetime (see
//! `OrderArena`/`Book::with_capacity` docs), so per-input books would
//! churn leaked allocations until libFuzzer's leak detector and RSS
//! limit fire. Each policy keeps a mirror pair in lockstep — both
//! books see every stream, so their histories stay identical and the
//! determinism check stays meaningful.

#![no_main]

use book_kit::{Book, Command, FeedEvent, GapPolicy, OrderId};
use libfuzzer_sys::fuzz_target;
use std::sync::{Mutex, OnceLock};

fn book_pairs() -> &'static [Mutex<(Book, Book)>; 2] {
    static PAIRS: OnceLock<[Mutex<(Book, Book)>; 2]> = OnceLock::new();
    PAIRS.get_or_init(|| {
        let fresh = || (Book::with_capacity(1024, 256), Book::with_capacity(1024, 256));
        [Mutex::new(fresh()), Mutex::new(fresh())]
    })
}

fuzz_target!(|data: &[u8]| {
    // Decode 9-byte frames: 1 op byte + 8 id/price/qty bytes (LE u64).
    let events: Vec<FeedEvent> = data
        .chunks(9)
        .enumerate()
        .filter(|(_, c)| c.len() == 9)
        .map(|(i, c)| {
            let x = u64::from_le_bytes(c[1..9].try_into().expect("9-byte chunk"));
            let seq = x.wrapping_add(i as u64);
            let cmd = match c[0] % 5 {
                0 => Command::AddBid { id: OrderId::new(x), price: x as i64, qty: x, ts_mono: x },
                1 => Command::AddAsk { id: OrderId::new(x), price: x as i64, qty: x, ts_mono: x },
                2 => Command::Cancel { id: OrderId::new(x) },
                3 => Command::Replace { id: OrderId::new(x), new_price: x as i64, new_qty: x },
                _ => Command::Execute { id: OrderId::new(x), qty: x },
            };
            FeedEvent { seq, command: cmd }
        })
        .collect();

    for (i, policy) in [GapPolicy::Fail, GapPolicy::Skip].into_iter().enumerate() {
        let mut pair = book_pairs()[i].lock().expect("fuzz pair mutex");
        let (book, mirror) = &mut *pair;
        match book_kit::replay(book, events.iter().copied(), policy) {
            Ok(report) => {
                // Determinism: a second replay must land on the same state.
                let report2 = book_kit::replay(mirror, events.iter().copied(), policy)
                    .expect("mirror replay of a succeeded stream");
                assert_eq!(report.checksum, report2.checksum, "replay is deterministic");
            }
            Err(err) => {
                // Mirror the failure into the pair book too: the mirror's
                // history stays identical, and the typed failure itself
                // must replay identically.
                let err2 = book_kit::replay(mirror, events.iter().copied(), policy)
                    .err()
                    .expect("mirror replay must fail identically");
                assert_eq!(err, err2, "replay failure is deterministic");
            }
        }
    }
});

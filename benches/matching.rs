#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Matching-engine benches for the T3 declaration (measurement standard
//! MS-2/MS-5): the hot path is order add / cancel / match (`Execute`) at
//! representative book depths of 100 and 1000 resting orders.
//!
//! Every fixture is arithmetic (id → price → side), no RNG, so two runs
//! replay the exact same book and the same operation order. Each measured
//! routine performs exactly one book operation; the compensating operation
//! (re-inserting what a match consumed, cancelling what an insert needs, …)
//! runs in `iter_batched` setup, outside the measurement window. The depth
//! therefore stays constant for the whole run and the numbers are pure
//! per-op costs at that depth.
//!
//! `RefCell` arbitrates the single-writer book between the setup and
//! routine closures (criterion owns both at once); its borrow check is a
//! few cycles against a `SeqCst` seqlock window, and it is the only
//! non-book work inside the measured region.
//!
//! `BatchSize::PerIteration` is required: criterion's batched sizes run a
//! whole batch of setups before the routines, which would break the
//! setup↔routine state pairing these benches rely on.

use book_kit::{Book, Command, OrderId};
use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use std::cell::{Cell, RefCell};
use std::hint::black_box;

/// Price levels per side the resting depth is spread over.
const LEVELS: u64 = 16;
/// Resting quantity per order; a full-fill match consumes exactly this.
const RESTING_QTY: u64 = 700;

/// Arithmetic fixture: order `id` rests on the bid side at this price.
fn bid_price(id: u64) -> i64 {
    1_000 - (id % LEVELS) as i64
}

fn add_bid(id: u64) -> Command {
    Command::AddBid {
        id: OrderId::new(id),
        price: bid_price(id),
        qty: RESTING_QTY,
        ts_mono: id,
    }
}

/// A book with `depth` resting bids over `LEVELS` price levels,
/// deterministic ids `0..depth`.
fn build_book(depth: u64) -> Book {
    let mut book = Book::with_capacity(depth as usize + 64, LEVELS as usize + 8);
    for id in 0..depth {
        book.apply(add_bid(id)).unwrap();
    }
    book
}

fn bench_depth(c: &mut Criterion, depth: u64) {
    let mut group = c.benchmark_group(format!("matching_depth_{depth}"));

    // Insert: the setup cancels the next resting order (unmeasured), the
    // routine re-inserts it at its own price (measured).
    group.bench_function("add_resting", |b| {
        let book = RefCell::new(build_book(depth));
        let next = Cell::new(0u64);
        b.iter_batched(
            || {
                let id = next.get() % depth;
                next.set(next.get() + 1);
                book.borrow_mut()
                    .apply(Command::Cancel {
                        id: OrderId::new(id),
                    })
                    .unwrap();
                id
            },
            |id| {
                book.borrow_mut().apply(add_bid(id)).unwrap();
            },
            BatchSize::PerIteration,
        );
    });

    // Cancel: the setup re-inserts what the previous routine cancelled
    // (unmeasured), the routine cancels the next resting order (measured).
    group.bench_function("cancel_resting", |b| {
        let book = RefCell::new(build_book(depth));
        let next = Cell::new(0u64);
        let pending = Cell::new(None::<u64>);
        b.iter_batched(
            || {
                if let Some(id) = pending.take() {
                    book.borrow_mut().apply(add_bid(id)).unwrap();
                }
                let id = next.get() % depth;
                next.set(next.get() + 1);
                id
            },
            |id| {
                book.borrow_mut()
                    .apply(Command::Cancel {
                        id: OrderId::new(id),
                    })
                    .unwrap();
                pending.set(Some(id));
            },
            BatchSize::PerIteration,
        );
    });

    // Match: the setup re-inserts what the previous routine fully filled
    // (unmeasured), the routine consumes the next resting order in one
    // full-fill `Execute` (measured) — the match-heavy hot path.
    group.bench_function("match_full_fill", |b| {
        let book = RefCell::new(build_book(depth));
        let next = Cell::new(0u64);
        let pending = Cell::new(None::<u64>);
        b.iter_batched(
            || {
                if let Some(id) = pending.take() {
                    book.borrow_mut().apply(add_bid(id)).unwrap();
                }
                let id = next.get() % depth;
                next.set(next.get() + 1);
                id
            },
            |id| {
                let applied = book
                    .borrow_mut()
                    .apply(Command::Execute {
                        id: OrderId::new(id),
                        qty: RESTING_QTY,
                    })
                    .unwrap();
                debug_assert_eq!(applied.executed, RESTING_QTY);
                debug_assert_eq!(applied.remaining, 0);
                black_box(applied);
                pending.set(Some(id));
            },
            BatchSize::PerIteration,
        );
    });

    group.finish();
}

fn bench_matching(c: &mut Criterion) {
    // Representative small and mid-size books; 1000 orders over 16 levels
    // is ~62 orders per level FIFO.
    for depth in [100u64, 1_000] {
        bench_depth(c, depth);
    }
}

criterion_group!(benches, bench_matching);
criterion_main!(benches);

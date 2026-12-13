//! Instruction-count gate for the matching hot path (measurement standard
//! MS-5, audit 2026-12-09 wave 2).
//!
//! One benchmark: `match_full_fill` at depth 1000 over 16 price levels -
//! a full-fill `Execute` against the FIFO head, the match-heavy path the
//! criterion suite (`benches/matching.rs`) measures in wall-clock. The
//! book fixture is built in `setup`, so the instruction count covers
//! exactly the match, not the 1000 resting adds that build the book.
//!
//! Baseline: 611 Ir, measured 2026-12-13 on the L3 workstation
//! with `CARGO_TARGET_DIR=$HOME/.cache/cargo-target-l3 cargo bench --bench
//! iai`. Instruction counts are a counter-class measurement (MS-3): they
//! are deterministic for a given binary, unlike the wall-clock numbers.
//!
//! iai-callgrind 0.16 expresses limits as regression deltas against a
//! saved baseline (under the target dir), not as absolute numbers, so the
//! documented Ir above is the committed baseline and the bench config
//! additionally asserts a 10% Ir soft limit for runs that do have a saved
//! baseline. A bench that silently runs zero benchmarks is a failing gate,
//! not a passing one: the run must print the instruction count.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use book_kit::{Book, Command, OrderId};
use iai_callgrind::{
    library_benchmark, library_benchmark_group, main, Callgrind, EventKind, LibraryBenchmarkConfig,
};

/// Price levels per side the resting depth is spread over (same fixture
/// as the criterion matching benches).
const LEVELS: u64 = 16;
/// Resting quantity per order; a full-fill match consumes exactly this.
const RESTING_QTY: u64 = 700;
/// Resting depth; the mid-size representative book from the criterion
/// suite (1000 orders over 16 levels is ~62 orders per level FIFO).
const DEPTH: u64 = 1_000;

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

/// A book with `DEPTH` resting bids over `LEVELS` price levels,
/// deterministic ids `0..DEPTH`. Runs outside the measured region.
fn setup_match() -> Book {
    let mut book = Book::with_capacity(DEPTH as usize + 64, LEVELS as usize + 8);
    for id in 0..DEPTH {
        book.apply(add_bid(id)).unwrap();
    }
    book
}

#[library_benchmark(config = LibraryBenchmarkConfig::default()
    .tool(Callgrind::default().soft_limits([(EventKind::Ir, 10f64)]))
)]
#[bench::match_full_fill(setup = setup_match)]
fn match_full_fill(mut book: Book) -> book_kit::Applied {
    let applied = book
        .apply(Command::Execute {
            id: OrderId::new(0),
            qty: RESTING_QTY,
        })
        .unwrap();
    debug_assert_eq!(applied.executed, RESTING_QTY);
    debug_assert_eq!(applied.remaining, 0);
    black_box(applied)
}

library_benchmark_group!(
    name = bench_matching;
    benchmarks = match_full_fill
);

main!(library_benchmark_groups = bench_matching);

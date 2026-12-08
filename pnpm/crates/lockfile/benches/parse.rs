//! Times `Lockfile::parse` on the big fixture. Run with
//! `cargo bench -p pnpm-lockfile --bench parse`.

// The CLI binary uses mimalloc; the bench does too so its numbers match it.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use pnpm_lockfile::Lockfile;
use std::{
    path::Path,
    time::Instant,
};

const BIG: &str = include_str!("../../testing-utils/src/fixtures/big/pnpm-lock.yaml");

// A bench reports through stdout; the lint exists for library code.
#[expect(clippy::print_stdout, reason = "a bench reports through stdout")]
fn main() {
    let path = Path::new("pnpm-lock.yaml");
    for _ in 0..5 {
        std::hint::black_box(Lockfile::parse(BIG, path).unwrap());
    }
    let mut times: Vec<_> = (0..50)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(Lockfile::parse(BIG, path).unwrap());
            start.elapsed()
        })
        .collect();
    times.sort_unstable();
    println!(
        "full parse ({} bytes): median {:.2?}, min {:.2?}, p90 {:.2?}",
        BIG.len(),
        times[25],
        times[0],
        times[45],
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Several routes in one job must not keep one run's weather, mask and
//! fronts while the next runs.

mod common;

use common::*;
use routing_plugin::job::run_batch;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let now = NOW.fetch_add(l.size(), SeqCst) + l.size();
        PEAK.fetch_max(now, SeqCst);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), SeqCst);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn peak_of(runs: usize) -> usize {
    let spec = format!(
        r#"{{"runs":[{}]}}"#,
        vec![uniform_w_spec(""); runs].join(",")
    );
    let h = FakeHost::uniform_w();
    let before = NOW.load(SeqCst);
    PEAK.store(before, SeqCst);
    run_batch(&h, &spec, &mut |_, _| {}).unwrap();
    PEAK.load(SeqCst) - before
}

// one test in this file: the counters are the whole process's
#[test]
fn memory_is_given_back_between_runs() {
    let one = peak_of(1);
    let four = peak_of(4);
    assert!(four <= one + one / 10, "one {one}, four {four}");
}

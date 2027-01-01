// SPDX-License-Identifier: GPL-3.0-or-later
//! What the rounds and searches came to, on stderr, for tools/trip-timer.
//! Only with the feature `trace`; no positions are told.

#[cfg(feature = "trace")]
mod on {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    thread_local! {
        static COUNTS: RefCell<BTreeMap<String, u64>> = RefCell::default();
    }

    /// One more of these in the search running.
    pub(crate) fn count(what: impl FnOnce() -> String) {
        COUNTS.with(|c| *c.borrow_mut().entry(what()).or_default() += 1);
    }

    /// A line, with what was counted since the last one.
    pub(crate) fn say(line: impl FnOnce() -> String) {
        let counts = COUNTS.with(|c| std::mem::take(&mut *c.borrow_mut()));
        let counts: Vec<_> = counts.iter().map(|(k, n)| format!("{k} {n}")).collect();
        eprintln!("trace: {} [{}]", line(), counts.join(", "));
    }
}

#[cfg(not(feature = "trace"))]
mod on {
    pub(crate) fn count(_: impl FnOnce() -> String) {}
    pub(crate) fn say(_: impl FnOnce() -> String) {}
}

pub(crate) use on::{count, say};

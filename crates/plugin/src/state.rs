// SPDX-License-Identifier: GPL-3.0-or-later
//! Is the last result still good? (design §4.1, B3)
//!
//! A run remembers which fields it read. When one of those is replaced by a
//! newer run or dropped (`field-replaced`, `field-dropped`), the result is
//! **stale** and the panel says "The forecast has been updated. Compute
//! again?". Nothing ever re-runs by itself.

/// What the last result is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    /// No run has finished yet.
    None,
    Fresh,
    /// A field the run read has changed.
    Stale,
}

#[derive(Clone, Debug, Default)]
pub struct ResultState {
    used: Vec<String>,
    has_result: bool,
    stale: bool,
}

impl ResultState {
    pub fn new() -> ResultState {
        ResultState::default()
    }

    /// A run finished having read these fields. (A run that was cancelled or
    /// failed has no result and does not call this.)
    pub fn finished(&mut self, used_field_ids: Vec<String>) {
        self.used = used_field_ids;
        self.has_result = true;
        self.stale = false;
    }

    fn changed(&mut self, id: &str) -> bool {
        if self.has_result && self.used.iter().any(|u| u == id) {
            self.stale = true;
            true
        } else {
            false
        }
    }

    /// A newer run replaced field `id`. True if the result went stale.
    pub fn field_replaced(&mut self, id: &str) -> bool {
        self.changed(id)
    }

    /// Field `id` was dropped by its publisher. True if the result went
    /// stale.
    pub fn field_dropped(&mut self, id: &str) -> bool {
        self.changed(id)
    }

    pub fn freshness(&self) -> Freshness {
        match (self.has_result, self.stale) {
            (false, _) => Freshness::None,
            (true, false) => Freshness::Fresh,
            (true, true) => Freshness::Stale,
        }
    }

    /// `none`, `fresh` or `stale`: the answer of the `status` command.
    pub fn status_text(&self) -> &'static str {
        match self.freshness() {
            Freshness::None => "none",
            Freshness::Fresh => "fresh",
            Freshness::Stale => "stale",
        }
    }

    /// The line the placeholder panel shows.
    pub fn panel_line(&self) -> &'static str {
        match self.freshness() {
            Freshness::None => "No route yet.",
            Freshness::Fresh => "Route ready.",
            Freshness::Stale => "The forecast has been updated. Compute again?",
        }
    }
}

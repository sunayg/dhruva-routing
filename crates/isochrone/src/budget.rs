// SPDX-License-Identifier: GPL-3.0-or-later
// Written for Dhruva (design routing-plugin §7.3); no upstream code.

//! Counting the bytes a run holds, so it stops before it runs out.
//!
//! The figures are fixed numbers, not `size_of`: `usize` is 4 bytes on
//! wasm32 and 8 on the host, and a run must stop at the same step on both.
//! They are upper bounds of what the structures take on the host (checked
//! by a test), plus a margin for the allocator.

/// A run may use this part of the budget it was given (design §7.3).
pub const LIMIT_NUM: u64 = 8;
pub const LIMIT_DEN: u64 = 10;

/// Bytes a stored isochrone point takes: its coordinates and its node id.
pub const STORED_POINT_BYTES: u64 = 32;
/// Bytes a point of the live ring pool takes (point node and skip entry).
pub const POOL_POINT_BYTES: u64 = 128;
/// Bytes a node of the route tree takes (a point and how it was reached).
pub const NODE_BYTES: u64 = 96;
/// Bytes one ring takes besides its points.
pub const RING_BYTES: u64 = 128;
/// What a candidate costs while a step is being built: a pool point, its
/// node, and the working copy.
pub const CANDIDATE_BYTES: u64 = POOL_POINT_BYTES + NODE_BYTES + 32;

/// How much a run may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    limit: u64,
}

impl Budget {
    /// `total_bytes` is what the host gave; the run keeps to 80% of it.
    pub fn new(total_bytes: u64) -> Budget {
        Budget {
            limit: total_bytes / LIMIT_DEN * LIMIT_NUM
                + total_bytes % LIMIT_DEN * LIMIT_NUM / LIMIT_DEN,
        }
    }

    /// The most the run may hold, bytes.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Would holding `bytes` stay within the limit?
    pub fn allows(&self, bytes: u64) -> bool {
        bytes <= self.limit
    }
}

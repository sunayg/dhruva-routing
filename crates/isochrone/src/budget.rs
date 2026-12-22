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
pub const STORED_POINT_BYTES: u64 = 24;
/// Bytes a slot of the ring pool takes: a point, a skip entry, a ring.
pub const POS_NODE_BYTES: u64 = 72;
pub const SKIP_NODE_BYTES: u64 = 40;
pub const ROUTE_NODE_BYTES: u64 = 96;
/// Bytes a node of the route tree takes (a point and how it was reached).
pub const NODE_BYTES: u64 = 96;
/// Bytes one stored ring takes besides its points.
pub const RING_BYTES: u64 = 128;
/// What one heading costs while a point's fan is being built: the
/// candidate `Position`, its tree `Node`, the ring point, and the tuple the
/// ring is made from.
pub const HEADING_TEMP_BYTES: u64 = 320;
/// What one point costs while `extract` makes the second pool and its two
/// tables of old-to-new ids, and the step's list of point ids and ring
/// walks: on top of the pool slots themselves.
pub const EXTRACT_TEMP_BYTES: u64 = 240;
/// What walking a ring of the live front costs per point (the list of its
/// points, the list of rings).
pub const WALK_POINT_BYTES: u64 = 16;
/// What one isochrone costs in the run's list of them, and its `Front`.
pub const ISO_BYTES: u64 = 96;
/// What one point of the second-last isochrone costs while the last leg to
/// the end is worked out: a candidate, its segment, the answer to it.
pub const LAST_LEG_POINT_BYTES: u64 = 320;

/// What a `Vec` of `len` items with room for `cap` takes, in addition to
/// what it holds, at the moment it grows to take `add` more: the new
/// allocation, while the old one is still there (a reallocation may copy).
/// Zero when there is room.
pub fn growth_bytes(cap: usize, len: usize, add: usize, item_bytes: u64) -> u64 {
    let need = len.saturating_add(add);
    if need <= cap {
        return 0;
    }
    let new_cap = need.max(cap.saturating_mul(2)).max(4);
    (new_cap as u64).saturating_mul(item_bytes)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_growing_vec_counts_its_new_allocation() {
        // room: nothing extra
        assert_eq!(growth_bytes(8, 4, 4, 10), 0);
        // full: doubles, and that whole new block is the transient
        assert_eq!(growth_bytes(8, 8, 1, 10), 16 * 10);
        // a big add: the need, not the doubling
        assert_eq!(growth_bytes(8, 8, 100, 10), 108 * 10);
        // an empty Vec gets at least four
        assert_eq!(growth_bytes(0, 0, 1, 10), 4 * 10);
    }
}

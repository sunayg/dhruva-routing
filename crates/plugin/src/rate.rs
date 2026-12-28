// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's limit on calls: 100 a second for each plugin, all kinds
//! together, then `rate-limited` until the second is over. A run near a
//! coast meets it all the time, so a call that must not be lost is made
//! again. (The chart checks wait in `chart.rs`, which also gives up and
//! sees a cancel.)

use dhruva_plugin_sdk::dhruva::plugin::types::HostError;

/// The pause before a refused call is made again. A refused call costs
/// nothing, so a short pause wastes little of the next second.
pub const PAUSE_MS: u64 = 100;
/// The limit passes within a second. Longer than this it is something else,
/// and a quick call (2 s at most) must still end in time.
const MAX_WAIT_MS: u64 = 1_200;

/// Makes `call` again while the engine says `rate-limited`, for a little
/// over a second at most. Any other answer comes back at once.
pub fn patiently<T>(
    mut sleep_ms: impl FnMut(u64),
    mut call: impl FnMut() -> Result<T, HostError>,
) -> Result<T, HostError> {
    let mut waited_ms = 0;
    loop {
        match call() {
            Err(HostError::RateLimited) if waited_ms < MAX_WAIT_MS => {
                sleep_ms(PAUSE_MS);
                waited_ms += PAUSE_MS;
            }
            other => return other,
        }
    }
}

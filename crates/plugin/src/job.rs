// SPDX-License-Identifier: GPL-3.0-or-later
//! The Compute job, written against small traits so it runs natively in
//! tests (the real ones are in `plugin.rs`).

/// What a running job can do: say how it is going, ask whether to stop,
/// tell the time, wait.
pub trait JobIo {
    /// Has the person (or the engine) cancelled the job? Asked at every
    /// step, so it must be cheap.
    fn cancelled(&self) -> bool;
    /// `jobs.progress`: a fraction (or none, for a stage line) and a line
    /// of text. A refusal is ignored.
    fn report(&self, fraction: Option<f32>, text: &str);
    /// Seconds since the job started (a monotonic clock).
    fn elapsed_s(&self) -> f64;
    /// Waits. The real one checks for cancel in slices.
    fn sleep_ms(&self, ms: u64);
}

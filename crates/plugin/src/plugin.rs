// SPDX-License-Identifier: GPL-3.0-or-later
//! The plugin: glue between the host API and the rest of the crate.
//!
//! Chart calls are made through [`WasmHost`], which only the Compute job
//! builds: an event, a panel press or a quick command never asks the charts.

use crate::chart::ChartCalls;
use crate::fields::FieldSource;
use crate::job::{Host, JobIo, run_compute};
use crate::offers;
use crate::state::ResultState;
use dhruva_plugin_sdk::dhruva::plugin::chart_query as wit;
use dhruva_plugin_sdk::prelude::*;
use std::cell::RefCell;
use std::time::Instant;

fn warn(text: String) {
    log::log(&LogLine {
        level: LogLevel::Warn,
        text,
    });
}

thread_local! {
    /// Is the last result still good. Calls come one at a time.
    static STATE: RefCell<ResultState> = RefCell::new(ResultState::new());
}

/// The panel says what the state is. Best effort.
fn show_state() {
    let line = STATE.with(|s| s.borrow().panel_line());
    if let Err(e) = ui::set_panel(offers::PANEL, &offers::panel(line)) {
        warn(format!("Cannot set the panel: {e:?}"));
    }
}

/// The host's side of one running job.
struct WasmHost {
    job: u64,
    started: Instant,
}

impl JobIo for WasmHost {
    fn cancelled(&self) -> bool {
        jobs::is_cancelled(self.job)
    }

    fn report(&self, fraction: Option<f32>, text: &str) {
        // A refusal (too many calls) only costs a line.
        let _ = jobs::progress(self.job, fraction, text);
    }

    fn elapsed_s(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn sleep_ms(&self, ms: u64) {
        // In slices, so a cancel is seen within 100 ms, not after the pause.
        crate::progress::sleep_in_slices(
            ms,
            100,
            || jobs::is_cancelled(self.job),
            |s| std::thread::sleep(std::time::Duration::from_millis(s)),
        );
    }
}

impl ChartCalls for WasmHost {
    fn check_segments(
        &self,
        segments: &[wit::Segment],
        options: &wit::CheckOptions,
    ) -> Result<Vec<wit::SegmentResult>, HostError> {
        chart_query::check_segments(segments, *options)
    }

    fn safety_mask(
        &self,
        area: wit::MaskArea,
        cell_deg: f64,
        options: &wit::CheckOptions,
    ) -> Result<wit::SafetyGrid, HostError> {
        chart_query::safety_mask(area, cell_deg, *options)
    }

    fn safety_depth_m(&self) -> Result<f64, HostError> {
        chart_query::safety_depth_m()
    }
}

impl FieldSource for WasmHost {
    fn list_fields(&self) -> Result<Vec<fields::FieldInfo>, HostError> {
        fields::list_fields()
    }

    fn read_grid(
        &self,
        field_id: &str,
        area: fields::Bbox,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<fields::GridSet, HostError> {
        fields::read_grid(field_id, area, from_ms, to_ms)
    }
}

impl Host for WasmHost {
    fn read_file(&self, name: &str) -> Result<Vec<u8>, String> {
        dhruva_plugin_sdk::storage::read_file(name).map_err(|e| e.to_string())
    }
}

fn text_arg<'a>(args: &'a [Arg], name: &str) -> Result<&'a str, String> {
    match args.iter().find(|(n, _)| n == name) {
        Some((_, Value::Text(t))) => Ok(t),
        _ => Err(format!("argument {name} (a text) is missing")),
    }
}

struct Routing;

impl Guest for Routing {
    fn init(_ctx: InitContext) -> Result<Offers, String> {
        show_state();
        Ok(offers::offers())
    }

    fn on_event(_e: Event) {}

    // The Compute button of the placeholder panel does nothing: a panel
    // press is a quick call, and quick calls never ask the charts. A job
    // is started by its command.
    fn on_ui(_panel: String, _node: String, _action: UiAction) {}

    fn run_command(name: String, args: Vec<Arg>) -> Result<Value, String> {
        match name.as_str() {
            offers::COMMAND_STATUS => Ok(Value::Text(
                STATE.with(|s| s.borrow().status_text().to_string()),
            )),
            #[cfg(feature = "test-probe")]
            offers::COMMAND_TEST_SEED => test_seed(&args),
            other => {
                let _ = &args;
                Err(format!("unknown command {other}"))
            }
        }
    }

    fn run_job(job: u64, name: String, args: Vec<Arg>) -> Result<Value, String> {
        match name.as_str() {
            offers::JOB_COMPUTE => {
                let spec = text_arg(&args, "spec")?;
                let host = WasmHost {
                    job,
                    started: Instant::now(),
                };
                let done = run_compute(&host, spec)?;
                // Only a run with a route is a result: a cancelled or
                // failed run leaves the last state as it was.
                if !done.summary.route.is_empty() {
                    STATE.with(|s| s.borrow_mut().finished(done.used.clone()));
                    show_state();
                }
                Ok(Value::Text(done.text))
            }
            #[cfg(feature = "test-probe")]
            offers::JOB_TEST_GOLDEN => test_golden(&args),
            other => {
                let _ = &args;
                Err(format!("unknown job {other}"))
            }
        }
    }
}

impl TimeGuest for Routing {
    // A field the last run read was replaced or dropped: its result is
    // stale. Nothing re-runs by itself.
    fn on_time_event(e: TimeEvent) {
        let changed = match e {
            TimeEvent::FieldReplaced(id) => STATE.with(|s| s.borrow_mut().field_replaced(&id)),
            TimeEvent::FieldDropped(id) => STATE.with(|s| s.borrow_mut().field_dropped(&id)),
            _ => false,
        };
        if changed {
            show_state();
        }
    }
}

dhruva_plugin_sdk::export_plugin_with_time!(Routing);

/// Runs the golden scenario in the params and answers with its fingerprint.
#[cfg(feature = "test-probe")]
fn test_golden(args: &[Arg]) -> Result<Value, String> {
    use crate::probe::{Params, golden_run, probe_of};
    let params: Params =
        serde_json::from_str(text_arg(args, "params")?).map_err(|e| format!("params: {e}"))?;
    let polar = dhruva_plugin_sdk::storage::read_file(&params.polar)
        .map_err(|e| format!("{}: {e}", params.polar))?;
    let wgrid = dhruva_plugin_sdk::storage::read_file(&params.wgrid)
        .map_err(|e| format!("{}: {e}", params.wgrid))?;
    let outcome = golden_run(&params, &polar, &wgrid)?;
    serde_json::to_string(&probe_of(&outcome))
        .map(Value::Text)
        .map_err(|e| e.to_string())
}

/// Publishes the wind of a `.wgrid` file (in the plugin's storage) as the
/// plugin's own field, because the test kit cannot put another plugin's
/// fields in the store. Answers with the field's id.
#[cfg(feature = "test-probe")]
fn test_seed(args: &[Arg]) -> Result<Value, String> {
    use crate::fields::grid_set_from_wgrid;
    use isochrone::wgrid::Grid;
    let file = text_arg(args, "wgrid")?;
    let dataset = text_arg(args, "dataset")?;
    let run_time_ms: i64 = text_arg(args, "run_time_ms")?
        .parse()
        .map_err(|_| "run_time_ms is not a number".to_string())?;
    let bytes = dhruva_plugin_sdk::storage::read_file(file).map_err(|e| format!("{file}: {e}"))?;
    let g = Grid::parse(&bytes).map_err(|e| format!("{file}: {e:?}"))?;
    let set = grid_set_from_wgrid(&g, run_time_ms);
    let meta = fields::FieldMeta {
        dataset: dataset.to_string(),
        quantity: fields::FieldQuantity::WindMps,
        level: fields::FieldLevel::HeightM(10.0),
        part: 0,
        run_time_ms,
        valid_times_ms: set.valid_times_ms.clone(),
        source: "GFS test".to_string(),
    };
    fields::publish(&meta, &set.grids)
        .map(Value::Text)
        .map_err(|e| format!("{e:?}"))
}

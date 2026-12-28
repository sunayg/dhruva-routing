// SPDX-License-Identifier: GPL-3.0-or-later
//! The plugin: glue between the host API and the rest of the crate.

use crate::offers;
use dhruva_plugin_sdk::prelude::*;

fn warn(text: String) {
    log::log(&LogLine {
        level: LogLevel::Warn,
        text,
    });
}

struct Routing;

impl Guest for Routing {
    fn init(_ctx: InitContext) -> Result<Offers, String> {
        // Best effort: a refusal is only logged.
        if let Err(e) = ui::set_panel(offers::PANEL, &offers::panel(offers::PANEL_PLACEHOLDER)) {
            warn(format!("Cannot set the panel: {e:?}"));
        }
        Ok(offers::offers())
    }

    fn on_event(_e: Event) {}

    // The Compute button of the placeholder panel does nothing: a panel
    // press is a quick call, and quick calls never ask the charts. A job
    // is started by its command.
    fn on_ui(_panel: String, _node: String, _action: UiAction) {}

    fn run_command(name: String, _args: Vec<Arg>) -> Result<Value, String> {
        match name.as_str() {
            "status" => Ok(Value::Text("none".to_string())),
            other => Err(format!("unknown command {other}")),
        }
    }

    fn run_job(_job: u64, name: String, args: Vec<Arg>) -> Result<Value, String> {
        match name.as_str() {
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
    fn on_time_event(_e: TimeEvent) {}
}

dhruva_plugin_sdk::export_plugin_with_time!(Routing);

#[cfg(feature = "test-probe")]
fn text_arg<'a>(args: &'a [Arg], name: &str) -> Result<&'a str, String> {
    match args.iter().find(|(n, _)| n == name) {
        Some((_, Value::Text(t))) => Ok(t),
        _ => Err(format!("argument {name} (a text) is missing")),
    }
}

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

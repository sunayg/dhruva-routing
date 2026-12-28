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

    fn run_job(_job: u64, name: String, _args: Vec<Arg>) -> Result<Value, String> {
        Err(format!("unknown job {name}"))
    }
}

impl TimeGuest for Routing {
    fn on_time_event(_e: TimeEvent) {}
}

dhruva_plugin_sdk::export_plugin_with_time!(Routing);

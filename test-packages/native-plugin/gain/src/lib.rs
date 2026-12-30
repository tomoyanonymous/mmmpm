//! Example of a native plugin in a mmmpm package

use mimium_lang::{function, numeric, types::Type};
use mimium_plugin_macros::{mimium_export_plugin, mimium_plugin_fn};

#[derive(Default)]
pub struct ExampleGain;

impl ExampleGain {
    #[mimium_plugin_fn]
    pub fn amplify(&mut self, input: f64, gain: f64) -> f64 {
        input * gain
    }
}

mimium_export_plugin! {
    plugin_type: ExampleGain,
    plugin_name: "example-gain",
    plugin_author: "mmmpm contributors",
    capabilities: {
        has_audio_worker: false,
        has_macros: false,
        has_runtime_functions: true,
    },
    runtime_functions: [
        ("__example_gain_amplify", amplify),
    ],
    macro_functions: [],
    type_infos: [
        {
            name: "__example_gain_amplify",
            ty_expr: function!(vec![numeric!(), numeric!()], numeric!()),
            stage: 1
        },
    ],
}

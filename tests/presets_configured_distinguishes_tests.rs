#[path = "support/presets.rs"]
mod support;

use phase::config::{CompiledConfig, EffectiveLandCheck, LandCheckSource, PhaseConfig};
use phase::presets::StackPreset;
use support::*;

#[test]
fn effective_land_check_distinguishes_configured_and_preset_sources() {
    let compile = |presets: &[&str], land_check_cmd: Option<&str>| {
        CompiledConfig::compile(PhaseConfig {
            presets: strings(presets),
            land_check_cmd: land_check_cmd.map(str::to_owned),
            live_check_cmd: "echo live".to_owned(),
            ..PhaseConfig::default()
        })
        .unwrap()
    };

    assert_eq!(
        compile(&["rust"], None).effective_land_check(),
        Some(EffectiveLandCheck {
            command: "cargo check --all-targets",
            source: LandCheckSource::Preset(StackPreset::Rust),
        })
    );
    assert_eq!(
        compile(&["rust"], Some("cargo check --all-targets")).effective_land_check(),
        Some(EffectiveLandCheck {
            command: "cargo check --all-targets",
            source: LandCheckSource::Configured,
        })
    );
    assert_eq!(
        compile(&["flutter"], None).effective_land_check(),
        Some(EffectiveLandCheck {
            command: "flutter analyze",
            source: LandCheckSource::Preset(StackPreset::Flutter),
        })
    );
    assert_eq!(compile(&["python"], None).effective_land_check(), None);
}

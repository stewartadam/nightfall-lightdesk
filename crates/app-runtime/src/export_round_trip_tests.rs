// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Exports opened by the desktop world builder, which only this crate can construct.

use nightfall_engine::logging::{LogConfig, TracingTarget};
use nightfall_engine::prelude::PanelLayouts;
use nightfall_fixture_library::manager::FixtureLibraryManager;
use nightfall_fixture_library::testing::{GdtfBuilder, GeometrySpec, ModeSpec};
use nightfall_showfile::ShowfileSnapshot;
use nightfall_showfile_storage::export::{ShowfileExportPolicy, prepare_showfile_export};

/// Unsaved value the exported snapshot carries, so the opened world can be told apart from
/// any stored copy.
const UNSAVED_MARKER: &str = "unsaved default layout";

/// Fixture reference whose profile only exists in the original fixture library.
fn export_fixture() -> nightfall_fixtures::prelude::Fixture {
    nightfall_fixtures::prelude::Fixture {
        make: "Export Test".to_string(),
        model: "Export Fixture".to_string(),
        mode: "Default".to_string(),
        ..Default::default()
    }
}

/// An export with all references opens in a fresh desktop world after the original libraries
/// are gone: it keeps unsaved settings, its fixture profile resolves, and its FX module is
/// installed for the new world.
#[test]
fn all_references_export_opens_in_the_desktop_world_builder() {
    let original = tempfile::tempdir().unwrap();
    let source = original.path().join("active");
    for name in ["active", "fixtures", "fx-modules"] {
        std::fs::create_dir(original.path().join(name)).unwrap();
    }
    let gdtf = original.path().join("fixtures/export.gdtf");
    GdtfBuilder::new("Export Test", "Export Fixture")
        .geometry(GeometrySpec::generic("Base"))
        .mode(ModeSpec::new("Default", "Base"))
        .write_to(&gdtf);
    std::fs::write(
        original.path().join("fx-modules/sparkle.wasm"),
        b"component bytes",
    )
    .unwrap();
    let mut snapshot = ShowfileSnapshot {
        metadata: nightfall_showfile::current_showfile_metadata(),
        ..Default::default()
    };
    snapshot.settings.insert(
        PanelLayouts::SECTION.key().to_string(),
        serde_json::json!({ "default_layout_id": UNSAVED_MARKER }),
    );
    snapshot.fixtures.push(export_fixture());
    snapshot
        .fx_module
        .push(nightfall_fx::prelude::StoredFxModule {
            module_name: "sparkle".to_string(),
            ..Default::default()
        });
    let prepared = prepare_showfile_export(
        snapshot,
        &source,
        original.path(),
        ShowfileExportPolicy::AllReferences,
    )
    .unwrap();
    assert!(prepared.warnings.is_empty(), "{:?}", prepared.warnings);
    original.close().unwrap();

    let _guard = crate::process_config_lock().lock().unwrap();
    let previous_data = nightfall::nightfall_data_dir();
    let previous_show = nightfall::active_show_data_dir();
    let isolated = tempfile::tempdir().unwrap();
    nightfall::set_nightfall_data_dir(Some(isolated.path().to_owned()));
    let config = LogConfig::new(
        |_| Ok(()),
        std::sync::Arc::new(std::sync::RwLock::new(TracingTarget::default())),
    );
    let app = crate::WorldFactory::new(config, false, false, false)
        .build(crate::WorldBootstrap::Showfile {
            name: Some("exported".to_string()),
            source: prepared.path(),
        })
        .unwrap();
    assert_eq!(
        app.world()
            .resource::<PanelLayouts>()
            .default_layout_id
            .as_deref(),
        Some(UNSAVED_MARKER)
    );
    assert!(
        app.world()
            .resource::<FixtureLibraryManager>()
            .geometry_for_fixture(&export_fixture())
            .is_some()
    );
    assert_eq!(
        std::fs::read(nightfall_fx_module::instances::fx_module_path("sparkle").unwrap()).unwrap(),
        b"component bytes"
    );
    drop(app);
    let mounted_root = nightfall::active_show_data_dir().unwrap();
    nightfall_showfile_storage::read_showfile_snapshot_from_path(&mounted_root).unwrap();

    nightfall::set_nightfall_data_dir(previous_data);
    if let Some(root) = previous_show {
        nightfall::set_active_show_data_dir(root);
    } else {
        nightfall::clear_active_show_data_dir();
    }
}

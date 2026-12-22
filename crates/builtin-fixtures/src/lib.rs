// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Fixture types that ship with Nightfall, offered by every runtime.
//!
//! Each type is a GDTF description in `descriptions/`, compiled into the program and
//! converted by the same importer as fixtures in the user's library. The desk lists them
//! beside its library files, and the browser demo, which has no library folder, offers
//! only these.

use std::io::{Cursor, Write as _};
use std::sync::OnceLock;

use bevy_app::{App, Plugin};
use nightfall_engine::protocol::dispatch_ast::register_converter;
use nightfall_fixtures::library::commands::AvailableFixtureInfo;
use nightfall_fixtures::prelude::{Fixture, FixtureGeometry, FixtureLayout, GeometryProvider};
use nightfall_gdtf_import::{GdtfSource, convert_gdtf_mode};

pub mod ast_conv;

#[cfg(test)]
mod tests;

/// Lets typed `store fix` commands create built-in fixtures in any runtime.
pub struct BuiltinFixturePlugin;

impl Plugin for BuiltinFixturePlugin {
    /// Registers the converter that turns typed fixture store commands into fixtures.
    fn build(&self, _app: &mut App) {
        register_converter::<ast_conv::BuiltinFixtureAstConverter>();
    }
}

/// Source-format label reported to clients for built-in fixture types.
pub const BUILTIN_SOURCE_FORMAT: &str = "Built-in";

/// Manufacturer of every built-in fixture type.
const GENERIC_MAKE: &str = "Generic";

/// One built-in fixture type and the modes its description offers.
#[derive(Debug)]
pub struct BuiltinFixtureProfile {
    /// Manufacturer name.
    pub make: &'static str,
    /// Model name.
    pub model: &'static str,
    /// Version string recorded on fixtures created from this type; it changes whenever the
    /// description does, so shows can offer the newer revision.
    pub asset_etag: &'static str,
    /// Renderer the visualizer draws this type with.
    layout: FixtureLayout,
    /// The type's GDTF `description.xml`.
    description: &'static str,
    /// Every mode converted, on first use.
    converted: OnceLock<Vec<ConvertedMode>>,
}

/// One mode of a built-in type, as the importer converted it.
#[derive(Debug)]
struct ConvertedMode {
    /// Mode name.
    name: String,
    /// Fixture the mode describes, with ID 0.
    fixture: Fixture,
    /// Geometry tree of the mode.
    geometry: Option<FixtureGeometry>,
}

impl BuiltinFixtureProfile {
    /// Declares a built-in type whose description is not converted until it is first used.
    const fn new(
        model: &'static str,
        asset_etag: &'static str,
        layout: FixtureLayout,
        description: &'static str,
    ) -> Self {
        Self {
            make: GENERIC_MAKE,
            model,
            asset_etag,
            layout,
            description,
            converted: OnceLock::new(),
        }
    }

    /// Returns every mode converted from the description, converting them on first use.
    ///
    /// Panics when the compiled description does not parse or convert; the tests convert
    /// every shipped description, so this cannot happen in a released build.
    fn modes(&self) -> &[ConvertedMode] {
        self.converted.get_or_init(|| {
            let mut archive = description_archive(self.description)
                .unwrap_or_else(|error| panic!("built-in {}: {error}", self.model));
            let names: Vec<String> = archive
                .description
                .fixture_types
                .first()
                .map(|fixture_type| {
                    fixture_type
                        .dmx_modes
                        .iter()
                        .filter_map(|mode| mode.name.as_ref().map(|name| name.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let source = GdtfSource {
                manufacturer: self.make.to_string(),
                model: self.model.to_string(),
                file_path: None,
            };
            names
                .into_iter()
                .map(|name| {
                    let converted = convert_gdtf_mode(&mut archive, &source, &name, 0)
                        .unwrap_or_else(|error| panic!("built-in {} {name}: {error}", self.model));
                    let mut fixture = converted.fixture;
                    fixture.layout = Some(self.layout);
                    ConvertedMode {
                        name,
                        fixture,
                        geometry: converted.geometry,
                    }
                })
                .collect()
        })
    }

    /// Returns the mode names clients may request for this type, default first.
    pub fn mode_names(&self) -> Vec<String> {
        self.modes().iter().map(|mode| mode.name.clone()).collect()
    }

    /// Returns the mode a fixture gets when no mode is requested.
    pub fn default_mode(&self) -> &str {
        self.modes().first().map_or("", |mode| mode.name.as_str())
    }

    /// Builds the transport-facing summary advertised in fixture-library listings.
    pub fn info(&self) -> AvailableFixtureInfo {
        AvailableFixtureInfo {
            make: self.make.to_string(),
            model: self.model.to_string(),
            modes: self.mode_names(),
            source_format: BUILTIN_SOURCE_FORMAT.to_string(),
            asset_etag: self.asset_etag.to_string(),
            gdtf_fixture_type_id: None,
            gdtf_revision: None,
            gdtf_revision_date: None,
            gdtf_data_version: None,
            file_name: None,
            missing_3d_model: false,
        }
    }

    /// Instantiates this type as a fixture with the given ID in the requested mode.
    ///
    /// Returns `None` when `mode` is not one of the type's modes, so callers cannot persist a
    /// fixture labelled with a mode the type never offered.
    pub fn create_fixture(&self, id: u32, mode: &str) -> Option<Fixture> {
        let converted = self.modes().iter().find(|offered| offered.name == mode)?;
        let mut fixture = converted.fixture.clone();
        fixture.identifiers.id = id;
        fixture.identifiers.uid = uuid::Uuid::new_v4();
        Some(fixture)
    }

    /// Returns the geometry tree of one mode, tagged with this type's revision, or `None` for
    /// a mode the type doesn't offer.
    pub fn geometry(&self, mode: &str) -> Option<FixtureGeometry> {
        let mut geometry = self
            .modes()
            .iter()
            .find(|offered| offered.name == mode)?
            .geometry
            .clone()?;
        geometry.gdtf_revision = Some(self.asset_etag.to_string());
        Some(geometry)
    }
}

/// Wraps a description in an in-memory GDTF archive and parses it.
fn description_archive(description: &str) -> Result<gdtf::GdtfFile, String> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(
        "description.xml",
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .map_err(|error| error.to_string())?;
    zip.write_all(description.as_bytes())
        .map_err(|error| error.to_string())?;
    let bytes = zip
        .finish()
        .map_err(|error| error.to_string())?
        .into_inner();
    gdtf::GdtfFile::new(Cursor::new(bytes)).map_err(|error| error.to_string())
}

/// Declares a built-in type from its file in `descriptions/`.
macro_rules! builtin {
    ($model:literal, $slug:literal, $version:literal, $layout:ident) => {
        BuiltinFixtureProfile::new(
            $model,
            concat!("builtin:", $slug, ":", $version),
            FixtureLayout::$layout,
            include_str!(concat!("../descriptions/", $slug, ".xml")),
        )
    };
}

/// Built-in types available even when no fixture files are installed, in catalog order.
static BUILTIN_FIXTURE_PROFILES: [BuiltinFixtureProfile; 11] = [
    builtin!(
        "100-segment LED Bar",
        "generic-100-segment-led-bar",
        "v2",
        LedBar
    ),
    builtin!(
        "10-segment Rotating RGBW Bar",
        "generic-10-segment-rotating-rgbw-bar",
        "v2",
        LinearWashBar
    ),
    builtin!(
        "12-segment RGBW Bar",
        "generic-12-segment-rgbw-bar",
        "v2",
        LedBar
    ),
    builtin!(
        "RGBPixelTape 180ch",
        "generic-rgb-pixeltape-180ch",
        "v2",
        LedBar
    ),
    builtin!(
        "RGBPixelTape 120ch GRB",
        "generic-rgb-pixeltape-120ch-grb",
        "v2",
        LedBar
    ),
    builtin!(
        "RGBPixelTape 120ch RGB",
        "generic-rgb-pixeltape-120ch-rgb",
        "v2",
        LedBar
    ),
    builtin!("Strobe Matrix", "generic-strobe-matrix", "v3", StrobeMatrix),
    builtin!(
        "RGB Strobe Bar 168ch",
        "generic-rgb-strobe-bar-168ch",
        "v3",
        RgbStrobeBar
    ),
    builtin!(
        "12-segment Rotating Wash Beam",
        "generic-12-segment-rotating-wash-beam",
        "v2",
        RotatingWashBeam
    ),
    builtin!(
        "Moving Head Spot 16ch",
        "generic-moving-head-spot-16ch",
        "v2",
        MovingHead
    ),
    builtin!(
        "Moving Head RGBW",
        "generic-moving-head-rgbw",
        "v2",
        MovingHead
    ),
];

/// Returns every built-in fixture type in catalog order.
pub fn builtin_fixture_profiles() -> &'static [BuiltinFixtureProfile] {
    &BUILTIN_FIXTURE_PROFILES
}

/// Looks up one built-in type by its exact make and model.
pub fn find_builtin_fixture_profile(
    make: &str,
    model: &str,
) -> Option<&'static BuiltinFixtureProfile> {
    BUILTIN_FIXTURE_PROFILES
        .iter()
        .find(|profile| profile.make == make && profile.model == model)
}

/// Supplies the geometry of patched built-in fixtures in runtimes without a fixture library.
///
/// Answers only for a fixture patched from the current revision of a built-in type, or one
/// with no recorded revision, so an older revision is never drawn with newer geometry.
pub struct BuiltinGeometryProvider;

impl GeometryProvider for BuiltinGeometryProvider {
    /// Returns the built-in type's geometry for the fixture's mode.
    fn get_geometry(&self, fixture: &Fixture) -> Option<FixtureGeometry> {
        find_builtin_fixture_profile(&fixture.make, &fixture.model)
            .filter(|profile| {
                fixture
                    .library_asset_etag
                    .as_deref()
                    .is_none_or(|revision| revision == profile.asset_etag)
            })?
            .geometry(&fixture.mode)
    }
}

/// A retired built-in model that is now one mode of another built-in type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RetiredBuiltinModel {
    /// Manufacturer name of the retired model.
    pub make: &'static str,
    /// Model name the retired profile was offered under.
    pub model: &'static str,
    /// Only mode the retired profile offered.
    mode: &'static str,
    /// Model of the built-in type that replaces it, with the same make.
    replacement_model: &'static str,
    /// Mode of the replacement type with the same channel layout.
    replacement_mode: &'static str,
}

/// Retired built-in models, kept so old store-fixture commands keep resolving.
static RETIRED_BUILTIN_MODELS: [RetiredBuiltinModel; 2] = [
    RetiredBuiltinModel {
        make: GENERIC_MAKE,
        model: "Strobe Matrix 308ch",
        mode: "Strobe",
        replacement_model: "Strobe Matrix",
        replacement_mode: "308ch",
    },
    RetiredBuiltinModel {
        make: GENERIC_MAKE,
        model: "Strobe Matrix 312ch",
        mode: "Strobe",
        replacement_model: "Strobe Matrix",
        replacement_mode: "312ch",
    },
];

/// Resolves a retired built-in model to the current type and mode with its channel layout.
///
/// `mode` must be the retired profile's only mode or empty (its default); any other mode was
/// never offered by the retired profile and resolves to `None`, as do unknown models.
fn resolve_retired_builtin_model(
    make: &str,
    model: &str,
    mode: &str,
) -> Option<(&'static BuiltinFixtureProfile, &'static str)> {
    let retired = RETIRED_BUILTIN_MODELS
        .iter()
        .find(|retired| retired.make == make && retired.model == model)?;
    if !mode.is_empty() && mode != retired.mode {
        return None;
    }
    let profile = find_builtin_fixture_profile(retired.make, retired.replacement_model)?;
    Some((profile, retired.replacement_mode))
}

/// Creates a built-in fixture for an exact make and model.
///
/// An empty mode selects the type's default mode. A retired built-in model resolves to the
/// mode of the type that replaced it, so commands written for it keep working. Returns
/// `None` for a mode the type doesn't offer and for identifiers no built-in type has.
pub fn create_builtin_fixture(id: u32, make: &str, model: &str, mode: &str) -> Option<Fixture> {
    let Some(profile) = find_builtin_fixture_profile(make, model) else {
        let (profile, mode) = resolve_retired_builtin_model(make, model, mode)?;
        return profile.create_fixture(id, mode);
    };
    let mode = if mode.is_empty() {
        profile.default_mode()
    } else {
        mode
    };
    profile.create_fixture(id, mode)
}

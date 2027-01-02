// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Geometry types for 3D visualization of fixtures.
//!
//! These types represent the GDTF geometry tree structure, including transforms,
//! model references, and mesh resources for rendering fixtures in the visualizer.

use std::collections::HashMap;

use nightfall_fixture_model::prelude::ElementParameterRef;
use serde::{Deserialize, Serialize};

/// 4x4 transformation matrix stored as column-major array.
///
/// Compatible with Three.js Matrix4.fromArray() format.
/// Contains rotation, scale, and translation in a single matrix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct Transform {
    /// Column-major 4x4 matrix elements (16 floats).
    /// Order: [col0_x, col0_y, col0_z, col0_w, col1_x, col1_y, col1_z, col1_w, ...]
    pub elements: [f32; 16],
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            elements: [
                1.0, 0.0, 0.0, 0.0, // column 0 (X axis)
                0.0, 1.0, 0.0, 0.0, // column 1 (Y axis)
                0.0, 0.0, 1.0, 0.0, // column 2 (Z axis)
                0.0, 0.0, 0.0, 1.0, // column 3 (translation)
            ],
        }
    }
}

/// Type of GDTF geometry node.
///
/// Determines how the geometry node behaves and what properties it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(rename_all = "snake_case")]
pub enum GeometryType {
    /// Basic geometry without special behavior.
    Generic,
    /// Articulated geometry with a rotation axis (pan/tilt).
    Axis,
    /// Light output geometry (beam emitter).
    Beam,
    /// Reference to another geometry (instancing).
    Reference,
    /// Beam filter (barn doors, iris).
    FilterBeam,
    /// Color filter (color wheels, CMY).
    FilterColor,
    /// Gobo filter (gobo wheels).
    FilterGobo,
    /// Display surface for media.
    Display,
}

/// Axis type for articulated geometry nodes.
///
/// Determines which axis the geometry rotates around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(rename_all = "snake_case")]
pub enum AxisType {
    /// Rotation around the node's local GDTF Z axis.
    Pan,
    /// Rotation around the node's local GDTF X axis.
    Tilt,
    /// Rotation around the node's local GDTF Y axis.
    Roll,
}

/// GDTF PrimitiveType for fallback geometry generation.
///
/// When no mesh file is available, primitives define the basic shape
/// to generate using the model dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(rename_all = "snake_case")]
pub enum PrimitiveType {
    /// Rectangular box.
    Cube,
    /// Cylindrical shape.
    Cylinder,
    /// Spherical shape.
    Sphere,
    /// Base/mounting plate of fixture.
    Base,
    /// U-shaped yoke for pan axis.
    Yoke,
    /// Head housing for tilt axis.
    Head,
    /// Scanner mirror assembly.
    Scanner,
    /// Conventional fixture body (PAR can, fresnel).
    Conventional,
    /// Cable/pigtail.
    Pigtail,
    /// Base variant 1.1.
    Base1_1,
    /// Scanner variant 1.1.
    Scanner1_1,
    /// Conventional variant 1.1.
    Conventional1_1,
    /// Undefined or unknown primitive.
    #[default]
    Undefined,
}

/// Model definition for a geometry node.
///
/// Contains the model name, primitive type for fallback rendering,
/// dimensions, and optional mesh file reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct GeometryModel {
    /// Model name from GDTF.
    pub name: String,
    /// Primitive type for fallback rendering when mesh is unavailable.
    pub primitive_type: PrimitiveType,
    /// Length (depth) of the model in meters.
    pub length: f32,
    /// Width of the model in meters.
    pub width: f32,
    /// Height of the model in meters.
    pub height: f32,
    /// Mesh file name (without extension) if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_file: Option<String>,
}

/// A node in the fixture's geometry tree.
///
/// Represents a single part of the fixture with its transform, model,
/// and relationships to other nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct GeometryNode {
    /// Unique name within the fixture (e.g., "Yoke", "Head", "Pixel_1").
    pub name: String,
    /// Type of geometry node.
    pub geometry_type: GeometryType,
    /// Local transform relative to parent (4x4 matrix).
    pub transform: Transform,
    /// Model definition if this node has visual geometry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<GeometryModel>,
    /// Rotations this node applies when its `controlled_element` moves, in
    /// application order: pan rotates about the local Z axis and tilt about
    /// the local X axis, on top of the node's authored transform. A node can
    /// carry both when one geometry holds pan and tilt channels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<AxisType>,
    /// Index of parent node in the nodes array (-1 for root).
    pub parent_index: i32,
    /// Indices of child nodes in the nodes array.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<u32>,
    /// Label of the element driving this node: the element whose color and
    /// intensity a beam emits, or whose pan/tilt parameter rotates an axis node.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controlled_element: Option<String>,
    /// Optical distribution of this aperture, preserved independently of other emitters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beam: Option<crate::physical::BeamOptics>,
    /// Parameters with gobo, prism, zoom or focus functions that shape this beam, inherited
    /// from the beam and its ancestors. The nearest geometry's parameter wins per attribute,
    /// so a local control overrides its ancestor's only for its own descendants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optical_parameters: Vec<ElementParameterRef>,
}

/// Format of a mesh resource file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(rename_all = "snake_case")]
pub enum MeshFormat {
    /// GLTF Binary format (.glb).
    Glb,
    /// 3D Studio Max format (.3ds).
    Max3ds,
}

/// Information about an available mesh resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct MeshResource {
    /// Format of the mesh file.
    pub format: MeshFormat,
    /// Relative path within GDTF archive (e.g., "models/gltf/Body.glb").
    pub path: String,
}

/// A verified member with the decoder the renderer should use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct MeshCandidate {
    /// Decoder for these bytes.
    pub format: MeshFormat,
    /// Backend-relative URL including the verified archive revision.
    pub url: String,
}

/// Transient delivery URLs indexed by the names the fixture description uses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct FixtureMedia {
    /// Candidates in preference order, by model file name.
    pub models: HashMap<String, Vec<MeshCandidate>>,
    /// PNG URLs by wheel slot media name.
    pub wheels: HashMap<String, String>,
    /// Approved PNG preview, when present.
    pub thumbnail: Option<String>,
}

/// Complete geometry tree for a fixture.
///
/// Contains all geometry nodes in a flat array with parent/child indices,
/// plus available mesh resources and the source GDTF file path.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct FixtureGeometry {
    /// Flat array of nodes (parent indices reference into this array).
    pub nodes: Vec<GeometryNode>,
    /// Indices of root nodes (typically just one).
    pub roots: Vec<u32>,
    /// Available mesh resources keyed by model name.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub mesh_resources: HashMap<String, MeshResource>,
    /// Only library geometry supplies URLs. A saved show cannot inject one.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub media: Option<FixtureMedia>,
    /// Local source for engine-side operations.
    #[serde(skip)]
    pub gdtf_path: Option<String>,
    /// Content fingerprint of the source archive; versions resource URLs so
    /// a revised archive at the same path is not served from stale caches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gdtf_revision: Option<String>,
}

/// Trait for providing geometry data for fixtures.
///
/// Implemented by fixture library to supply geometry at runtime.
/// The fixtures crate uses this to materialize fixtures with geometry
/// without directly depending on the fixture-library crate.
pub trait GeometryProvider: Send + Sync {
    /// Get geometry for a patched fixture from the library revision it was created from.
    ///
    /// Returns `None` if the fixture source doesn't have geometry (e.g., OFL),
    /// or if its revision is unavailable and no available revision has the
    /// same element structure.
    fn get_geometry(&self, fixture: &crate::fixture::Fixture) -> Option<FixtureGeometry>;
}

/// Resource wrapper for a geometry provider.
///
/// This is registered by the fixture-library crate to allow the fixtures crate
/// to access geometry without a direct dependency.
#[derive(bevy_ecs::prelude::Resource)]
pub struct GeometryProviderResource(pub Box<dyn GeometryProvider>);

impl GeometryProviderResource {
    /// Create a new geometry provider resource.
    pub fn new(provider: impl GeometryProvider + 'static) -> Self {
        Self(Box::new(provider))
    }

    /// Get geometry for a patched fixture.
    pub fn get_geometry(&self, fixture: &crate::fixture::Fixture) -> Option<FixtureGeometry> {
        self.0.get_geometry(fixture)
    }
}

/// Names the fixture type a geometry belongs to: the library revision of one mode.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FixtureTypeKey {
    /// Name of the fixture manufacturer.
    pub make: String,
    /// Fixture model.
    pub model: String,
    /// DMX mode name.
    pub mode: String,
    /// Fingerprint of the library revision the type was parsed from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_asset_etag: Option<String>,
}

impl FixtureTypeKey {
    /// Returns the key of the type `fixture` was patched from.
    pub fn of(fixture: &crate::fixture::Fixture) -> Self {
        Self {
            make: fixture.make.clone(),
            model: fixture.model.clone(),
            mode: fixture.mode.clone(),
            library_asset_etag: fixture.library_asset_etag.clone(),
        }
    }
}

/// Geometry trees the open show saved, one per fixture type.
///
/// A show keeps the geometry it was patched with, so the visualizer draws a fixture the same
/// way whether or not the library still has its source revision. Only the location of the
/// source archive, which holds the 3D model files and varies between machines, comes from the
/// library.
#[derive(bevy_ecs::prelude::Resource, Debug, Clone, Default)]
pub struct ShowFixtureGeometries {
    geometries: HashMap<FixtureTypeKey, FixtureGeometry>,
}

impl ShowFixtureGeometries {
    /// Replaces every saved geometry, as when a show is opened.
    pub fn replace(
        &mut self,
        geometries: impl IntoIterator<Item = (FixtureTypeKey, FixtureGeometry)>,
    ) {
        self.geometries = geometries.into_iter().collect();
    }

    /// Returns the geometry the show saved for a fixture type, if any.
    pub fn get(&self, key: &FixtureTypeKey) -> Option<&FixtureGeometry> {
        self.geometries.get(key)
    }

    /// Returns the geometry to save for `fixture`'s type: the one the show already has, or
    /// the library's, without the machine-specific archive location.
    ///
    /// Library geometry is saved only when it comes from the fixture's own revision. A
    /// stand-in revision with the same controls may have other models, and saving its tree
    /// would keep it even after the right revision is installed again.
    pub fn geometry_to_save(
        &self,
        fixture: &crate::fixture::Fixture,
        library: Option<&GeometryProviderResource>,
    ) -> Option<FixtureGeometry> {
        if let Some(saved) = self.get(&FixtureTypeKey::of(fixture)) {
            return Some(saved.clone());
        }
        let mut geometry = library_geometry_of_own_revision(fixture, library?)?;
        geometry.media = None;
        geometry.gdtf_path = None;
        geometry.gdtf_revision = None;
        Some(geometry)
    }

    /// Returns the geometry to draw `fixture` with: the show's own when it saved one, or
    /// else the library's.
    ///
    /// A saved tree takes the archive location from the library only when the library has
    /// the fixture's own revision, since its model names point into that archive. Without it
    /// the tree is drawn with plain shapes.
    pub fn geometry_to_draw(
        &self,
        fixture: &crate::fixture::Fixture,
        library: Option<&GeometryProviderResource>,
    ) -> Option<FixtureGeometry> {
        let Some(saved) = self.get(&FixtureTypeKey::of(fixture)) else {
            return library.and_then(|library| library.get_geometry(fixture));
        };
        let mut geometry = saved.clone();
        if let Some(from_library) =
            library.and_then(|library| library_geometry_of_own_revision(fixture, library))
        {
            geometry.media = from_library.media;
            geometry.gdtf_path = from_library.gdtf_path;
            geometry.gdtf_revision = from_library.gdtf_revision;
        }
        Some(geometry)
    }
}

/// Returns the library's geometry for `fixture` when it comes from the revision the fixture
/// was patched from. A fixture with no recorded revision accepts whichever the library uses.
fn library_geometry_of_own_revision(
    fixture: &crate::fixture::Fixture,
    library: &GeometryProviderResource,
) -> Option<FixtureGeometry> {
    let geometry = library.get_geometry(fixture)?;
    match &fixture.library_asset_etag {
        Some(revision) if geometry.gdtf_revision.as_ref() != Some(revision) => None,
        _ => Some(geometry),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    /// Library stand-in that returns one fixed geometry for every fixture.
    struct FixedLibrary(FixtureGeometry);

    impl GeometryProvider for FixedLibrary {
        /// Returns the fixed geometry, as a library holding the fixture's revision would.
        fn get_geometry(&self, _fixture: &Fixture) -> Option<FixtureGeometry> {
            Some(self.0.clone())
        }
    }

    /// Builds a geometry with `roots` root nodes and an archive at `path`, so tests can tell
    /// geometries apart.
    fn geometry(roots: u32, path: Option<&str>) -> FixtureGeometry {
        FixtureGeometry {
            roots: (0..roots).collect(),
            gdtf_path: path.map(str::to_string),
            gdtf_revision: path.map(|_| "sha256:spot".to_string()),
            ..Default::default()
        }
    }

    /// Builds a fixture of the given model from one library revision.
    fn fixture(model: &str) -> Fixture {
        Fixture {
            make: "Acme".into(),
            model: model.into(),
            mode: "Standard".into(),
            library_asset_etag: Some("sha256:spot".into()),
            ..Default::default()
        }
    }

    /// Checks that a show without saved geometry saves the library's without its archive
    /// location, which is specific to the machine that saved it.
    #[test]
    fn saving_takes_library_geometry_without_its_archive_location() {
        let library = GeometryProviderResource::new(FixedLibrary(geometry(2, Some("/lib/a.gdtf"))));
        let saved = ShowFixtureGeometries::default()
            .geometry_to_save(&fixture("Spot"), Some(&library))
            .unwrap();
        assert_eq!(saved, geometry(2, None));
    }

    /// Checks that a show's saved geometry wins over the library's when drawing and saving,
    /// and that drawing still takes the archive location from the library so 3D models load.
    #[test]
    fn saved_geometry_wins_and_borrows_the_library_archive_location() {
        let library = GeometryProviderResource::new(FixedLibrary(geometry(5, Some("/lib/a.gdtf"))));
        let mut show = ShowFixtureGeometries::default();
        show.replace([(FixtureTypeKey::of(&fixture("Spot")), geometry(1, None))]);

        let drawn = show
            .geometry_to_draw(&fixture("Spot"), Some(&library))
            .unwrap();
        assert_eq!(drawn.roots, vec![0]);
        assert_eq!(drawn.gdtf_path.as_deref(), Some("/lib/a.gdtf"));
        assert_eq!(
            show.geometry_to_save(&fixture("Spot"), Some(&library)),
            Some(geometry(1, None))
        );
    }

    /// Checks that geometry from a stand-in library revision is neither saved nor lends its
    /// archive to the show's saved tree, whose model names belong to another archive.
    #[test]
    fn stand_in_revision_geometry_is_not_saved_or_borrowed() {
        let mut stand_in = geometry(4, Some("/lib/other.gdtf"));
        stand_in.gdtf_revision = Some("sha256:other".into());
        let library = GeometryProviderResource::new(FixedLibrary(stand_in.clone()));

        let empty = ShowFixtureGeometries::default();
        assert_eq!(
            empty.geometry_to_save(&fixture("Spot"), Some(&library)),
            None
        );
        assert_eq!(
            empty.geometry_to_draw(&fixture("Spot"), Some(&library)),
            Some(stand_in)
        );

        let mut show = ShowFixtureGeometries::default();
        show.replace([(FixtureTypeKey::of(&fixture("Spot")), geometry(1, None))]);
        assert_eq!(
            show.geometry_to_draw(&fixture("Spot"), Some(&library)),
            Some(geometry(1, None))
        );
    }

    /// Checks that a saved geometry is drawn without a library, and that a type the show
    /// saved nothing for falls back to the library.
    #[test]
    fn drawing_falls_back_per_type() {
        let mut show = ShowFixtureGeometries::default();
        show.replace([(FixtureTypeKey::of(&fixture("Spot")), geometry(1, None))]);

        assert_eq!(
            show.geometry_to_draw(&fixture("Spot"), None),
            Some(geometry(1, None))
        );
        assert_eq!(show.geometry_to_draw(&fixture("Wash"), None), None);
        let library = GeometryProviderResource::new(FixedLibrary(geometry(3, Some("/lib/w.gdtf"))));
        assert_eq!(
            show.geometry_to_draw(&fixture("Wash"), Some(&library)),
            Some(geometry(3, Some("/lib/w.gdtf")))
        );
    }
}

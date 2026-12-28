// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Export the model bundles and procedural objects used by the visualizer.

use std::{
    collections::{HashMap, HashSet},
    io,
};

use nightfall_fixture_model::prelude::fixture_asset_etag;
use nightfall_object_library::manager::{
    ObjectLibraryManager, decode_object_path, extract_model_from_bundle,
};
use nightfall_object_library::showfile::showfile_model_name;
use nightfall_scene_objects::prelude::{SceneObject, SceneObjectProperties};
use nightfall_show_assets::prelude::*;
use uuid::Uuid;

use super::{Kind, Layer, Object, Row, export_transform, layer};
use crate::geometry::{Mesh, read_gltf};

/// Explains simplified renderings before the operator downloads the archive.
pub(super) fn row(object: &SceneObject) -> Row {
    let (category, issue) = match &object.properties {
        SceneObjectProperties::Custom(p) => (
            "Scene objects",
            p.color_override
                .as_ref()
                .map(|_| "Uses the model's original materials"),
        ),
        SceneObjectProperties::Truss(_) => ("Trusses", Some("Uses simplified truss geometry")),
        SceneObjectProperties::Audience(_) => {
            ("Audience", Some("Exports the audience area as a volume"))
        }
        SceneObjectProperties::StageElement(_) => (
            "Stage elements",
            Some("Uses the visualizer's placeholder cube"),
        ),
    };
    Row {
        uid: object.identifiers.uid,
        id: object.identifiers.id,
        name: object.identifiers.label.clone(),
        category: category.into(),
        profile: None,
        patch: vec![],
        issue: issue.map(String::from),
    }
}

/// Packages selected objects under stable layers, sharing identical GLBs between instances.
pub(super) fn append(
    layers: &mut Vec<Layer>,
    objects: &[SceneObject],
    selected: &HashSet<Uuid>,
) -> io::Result<HashMap<String, Vec<u8>>> {
    let mut models = HashMap::new();
    let mut trusses = Vec::new();
    let mut scenery = Vec::new();
    let mut items: Vec<_> = objects
        .iter()
        .filter(|o| selected.contains(&o.identifiers.uid))
        .collect();
    items.sort_by_key(|o| o.identifiers.id);
    for o in items {
        let p = o.placement.position;
        let r = o.placement.rotation;
        let mut matrix = export_transform([p.x, p.y, p.z], [r.x, r.y, r.z]);
        let mut mesh = Mesh::default();
        let bytes = match &o.properties {
            SceneObjectProperties::Custom(props) => {
                let path =
                    match showfile_model_name(&props.model_path) {
                        Some(name) => ShowAssets::open_show()?.path(&name)?,
                        None => ObjectLibraryManager::get_library_path()
                            .and_then(|library| {
                                Ok(library
                                    .join(decode_object_path(&props.model_path)?.bundle_filename))
                            })
                            .map_err(io::Error::other)?,
                    };
                let bytes = extract_model_from_bundle(&path).map_err(io::Error::other)?;
                for axis in matrix.axes.iter_mut().flatten() {
                    *axis *= f64::from(props.scale);
                }
                if !props.keep_model_origin {
                    let mesh = read_gltf(&bytes).map_err(io::Error::other)?;
                    if mesh.is_empty() {
                        return Err(io::Error::other("Empty scenery model"));
                    }
                    let mut min = [f32::INFINITY; 3];
                    let mut max = [f32::NEG_INFINITY; 3];
                    for vertex in mesh.positions {
                        for i in 0..3 {
                            min[i] = min[i].min(vertex[i]);
                            max[i] = max[i].max(vertex[i]);
                        }
                    }
                    matrix.origin = matrix.apply_point(
                        [-(min[0] + max[0]) / 2., -(min[1] + max[1]) / 2., -min[2]].map(f64::from),
                    );
                }
                bytes
            }
            SceneObjectProperties::Truss(props) => {
                let d = props.diameter * 1000.;
                for y in [-0.45, 0.45] {
                    for z in [-0.45, 0.45] {
                        cuboid(
                            &mut mesh,
                            [0., d * y, d * z],
                            [props.length * 1000., d * 0.1, d * 0.1],
                        );
                    }
                }
                mesh.to_glb()
            }
            SceneObjectProperties::Audience(props) => {
                cuboid(
                    &mut mesh,
                    [0., 0., 850.],
                    [props.width * 1000., props.depth * 1000., 1700.],
                );
                mesh.to_glb()
            }
            SceneObjectProperties::StageElement(props) => {
                let side = props.scale * 1000.;
                cuboid(&mut mesh, [0., 0., side / 2.], [side; 3]);
                mesh.to_glb()
            }
        };
        let file = format!("model-{}.glb", fixture_asset_etag(&bytes));
        models.entry(file.clone()).or_insert(bytes);
        let (target, kind) = if matches!(o.properties, SceneObjectProperties::Truss(_)) {
            (&mut trusses, Kind::Truss(file))
        } else {
            (&mut scenery, Kind::SceneObject(file))
        };
        target.push(Object {
            uuid: o.identifiers.uid,
            name: o.identifiers.label.clone(),
            matrix,
            kind,
        });
    }
    layers.push(layer("Trusses and Supports", trusses));
    layers.push(layer("Scene Objects", scenery));
    Ok(models)
}

/// Emits a closed box in MVR coordinates for simplified procedural objects.
fn cuboid(mesh: &mut Mesh, center: [f32; 3], size: [f32; 3]) {
    let base = mesh.positions.len() as u32;
    for corner in 0..8 {
        mesh.positions.push(std::array::from_fn(|i| {
            center[i] + size[i] * if corner & (1 << i) == 0 { -0.5 } else { 0.5 }
        }));
    }
    for [a, b, c, d] in [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ] {
        mesh.indices.extend([a, b, c, a, c, d].map(|i| base + i));
    }
}

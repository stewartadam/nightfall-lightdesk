// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Showfile storage for scene object model bundles.
//!
//! Saved shows keep their own copy of every `.robj` bundle a scene object uses, under
//! [`SHOWFILE_OBJECT_SNAPSHOTS_DIR`], so a show keeps rendering after the library bundle
//! changes or disappears. These helpers snapshot library bundles into a show and name the bundles
//! that its scene objects use.

use std::collections::HashMap;
use std::path::Path;

use nightfall_scene_objects::prelude::*;
use nightfall_show_assets::prelude::*;

use crate::manager::{
    ObjectLibraryManager, ObjectModelPathScope, decode_object_path, encode_showfile_object_path,
};
use crate::{ObjectLibraryError, Result};

/// Folder of a show that holds the scene object bundles a showfile references.
pub const SHOWFILE_OBJECT_SNAPSHOTS_DIR: &str = "scene-objects";

/// Returns the object-library model path stored on a scene object, if its kind has one.
pub fn scene_object_model_path(scene_object: &SceneObject) -> Option<&str> {
    match &scene_object.properties {
        SceneObjectProperties::StageElement(properties) => Some(&properties.model_path),
        SceneObjectProperties::Custom(properties) => Some(&properties.model_path),
        _ => None,
    }
}

/// Returns the mutable object-library model path stored on a scene object, if its kind has one.
pub fn scene_object_model_path_mut(scene_object: &mut SceneObject) -> Option<&mut String> {
    match &mut scene_object.properties {
        SceneObjectProperties::StageElement(properties) => Some(&mut properties.model_path),
        SceneObjectProperties::Custom(properties) => Some(&mut properties.model_path),
        _ => None,
    }
}

/// Copies a library-scoped bundle into the show and returns the showfile-scoped token for it.
///
/// Returns `Ok(None)` when the token is not a library reference, so callers can pass every
/// model path through unchanged. A snapshot is named after its contents, so two library
/// revisions of the same bundle never overwrite each other inside one show, and saving the
/// same revision again reuses the copy the show already has.
pub fn snapshot_library_model_path(
    model_path: &str,
    library_path: &Path,
    assets: &ShowAssets,
) -> Result<Option<String>> {
    let Ok(object_model_path) = decode_object_path(model_path) else {
        return Ok(None);
    };
    if object_model_path.scope != ObjectModelPathScope::Library {
        return Ok(None);
    }

    let source_bundle_path = library_path.join(&object_model_path.bundle_filename);
    if !source_bundle_path.exists() {
        return Err(ObjectLibraryError::NotFound {
            name: source_bundle_path.display().to_string(),
        });
    }

    let version = crate::manager::object_bundle_version(&source_bundle_path)?;
    let snapshot_name = format!("{version}-{}", object_model_path.bundle_filename);
    let name = format!("{SHOWFILE_OBJECT_SNAPSHOTS_DIR}/{snapshot_name}");
    if !assets.contains(&name) {
        assets
            .change(|writer| writer.add_file(&name, &source_bundle_path))
            .map_err(|source| ObjectLibraryError::ShowfileCopy {
                path: source_bundle_path,
                source,
            })?;
    }

    Ok(Some(encode_showfile_object_path(Path::new(&snapshot_name))))
}

/// Rewrites library-scoped model paths on scene objects to showfile-scoped snapshots.
///
/// Scene objects sharing one library bundle share one snapshot. A bundle that cannot be
/// copied is logged and its scene object keeps the library reference, so saving never fails
/// because one model is missing.
pub fn snapshot_library_models(scene_objects: &mut [SceneObject], assets: &ShowAssets) {
    let library_path = match ObjectLibraryManager::get_library_path() {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(
                "Failed to resolve object library path for showfile model snapshots: {}",
                error
            );
            return;
        }
    };

    let mut snapshot_model_paths: HashMap<String, String> = HashMap::new();
    for scene_object in scene_objects {
        let Some(model_path) = scene_object_model_path_mut(scene_object) else {
            continue;
        };
        if let Some(snapshot_model_path) = snapshot_model_paths.get(model_path) {
            *model_path = snapshot_model_path.clone();
            continue;
        }

        let original_model_path = model_path.clone();
        match snapshot_library_model_path(&original_model_path, &library_path, assets) {
            Ok(Some(snapshot_model_path)) => {
                snapshot_model_paths.insert(original_model_path, snapshot_model_path.clone());
                *model_path = snapshot_model_path;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(
                    "Failed to snapshot scene object model path {}: {}",
                    original_model_path,
                    error
                );
            }
        }
    }
}

/// Returns the name under which the show holds the bundle that a model path references.
///
/// Returns `None` for library references and unreadable tokens, whose bundle is not in the show.
pub fn showfile_model_name(model_path: &str) -> Option<String> {
    let object_model_path = decode_object_path(model_path).ok()?;
    (object_model_path.scope == ObjectModelPathScope::ShowfileData).then(|| {
        format!(
            "{SHOWFILE_OBJECT_SNAPSHOTS_DIR}/{}",
            object_model_path.bundle_filename
        )
    })
}

/// Returns the name under which the show holds the bundle that a scene object uses, if it uses one
/// of the show's own.
pub fn scene_object_asset(scene_object: &SceneObject) -> Option<String> {
    scene_object_model_path(scene_object).and_then(showfile_model_name)
}

/// Returns whether the show's file called `name` is a bundle that only scene objects use.
pub fn is_scene_object_asset(name: &str) -> bool {
    name.strip_prefix(SHOWFILE_OBJECT_SNAPSHOTS_DIR)
        .is_some_and(|rest| rest.starts_with('/') && rest.ends_with(".robj"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::encode_object_path;

    /// Verifies a library token is rewritten to a showfile token whose bundle was copied into the
    /// show, and that saving the same library bundle again reuses that copy.
    #[test]
    fn library_bundles_are_copied_into_the_show_once() {
        let temp_root = tempfile::tempdir().expect("create temp root");
        let library_path = temp_root.path().join("objects");
        std::fs::create_dir_all(&library_path).expect("create temp library directory");
        let bundle = library_path.join("object-a.robj");
        std::fs::write(&bundle, b"bundle").expect("write temp object bundle");
        let token = encode_object_path(&bundle);
        let assets = ShowAssets::at(&temp_root.path().join(DRAFT_DIR));
        let snapshot = || {
            snapshot_library_model_path(&token, &library_path, &assets)
                .expect("snapshot should succeed")
                .expect("library path should be converted to showfile path")
        };

        let first = snapshot();
        let name = showfile_model_name(&first).expect("the token names a file of the show");
        assert!(name.ends_with("object-a.robj"));
        let copy = assets.path(&name).expect("the show holds the bundle");
        assert_eq!(std::fs::read(copy).unwrap(), b"bundle");
        assert_eq!(snapshot(), first);
        assert_eq!(assets.names().unwrap(), [name]);
    }

    /// Verifies showfile tokens and unreadable tokens are left for the caller unchanged.
    #[test]
    fn snapshot_library_model_path_ignores_non_library_tokens() {
        let temp_root = tempfile::tempdir().expect("create temp root");
        let showfile_token = encode_showfile_object_path(Path::new("abc-object-a.robj"));

        for token in [showfile_token.as_str(), "not-a-token"] {
            assert_eq!(
                snapshot_library_model_path(
                    token,
                    temp_root.path(),
                    &ShowAssets::at(temp_root.path())
                )
                .expect("non-library tokens never fail"),
                None
            );
        }
    }

    /// Verifies only tokens of bundles inside a show have a name there.
    #[test]
    fn showfile_model_name_ignores_library_bundles() {
        assert_eq!(
            showfile_model_name(&encode_showfile_object_path(Path::new("abc-object-a.robj")))
                .as_deref(),
            Some("scene-objects/abc-object-a.robj")
        );
        assert_eq!(
            showfile_model_name(&encode_object_path(Path::new("object-a.robj"))),
            None
        );
    }

    /// Verifies only bundles in the show's object folder count as files of scene objects.
    #[test]
    fn scene_object_assets_are_bundles_in_the_object_folder() {
        assert!(is_scene_object_asset("scene-objects/abc-object-a.robj"));
        for other in [
            "scene-objects/notes.txt",
            "scene-objects.robj",
            "fixtures/a.robj",
        ] {
            assert!(!is_scene_object_asset(other), "{other} is not a bundle");
        }
    }
}

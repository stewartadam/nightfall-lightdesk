// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Show data types shared across the engine, the browser demo, and the WASM bridge.
//!
//! This crate holds the plain show model that many crates need without depending on the
//! engine: Blueprints, boards, macros, groups, value sources, transitions, color paths,
//! variables, object stores and stored object queries, and spatial selection projection. It also
//! tracks the process-wide data directory and the mounted show data directory that storage
//! helpers read.

use std::{
    path::PathBuf,
    sync::{OnceLock, RwLock},
};

pub mod blueprint;
pub mod board;
pub mod color_path;
pub mod command_types;
pub mod constants;
pub mod data;
pub mod engine;
pub mod fan;
pub mod macros;
pub mod object_query;
pub mod partial_result;
pub mod playback_speed;
pub mod spanned_selection;
pub mod spatial_projection;
pub mod stores;
pub mod transitions;
pub mod value_source;
pub mod variables;

pub mod prelude {
    pub use crate::SimpleUuid;
    pub use crate::blueprint::{
        Blueprint, BlueprintAddress, BlueprintApplication, BlueprintResolution, BlueprintSelector,
    };
    pub use crate::board::{
        BOARD_IMAGE_DIR, BOARD_TARGET_TYPES, Board, BoardCell, BoardElement, BoardElementKind,
        BoardPlacementError, MAX_BOARD_DIMENSION, board_image_path, is_board_image_asset,
        is_board_image_id,
    };
    pub use crate::color_path::{
        ColorAttributeTiming, ColorInterpolationSpace, ColorPath, ColorPathDefault, ColorPathId,
        ColorPathRgb, ColorPathTiming, ColorPathTimingComponent, HueDirection, builtin_color_paths,
        color_path_channel_ratio, color_path_midpoint_brightness_multiplier,
        color_path_preview_samples, resolved_interpolation_space, sample_color_path,
        sample_color_path_with_timing,
    };
    pub use crate::command_types::{
        Axis, ElementSelectorExpr, FixtureRangeExpr, GridSize, GroupRefExpr, IdExpr,
        IndexedFixture, InvertMode, ObjectIdentity, ObjectRef, ObjectType, ProjectedCoord,
        ProjectionBounds, ResolvedSelection, SelectionExpr, SelectionIndex, SelectionType,
        SpatialClause, SpatialSelection, UnresolvedFixtureRef,
    };
    pub use crate::data::{
        FixtureRef, Group, HasIdentifiers, Identifiers, Priority, References, RigSource,
    };
    pub use crate::fan::{
        resolve_fan, resolve_fan_duration, resolve_fan_number, resolve_fanned_parameter_value,
    };
    pub use crate::macros::Macro;
    pub use crate::object_query::{ObjectIdRange, ObjectQuery};
    pub use crate::partial_result::PartialResult;
    pub use crate::serde_instant;
    pub use crate::serde_uuid_simple;
    pub use crate::spanned_selection::SpannedSelection;
    pub use crate::spatial_projection::{
        SpatialProjectionError, project_resolved_spatial_selection, project_spanned_selection,
        project_spanned_selection_with_expander,
    };
    pub use crate::stores::{FilterType, InclusionMode, InclusionSettings};
    pub use crate::transitions::{
        AttributeTransitions, CueTriggerType, FadeCurve, MaterializedTransition,
        MaterializedTransitionDescriptor, PartialTransition, SequenceStepTiming,
        SequenceStepTimingSummary, SequenceTimingSummary, Transition, TransitionMode,
        cue_authored_duration, evaluate_cubic_bezier, sequence_activation_interval,
        sequence_next_activation_position, sequence_timing_summary,
        sequence_wraparound_is_zero_length,
    };
    pub use crate::value_source::ValueSource;
    pub use crate::variables::VariableValue;
}

use serde::{Deserialize, Serialize};
use uuid::Uuid;

static ACTIVE_SHOW_DATA_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
static CONFIGURED_DATA_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
static SHOW_STORAGE_IS_FAILOVER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Returns the Nightfall data directory.
///
/// A typed startup override is preferred. Otherwise this falls back to the
/// platform-specific app data directory.
pub fn nightfall_data_dir() -> Option<PathBuf> {
    resolve_nightfall_data_dir(configured_data_dir(), platform_nightfall_data_dir())
}

/// Sets the typed process-wide data-directory override used by storage helpers.
pub fn set_nightfall_data_dir(path: Option<PathBuf>) {
    let mut guard = configured_data_dir_lock()
        .write()
        .expect("configured data directory lock should not be poisoned");
    *guard = path;
}

/// Returns the mounted show data directory used for showfile-scoped runtime assets.
///
/// The backend normally points this at a working draft folder so browser-side
/// asset uploads and object snapshots cannot mutate the canonical saved
/// showfile folder until the user explicitly saves.
pub fn active_show_data_dir() -> Option<PathBuf> {
    let override_dir = active_show_data_dir_override();
    override_dir
        .or_else(|| showfile_library_dir().map(|shows| shows.join(crate::constants::SHOW_DATA_DIR)))
}

/// Sets the mounted show data directory for showfile-scoped runtime assets.
pub fn set_active_show_data_dir(path: impl Into<PathBuf>) {
    let lock = active_show_data_dir_lock();
    let mut guard = lock
        .write()
        .expect("active show data directory lock should not be poisoned");
    *guard = Some(path.into());
}

/// Clears the mounted show data directory override and returns to the default show folder.
pub fn clear_active_show_data_dir() {
    let lock = active_show_data_dir_lock();
    let mut guard = lock
        .write()
        .expect("active show data directory lock should not be poisoned");
    *guard = None;
}

/// The native host publishes its selection before building the first world. An unresolved
/// selection must stay unavailable until the operator repairs it.
static SHOW_LIBRARY: RwLock<Option<Result<PathBuf, String>>> = RwLock::new(None);

/// Publish the local library independently of the active draft and failover storage.
pub fn set_showfile_library(path: Result<PathBuf, String>) {
    *SHOW_LIBRARY.write().expect("show library lock poisoned") = Some(path);
}

/// Resolve the platform's localized or redirected Documents folder on the engine host.
pub fn default_showfile_library() -> Result<PathBuf, String> {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.document_dir().map(|dir| dir.join("Nightfall")))
        .ok_or_else(|| "Cannot locate Documents. Choose a showfile folder in Desk Settings or set NIGHTFALL_SHOWFILES_DIR.".into())
}

/// Read the host selection without touching the disk, including unavailable paths.
pub fn selected_showfile_library() -> Option<Result<PathBuf, String>> {
    SHOW_LIBRARY
        .read()
        .expect("show library lock poisoned")
        .clone()
}

/// Reject relative paths and disconnected drives before any operation can create folders.
pub fn check_showfile_library(path: &std::path::Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!(
            "Choose an absolute showfile folder path. Got “{}”.",
            path.display()
        ));
    }
    std::fs::read_dir(path)
        .map_err(|error| format!("Cannot open showfile folder {}. {error}", path.display()))?;
    if let Some(private) = failover_data_dir()
        && (path == private
            || private
                .canonicalize()
                .is_ok_and(|dir| path.canonicalize().is_ok_and(|root| root == dir)))
    {
        return Err(format!(
            "{} is reserved for failover. Choose another folder.",
            path.display()
        ));
    }
    Ok(())
}

/// Standalone worlds without a host create their own isolated library on first save.
pub fn showfile_library() -> Result<PathBuf, String> {
    let Some(selection) = selected_showfile_library() else {
        return configured_data_dir()
            .map(|dir| dir.join(crate::constants::SHOWS_DIR))
            .map_or_else(default_showfile_library, Ok);
    };
    let path = selection?;
    check_showfile_library(&path)?;
    Ok(path)
}

/// Returns the local library when the desk could resolve its location.
pub fn showfile_library_dir() -> Option<PathBuf> {
    showfile_library().ok()
}

/// Returns the folder that holds a failover pair's show and its assets, kept apart from this
/// computer's own showfiles so a backup never adds to or overwrites them.
pub fn failover_data_dir() -> Option<PathBuf> {
    nightfall_data_dir().map(|data_dir| data_dir.join(crate::constants::FAILOVER_DIR))
}

/// Returns the folder that holds the open show's saved copy, working draft and backups: the
/// failover folder while this computer runs a failover pair's show, otherwise its own showfiles.
pub fn show_storage_root() -> Result<PathBuf, String> {
    if show_storage_is_failover() {
        failover_data_dir().ok_or_else(|| "Cannot locate the failover folder.".into())
    } else {
        showfile_library()
    }
}

/// Returns whether the open show is stored in the failover folder rather than with this
/// computer's own showfiles.
pub fn show_storage_is_failover() -> bool {
    SHOW_STORAGE_IS_FAILOVER.load(std::sync::atomic::Ordering::Relaxed)
}

/// Selects where the open show is stored: the failover folder, or this computer's showfiles.
pub fn set_show_storage_failover(failover: bool) {
    SHOW_STORAGE_IS_FAILOVER.store(failover, std::sync::atomic::Ordering::Relaxed);
}

/// Returns the process-wide active show data directory lock.
fn active_show_data_dir_lock() -> &'static RwLock<Option<PathBuf>> {
    ACTIVE_SHOW_DATA_DIR.get_or_init(|| RwLock::new(None))
}

/// Returns the currently mounted show data directory override when one is set.
fn active_show_data_dir_override() -> Option<PathBuf> {
    active_show_data_dir_lock()
        .read()
        .expect("active show data directory lock should not be poisoned")
        .clone()
}

/// Returns the process-wide configured data-directory lock.
fn configured_data_dir_lock() -> &'static RwLock<Option<PathBuf>> {
    CONFIGURED_DATA_DIR.get_or_init(|| RwLock::new(None))
}

/// Returns the typed process-wide data-directory override when one is set.
fn configured_data_dir() -> Option<PathBuf> {
    configured_data_dir_lock()
        .read()
        .expect("configured data directory lock should not be poisoned")
        .clone()
}

fn resolve_nightfall_data_dir(
    env_override: Option<PathBuf>,
    platform_data_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    env_override.or(platform_data_dir)
}

/// The bundle identifier, which also names the data directory on macOS and Windows.
const APP_IDENTIFIER: &str = "live.nightfall.lightdesk";

/// Returns the data directory this platform gives Nightfall when none is configured: a folder
/// named after the bundle identifier on macOS and Windows, and `nightfall` on Linux.
fn platform_nightfall_data_dir() -> Option<PathBuf> {
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        directories::BaseDirs::new().map(|base_dirs| base_dirs.data_dir().join(APP_IDENTIFIER))
    } else {
        placeholder_data_dir()
    }
}

/// Returns the folder that held the data directory up to 0.1.0-beta.2, on the platforms where it
/// had another name: macOS and Windows.
pub fn former_nightfall_data_dir() -> Option<PathBuf> {
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        placeholder_data_dir()
    } else {
        None
    }
}

/// Returns the data directory for the placeholder project name `com.nightfall.nightfall`. Linux
/// uses only the last part of that name.
fn placeholder_data_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "nightfall", "nightfall")
        .map(|project_dirs| project_dirs.data_dir().to_path_buf())
}

/// Serde module for UUID serialization using simple format (no hyphens) that works
/// with both borrowed and owned strings during deserialization.
///
/// Use this instead of `uuid::serde::simple` when deserializing from `serde_json::Value`
/// (which cannot provide borrowed strings).
pub mod serde_uuid_simple {
    use std::str::FromStr;

    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use uuid::Uuid;

    pub fn serialize<S>(uuid: &Uuid, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&uuid.simple().to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Uuid, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s: String = String::deserialize(deserializer)?;
        Uuid::from_str(&s).map_err(|e| D::Error::custom(format!("Invalid UUID: {}", e)))
    }
}

/// Serde module for optional UUIDs using the same simple string format as
/// [`serde_uuid_simple`].
///
/// Without it, an `Option<Uuid>` falls back to uuid's default serde, which
/// emits raw bytes on binary formats such as the MessagePack websocket while
/// clients expect a string.
pub mod serde_option_uuid_simple {
    use std::str::FromStr;

    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use uuid::Uuid;

    /// Writes a present UUID as a simple-format string and an absent one as none.
    pub fn serialize<S>(uuid: &Option<Uuid>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match uuid {
            Some(uuid) => serializer.serialize_some(&uuid.simple().to_string()),
            None => serializer.serialize_none(),
        }
    }

    /// Reads an optional UUID string, accepting simple or hyphenated formats.
    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Uuid>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Option::<String>::deserialize(deserializer)?
            .map(|s| {
                Uuid::from_str(&s).map_err(|e| D::Error::custom(format!("Invalid UUID: {}", e)))
            })
            .transpose()
    }
}

/// A UUID wrapper that serializes/deserializes using simple format (no hyphens).
///
/// Use this type when you need `Vec<Uuid>` or `HashMap<Uuid, _>` with simple format
/// serialization, since serde attributes cannot be applied to generic type arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SimpleUuid(#[serde(with = "serde_uuid_simple")] pub Uuid);

impl From<Uuid> for SimpleUuid {
    fn from(uuid: Uuid) -> Self {
        SimpleUuid(uuid)
    }
}

impl From<SimpleUuid> for Uuid {
    fn from(simple: SimpleUuid) -> Self {
        simple.0
    }
}

pub mod serde_instant {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    use web_time::{Instant, SystemTime};

    pub fn serialize<S>(instant: &Instant, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let system_now = SystemTime::now();
        let instant_now = Instant::now();
        let approx = system_now - (instant_now - *instant);
        approx.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Instant, D::Error>
    where
        D: Deserializer<'de>,
    {
        let de = SystemTime::deserialize(deserializer)?;
        let system_now = SystemTime::now();
        let instant_now = Instant::now();
        let duration = system_now.duration_since(de).map_err(Error::custom)?;
        let approx = instant_now - duration;
        Ok(approx)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        active_show_data_dir, clear_active_show_data_dir, resolve_nightfall_data_dir,
        set_active_show_data_dir,
    };

    #[test]
    fn data_dir_resolution_prefers_env_override() {
        let override_dir = Some(PathBuf::from("/tmp/nightfall-override"));
        let platform_dir = Some(PathBuf::from("/tmp/nightfall-platform"));

        assert_eq!(
            resolve_nightfall_data_dir(override_dir.clone(), platform_dir),
            override_dir
        );
    }

    #[test]
    fn data_dir_resolution_falls_back_to_platform_dir() {
        let platform_dir = Some(PathBuf::from("/tmp/nightfall-platform"));

        assert_eq!(
            resolve_nightfall_data_dir(None, platform_dir.clone()),
            platform_dir
        );
    }

    /// macOS and Windows name the folder after the bundle identifier, directly in the user's
    /// application data folder, and know the folder it replaced.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn data_dir_is_named_after_the_bundle_identifier() {
        let current = super::platform_nightfall_data_dir().unwrap();
        let former = super::former_nightfall_data_dir().unwrap();
        let (current_end, former_end) = if cfg!(target_os = "macos") {
            (
                "Application Support/live.nightfall.lightdesk",
                "Application Support/com.nightfall.nightfall",
            )
        } else {
            (
                "Roaming/live.nightfall.lightdesk",
                "Roaming/nightfall/nightfall/data",
            )
        };
        assert!(current.ends_with(current_end));
        assert!(former.ends_with(former_end));
    }

    /// Verifies show-local runtime paths use the mounted draft override when present.
    #[test]
    fn active_show_data_dir_prefers_process_override() {
        set_active_show_data_dir("/tmp/nightfall/drafts/default.nightfall-show");

        assert_eq!(
            active_show_data_dir(),
            Some(PathBuf::from(
                "/tmp/nightfall/drafts/default.nightfall-show"
            ))
        );

        clear_active_show_data_dir();
    }
}

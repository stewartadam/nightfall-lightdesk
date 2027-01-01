// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::path::{Path, PathBuf};
#[cfg(feature = "http")]
use std::time::{SystemTime, UNIX_EPOCH};

use nightfall_show_assets::prelude::*;
#[cfg(feature = "http")]
use uuid::Uuid;

use crate::timeline::Timeline;

/// Folder of a show that holds the audio of its timelines.
pub const TIMELINE_AUDIO_DIR: &str = "timeline-audio";

impl Timeline {
    /// Returns the name under which the show holds this timeline's audio, or `None` when the
    /// timeline has no audio or plays a file outside the show.
    pub fn audio_asset(&self) -> Option<&str> {
        let name = self.audio_path.trim();
        in_audio_folder(name).then_some(name)
    }
}

/// Returns whether the show's file called `name` is audio that only timelines use.
///
/// Another kind of file in the same folder was put there by the user, so it is not one.
pub fn is_timeline_audio_asset(name: &str) -> bool {
    in_audio_folder(name) && supported_audio_extension(name).is_some()
}

/// Returns whether `name` is a path inside the show's timeline audio folder.
fn in_audio_folder(name: &str) -> bool {
    name.strip_prefix(TIMELINE_AUDIO_DIR)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Turns an uploaded file's stem into lowercase letters, digits and dashes, or `track` when
/// nothing is left of it.
#[cfg(feature = "http")]
fn sanitize_audio_filename_stem(value: &str) -> String {
    let mut sanitized = String::with_capacity(value.len());
    let mut previous_was_dash = false;

    for character in value.chars() {
        let next = if character.is_ascii_alphanumeric() {
            Some(character.to_ascii_lowercase())
        } else if matches!(character, '-' | '_') {
            Some('-')
        } else {
            None
        };

        if let Some(next) = next {
            sanitized.push(next);
            previous_was_dash = false;
        } else if !previous_was_dash {
            sanitized.push('-');
            previous_was_dash = true;
        }
    }

    sanitized = sanitized.trim_matches('-').to_string();
    if sanitized.is_empty() {
        "track".to_string()
    } else {
        sanitized
    }
}

/// Returns the lowercase extension of a file that timelines can play, or `None` for other files.
fn supported_audio_extension(filename: &str) -> Option<&'static str> {
    let extension = Path::new(filename)
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "mp3" => Some("mp3"),
        "wav" => Some("wav"),
        "m4a" => Some("m4a"),
        "mp4" => Some("mp4"),
        _ => None,
    }
}

#[cfg(feature = "http")]
pub(crate) fn timeline_audio_relative_path(
    timeline_uid: Uuid,
    original_filename: &str,
) -> Result<String, String> {
    let extension = supported_audio_extension(original_filename)
        .ok_or_else(|| format!("unsupported audio file type: {}", original_filename))?;
    let stem = Path::new(original_filename)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(sanitize_audio_filename_stem)
        .unwrap_or_else(|| "track".to_string());
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);

    Ok(format!(
        "{}/{}/{timestamp_ms}-{stem}.{extension}",
        TIMELINE_AUDIO_DIR,
        timeline_uid.simple()
    ))
}

/// Find a timeline's audio file for reading. Look it up again each time it is opened, because an
/// upload can replace it.
pub(crate) fn resolve_timeline_audio_path(audio_path: &str) -> Result<PathBuf, String> {
    ShowAssets::open_show()
        .and_then(|assets| assets.path(audio_path))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A timeline names its audio only when the show holds it, and only playable files in the audio
    /// folder count as audio of timelines.
    #[test]
    fn timelines_name_the_audio_the_show_holds() {
        let asset = |audio_path: &str| {
            let timeline = Timeline {
                audio_path: audio_path.into(),
                ..Default::default()
            };
            timeline.audio_asset().map(str::to_owned)
        };
        let name = "timeline-audio/t1/track.WAV";
        assert_eq!(asset(&format!(" {name} ")).as_deref(), Some(name));
        assert!(is_timeline_audio_asset(name));
        for outside in ["", "/music/track.wav", "timeline-audio.wav"] {
            assert_eq!(asset(outside), None);
            assert!(!is_timeline_audio_asset(outside));
        }
        assert!(!is_timeline_audio_asset("timeline-audio/notes.txt"));
    }

    /// HTTP audio uploads retain the owning timeline in their stored relative path.
    #[cfg(feature = "http")]
    #[test]
    fn timeline_audio_relative_path_uses_timeline_uid_directory() {
        let timeline_uid = Uuid::from_u128(0x1234);
        let path =
            timeline_audio_relative_path(timeline_uid, "Intro Mix.Final!.mp3").expect("path");

        assert!(path.starts_with("timeline-audio/00000000000000000000000000001234/"));
        assert!(path.ends_with("-intro-mix-final.mp3"));
    }
}

// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! On-demand snapshots taken from the active engine world, independently of WebSocket connectivity.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, mpsc};

/// Showfile state and the asset root belonging to the same engine snapshot.
#[derive(Clone)]
pub struct DiagnosticShowfile {
    pub snapshot: nightfall_showfile::ShowfileSnapshot,
    /// Name of the open showfile in a live capture, or `None` for the default showfile and for
    /// stored fallbacks.
    pub showfile_name: Option<String>,
    pub asset_root: PathBuf,
    pub source: &'static str,
}

/// Source label of a capture taken from the running engine rather than from storage.
pub const LIVE_SOURCE: &str = "current engine state";

type Reply = tokio::sync::oneshot::Sender<Result<DiagnosticShowfile, String>>;
static REQUESTS: OnceLock<Mutex<Option<mpsc::SyncSender<Reply>>>> = OnceLock::new();

/// Requests that may wait for the same frame's capture. Exports, diagnostic bundles and every
/// following backup's revision checks share the channel, so it holds several at once.
const PENDING_CAPTURE_REQUESTS: usize = 8;

/// Registers a bounded request channel for the active session, surviving its world swaps.
pub(crate) fn register_requests() -> mpsc::Receiver<Reply> {
    let (sender, receiver) = mpsc::sync_channel(PENDING_CAPTURE_REQUESTS);
    *REQUESTS.get_or_init(Mutex::default).lock().unwrap() = Some(sender);
    receiver
}

/// Captures requested state on the engine thread without changing or saving the user's showfile.
///
/// Every request waiting this frame is answered from one capture, so concurrent exports and
/// backup revision checks cost a single snapshot of the world.
pub(crate) fn respond_to_requests(
    receiver: &mpsc::Receiver<Reply>,
    world: &mut bevy_ecs::prelude::World,
) {
    let replies: Vec<Reply> = receiver
        .try_iter()
        .filter(|reply| !reply.is_closed())
        .collect();
    if replies.is_empty() {
        return;
    }
    let result = nightfall_showfile::snapshot_from_world(world).and_then(|snapshot| {
        Ok(DiagnosticShowfile {
            snapshot,
            showfile_name: world
                .get_resource::<crate::systems::showfile_events::CurrentShowfile>()
                .and_then(|current| current.name().map(str::to_string)),
            asset_root: nightfall::active_show_data_dir().ok_or("No active showfile")?,
            source: LIVE_SOURCE,
        })
    });
    for reply in replies {
        let _ = reply.send(result.clone());
    }
}

/// Reads the latest stored snapshot when startup has not produced an active engine world.
pub(crate) fn read_stored_showfile(asset_root: PathBuf) -> Result<DiagnosticShowfile, String> {
    let snapshot = crate::systems::showfile_events::read_showfile_snapshot_from_path(&asset_root)
        .map_err(|error| format!("Could not read the stored showfile: {error}"))?;
    Ok(DiagnosticShowfile {
        snapshot,
        showfile_name: None,
        asset_root,
        source: "latest stored snapshot (engine unavailable)",
    })
}

/// Requests live state, falling back to disk if the engine cannot respond during startup or a stall.
pub async fn capture_showfile() -> Result<DiagnosticShowfile, String> {
    let sender = REQUESTS.get().and_then(|lock| lock.lock().ok()?.clone());
    if let Some(sender) = sender {
        let (reply, response) = tokio::sync::oneshot::channel();
        if sender.try_send(reply).is_ok() {
            if let Ok(Ok(Ok(snapshot))) =
                tokio::time::timeout(std::time::Duration::from_secs(3), response).await
            {
                return Ok(snapshot);
            }
        }
    }
    let root = nightfall::active_show_data_dir().ok_or("No active showfile")?;
    tokio::task::spawn_blocking(move || read_stored_showfile(root))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Startup fallback reads the latest stored draft without changing it and labels its provenance.
    #[test]
    fn stored_snapshot_retains_contents_and_reports_missing_showfiles() {
        let directory = tempfile::tempdir().unwrap();
        assert!(read_stored_showfile(directory.path().to_owned()).is_err());
        let path = directory.path().join("showfile.json");
        let mut stored = nightfall_showfile::ShowfileSnapshot {
            metadata: nightfall_showfile::current_showfile_metadata(),
            ..Default::default()
        };
        stored.metadata.nightfall_version = "test".to_string();
        let bytes = nightfall_showfile::serialize_showfile_snapshot_json(&stored).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let snapshot = read_stored_showfile(directory.path().to_owned()).unwrap();
        assert_eq!(snapshot.snapshot.metadata.nightfall_version, "test");
        assert!(snapshot.source.contains("engine unavailable"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), bytes);
    }

    /// The startup fallback reads a stored snapshot that was saved gzip-compressed.
    #[test]
    fn stored_snapshot_reads_compressed_showfiles() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        let mut stored = nightfall_showfile::ShowfileSnapshot {
            metadata: nightfall_showfile::current_showfile_metadata(),
            ..Default::default()
        };
        stored.metadata.nightfall_version = "compressed".to_string();
        let json = nightfall_showfile::serialize_showfile_snapshot_json(&stored).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(json.as_bytes()).unwrap();
        std::fs::write(
            directory.path().join("showfile.json.gz"),
            encoder.finish().unwrap(),
        )
        .unwrap();
        let snapshot = read_stored_showfile(directory.path().to_owned()).unwrap();
        assert_eq!(
            nightfall_showfile::serialize_showfile_snapshot_json(&snapshot.snapshot).unwrap(),
            json
        );
    }

    /// Requests capture unsaved state from whichever world is active without modifying desk settings.
    #[test]
    fn queued_requests_follow_the_active_world_after_a_swap() {
        use nightfall_engine::prelude::{PanelLayouts, register_settings_section};
        let (sender, receiver) = mpsc::sync_channel(1);
        for device in ["unsaved first world", "replacement world"] {
            let mut world = bevy_ecs::prelude::World::new();
            nightfall_showfile::initialize_showfile_resources(&mut world);
            register_settings_section(&mut world, PanelLayouts::SECTION);
            world.resource_mut::<PanelLayouts>().default_layout_id = Some(device.to_string());
            let before = serde_json::to_value(world.resource::<PanelLayouts>()).unwrap();
            let (reply, mut response) = tokio::sync::oneshot::channel();
            sender.try_send(reply).unwrap();
            respond_to_requests(&receiver, &mut world);
            let snapshot = response.try_recv().unwrap().unwrap();
            assert_eq!(
                snapshot.snapshot.settings["panelLayouts"]["default_layout_id"],
                device
            );
            assert_eq!(snapshot.source, "current engine state");
            assert_eq!(
                serde_json::to_value(world.resource::<PanelLayouts>()).unwrap(),
                before
            );
        }
    }
}

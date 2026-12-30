// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Save under another name without writing through the destination or mounting a partial draft.

use std::{
    collections::VecDeque,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
};

use super::*;

/// Identify the folder and changes to its saves, draft and assets without reading media bytes.
fn fingerprint(folder: &Path) -> io::Result<u64> {
    /// Include names and file metadata in a stable order. Never descend through a link.
    fn visit(path: &Path, hash: &mut DefaultHasher) -> io::Result<()> {
        let metadata = path.symlink_metadata()?;
        metadata.file_type().hash(hash);
        metadata.len().hash(hash);
        metadata.modified()?.hash(hash);
        metadata.created().ok().hash(hash);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            metadata.ino().hash(hash);
        }
        if metadata.is_dir() {
            let mut names = fs::read_dir(path)?
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<io::Result<Vec<_>>>()?;
            names.sort();
            for name in names {
                name.hash(hash);
                visit(&path.join(name), hash)?;
            }
        }
        Ok(())
    }

    if !folder.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("The destination is not a show folder"));
    }
    let mut hash = DefaultHasher::new();
    visit(folder, &mut hash)?;
    Ok(hash.finish())
}

/// The name on disk, including its case, and what was there when the operator was asked.
#[derive(PartialEq, Eq)]
pub(super) struct Destination {
    name: String,
    previous: Option<u64>,
}

impl Destination {
    /// Include draft-only and damaged shows even if discovery cannot list them.
    fn inspect(root: &Path, name: &str) -> Result<Self, String> {
        let Some(existing) = existing_showfile_name(root, Some(name))? else {
            return Ok(Self {
                name: name.to_owned(),
                previous: None,
            });
        };
        let path = root.join(showfile_folder_name(Some(&existing))?);
        let stamp = fingerprint(&path)
            .map_err(|error| format!("Cannot check the show \"{existing}\": {error}"))?;
        Ok(Self {
            name: existing,
            previous: Some(stamp),
        })
    }

    /// Recheck after staging, move the old show to Trash, then install one complete folder.
    /// Restore only into a free name if publication fails.
    fn publish(&self, root: &Path, staged: &Path) -> Result<(), String> {
        let name = Some(self.name.as_str());
        let destination = root.join(showfile_folder_name(name)?);
        let _writer = if self.previous.is_some() {
            nightfall_showfile_storage::ShowStorageWriter::lock_for_move(&destination)
                .map_err(|error| format!("Cannot lock the show for replacement: {error}"))?
        } else {
            None
        };
        if Self::inspect(root, &self.name)? != *self {
            return Err(CHANGED.into());
        }
        let entry = self
            .previous
            .map(|_| trash_showfile_in_root(root, name, trash::now_ms()))
            .transpose()?;
        let install = validate_new_showfile_name_in_root(root, name).and_then(|()| {
            fs::rename(staged, &destination)
                .map_err(|error| format!("Cannot install the new show: {error}"))
        });
        if let Err(error) = install {
            if let Some(id) = entry
                && let Err(rollback) = restore_trashed_showfile_in_root(root, &id, None)
            {
                return Err(format!(
                    "{error}. The previous show remains in Recently deleted. Cannot restore it: {rollback}"
                ));
            }
            return Err(error);
        }
        Ok(())
    }
}

const CHANGED: &str = "The show changed. Save again to confirm the replacement.";

/// One approval belongs to the requesting client and the mounted source in this world.
struct Approval {
    token: String,
    client: ReplyTarget,
    source: PathBuf,
    destination: Destination,
}

/// Bounded, world-local approvals. A canceled or disconnected client need not send a command.
#[derive(Default)]
pub struct OverwriteApprovals(VecDeque<Approval>);

impl OverwriteApprovals {
    /// Reject the first request with the name to display. Consume the exact retry only once.
    fn authorize(
        &mut self,
        event: &CommandEnvelope<ShowfileCommand>,
        source: PathBuf,
        destination: Destination,
    ) -> Result<Destination, CommandError> {
        if let ShowfileCommand::OverwriteShowfile { approval, name } = &event.command {
            let pending = self
                .0
                .iter()
                .position(|item| item.token == *approval && item.client == event.reply_target)
                .and_then(|index| self.0.remove(index));
            if pending.is_some_and(|item| {
                item.source == source
                    && item.destination == destination
                    && *name == destination.name
            }) {
                return Ok(destination);
            }
            return Err(save_error(CHANGED));
        }
        if destination.previous.is_none()
            || matches!(event.command, ShowfileCommand::ForceSaveNamedShowfile(_))
        {
            return Ok(destination);
        }
        let token = uuid::Uuid::new_v4().to_string();
        let error = CommandError::new(
            "showfile.overwrite_confirmation_required",
            format!(
                "Confirm before replacing the show \"{}\".",
                destination.name
            ),
        )
        .with_details(serde_json::json!({"name":destination.name, "approval":token}));
        if self.0.len() == 32 {
            self.0.pop_front();
        }
        self.0.push_back(Approval {
            token,
            client: event.reply_target.clone(),
            source,
            destination,
        });
        Err(error)
    }
}

/// Present file and stale-approval errors through the same channel as ordinary save errors.
fn save_error(message: impl Into<String>) -> CommandError {
    CommandError::new("showfile.command_failed", message)
}

/// Keep ordinary saves on the background writer. Check a new name before copying any files.
pub(super) fn destination(
    current: &CurrentShowfile,
    event: &CommandEnvelope<ShowfileCommand>,
    approvals: &mut OverwriteApprovals,
) -> Result<Option<Destination>, CommandError> {
    let requested =
        commands::effective_save_showfile_name(&event.command, current).map_err(save_error)?;
    let name = showfile_name_stem(requested.as_deref()).map_err(save_error)?;
    if name.to_lowercase()
        == current
            .name()
            .unwrap_or(DEFAULT_SHOWFILE_NAME)
            .to_lowercase()
    {
        if matches!(event.command, ShowfileCommand::OverwriteShowfile { .. }) {
            return Err(save_error(CHANGED));
        }
        return Ok(None);
    }
    let root = showfile_library_root_path().map_err(save_error)?;
    let destination = Destination::inspect(&root, &name).map_err(save_error)?;
    let source = show_data_dir_path().map_err(save_error)?;
    approvals.authorize(event, source, destination).map(Some)
}

/// Finish the revision and its shared media before moving either show. Change the mount and
/// refresh fixture files only once the new folder is in place.
pub(super) fn run(
    destination: Destination,
    job: save::ShowSaveJob,
    approvals: &mut OverwriteApprovals,
    commands: &mut Commands,
) -> Result<(Option<String>, save::ShowSaveOutcome), String> {
    let root = showfile_library_root_path()?;
    let name = current_showfile_name(Some(&destination.name))?;
    let draft = library_showfile_draft_dir_path(name.as_deref())?;
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let staged = tempfile::Builder::new()
        .prefix(".save-")
        .tempdir_in(&root)
        .map_err(|error| format!("Cannot prepare the new show: {error}"))?;
    let mut saved = job.stage(staged.path())?;
    let removed =
        assets::share_saved_assets(&saved.draft_dir, std::mem::take(&mut saved.stored_assets))
            .map_err(|error| format!("Cannot prepare the draft assets: {error}"))?;
    destination.publish(&root, staged.path())?;
    approvals.0.clear();
    select_library_show_storage();
    nightfall::set_active_show_data_dir(&draft);
    saved.draft_dir = draft;
    background::refresh_fixture_files(commands, &removed);
    Ok((name, saved))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A linked show name cannot authorize moving the folder it points at.
    #[cfg(unix)]
    #[test]
    fn linked_destination_is_not_replaceable() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("Tour.nightfall-show"))
            .unwrap();
        assert!(Destination::inspect(root.path(), "Tour").is_err());
    }

    /// A concurrent writer owns the old folder until it finishes its save.
    #[test]
    fn publication_never_moves_a_busy_show() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let show = root.join("Tour.nightfall-show");
        let _writer = nightfall_showfile_storage::ShowStorageWriter::open(&show).unwrap();
        let target = Destination::inspect(root, "Tour").unwrap();
        let stage = tempfile::tempdir_in(root).unwrap();
        assert!(
            target
                .publish(root, stage.path())
                .unwrap_err()
                .contains("lock")
        );
        assert!(show.join("revisions").is_dir());
        assert!(!root.join("trash").exists());
    }

    /// If the final rename fails after trashing, put the previous folder back intact.
    #[test]
    fn failed_publication_rolls_back_the_move_to_trash() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let show = root.join("Tour.nightfall-show");
        fs::create_dir_all(show.join("draft")).unwrap();
        fs::write(show.join("draft/audio"), b"original").unwrap();
        let target = Destination::inspect(root, "Tour").unwrap();
        let error = target.publish(root, &root.join("missing")).unwrap_err();
        assert!(error.contains("Cannot install"), "{error}");
        assert_eq!(fs::read(show.join("draft/audio")).unwrap(), b"original");
        assert_eq!(fs::read_dir(root.join("trash")).unwrap().count(), 0);
    }

    /// A name reserved by another save during staging must stay with the other save.
    #[test]
    fn publication_rechecks_free_and_occupied_names_after_staging() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let stage = tempfile::tempdir_in(root).unwrap();
        let free = Destination::inspect(root, "tour").unwrap();
        let show = root.join("Tour.nightfall-show");
        fs::create_dir(&show).unwrap();
        let taken = Destination::inspect(root, "Tour").unwrap();
        fs::write(show.join("recording"), b"new").unwrap();
        for target in [free, taken] {
            assert_eq!(target.publish(root, stage.path()).unwrap_err(), CHANGED);
            assert!(!root.join("trash").exists());
            assert_eq!(fs::read(show.join("recording")).unwrap(), b"new");
        }
    }
}

// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Desk storage survives show changes and can be repaired before any show opens.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use serde::Serialize;

static ENVIRONMENT: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Host paths shown to the operator even when listing the library fails.
#[derive(Serialize)]
pub(super) struct FolderSettings {
    path: Option<PathBuf>,
    overridden: bool,
    error: Option<String>,
}

/// Keep this preference outside the show and its revision history.
fn preference_path() -> Result<PathBuf, String> {
    nightfall::nightfall_data_dir()
        .map(|root| root.join("showfile-folder.json"))
        .ok_or_else(|| "Cannot locate the Nightfall data folder.".into())
}

/// Only the platform default can be created automatically. A missing mount must stay missing.
fn create_default() -> Result<PathBuf, String> {
    let path = nightfall::default_showfile_library()?;
    if let Err(error) = fs::create_dir(&path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(format!("Cannot create {}. {error}", path.display()));
    }
    Ok(path)
}

/// A broken preference needs attention. Falling back could put new shows on the wrong drive.
fn resolve(
    environment: Option<PathBuf>,
    preference: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<PathBuf, String> {
    if let Some(path) = environment {
        return Ok(path);
    }
    let file = preference()?;
    match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("Cannot read {}. {error}", file.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => create_default(),
        Err(error) => Err(format!("Cannot read {}. {error}", file.display())),
    }
}

/// Check that the engine can list shows and stage a write without touching any show.
pub(super) fn check(path: &Path) -> Result<(), String> {
    nightfall::check_showfile_library(path)?;
    tempfile::tempfile_in(path)
        .map(drop)
        .map_err(|error| format!("Cannot use showfile folder {}. {error}", path.display()))
}

/// Configure storage once per engine process before conversion or startup commands.
pub(crate) fn initialize(environment: Option<PathBuf>) {
    let path = resolve(
        ENVIRONMENT.get_or_init(|| environment).clone(),
        preference_path,
    );
    nightfall::set_showfile_library(path);
    if let Some(error) = settings().error {
        tracing::error!(
            "{error} Show library unavailable. Check Desk Settings or NIGHTFALL_SHOWFILES_DIR."
        );
    }
}

/// Report the selection independently of the show listing so errors remain repairable.
pub(super) fn settings() -> FolderSettings {
    let path = nightfall::selected_showfile_library().unwrap_or_else(nightfall::showfile_library);
    let error = path.clone().and_then(|path| check(&path)).err();
    FolderSettings {
        path: path.ok(),
        overridden: ENVIRONMENT.get().is_some_and(Option::is_some),
        error,
    }
}

/// Replace the preference atomically before publishing the new library to readers.
fn save(file: &Path, folder: &str) -> Result<PathBuf, String> {
    if folder.is_empty() {
        let path = create_default()?;
        check(&path)?;
        match fs::remove_file(file) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(format!("Cannot reset {}. {error}", file.display())),
        }
        return Ok(path);
    }
    let path = PathBuf::from(folder);
    check(&path)?;
    let write = || -> io::Result<()> {
        let parent = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&serde_json::to_vec(&path)?)?;
        temp.persist(file)?;
        Ok(())
    };
    write().map_err(|error| format!("Cannot save {}. {error}", file.display()))?;
    Ok(path)
}

/// Serialize folder changes with show commands, including requests from other clients.
pub(super) fn change(folder: &str, idle: bool) -> Result<(), String> {
    if ENVIRONMENT.get().is_some_and(Option::is_some) {
        return Err(
            "Change NIGHTFALL_SHOWFILES_DIR on the engine host and restart Nightfall.".into(),
        );
    }
    if !idle {
        return Err("Close the current show before changing the showfile folder.".into());
    }
    let path = save(&preference_path()?, folder)?;
    nightfall::set_showfile_library(Ok(path));
    nightfall::clear_active_show_data_dir();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rejected choice leaves both the saved preference and the shows in place.
    #[test]
    fn folder_priority_and_failed_change() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("preference");
        let shows = root.path().join("tour");
        fs::create_dir(&shows).unwrap();
        let show = shows.join("Tour.nightfall-show");
        fs::create_dir(&show).unwrap();
        save(&file, shows.to_str().unwrap()).unwrap();
        let missing = root.path().join("missing");
        assert!(save(&file, missing.to_str().unwrap()).is_err());
        assert!(!missing.exists());
        assert_eq!(resolve(None, || Ok(file.clone())).unwrap(), shows);
        assert_eq!(
            resolve(Some(missing.clone()), || Ok(file)).unwrap(),
            missing
        );
        assert!(show.exists());
        assert!(change("ignored", false).unwrap_err().contains("Close"));
    }

    /// Malformed preferences must not silently select Documents, even on first start.
    #[test]
    fn unreadable_preference_keeps_the_library_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("showfile-folder.json");
        fs::write(&file, b"{").unwrap();
        let error = resolve(None, || Ok(file)).unwrap_err();
        assert!(error.contains("showfile-folder.json"));
        assert!(check(Path::new("relative")).is_err());
    }
}

// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

// SPDX-License-Identifier: MPL-2.0
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
};

use nightfall_showfile_history::{Assets, History};

fn audio(id: &str) -> Assets {
    [("timeline-audio/music.wav".into(), id.into())].into()
}

#[test]
fn cue_edits_preserve_one_media_object_and_reopen() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let show = dir.path().join("Tour.nightfall-show");
    let mut history = History::create(&show)?;
    let size = 16 * 1024 * 1024;
    let id = history.import(io::repeat(42).take(size))?;
    let path = show.join("assets").join(&id);
    let before = fs::metadata(&path)?;
    for n in 1..=10 {
        history.stage(&[n], 32, "current", audio(&id))?;
        history.save(0)?;
    }
    drop(history);
    let history = History::open(&show)?;
    assert_eq!(history.saved().len(), 10);
    assert_eq!(fs::read_dir(show.join("assets"))?.count(), 1);
    assert_eq!(before.len(), size);
    assert_eq!(before.modified()?, fs::metadata(path)?.modified()?);
    assert_eq!(history.load(&history.saved()[9])?.1, [10]);
    Ok(())
}

#[test]
fn old_audio_survives_retention_drafts_undo_and_independent_export() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut h = History::create(&dir.path().join("show"))?;
    let a = h.import(&b"first"[..])?;
    let old = h.stage(b"unreadable old schema", 1, "ancient", audio(&a))?;
    h.save(1)?;
    let b = h.import(&b"second"[..])?;
    h.stage(b"two", 32, "current", audio(&b))?;
    h.save(1)?;
    h.collect(Default::default())?;
    let out = dir.path().join("export");
    h.export(&old, &out)?;
    h.stage(b"three", 32, "current", audio(&b))?;
    h.save(1)?;
    assert_eq!(h.saved().len(), 2);
    h.stage(b"draft", 32, "current", audio(&a))?;
    h.collect(Default::default())?;
    assert!(h.asset(&a).is_ok());
    h.stage(b"edited", 32, "current", audio(&b))?;
    h.collect(BTreeSet::from([a.clone()]))?;
    assert!(h.asset(&a).is_ok());
    h.collect(Default::default())?;
    assert!(h.asset(&a).is_err());
    let copy = History::open(&out)?;
    assert_eq!(copy.saved(), &[old.clone()]);
    assert_eq!(copy.load(&old)?.1, b"unreadable old schema");
    assert!(copy.asset(&b).is_err());
    Ok(())
}

#[test]
fn corrupt_manifest_blocks_all_cleanup_and_invalid_draft_keeps_previous_head() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    let mut h = History::create(&root)?;
    let saved = h.stage(b"old", 17, "older", Assets::new())?;
    h.save(1)?;
    let draft = h.stage(b"draft", 32, "current", Assets::new())?;
    let unused = h.import(&b"pending"[..])?;
    assert!(h.stage(b"x", 32, "current", audio("../escape")).is_err());
    assert_eq!(h.draft(), Some(draft.as_str()));
    fs::write(root.join("revisions").join(&saved), b"{}")?;
    assert!(h.collect(Default::default()).is_err());
    assert!(h.asset(&unused).is_ok());
    assert!(h.load(&saved).is_err());
    assert_eq!(h.load(&draft)?.1, b"draft");
    Ok(())
}

#[test]
fn incompatible_index_is_never_reinitialized() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("show");
    drop(History::create(&root)?);
    let index = root.join("history.json");
    let future = r#"{"container_version":2,"sequence":1,"saved":[],"draft":null}"#;
    fs::write(&index, future)?;
    assert!(History::open(&root).is_err());
    assert!(History::create(&root).is_err());
    assert_eq!(fs::read_to_string(index)?, future);
    Ok(())
}

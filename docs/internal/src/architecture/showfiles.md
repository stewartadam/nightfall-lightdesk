# Showfiles and loading a show

{{#include ../includes/human-review-disclaimer.md}}

A showfile is a folder that holds one saved show: a versioned JSON snapshot of the rig, the programming, and the controls, plus the files the show refers to, such as timeline audio. The engine never edits a saved showfile while you work. It works on a draft copy, saves that draft in the background, and adds a revision to the saved show only when you save. Loading a show doesn't change the running world either. The native host builds a complete new engine world from the showfile and swaps it in, while clients and IO services stay connected. Knowing these paths tells you what you must change when a domain gains data that should survive a restart, and what a contributor can and can't rely on during a show load.

This page uses the [running example](../README.md#a-running-example) and builds on [how the pieces fit together](system-overview.md). It uses two engine terms:

- The **world** is the Bevy container that holds all of the engine's show state. One world runs at a time.
- A **domain** is one area of the show, such as fixtures and patch, or cues and sequences, together with the plugins that own its state.

## What a showfile stores

A showfile stores what you programmed and how the desk is set up. Its JSON snapshot groups objects the way the [concept map](../concepts/concept-map.md) does:

| Group | Contents |
|-------|----------|
| Rig | Fixtures with their profiles embedded, DMX routes, scene objects, and color paths. |
| Programming | Cues, sequences, groups, masters, blueprints, FX, flows, timecodes, timelines, and macros. |
| Controls | Clips, faders, boards, MIDI devices, MIDI and OSC mappings, variables, and parked parameters. |
| Settings | Settings sections, each owned by one crate, such as IO, programming, audio, UI, and showfile backups. Also show tempo (BPM, beats per bar, and launch quantize mode) and version metadata. |

The files beside the snapshot hold what doesn't fit in JSON. Each save has a manifest that records its version, its time, and the files it uses, so the show list loads without reading any snapshot. Timeline audio, 3D object bundles, and images on board buttons are copied into the folder. A save also copies in the fixture profiles and FX modules that the show uses from the shared libraries. [The show folder on disk](#the-show-folder-on-disk) lists the exact paths.

A showfile stores definitions, never live state. These things are not saved:

- Running playbacks, their positions, fades in progress, and clip launches armed for the next beat or bar. After a load, no clip is running, even if `First playback` was in `Red` when you saved.
- The programmer. The 50% intensity you held on `Par 1` is gone after a load.
- Undo history.
- Fader levels and pickup state. A fader saves its assignment and button mode only.

The snapshot is flat JSON: one top-level key per kind of object, such as `fixtures`, `routes`, `cues`, `sequences`, `clips`, `faders`, and `settings`, and a `metadata` object. Every field name is snake_case, except inside a saved panel layout, which holds the panel library's own format. The `settings` object holds one entry per settings section, keyed by the section name, such as `io` or `showfile`. The metadata records the Nightfall version that wrote the file, the schema version (`showfile_version`), and the save time.

### The show folder on disk

Every local show has a UUID. Its root manifest holds the ID, the display name and the format version. The library records which ID to use when you save without a name. The following tree shows a show and the folders the engine keeps beside it in the data directory:

```plaintext
<data-dir>/
  shows/
    library.json                            format version and default show ID
    <uuid>.nightfall-show/                  one show
      manifest.json                         display name, ID and format version
      draft/                                working draft
        showfile.json.gz                    gzip-compressed snapshot
        manifest.json                       the draft's hash, the save it is based on, and its files in assets/
      revisions/<UTC time>-<hash>/          one save, such as 20261224T100947Z-24f06e24
        showfile.json.gz                    gzip-compressed snapshot
        manifest.json                       the files the save uses, its version, and its time
      assets/<kind>/<SHA-256>.<ext>         a file that the draft or a save uses
      .writer                               lock held while files or saves change
    trash/<entry>/                          deleted shows, kept for 7 days
  failover/
    <uuid>.nightfall-show/                  a failover pair's show
      manifest.json                         source identity and display name
      mirror/                               the primary's show as last received
      draft/                                working draft once this computer runs the show
  fixtures/  objects/  fx-modules/          installed libraries shared by all shows
```

When the engine first opens a library it writes each show's identity before moving the folder. It finishes by writing `library.json`. This lets the next startup finish an interrupted move and preserves old names that look like UUIDs. Each trash entry has its own scope. Restoring a deleted show keeps its ID even if you give it a new name.

The engine checks all IDs before repairing a folder name. If two folders claim one ID, or another folder occupies the intended location, both stay in place. The engine refuses to open an ambiguous show. When names match but IDs differ, the list supplies labels with enough digits of each ID to tell them apart. Exported names omit those digits.

The picker sends the UUID when you select a draft, an earlier save or the latest save. The browser stores the ID from the engine's confirmation. If the show no longer exists, startup shows the picker even if another show has the same name. Save As creates a separate show with a new ID.

For two shows with the same name, use Rename to give one a free name. For two folders with the same ID, choose Import as copy beside the copied folder. This gives that folder a new ID and name. The original keeps its identity. Neither operation changes the saved revisions.

A backup compares both the primary's show ID and the live fingerprint. A name change updates the mirror's label without a new transfer. When either the identity or the contents change, the backup requests a live archive for the expected ID and verifies the ID returned with the capture. Save As gives the backup its own local show and leaves the mirror in place.

A show folder holds everything that belongs to the show: its saves, the files they use, and the working draft. A new show gets its folder when it is created, with a draft and no saves yet.

Each save is one folder under `revisions/`. Its manifest lists every file the save uses by the name the show refers to it, such as `timeline-audio/<timeline-uid>/track.wav`, together with the stored file under `assets/` and its SHA-256 hash. A stored file is named after its full hash and keeps its extension, such as `audio/<SHA-256>.wav`. Two files with the same contents share one stored file whatever the show calls them, and two different files never get the same name. To find a file by hand, look up its name in the manifest. Stored files are grouped in one folder per kind of file: `audio/`, `images/`, `objects/`, `fixtures/`, and `fx-modules/`. The folder says what a file is, and the name in the manifest says what the show uses it for, so a stored image can later serve more than board buttons. Every save and draft that uses the same audio track or 3D object shares one stored copy, so saving a small edit writes only a new snapshot. Timeline audio, board images, 3D object bundles, packaged fixture profiles, and packaged FX modules are all stored this way.

### Reading and changing a show's files

Code never builds a path to a show's file. It asks `ShowAssets`, in the `nightfall-show-assets` crate, for the file by the name the show uses. `ShowAssets` can add, read, list, and remove files, so no other feature needs to know about `assets/`, checksums, or the lock. The `nightfall-showfile-storage` crate below it defines how a show folder is laid out on disk.

- **New files go straight into `assets/`.** An uploaded audio file, an imported object, or a copied fixture profile is stored under its final name right away, and the `assets` entry of the draft's `manifest.json` maps the show's name for it to the stored file. A save doesn't move or copy any files.
- **Changes wait for a running save.** Every change to `assets/` holds the show's `.writer` lock, and so does a save. A file that you add during a save waits until the save ends, and isn't part of it. A save therefore never deletes a file that was just added. A change that can't get the lock within 10 seconds fails with an error.
- **Look a file up each time you open it.** A name can get other contents, and saving under a new name moves the show to another folder. Keep the name, not the path. The fixture library does this for the show's own profiles. It keeps the path of profiles from the shared library.
- **Files nobody uses are removed by the next save.** Discarding a draft can leave files in `assets/` that no save uses. The show's next save deletes them.

The mounted show can also look up a file by its SHA-256 hash. `MountedAssets` builds both lookups together under the writer lock. Only names supplied by the active show appear in this index. Two names can share a hash and still have different cleanup rules. Rebuild the index when references or loose files change. If the manifest can't be read, the mount stops serving files until a refresh succeeds.

An upload can wait in a temporary file until a feature gives it a name. Dropping the pending upload deletes the file. Only the mount that staged it can attach it, even if the same draft opens again. A feature adds the name to the approved set once the show refers to it.

A file that you put into the draft folder by hand is found under its path in the folder, and wins over a stored file with that name. The next save stores it, unless its name has a colon or a backslash, which Windows can't hold. The save then leaves the file out and tells the user. An exported show has no `assets/` folder and holds its files under their own names, and `ShowAssets` reads those the same way.

### What the format guarantees

The show folder is a data format that later builds keep reading, so these rules hold for every build:

1. A reader takes the path of a stored file from the manifest. Only the code that stores a new file chooses its folder, and nothing works out a path from a file's name or kind.
2. A stored path is a file name, or one folder and a file name. Cleanup of unused files walks exactly that depth.
3. A folder under `assets/` says what kind of file it holds. The name in the manifest says what the show uses the file for.
4. A new kind of file gets a new folder. An existing folder is never renamed or reused for another kind. Earlier saves keep pointing at the folders they were written with.
5. Stored files and manifests never change after they are written.

A manifest records its `container_version`. A reader ignores manifest fields that it doesn't know, so a later build can add an optional field without a new version. Because manifests never change, an older build can't drop such a field from a save. A change that an older build would misread raises the version instead. A build that meets a higher version reports that a newer Nightfall saved the show and names that version. It doesn't call the save damaged, and it deletes nothing from the show while such a save exists.

A draft has a `manifest.json` with the same field names as a save's. It has no `sequence` and no `snapshot_sha256`, because a draft is rewritten in place. It records the size and modification time of its show data instead, so a reader can tell whether the manifest still describes that file without reading it.

A manifest's `based_on` entry names the save it was made from. A draft's entry also holds the hash of the state it started from, which tells whether the draft has changes. Saves are listed in the order they were made, which isn't the order they were built on each other: a save made after you open an earlier save is based on that save, not on the newest.

There is no index of saves. The engine lists the folders under `revisions/` and orders them by the `sequence` number in their manifests. Folder names sort in the order of their save times, which helps when you look at a show by hand. A save is written into a temporary folder, synced to disk, read back and checked, and only then renamed into `revisions/`. An interrupted save therefore leaves either no new folder or a complete one. Files under `revisions/` and `assets/` never change once they are written.

The engine skips a folder under `revisions/` that has no manifest, so you can delete a save's folder by hand. If the newest save is gone, the show opens at the one before it.

A folder with a snapshot and no `revisions/` folder is a plain show folder: the snapshot and its files under their own names. Exports have this layout, and so does the failover mirror. The engine opens a plain folder from any path, and the first save under a name creates that name's show folder.

### Copies of library files

Fixture profiles and FX modules come from libraries that all shows share. A save copies each one that the show uses into the show, unless the show already holds it. A fixture profile is copied as `fixtures/<file name>-<revision>.gdtf`, and an FX module keeps its file name under `fx-modules/`. The engine reads a show's own copy before the library, so installing, changing or deleting a library file doesn't change a saved show. Deleting a profile in the Fixture Library removes the installed file and leaves the open show's copy, which stays listed as the show's. [ADR 9](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/adr/0009-shows-keep-their-own-copies-of-library-files.md) records the reasons.

The engine thread copies the library files into the show when it captures the snapshot, before the write starts. A library file that you replace or delete during the write therefore doesn't change the save. Only a file that the show doesn't hold yet is copied, so most saves copy nothing. A file that is missing from the library is skipped, and the show reports it when it loads.

When the show stops using a copy, the next save leaves it out. The draft keeps it so that undo can bring it back, and opening the show again drops it. Earlier saves keep their copies, and the stored file is deleted with the last save that lists it.

A show can also hold profiles and modules that Nightfall didn't copy from a library, such as profiles from an MVR import and files you placed in the show folder. The show can have the only copy of such a file, so a save never leaves it out. To tell the two apart, the manifests of saves and drafts set `library_copy` on each copy. A file with other contents under the same name counts as yours. Exports don't carry the mark, so every file in an exported show counts as the show's own.

Only the fixture library can tell which profile a fixture uses, and the engine reads a resumed draft before the library does. A resumed draft therefore drops unused modules right away and keeps unused profiles until the show is opened from a save.

### Shows from earlier versions

Earlier versions kept the saved show, its working draft, and one full copy per earlier save in three places at the top of the data directory: `<name>.nightfall-show/`, `drafts/`, and `backups/`. The engine doesn't list or open shows in that layout. It converts them:

- When the web UI starts and the engine reports shows in the earlier layout, the UI asks before anything changes. The prompt gives the number of shows and says that earlier versions can't open converted shows. The operator converts or quits. A conversion that can need more disk space than is free fails before it changes anything, and its message gives both amounts.
- A start that nobody watches, which is a start without a window that runs startup commands, converts without asking.

A conversion copies. The earlier saves become the show's first saves, the saved show becomes its newest save, and the draft becomes the show's draft. The snapshots are stored as they are and are not parsed or migrated. The originals then move into one entry per show under `shows/trash/`, where the show list names them "Tour, before conversion" and keeps them for 7 days. Restoring such an entry converts it again into a show folder and leaves the entry in the trash until it expires.

The converted show is built in a staging folder beside the shows and gets its final name last. A conversion that was interrupted is offered again and finished by the next one. Entries that were already in the earlier layout's `trash/` move to `shows/trash/` unchanged, and restoring one of them converts it the same way.

A conversion copies and hashes every file of every show. The web UI starts it with `POST /api/v1/showfiles/convert` and restores deleted shows with `POST /api/v1/showfiles/deleted/{entry_id}/restore`. Both run on a blocking thread. The ID selects one deletion. Send `{}` for its original name or `{"restore_as":"Tour"}` for another free name. A collision returns 409.

### Show discovery and selection

Use `GET /api/v1/showfiles` to list IDs, labels and names. `GET /api/v1/showfiles/{id}` reads the stored name for a UUID. A missing ID never selects another show with the same name. `POST /api/v1/showfiles/availability` accepts `{"name":"Tour"}` and returns `available` and a reason if that name is taken. The engine checks again on publication. Read recoverable draft metadata at `GET /api/v1/showfiles/{id}/revisions/draft`. A missing draft returns `{"draft":null}`. The draft never counts as the latest save.

A computer that follows a primary as its failover backup stores the primary's show under `failover/`, so it never adds to or overwrites its own showfiles. Its draft, autosaves, and saves stay there while it runs that show, including after a takeover. Saving under a new name makes it one of the computer's own showfiles again. The show list, trash, imports, and saves always use the computer's own showfiles. [ADR 4](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/adr/0004-failover-primary-and-backup.md) records the failover design.

The engine writes the snapshot gzip-compressed. It also reads a plain `showfile.json`, which is what a zip export contains, and prefers the compressed file when both exist. A snapshot can be at most 1 GiB uncompressed.

Files that a show refers to live inside its folder, and the snapshot refers to them by relative path. A timeline stores the path of its audio file, such as `timeline-audio/<timeline-uid>/<timestamp>-track.wav`. A save lists only the audio files, scene object copies, and board images that its snapshot refers to, plus any other files in the draft. The draft keeps unused ones so that undo can bring them back, until the next load of that draft starts a new undo history and removes them.

The crate that owns an object type says which files an object uses, and which files in a show only that type uses. Saves, imports, and validation ask it, so none of them reads an object's file paths itself. When you add a file to an object, add both answers to the owning crate and include them where a show's used files are collected. Otherwise the file never counts as missing or unused, and an import leaves it behind.

A show can refer to a file that is missing, for example after an import without its assets. The engine still saves the show. [Validating a show before it opens](#validating-a-show-before-it-opens) describes what the operator sees when such a show opens.

### Data directories

The data directory is in the folder that the `directories` crate returns for application data. On macOS and Windows, it has the name of the bundle identifier. The following table lists where it is on each platform:

| Platform | Data directory | Fixture library |
|----------|----------------|-----------------|
| Linux | `$XDG_DATA_HOME/nightfall`, usually `~/.local/share/nightfall` | `~/.local/share/nightfall/fixtures` |
| macOS | `~/Library/Application Support/live.nightfall.lightdesk` | `~/Library/Application Support/live.nightfall.lightdesk/fixtures` |
| Windows | `%APPDATA%\live.nightfall.lightdesk` | `%APPDATA%\live.nightfall.lightdesk\fixtures` |

Set `NIGHTFALL_DATA_DIR` to use another directory, for example to keep test shows away from your own. The application log file is in the data directory too.

Versions up to 0.1.0-beta.2 kept the data in `~/Library/Application Support/com.nightfall.nightfall` on macOS and in `%APPDATA%\nightfall\nightfall\data` on Windows. At startup, before it opens any file, Nightfall renames that folder to the current one. It leaves the folder alone and uses it until the next start when the rename fails or another Nightfall engine keeps running, because an earlier version would go on saving to the old path. When both folders hold data, Nightfall uses the current one and logs a warning about the other. A configured `NIGHTFALL_DATA_DIR` is never moved.

## Versions and migrations

Every showfile records the schema version that wrote it. The engine reads the version first and decides what to do with the rest of the file:

- A file at the current version deserializes straight into the current Rust types.
- A file at an older supported version goes through migrations first. Each migration step rewrites the raw JSON from one version to the next. The engine runs every step from the file's version up to the current one, stamps the current version into the metadata, and only then deserializes the result.
- A file older than the oldest supported version, or newer than the current one, fails with an "unsupported showfile version" error. A file without a valid version fails too, rather than being treated as an old one.

Migrations work on raw JSON rather than on Rust types, because the data they convert often has no Rust type anymore. For example, the step from schema 19 to 20 turns each `controlAssignments` entry into a `controlSlots` entry with the Go button mode, and the type for the old list no longer exists.

Loading migrates in memory. The engine writes the migrated snapshot into the show's working draft right away, but the saved folder keeps the old schema until you save. An older build of Nightfall can't open the show after that save, because it rejects versions newer than its own.

> [!WARNING]
> Change the shape of existing JSON only together with a new schema version and a migration step. A renamed or restructured field that deserializes with a default instead silently drops data from every older showfile.

## Loading: how each domain applies its part

The `showfile` crate turns a parsed snapshot into world state. It doesn't know where the bytes came from: the native host reads files, and the browser demo reads its packaged demo show.

Each domain has a load contributor that applies its slice of the snapshot. The contributors run in a fixed order, so a domain that refers to objects of another domain always finds them. The following diagram shows the dependencies between load domains:

```mermaid
flowchart TB
  accTitle: Load order between showfile domains
  accDescr: Color paths load after fixtures and patch. Clips load after cue structure, FX, and flows. Timecodes and timelines load after scene objects, cue structure, FX, flows, and clips. Desk state, boards, macros, and park have no dependencies.
  fixtures[Fixtures and patch] --> colorpaths[Color paths]
  cues[Cue structure] --> clips[Clips]
  fx[FX] --> clips
  flows[Flows] --> clips
  clips --> timelines[Timecodes and timelines]
  scene[Scene objects] --> timelines
  cues --> timelines
  fx --> timelines
  flows --> timelines
```

Desk state, boards, macros, and park have no dependencies. Park keys parked parameters by fixture UID, so it applies whatever loads first. The crate sorts the domains with a depth-first walk of this graph and fails the load if the graph has a cycle.

Loading then runs in three phases, and each phase visits every domain in that order before the next phase starts:

1. **Import definitions.** Each domain copies its definitions into the world's stores and plain settings. `Par 1`, `First sequence`, `Red`, and `Blue` arrive here.
1. **Resolve links.** This phase is for work that needs another domain's definitions. No domain uses it today.
1. **Materialize runtime.** Domains create the runtime objects that the frame needs, derived from the definitions: fixture parameters, step FX, clip instances such as `First playback`, timecode generators, and timelines.

Keeping object creation in the last phase means every definition is in place before anything starts running against it. Before the phases run, the load also rejects a showfile that holds two different library versions of the same 3D object, and it rewrites group references in selections so they point at groups by a stable identity.

## Snapshots: from world to showfile

Saving runs the same domains in the other direction. Each domain has a save contributor that reads the world and returns its slice, and the crate merges the slices into the flat snapshot. Contributors sort objects by ID, so the same show always serializes to the same JSON. That stability matters, because the engine detects unsaved changes by comparing hashes.

The engine keeps a hash of the clean show: the snapshot as it was last loaded or saved. To check whether the show has changed, it takes a new snapshot, serializes it with the clean snapshot's metadata in place of its own, and compares the hashes. Copying the metadata first keeps the save time and app version from counting as a change. The hash covers a canonical form of the JSON with every object's keys sorted, so a persisted map that iterates in a different order doesn't count as a change either.

## Drafts: the working copy

While a show is open, the engine works in the `draft/` folder inside the show folder, never in its saves. When you load a show, the engine prepares the draft from the chosen save and points the process's active show folder at the draft. The show's files stay where they are, because the draft and the saves [share them](#reading-and-changing-a-shows-files). The saves change only when you save.

The engine saves the draft when the show has changed since the last load or save. The following events trigger a draft save:

- Every 60 seconds.
- When the last client disconnects. Closing one browser tab while another stays open saves nothing.
- When the engine quits through the quit command, a termination signal, or the desktop app closing.
- When a client sends the command to save the draft.
- Before a world swap replaces the show, such as when you open, recover, or create another show.

Drafts and saves are [written in the background](#writing-in-the-background), so the look on stage keeps moving while the storage works.

The engine keeps the result of the latest draft save in `DraftSaveStatus` and publishes it to every client, including clients that connect later. While draft saves fail, the web UI keeps an error toast up and asks for confirmation before the page closes, and the desktop app asks before it quits.

The draft's manifest records the save the draft started from and the hash of that save's contents. When you open the list of shows, a draft counts as recoverable unless it started from the show's newest save and has not changed since. The native backend doesn't open a show by itself at startup. Unless `NIGHTFALL_SAMPLE_DATA` asks for the sample show, it starts with an empty world, and the web UI offers to recover the last show's draft or to open a show. Both choices load the show through a world swap.

> [!WARNING]
> Loading a save of a show replaces that show's draft folder, which discards any unsaved draft of that show. To keep the draft, load the draft instead.

## Saving

An explicit save adds the working draft to the show as its newest save. The following diagram shows the steps:

```mermaid
flowchart TB
  accTitle: Saving a show
  accDescr: The engine snapshots the world and writes it into the working draft. It writes the snapshot and manifest into a temporary folder, reads them back, and renames that folder into the revisions folder. It then removes the saves beyond the number to keep and the files that neither the draft nor a remaining save uses.
  snap[Snapshot the world] --> draft[Write the snapshot into the working draft]
  draft --> stage[Write the snapshot and manifest into a temporary folder]
  stage --> check[Sync, read back, and check]
  check --> publish[Rename the folder into revisions]
  publish --> clean[Remove old saves and files that no save uses]
```

Save As works the same way with a new name. The engine first copies the current draft and its files into the new name's show folder and points the active show folder at it. The fixture library follows without reading its profiles again.

The number of earlier saves to keep is the `backup_retention` field of the show's `showfile` settings section, 20 by default, and 0 keeps all of them. You can load an earlier save: the engine loads it into the show's working draft and adds nothing to the saves until you save.

Old saves and unused files are deleted only after the new save has been read back from disk. While a save's manifest can't be read, the engine deletes no files, because it can't tell which files that save uses.

Only one writer can change a show's saves and files at a time, which a lock on the show's `.writer` file ensures. Others wait for it. Reading needs no lock.

To recover files from a show without starting Nightfall, run the `recover` example of the `nightfall-showfile-storage` crate.

Deleting a show moves its whole folder into one entry under `trash/`. You can restore it from the show list for 7 days. When another show has taken its name, the UI asks first and offers to restore it under the next free name, such as "Tour (2)". The engine purges older entries the next time it lists deleted shows. You can't delete the show that is open.

### Writing in the background

The engine thread only copies the show's state into a snapshot, and the library files that the show doesn't hold yet into the show. A thread named `showfile-write` hashes, compresses, and writes it. In the first frame after the write ends, the engine records the result: the new clean baseline, `DraftSaveStatus`, and the answer to the save command.

Edits that you make during a save aren't part of it, and still count as unsaved changes afterwards. The same goes for the show's files: one that you add, replace, or delete during a save changes when the save ends, and the next save records the change.

Only one write runs at a time. An autosave that comes due during a write is skipped, because that write just captured the show. Some work has to wait for a running write:

| Work | How it waits |
|------|--------------|
| Another save, an import, or discarding or deleting a show | The engine thread waits, so the look holds still until the write ends. |
| Uploading a file to the show | The upload finishes after the write. Frames keep running. |
| Another change to the show's files, such as installing fixture types from a rig file or deleting a show's profile | The engine thread waits. |
| Opening or creating a show | Frames keep running, and the world swap starts after the write is recorded. |
| Quitting | The engine finishes the write, saves the draft, and then exits. |

Saving under a new name doesn't run in the background, because it moves the active show folder that audio, 3D objects, and FX modules load from. The look holds still while it runs.

While the engine thread waits, DMX output continues with the latest frames.

## Validating a show before it opens

Listing shows never reads their data. Before sending a load command, the web UI calls `POST /api/v1/showfiles/{id}/validate`. Send `{}` for the latest save, `{"revision":"…"}` for one save or `{"draft":true}` for the working draft. Selecting both returns 422. Validation runs on a blocking thread while the open show keeps running. The response streams one JSON value per line with progress followed by a result or failure. The UI shows progress once validation has taken a moment.

The browser and the backup both request a ZIP from `POST /api/v1/showfiles/current/export`. The backup sends `expected_id` and requests all references. The host returns 409 if it captured a different show. The backup accepts only a live capture with a matching `x-showfile-id` header.

The validation compares the chosen save's snapshot and every file the save uses with the hashes in its manifest. For a draft, it validates the files the draft maps to `assets/`. It reports four kinds of findings, and the UI asks the operator what to do about each:

- **Damaged save.** The snapshot is missing or has changed. The message says which show and save are damaged and when the save before it was made, and offers a return to the show that is open, the save before it, the draft if there is one, or another choice. The earlier save is validated when the operator picks it.
- **Save from a newer version.** The manifest's schema version or its container version is newer than this build's. The message names the version that wrote it and offers the same choices.
- **Latest save that can't be read.** A save whose manifest is unreadable is left out of the show's saves, so the save before it would open as if it were the latest. The validation reports it as a damaged latest save instead, with its save time taken from its folder name, and the newest save that can be read is offered and listed as an earlier save.
- **Missing or changed files.** The message lists the files. The operator can open the show anyway and replace them.

While a long validation runs, the operator can cancel it or open the show without it. The engine stops reading when the web UI ends the request.

A validation never changes or repairs anything. A load that doesn't go through the web UI, such as a startup command, skips it. Opening then logs the files that are missing and still opens the show.

## World swaps: loading without disconnecting

A native host loads a show, or creates a new one, by building a fresh world and swapping it in. It never clears the running world and refills it. Building fresh means a load can't leave stale state behind from the previous show, and the running show keeps going until the new one is complete.

Three pieces work together:

- The **world factory** builds a complete engine world from a bootstrap source: an empty show, the sample show, or a showfile. Every world it builds shares the same process-scoped services.
- The **swap orchestrator** owns the active world, stages a new one, and replaces the active world with it.
- The **session loop** runs the active world's frames on the engine thread and handles swap requests between frames.

### What happens during a swap

The following diagram shows a load of a named show from one client:

```mermaid
sequenceDiagram
  accTitle: Loading a show through a world swap
  accDescr: The web UI sends a load command. The outgoing world queues a swap request. After the frame, the session loop saves the outgoing world's draft, pauses the outgoing world, and stages a new world from the showfile. If staging succeeds, the loop completes the command, swaps the worlds, and the new world sends WorldReplaced. The UI then resyncs. If staging fails, the loop resumes the outgoing world and fails the command.
  participant UI as Web UI
  participant Old as Outgoing world
  participant Session as Session loop
  participant New as Staged world
  UI->>Old: LoadNamedShowfile
  Old->>Session: Queue a swap request
  Session->>Old: Save the draft if the show changed
  Session->>Old: Pause commands and output
  Session->>New: Build world and apply the showfile
  alt Staging succeeds
    Session->>Old: Complete the load command
    Old-->>UI: CommandResult succeeded
    Session->>New: Swap in and resume
    New-->>UI: WorldReplaced
    UI->>New: ResyncState
    New-->>UI: Full state, then ResyncComplete
  else Staging fails
    Session->>Old: Resume and restore its app state
    Old-->>UI: CommandResult failed
  end
```

The swap runs in these steps:

1. The showfile command handler doesn't load anything itself. It queues a swap request with the command's ID, the show name, and the folder to read, and the frame finishes normally.
1. After the frame, the session loop takes the queued requests. Before it handles any of them, it saves the outgoing show's draft once if the show has changed. A failed save doesn't stop the switch, so a broken draft folder never traps the operator in the current show.
1. The session loop handles the requests one at a time, in the order they arrived.
1. The orchestrator sets the outgoing world's app state to show loading and pauses its command processing and output. For the system sets this affects, see [the frame loop](../engine/frame-loop.md).
1. The world factory builds the new world. For a showfile, it parses and migrates the snapshot, prepares the show's draft folder, points the fixture library at the show folder's packaged profiles, applies the snapshot, and records the clean hash. The new world stays paused.
1. If staging succeeded, the loop completes the load command in the outgoing world and sends its result to clients straight away, because the outgoing world won't run another frame to send it.
1. The orchestrator swaps the worlds, resumes the new one, and drops the outgoing world.
1. The new world sends `WorldReplaced` to every client and queues a notice that the current showfile changed.

Staging runs on the engine thread between two frames, so the outgoing world runs no frames while the new world builds. The DMX output workers run on their own threads. The Art-Net and sACN workers keep resending the last frames they received, so the lights hold their look until the new world renders.

Because the session loop saves the outgoing draft before the swap, edits made since the last periodic autosave survive a switch to another show. If that save fails, the session loop sends every client a sticky error toast once the swap succeeds, because the outgoing world and its draft save status are gone by then.

### What survives a swap

The world holds the show, but some things belong to the process, so a swap doesn't touch them:

- The client transport: the channels between the clients and the engine, and the websocket server. Clients stay connected, and commands sent during staging wait in the channels for the new world.
- The IO services for Art-Net, sACN, and USB DMX output, MIDI and OSC input, and audio. They start once per process, so a load doesn't drop sockets or MIDI connections.
- The process settings, such as the data directory, the transport permissions, and the shared schedule of send times that paces frames and DMX output.

Everything else is new: the show data, the programmer, undo history, running playbacks, and any per-client watches. HTTP routes are replaced too. Domain plugins register their routes while the new world builds, and the new world installs them in the running server during its first frame, so routes that serve files from the current show serve the new show's files.

### What clients see

A client sees the load command succeed, followed by `WorldReplaced`. The web UI then hides the panel area behind a veil and resyncs the same way it does after connecting, as described in [resync on connect and after gaps](client-protocol.md#resync-on-connect-and-after-gaps). It reveals the panels once the resync is complete, the new current showfile is confirmed, and the panel layout for that show is restored, or after 10 seconds at most. Every client resyncs, not only the one that asked for the load.

### When a load fails

If building the new world fails, the orchestrator resumes the outgoing world, restores its app state, and fails the command with the error code `showfile.world_swap_failed`. The current show keeps running and clients stay connected. Most failures, such as an unreadable file, an unsupported version, or conflicting library versions, happen while the engine parses and validates the snapshot, before anything changes on disk.

> [!WARNING]
> The draft folder and the active show folder are process-wide, not part of a world. Once the snapshot has parsed and validated, staging replaces the loaded show's draft folder and points the active show folder at it before it applies the snapshot. If a later step fails, for example the fixture library scan of the show folder, the outgoing world keeps running with its active show folder pointing at the other show's draft. Uploads and draft saves after such a failure can mix files between the two shows.

Importing parts of another showfile is different: the engine merges the selected domains into a combined snapshot and reloads it into the running world in place, without a swap. The browser demo has no showfile handling at all. It applies its packaged demo show once at startup.

## Add data to the showfile

When a domain gains state that should survive a restart, you add a field to the showfile snapshot, and the domain's save and load code fills and reads it. When the change renames, removes, or restructures data that older showfiles already hold, you also add a migration that upgrades those files as they load.

Settings don't need either. A crate that registers a settings section has it saved and restored with the rest of the show's settings.

### Add a stored field

A new field passes through the snapshot, the domain's contributor, and the app code that resets and imports shows. The table lists each change in order, with its file under `crates/`.

| Change | What to do | Where |
|--------|------------|-------|
| Snapshot | Add the field. Default it when it's missing, so older files still load. Keep the snake_case name, without a serde rename. | `showfile/src/snapshot.rs` |
| Contributor | Fill the field on save. On load, read plain data in the import phase and create entities only in the materialize phase. | `showfile/src/contributors/<domain>.rs` |
| Contributor wiring | Copy the field between the domain's slice and the snapshot. | `showfile/src/contributors/mod.rs` |
| Resources | Add any resource the domain needs that the showfile code doesn't reach yet to the save and apply state. | `showfile/src/world.rs` and `apply.rs` |
| Reset | Clear the resource so an import starts from an empty store. The build fails until reset handles the new resource. | `app-runtime`, `showfiles/load/reset.rs` |
| Import | Decide how importing one show into another merges the field. | `app-runtime`, `showfiles/import.rs` |
| Load order | For a new load domain only, register the domain and the domains it depends on. | `showfile/src/apply.rs` |
| Round-trip test | Save a world, serialize and parse it, and load it into a fresh world. | The domain's contributor tests |

The change that added boards is a worked example. It added a field and a new load domain without a schema change.

A field's save and load don't have to belong to the same domain. Color path defaults, for example, are saved by the color paths contributor and applied by the fixtures and patch contributor, because the fixture store holds them.

Types that the showfile stores use snake_case names on the wire to the web UI too, because one Rust type serves both. Don't put `rename_all = "camelCase"` on such a type. [Shared message types](client-protocol.md#shared-message-types-come-from-rust) follow the same rule.

### Add a migration

A migration upgrades a showfile by one schema version, working on the raw JSON before the engine reads it. The change that renamed control slots to faders (schema 22 to 23) is a worked example. It also rewrote the stored actions that referred to control slots.

1. Increase the current schema version by one, in `crates/showfile/src/lib.rs`.
1. Add a step from the previous version in `crates/showfile/src/migrations.rs`. Give a larger step its own module in the `migrations` folder next to it.
1. Write the step against raw JSON, and say in its doc comment which two versions it converts between. Return an error for data it can't convert rather than dropping it, and leave a file without the old shape unchanged.
1. Test both cases: a file with the old shape, and a file without it.
1. Run the validate example on real showfiles. It parses and migrates them the same way the engine does:

   ```sh
   cargo run -p nightfall-showfile --features midi,osc --example validate -- <showfile>
   ```

## In the code

| Concept | Where to look |
|---------|---------------|
| Snapshot type, schema version, and parsing | `crates/showfile/src/snapshot.rs`, `crates/showfile/src/lib.rs` |
| Migration steps and the oldest supported version | `crates/showfile/src/migrations.rs`, `crates/showfile/src/migrations/` |
| Load domains, phases, and order | `crates/showfile/src/apply.rs` |
| Save and load contributors for each domain | `crates/showfile/src/contributors/` |
| Snapshot of a world | `crates/showfile/src/world.rs` |
| Settings sections and how the showfile saves them | `crates/engine/src/settings.rs`, `crates/showfile/src/contributors/desk_state.rs` |
| Showfile commands, such as save, load, delete, and import | `crates/app-runtime/src/showfiles/commands.rs` |
| Folder names and paths | `crates/app-runtime/src/showfiles/paths.rs` |
| Reading and writing snapshots and manifests | `crates/app-runtime/src/showfiles/snapshot.rs`, `crates/app-runtime/src/showfiles/manifest.rs` |
| Saving to and opening from revisions | `crates/app-runtime/src/showfiles/revisions.rs` |
| A show's files by name, and the draft's list of them | `crates/show-assets/src/assets.rs` |
| Which files an object uses | `crates/timeline/src/storage.rs`, `crates/common/src/board.rs`, `crates/object-library/src/showfile.rs` |
| Which files a show uses, removing the others, and import copies | `crates/app-runtime/src/showfiles/assets.rs` |
| Copying, staging and replacing whole folders | `crates/app-runtime/src/showfiles/folders.rs` |
| Saves | `crates/showfile-storage/src/revisions.rs` |
| Names and digests of stored files | `crates/showfile-storage/src/assets.rs` |
| Stored files and the writer lock | `crates/showfile-storage/src/store.rs` |
| Manifests of saves and of plain show folders | `crates/showfile-storage/src/manifest.rs` |
| Converting shows from earlier versions | `crates/app-runtime/src/showfiles/conversion.rs` |
| Validating a show before it opens | `crates/app-runtime/src/showfiles/validation.rs`, `webui/features/showfile/dialogs/open-validation.tsx` |
| Saving, drafts, and trash | `crates/app-runtime/src/showfiles/save.rs`, `revisions.rs`, `draft.rs`, `trash.rs` in the same folder |
| Writing in the background and recording the result | `crates/app-runtime/src/showfiles/background.rs` |
| Board image uploads | `crates/app-runtime/src/showfiles/board_images.rs` |
| Periodic and last-client draft saves | `crates/app-runtime/src/composition.rs` |
| Draft save status sent to clients | `crates/app-runtime/src/showfiles/draft_status.rs` |
| Snapshot hashing for unsaved-change checks | `crates/app-runtime/src/showfiles/snapshot.rs` |
| Data directory, failover folder, and active show folder | `crates/common/src/lib.rs` |
| Move from the data directory of earlier versions | `crates/app-runtime/src/data_dir_move.rs` |
| World factory and bootstrap sources | `crates/app-runtime/src/world_factory.rs` |
| Staging, pausing, and swapping worlds | `crates/app-runtime/src/swap_orchestrator.rs` |
| Session loop, the outgoing draft save, and `WorldReplaced` | `crates/app-runtime/src/session.rs` |
| Attaching a new world to the running server | `crates/websocket/src/lib.rs` |
| Web UI veil during a show load | `webui/state/showfile-transition.ts`, `webui/components/shell/docking/showfile-transition-veil.tsx` |

## Related topics

- [How the pieces fit together](system-overview.md)
- [How the engine and the web UI talk](client-protocol.md)
- [Crate map](crate-map.md)
- [The frame loop](../engine/frame-loop.md)
- [From command to state change](../engine/command-path.md)

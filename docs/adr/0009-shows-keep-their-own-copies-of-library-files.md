# 9. Shows keep their own copies of the library files they use

- Status: Accepted
- Date: 2026-12-28

## Context

Nightfall has libraries that every show on a computer shares: fixture profiles as GDTF files under `fixtures/` in the data directory, and FX modules as WebAssembly components under `fx-modules/`.

A show refers to an FX module by name, and the engine loads the file with that name when the show opens. A show stores the parsed fixture type of each patched fixture, and it reads the GDTF file again for the fixture's 3D model and when you patch more fixtures of that type.

A shared library file can change without the show changing. You can install a newer version of an FX module for one show, edit a profile, or delete a file that looked unused. Every show that refers to that file then behaves differently the next time it opens, or fails to load the module at all. Nothing in those shows records that anything changed, and their earlier saves change with them.

A show folder can already hold its own fixture profiles and FX modules. The engine looks there first and falls back to the library. Until now only an exported show had them, because the export copies in the files the show uses.

## Decision

Saving a show copies the fixture profiles and FX modules that the show uses from the library into the show. The copies are stored with the save, like timeline audio and 3D objects. Each save records the files it used, and saves that use the same file share one stored copy.

A show reads its own copy whenever it has one. A change to the library doesn't reach a show until you update that show's copy.

Show integrity comes first. A show that ran correctly at its last save must open and run the same way later, on the same computer or on another one.

## Consequences

- A show folder holds everything the show needs to run. Copying the folder to another computer moves the show, and an export has nothing to add.
- Each show grows by the size of the profiles and modules it uses, typically a few megabytes.
- An earlier save opens with the profiles and modules it was saved with.
- Installing a newer version of a library file doesn't update the shows that use the older one. Updating is a separate step for each show. Fixtures have **Use the newer revision** for this. FX modules need an equivalent action.
- Deleting a profile from the library removes the installed file and leaves the open show's copy. The profile stays listed as the show's, and deleting it again removes it from the show.
- A show that was saved before this change takes its copies at its next save. Until then it reads the library.
- A show drops the copies that Nightfall made once it stops using them. Files that reached the show any other way stay, because the show can hold the only copy.
- A file that is missing from the library at save time can't be copied. The save still succeeds, and the show reports the missing file when it loads, as it does today.

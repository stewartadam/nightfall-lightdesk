# Fixtures, patching, and DMX output

{{#include ../includes/human-review-disclaimer.md}}

A show's look comes from the values that cues, the programmer, and effects set on fixtures, such as a light's intensity, color, or position. Each fixture's profile defines the shape of the DMX data the light expects: which channels it has, how many bytes each attribute takes, and what each range of values does. The patch tells the console where to send that data, as an address in a console universe and the DMX routes that carry the universe to an output.

This page follows a value from a cue to the bytes in an Art-Net, sACN, or USB frame. It covers the profile model, the GDTF and Open Fixture Library (OFL) importers, the parameter entities a patched fixture becomes, the route graph and how patch changes are validated, and the order in which console universes, direct fixture patches, and DMX input combine into one output frame. Changes to an importer, the patch, or the `DmxOutput` system set depend on these details, because each step relies on what the step before it produced.

The page builds on [how a show becomes light](../concepts/show-to-light.md) and [priorities and merging](../concepts/priorities-and-merging.md), and it places each step in the render pass that [the frame loop](../engine/frame-loop.md) describes. It follows `Par 1`, patched at console universe 1, address 1.

## How a cue's values reach the wire

The following diagram follows `Par 1` while `First playback` runs cue `Red` and the programmer holds the fixture's intensity at 50%. Each parameter of the fixture is its own entity, and each one writes its own DMX channel:

```mermaid
flowchart TB
  accTitle: How a cue's values reach the wire
  accDescr: Cue Red in First playback paints a playback layer, and the programmer paints its own layer. The compositor merges the two layers into the four parameter entities of Par 1: intensity, red, green, and blue. After masters, virtual dimmers, relations, and park, each parameter is encoded into its own channel of console universe 1, channels 1 to 4. A DMX route sends console universe 1 to an Art-Net frame, which also takes any DMX input passed through, and the Art-Net worker sends the frame.
  cue[Cue Red in First playback] --> playLayer[Playback layer, priority 0]
  programmer[Programmer holds intensity at 50%] --> progLayer[Programmer layer, priority 127]
  playLayer --> merge[Compositor merges the layers]
  progLayer --> merge
  merge --> params
  subgraph params["Par 1 parameter entities, after masters, virtual dimmers, relations, and park"]
    intensity([Intensity])
    red([Red])
    green([Green])
    blue([Blue])
  end
  subgraph universe["Console universe 1"]
    ch1[Channel 1]
    ch2[Channel 2]
    ch3[Channel 3]
    ch4[Channel 4]
  end
  intensity -- encode --> ch1
  red -- encode --> ch2
  green -- encode --> ch3
  blue -- encode --> ch4
  universe -- DMX route --> frame{{Art-Net frame for universe 1}}
  input([DMX input pass-through]) --> frame
  frame --> worker([Art-Net worker sends the frame])
```

The profile decided that `Par 1` has these four parameters and that each takes one channel. The importer loaded that definition into the show when you patched the fixture. The patch decided the addresses in console universe 1, and the DMX route decides which output carries the universe. When several sources write the same wire channel, output frame composition decides which one wins. [The bytes `Par 1` sends](#the-bytes-par-1-sends) works through the numbers.

## The profile model

A fixture profile is a data definition, such as a GDTF or OFL file in the fixture library, and one definition can describe several DMX modes. When you patch a fixture, the importer loads the mode you chose into the show as a `Fixture`. The fixture remembers its mode name and a fingerprint of the library file it came from, so it keeps working even if the library file changes or disappears. Because the show holds each patched fixture's definition, one show can hold fixtures of the same make, model, and mode from different library revisions. The library command `UpdateFixturesToRevision` rebuilds selected fixtures from another revision as one undo step, and they keep their ID, UID, label, placement, and DMX patch.

The following diagram shows the parts of a converted fixture:

```mermaid
flowchart TB
  accTitle: Parts of a converted fixture
  accDescr: A fixture has elements. Each element has parameter metadata, one per attribute. Parameter metadata has DMX slots and optional functions. A function can have channel sets, a DMX-to-physical curve, a mode master condition, and relations to master parameters.
  fixture[Fixture] -- has --> element[Elements]
  element -- has --> meta[Parameter metadata]
  meta -- placed by --> slots[DMX slots]
  meta -- has --> function[Functions: DMX ranges]
  function -- has --> sets[Channel sets]
  function -- may require --> modemaster[Mode master condition]
  function -- may follow --> relation[Relations to master parameters]
```

The `fixture-model` crate defines parameter metadata, functions, mode masters, and relations. It has no engine or ECS dependencies, so the engine and the 3D visualizer share one implementation. The web UI reaches it through the WASM bridge, as [how the pieces fit together](../architecture/system-overview.md) explains.

### Parameters and DMX slots

Each parameter controls one attribute of one element and carries its own metadata. The fields that shape output are:

| Field | Description |
|-------|-------------|
| `attribute` | The attribute the parameter controls, such as `Intensity`, `Red`, or `Pan`. The engine looks parameters up by element and attribute, so an element needs a distinct attribute for each parameter. |
| `resolution` | Channel width: `Coarse` (8-bit), `Fine` (16-bit), `UltraFine` (24-bit), or `Uber` (32-bit). |
| `dmx_slots` | Where the bytes go: `Sequential` (right after the previous parameter), `Explicit` (a DMX break and 1-based footprint slots for each byte, most significant first), or `Virtual` (no slot at all). |
| `min`, `max` | The logical value range. Output is clamped to it. |
| `value_polarity`, `native_unit` | Whether values are unsigned or centered on zero, and the unit operators see, such as percent or degrees. |
| `offset` | A calibration offset added after merging and before clamping. Operators set it per fixture with `store fixture … offset` or in the **Output offsets** section the **Patch** panel shows in **Properties**. |
| `is_inverted` | Mirrors the range on output, for example for a fixture hung upside down. |
| `merge_type` | `HTP` or `LTP`, the rule for equal-priority layers. |
| `use_grandmaster` | Whether intensity masters scale this parameter. |
| `default_dmx`, `highlight_dmx` | The DMX value the fixture rests at, and the value used while the element is highlighted. |
| `is_snap` | Marks a parameter that should not fade. |
| `functions` | DMX ranges with distinct meanings. An empty list means one linear function over the whole range. |

A parameter's live value is a logical value in its `min` to `max` range. Encoding it for the wire takes three steps:

1. Add the calibration offset, clamp to the logical range, and mirror the value when the parameter is inverted.
1. Normalize the result to 0 to 1 and scale it to the resolution's maximum, such as 255 for coarse or 65535 for fine, rounding to the nearest integer.
1. Split the integer into bytes, most significant first.

A DMX break is a group of channels with its own start address. Most fixtures use only break 1. Some GDTF modes put an accessory, such as a color scroller, on break 2.

### Functions, mode masters, and relations

These are types in Nightfall's fixture model (`ParameterFunction`, `ModeMasterCondition`, and `FunctionRelation` in `crates/fixture-model`). They take their concepts and names from GDTF, and the GDTF importer fills them in. Some rules on this page are Nightfall's own, such as which function wins when ranges overlap and how far relations chain. [ADR 7](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/adr/0007-gdtf-native-fixture-model.md) records why the fixture model follows GDTF.

Many channels mean different things in different parts of their DMX range. For example, a gobo wheel channel can select a gobo from 0 to 127 and spin the wheel from 128 to 255. Nightfall models each range as a function: one DMX range of a parameter with one meaning, imported from a GDTF channel function. Function here means a job the channel does, in the sense GDTF uses. It isn't a function in the mathematical sense, such as `f(x)`. OFL calls the same idea a capability. Each function has a physical range and unit, optional named channel sets (such as "Gobo 3"), and an optional DMX-to-physical curve made of cubic segments.

A **mode master** makes a function active only while another parameter outputs a DMX value in a given range. A fixture's shutter channel can mean strobe speed in one mode and pulse shape in another.

A **relation** lets a master parameter change a follower function's level:

- `Multiply` scales the follower's position within its active function by the master's level. A pixel's red channel that follows the body dimmer works this way.
- `Override` replaces the follower's position with the master's level.

The master's level is the 0 to 1 level it outputs, after its calibration offset and inversion, the same level its DMX bytes encode. An inverted dimmer at full therefore blacks out its followers.

The follower's active function is the first one whose DMX range contains the follower's value and whose mode master condition holds. The evaluator follows chains of masters up to `MAX_RELATION_DEPTH` (8) levels and treats anything deeper as a cycle.

Relations need a decision about who applies them. When both the master and the follower have DMX slots, the light applies the relation itself, so the console sends the raw values and only the visualizer simulates the relation. When either side is virtual, the light never sees that channel, so the console must apply the relation before output. `RelationScope::Console` and `RelationScope::Fixture` encode that split, and both sides use the same `FixtureEvaluator`.

### Two kinds of virtual channel

"Virtual" means two different things in the profile model:

- A parameter whose `dmx_slots` is `Virtual` occupies no DMX slot. The GDTF importer produces these for channels without an `Offset`, such as a virtual dimmer that masters the color emitters of each pixel, and for a channel that reuses another channel's slots. Only relations make these parameters affect output.
- A parameter whose attribute is `VirtualIntensity` is a desk-side dimmer for lights without an intensity channel. Some built-in profiles, such as the pixel bars and strobes in the `fixtures` crate, include one. It never occupies a slot, starts at full when the profile gives no default, and dims the element's color parameters through the virtual dimmer system.

### Which attributes masters affect

Nightfall has no separate grandmaster. Every intensity master works the same way, whether it targets all fixtures, a group, or a selection. A master scales a parameter within its target only when both conditions hold:

- The parameter's attribute is `Intensity` or `VirtualIntensity`.
- The profile sets `use_grandmaster` on it.

Both importers set `use_grandmaster` on intensity parameters. The GDTF importer then clears it on some virtual dimmers so that a master scales each light path once, as the next section describes. Setting `use_grandmaster` on any other attribute has no effect. Despite its name, the field controls every intensity master, not only one that targets all fixtures.

### The profile of `Par 1`

`Par 1` comes from the tutorial's OFL file, `nightfall@tutorial-rgbi-par.json`, mode **4 channel**. The importer produces one element, labeled `Main`, with four parameters:

| Attribute | Resolution | Slots | Merge rule | Masters affect it | Default |
|-----------|------------|-------|------------|-------------------|---------|
| Intensity | Coarse | Sequential, slot 1 | HTP | Yes | 0 |
| Red | Coarse | Sequential, slot 2 | LTP | No | 0 |
| Green | Coarse | Sequential, slot 3 | LTP | No | 0 |
| Blue | Coarse | Sequential, slot 4 | LTP | No | 0 |

Each parameter has a logical range of 0 to 255, no offset, no inversion, and no functions. The file declares no `precedence`, so intensity merges HTP and red, green, and blue merge LTP. The profile has no virtual parameters and no relations, so the virtual dimmer and relation systems leave it alone.

## Importing GDTF and OFL profiles

The `fixture-library` crate scans the library directory for `.gdtf` and `.json` files, watches it for changes, and converts a mode on demand when you create fixtures. When a GDTF archive fails strict parsing over a known authoring fault, such as a NaN placeholder in an optional number, the library repairs its `description.xml` in memory and parses it again, as [Repairs to malformed GDTF files](#repairs-to-malformed-gdtf-files) lists. A file that still can't load appears in the **Fixture Library** panel with the parser's error. The browser demo uses a built-in library with compiled-in profiles instead. The two importers follow different rules:

| Topic | GDTF importer | OFL importer |
|-------|---------------|--------------|
| Elements | One element per geometry instance that owns channels, in first-channel order. | One element named `Main`. Matrix fixtures get a `Master` element for shared channels and one element per pixel. |
| Merge rule | `Intensity` and `VirtualIntensity` are HTP. Everything else is LTP. | Each channel's `precedence` field decides. A missing or unknown value falls back to the GDTF rule: `Intensity` and `VirtualIntensity` are HTP, everything else LTP. Matrix template channels use the same fallback. |
| Masters | `use_grandmaster` on intensity, then cleared on virtual dimmers that would scale a light path twice. | `use_grandmaster` on intensity. |
| DMX slots | `Explicit`, from the channel's `Offset` and DMX break. Channels without an offset become `Virtual`. | `Sequential`, in mode channel order. |
| Resolution | From the number of offset bytes, up to 4. | From the channel's `dmxValueResolution` field, 8-bit by default. |
| Functions, mode masters, relations | Imported from channel functions, `ModeMaster` links, and the mode's relations. | Not imported. OFL capabilities match functions, but the importer reads only the first one, to choose the attribute. Switching channels import as separate parameters, not mode masters. OFL has no relations. |
| Defaults and inversion | `default_dmx` and `highlight_dmx` from the channel. Pan and tilt ranges come from the physical range, and a reversed range sets inversion. | No `default_dmx`. Pan and tilt ranges come from `panMax` and `tiltMax`. Inversion comes from the channel's `invert` flag. |

Both importers map unknown attribute names to `Attribute::Custom` with the source name as its label, so no channel is silently dropped for having an unfamiliar name.

> [!WARNING]
> OFL parameters are `Sequential`, so their addresses depend on every earlier parameter being present. The OFL importer skips mode entries it can't find in `availableChannels`, including `null` placeholders and fine channel aliases such as `Pan fine`, and every later channel then lands one slot early. Within each pixel element, channels follow the profile's template channel map, not the mode's channel order, so pixel channel addresses can differ from the profile. Matrix fixtures also pack the `Master` element before the pixels, whatever order the mode lists them in. Check the addresses of OFL modes with 16-bit or unused channels before you rely on them.

### Repairs to malformed GDTF files

Some published GDTF files break the specification in ways that don't change what Nightfall reads from them. When the parser rejects a file, the library rewrites the faults in this table and parses the file again. A file that parses as published is never changed. Loading never writes a repaired file back to disk, but when you open a repaired file in the fixture editor and save it, the saved file carries the repairs. Each repair is logged as a warning.

| Fault in the file | What the library does |
|-------------------|-----------------------|
| A NaN placeholder, such as `-nan(ind)`, in an optional number | Drops the attribute. |
| A NaN color on a slot, emitter, or filter, which requires a color | Replaces the color with white (D65). |
| A feature group with no pretty name | Uses the group's name. |
| A DMX channel with no offset | Gives it no offset, so it imports as a virtual parameter. |
| Gamut points written outside the `{x,y,Y}` list syntax | Rewrites the list as braced triples. A list whose number count isn't a multiple of three stays as published, and the file fails to load. |
| A channel set that starts below DMX 0 | Drops the channel set, which only labels a range. |
| A wiring component type outside the specification, such as Martin's `VMXInput` | Imports it as an `Input`. Nightfall reads only a wiring object's position. |
| A laser geometry | Imports it as a plain geometry with its name, model, and position, and drops its protocols. |

The gamut and laser repairs work around constructs that `gdtf-rs` can't read yet, and can go once the parser reads them. The rest fix faults in the files themselves. The code is in `crates/fixture-library/src/gdtf_repair.rs`.

The GDTF importer resolves each mode once and records diagnostics for problems it works around:

- A channel whose offsets the model can't represent (more than four bytes, or slots outside 1 to 512) is dropped.
- A channel that reuses another channel's slots becomes a `Virtual` copy, so two parameters never write the same byte. Links that name the copy resolve to the channel that owns the slots.
- A mode master or relation that names a channel which produced no parameter is dropped.

After linking, the GDTF importer decides which virtual dimmers respond to intensity masters. A virtual dimmer gives up its master response when it follows another dimmer, when it mirrors a physical dimmer whose slots it shares, or when a physical dimmer already covers every channel it masters. Otherwise a master at 50% would scale the light twice, once through the physical dimmer and once through the virtual one.

The GDTF importer also adds relations that profiles leave implicit. A GDTF attribute acts on its geometry and every geometry below it, so a master dimmer on a fixture body scales the lamps below it even when each lamp has a dimmer of its own. The importer makes each physical dimmer without a relation of its own follow the nearest physical dimmer on a geometry above it, with a `Multiply` relation. Both channels have DMX slots, so the fixture applies the relation, only the visualizer simulates it, and the console's DMX output doesn't change.

> [!WARNING]
> Importer changes alter the output of every show that patches an affected fixture. Run the GDTF bench described in [GDTF regression testing](../contributing/gdtf-regression-testing.md) before you change the GDTF converter.

### Profile fix-ups

A GDTF channel function may leave out `PhysicalFrom` and `PhysicalTo`, which GDTF then takes as 0 and 1. That default means nothing for many attributes, such as a color temperature of 0 to 1 Kelvin. The GDTF importer sees which ranges the file leaves out and gives those the attribute's usual range instead. The OFL importer does the same for capabilities without values in one unit. A range the file writes is kept as written, even 0 to 1.

| Attribute | Range for a function that leaves it out |
|-----------|-----------------------------------------|
| `HSB_Hue` | 0 to 360 degrees |
| `HSB_Saturation`, `HSB_Brightness`, `CIE_Brightness` | 0 to 100 percent |
| `CTO`, `CTC`, `CTB` | 6500 to 3200 K (CTO), 10,000 to 2000 K (CTC), 6500 to 10,000 K (CTB) |
| `Shutter(n)Strobe` and its pulse, random and effect variants | 1 to 20 Hz |
| `Pan`, `Tilt` | ±270° pan, ±135° tilt |
| `Iris` | 1 to 0, the aperture from open to closed |
| Others, `Zoom` included | GDTF's 0 to 1 |

`Zoom` keeps 0 to 1 although the attribute table gives 10° to 40°: the visualizer maps a 0 to 1 zoom onto the fixture's own beam and field angles, which describe its lens better than a generic range.

After either importer converts a mode, and for built-in profiles too, the library fixes up each element so that every attribute states its physical values on one scale. The console and the visualizer then read physical values as they stand, without guessing. The fix-ups never guess from a range's size whether a profile wrote it, and they are idempotent.

| Attribute | Physical values after the fix-up | What the fix-up does |
|-----------|----------------------------------|----------------------|
| `ColorAdd_*`, `ColorSub_*` | 0-1 | Divides a percent range by 100, and a wider one by its larger end. |
| `CIE_X`, `CIE_Y` | Chromaticity, 0-1 | Divides a range beyond 1 by 10,000. |
| `Iris` | Aperture, 1 open, 0 closed | Divides a range beyond 1, such as a percentage, by its larger end. |
| `Shutter(n)` | Transmission, 1 open, 0 closed | Keeps an authored constant. Otherwise each channel set without a constant gets 0 when its name contains "closed" and 1 if not, and the function does the same from its own name. |

Saved shows no longer record which ranges their profile left out. Showfile schema 33 runs the fix-ups on fixtures saved before it and, for those fixtures only, takes a varying range within 0-1 as left out: hue scales by 360 and percentages by 100, color temperature, strobe, pan and tilt fill in their usual range in the authored direction, and a rising iris range becomes the aperture.

Three more fix-ups complete what profiles leave out:

- A color parameter without functions, as built-in and OFL profiles have, gets one function over its whole DMX range.
- A function named after its Nightfall attribute, such as `Red`, takes the GDTF name, such as `ColorAdd_R`. Cyan, magenta, and yellow are additive (`ColorAdd_C`) on an element that also has red, green, or blue, and subtractive filters (`ColorSub_C`) otherwise.
- An additive function without a linked emitter takes the color that the file's attribute definition gives, or else the color GDTF's attribute list assigns. An indirect `ColorRGB_Red` function emits the red primary, and so on. A function without a unit takes its attribute's GDTF unit. Hue, percentage, color component and chromaticity functions always take it.

The shutter and iris readings and the CTC and CTB ranges are Nightfall's own, as GDTF gives those attributes no unit or range. The code is in `crates/fixture-model/src/profile_fixups.rs`, and the attribute table it reads, which the fixture editor also uses for new channels, is in `crates/fixture-model/src/gdtf_attributes.rs`.

### Editing fixture types

The fixture editor builds GDTF fixture types and saves them into the user fixture library. Its `FixtureEditorCommand` works on drafts that the engine keeps in the `FixtureDrafts` resource and shares with every client. A draft starts blank, from one of six generic templates, as a copy of a library fixture saved under a new name, or from a library file that the save overwrites. Each edit applies to a copy of the draft's GDTF description and is kept only when it succeeds, so a rejected edit never leaves a draft half changed. Every change sends all clients the draft's full view with a new version. An edit can name the version it was made against, and the engine rejects it with `fixture_editor.stale_draft` when the draft has changed since.

After each change, the engine lists the draft's problems. It also converts every mode the way the library converts a saved file, so anything the GDTF importer rejects or works around shows up before you save. Problems with error severity block saving. A save writes `<manufacturer>@<name>.gdtf`, or the edited file's own name, appends a GDTF revision entry, and keeps the models and images of the source archive. It fails with `fixture_editor.file_exists` unless the request sets `overwrite` or the draft wrote that file itself.

## A patched fixture becomes entities

A fixture isn't an entity. The engine stores `Fixture` values in `FixtureDataProviderExt`, a data provider keyed by fixture UID. Elements aren't entities either: code refers to an element with a `FixtureRef`, which holds the fixture UID and a 1-based element index. Only parameters are entities. Each one carries a `Parameter` component with the profile metadata and its live values.

When the library commands `CreateFixtureFromLibrary` or `CreateFixturesFromLibrary` create fixtures, they convert the mode once, validate every requested fixture ID, store the fixtures, and spawn one parameter entity per parameter of every element. The fixture command `PatchRig`, which MVR rig import uses, adds, changes, and removes a whole rig's fixtures and patches them as one change. It keeps all of the change or none of it, and spawns the same entities for each fixture it adds. Loading a showfile spawns the same entities. A parameter index maps each (element, attribute) pair to its entity and back, so commands, layers, and routes can find the parameter that `fixture 1 red` means.

Engine code works with whole `Fixture` values, and each one holds a full copy of its profile's elements. Lists of fixtures are saved and sent in a smaller shape, `FixturesByType`: each distinct fixture type once, and each patched fixture as its identity, placement, own offsets, and the index of its type. Showfiles, `PatchRig`, and the `FixtureDefinitions` message use it, and `FixtureGeometries` shares geometry trees the same way. The web UI turns both messages back into one entry per fixture. When you add a message or a saved field that holds many fixtures, use the same shape, because a single fixture with many elements can take more than 100 KB.

Each parameter starts at its profile default. When the profile gives no default, `VirtualIntensity` starts at full so that the element isn't dark, and every other parameter starts at a logical value of 0.

> [!WARNING]
> The `StoreFixture` command only stores the fixture definition. It doesn't spawn or rebuild parameter entities, so a fixture created or reshaped through it has no parameters to control or patch. Create fixtures through the library commands.

For `Par 1`, the result is one stored fixture, one element reference with index 1, and four parameter entities for intensity, red, green, and blue.

## The route graph

DMX routes connect four kinds of endpoint: fixtures, console universes, output transports, and input transports. A route has a source, a target, a priority, and a clone flag. The **DMX Routes** tab of the **Patch** panel lists them. The following diagram shows the paths the engine resolves:

```mermaid
flowchart TB
  accTitle: DMX route paths
  accDescr: Output routes send fixtures to console universes or straight to output transports, and console universes to output transports. Input routes send input transports to fixtures, console universes, or straight to output transports for pass-through.
  inputs([Input transport universes]) -- input route --> fixtures[Fixture parameters]
  inputs -- input route --> console[(Console universes)]
  inputs -- pass-through input route --> outputs([Output transport universes])
  fixtures -- output route --> console
  fixtures -- direct output route --> outputs
  console -- output route --> outputs
```

The engine keeps three route lists:

- **Output routes** send fixture parameters to console universes or straight to an output transport, and send console universes to output transports.
- **Input routes** send incoming DMX to fixture parameters, to console universes, or straight to an output transport. Console and fixture sources are also possible, for example to copy one fixture's values onto others.
- **Disabled routes** filter out matching input sources. Only inputs can be disabled. To stop an output, remove its route.

When two routes conflict, the higher priority wins, and among equal priorities the earlier route wins. Fixture-to-console routes resolve this way per parameter: a parameter has at most one console address. Fixture-to-transport routes add up instead, so a fixture patched to two transports sends to both.

A fixture route can select whole fixtures, one element, or one parameter. It places its fixtures in order:

- The Nth fixture lands in the Nth universe of the route's universe range, and every fixture past the end of the range lands in the last universe.
- Fixtures that share a universe are packed one after another from the route address, unless the clone flag puts every fixture at the same address.
- A whole-fixture selection keeps the profile's footprint offsets. An element or parameter selection is rebased so its first byte lands on the route address.
- Fixture routes cover break 1. Each additional DMX break needs its own `FixtureBreak` route with its own address.
- Parameters without slots, including `VirtualIntensity`, get no output address. An input route that targets a fixture can still drive a `VirtualIntensity` parameter, which it treats as one sequential intensity byte.

The **Patch** wizard creates `Par 1` through the library, then adds one output route: source fixture 1, target console universe 1 at address 1, priority 0, no clone. The fixture's footprint is four slots, so its parameters get console addresses 1 to 4.

### How routes resolve each frame

Resolution happens in two places, and only when routes, fixtures, or output targets change:

- In `Update`, during `InputHandling`, the engine derives every parameter's console address from the fixture-to-console routes and resolves the input routes into a list ordered by precedence.
- In the render pass, at the start of `DmxOutput`, the engine resolves the output routes. It writes each parameter's direct transport destinations and console address into components on the parameter entity, and builds an output routing plan: which (transport, universe) frames exist and which console windows, direct buffers, and input windows feed each one. It then clears every value that output routes wrote, so a moved or removed route leaves no stale bytes behind.

### Staged patch validation

Every patch change is staged before it takes effect. The following diagram shows how a patch command is checked:

```mermaid
sequenceDiagram
  accTitle: Staged patch validation
  accDescr: A patch command reaches the fixture command handler. The handler validates the current routes, applies the change to copies, and validates the copies. It commits the copies only when no new issue appears, and otherwise rejects the command and leaves the live routes untouched.
  participant Client as Web UI or command line
  participant Handler as Patch command handler
  participant Copies as Staged route copies
  participant Live as Live routes
  Client->>Handler: AddDmxRoute or RemoveDmxRoutes
  Handler->>Handler: Validate live routes, record existing issues
  Handler->>Copies: Apply the change to copies
  Handler->>Copies: Validate the copies
  alt No new issue
    Handler->>Live: Replace with the copies
    Handler-->>Client: Success
  else New issue found
    Handler-->>Client: Failure with the first new issue
  end
```

Issues that existed before the change are tolerated, so one bad route in a loaded show doesn't block every later edit. `UpdateFixturePatch`, which moves a fixture's single transport patch, rejects the change when any issue involves that fixture.

Validation always checks the following:

- Console patch overlaps and fixtures that run past channel 512 of a console universe, using only the addresses output actually uses.
- Fixtures whose transport patch runs past channel 512.
- Fixture-to-fixture input routes whose shapes don't match.

In the default strict mode, validation also rejects:

- Overlapping transport-to-console input routes with the same priority.
- Any two output or pass-through spans that overlap on the same transport universe and address.
- A console-to-transport route and a direct fixture-to-transport route on the same transport universe.

Permissive mode drops the strict rules. When a showfile loads, the engine validates its routes but only logs the issues, so a loaded show can contain overlaps that a new patch command would reject.

## Console universes and output transports

A console universe is Nightfall's internal 512-channel address space, numbered from 1. An output transport is a concrete destination: sACN multicast or unicast, Art-Net broadcast or unicast, or a USB DMX interface. The USB output worker drives uDMX, Enttec DMX USB Pro, and FTDI Open DMX interfaces, each through its own driver. Commands and routes name transports by target ID. Every show has the targets `sacn`, `artnet`, and `udmx`, and you can add more in **I/O Transports**. FTDI interfaces share a USB ID with generic serial adapters, so a target must select them explicitly.

Each world tracks USB assignments by target and live attachment. When targets or inventory change, the resolver keeps every still-attached assignment whose saved selector is unchanged. It groups the remaining targets and free adapters by vendor, product and serial number. A single configured target can use its saved port. When several targets share an identity, a saved port cannot settle a tie. The operator chooses among free adapters until only one output and one matching adapter remain. The built-in automatic target uses the first uDMX interface that no explicit target claims or waits for.

The USB service scans at startup and when devices connect or disconnect. A periodic scan catches changes the operating system missed. The service gives each attachment a temporary ID and sends the engine the device list and IDs together. The active world publishes each frame with a revocable binding to an attachment ID. The worker opens the adapter on its first frame and reuses the handle while output continues.

When the service detects a disconnect, it drops the handle and retires the ID. An adapter plugged into the same port gets a new ID, even if it reports the same serial number. The worker discards frames with retired IDs until the engine publishes a frame for the new attachment.

Building a staged world leaves the active world's bindings intact. Committing a swap revokes them, including copies the worker took before the swap. The incoming world can reuse a healthy handle, but its first frame always starts a fresh write, even when the channel values match. Open DMX refresh waits for a live binding.

The `ConsoleDmxUniverses` resource holds two numbering spaces:

- Console universes, keyed by console universe number. They hold fixture values at their console addresses, manual `channel` writes, and input routed to the console.
- Direct output buffers, keyed by (transport, wire universe). They hold the values of fixtures patched straight to a transport.

Every channel in both spaces records its origin: an output route, an input transport, or a manual command. A channel without an origin is free. Neither space is sent as it is. Console space reaches the wire only through a console-to-transport route, which is why the tutorial runs without hardware.

In each render pass, the `dmx_universes` system encodes every parameter that has a console address or a direct destination, and writes its bytes to both places. It writes console channels with the output route origin and skips any channel that a manual write owns.

> [!WARNING]
> A manual `channel` write owns its console channel until you release it. On a console-patched fixture, the manual byte stays on that channel even when a higher-priority layer, such as the programmer, sets the parameter. The manual value also enters the compositor as a layer at priority -127, which is what the **Fixtures** panel shows. The engine decodes the byte through the parameter's inversion and calibration offset, so the layer holds the value that outputs that byte. The wire and the parameter value can therefore disagree until you release the channel.

## Composing an output frame

At the end of `DmxOutput`, the engine composes one 512-channel frame for each (transport, wire universe) in the routing plan. The output workers send these frames. [The frame loop](../engine/frame-loop.md#dmx-output-runs-on-its-own-threads) explains how the workers pick them up on their own clocks.

The following diagram shows the composition order. Each step overwrites the channels it writes, so a later step wins:

```mermaid
flowchart TB
  accTitle: Output frame composition order
  accDescr: A frame starts as zeros. Console windows routed by console-to-transport routes are copied first, lowest precedence first. Direct fixture output buffers are copied next. Input pass-through windows are copied last, lowest precedence first.
  zero[Frame of 512 zeros] --> console["1: Console windows, written channels only, highest-priority route last"]
  console --> direct["2: Direct fixture output buffer, written channels only"]
  direct --> passthrough["3: Input pass-through windows, highest-priority route last"]
  passthrough --> frame([Frame sent on the wire])
```

Only channels that something wrote are copied from the console and direct buffers, so an unused console channel never masks a value from another window. A frame with no data from any source isn't composed at all.

The workers send each cycle's universes one after another. For effects that span several universes, the IO settings `artnet_sync_enabled` and `sacn_sync_enabled` make the workers end each cycle with an ArtSync packet, or an sACN synchronization packet on `sacn_sync_universe`, so receivers in synchronous mode apply all universes at once. Both are off by default.

When a console universe, a direct fixture patch, and DMX input pass-through all target the same wire channel, the result is:

| Sources writing the channel | Value on the wire |
|-----------------------------|-------------------|
| Console window only | The console channel value. |
| Console window and direct fixture patch | The direct fixture value. Route priority does not matter between the two. |
| Any of the above and an active pass-through window | The incoming DMX value. |
| Two console windows | The value from the higher-priority route, then the earlier route. |
| Two pass-through windows | The value from the higher-priority route, then the earlier route. |

Strict validation rejects all of these overlaps when you add a route, so in practice the order matters for shows in permissive mode and for overlaps that existed before a change. The order is still the contract that output relies on: pass-through is the strongest source, and a direct fixture patch beats routed console space.

## DMX input

Art-Net and sACN input adapters receive frames on their own threads and publish each accepted frame to the engine. When several senders transmit the same universe, the adapter keeps one buffer per sender and publishes the combined universe, not whichever packet arrived last:

- sACN identifies senders by CID. The highest packet priority wins, senders tied at that priority merge HTP per channel, and a sender silent for 2.5 seconds drops out. A stream termination packet removes its sender at once.
- Art-Net packets carry no priority, so senders, identified by IP address, merge HTP per channel and drop out after 10 seconds of silence.
- Nightfall's own output looped back to its input is published as it is and never merged, so it can't hold channels up.

In the render pass, during `LayerGeneration`, the engine stores the frame and applies every input route whose source matches its transport and universe. The following diagram shows the three paths an input frame can take:

```mermaid
flowchart TB
  accTitle: Paths for incoming DMX
  accDescr: An accepted input frame is stored by transport and universe. Routes to fixtures, and console-patched fixtures under a route to the console, receive values in the input layer at priority -128. A route to the console also writes the raw channels into the console universe. A pass-through route copies a window of the frame into an output frame.
  frame([Accepted input frame]) --> store[(Input universes by transport and universe)]
  store --> layer["Input layer at priority -128"]
  store --> consolech[(Console universe channels)]
  store --> pass[Pass-through window in an output frame]
  layer --> merged[Merged with every other layer]
```

Each path behaves differently:

- **Input to fixtures.** The engine decodes each target parameter's bytes into an absolute value and asserts it in the input layer, which has priority -128 (`TRANSPORT_INPUT_LAYER_PRIORITY`). Every other layer overrides it. When two routes drive the same parameter, the stronger route keeps it until its route is removed or its source goes stale.
- **Input to a console universe.** The engine writes the raw channels into console space with the input transport origin. Fixtures that are console-patched in that universe, at or after the route address, also receive their values through the input layer. Later in the same render pass, `dmx_universes` overwrites the channels those fixtures occupy with their merged output, so on fixture channels the input arrives only through the layer. Channels without a fixture keep the input value.
- **Pass-through.** A route from an input transport to an output target copies a window of the latest input frame into the output frame, as step 3 of the composition order. It never writes into the stored input universes, so a frame received on the target's own transport and universe stays as it was sent.

When a source stops sending, the IO setting for input signal loss decides what happens. The default policy, `Hold`, keeps the last values. With `ClearAfterTimeout`, the engine frees the console channels and clears the input layer values owned by a source whose last frame is older than the timeout (2000 ms by default), and stops passing its frame through until a new one arrives. A console universe left without any owned channel is dropped, so console-to-transport routes stop sending it. The fixture command `ReleaseStaleInputs` applies the same clear on demand.

## Virtual dimmers and relations at render time

After the compositor writes each parameter's merged value, the `VdimProcessing` system set adjusts it in a fixed order:

1. **Intensity masters** multiply every targeted parameter whose attribute is `Intensity` or `VirtualIntensity` and whose `use_grandmaster` is set. Several masters on one fixture multiply together.
1. **Virtual dimmers** take each `VirtualIntensity` value as a level from 0 to 1, apply a gamma of 1.6 (`DEFAULT_GAMMA`), and multiply the element's color parameters by the result. The affected attributes are red, green, blue, amber, white, warm white, cool white, cyan, magenta, yellow, and UV.
1. **Virtual relations** run the fixture model's evaluator in console scope for every fixture with at least one relation involving a virtual channel, and write the followers' new values.

Park adds two steps to this set. Parked `VirtualIntensity` values are written after intensity masters and before virtual dimmers, so a parked virtual dimmer still dims its element's colors by the parked level. Every parked parameter is then written last, after virtual relations, so its parked value is exactly what `dmx_universes` encodes.

The order matters. A master scales a virtual dimmer before the virtual dimmer scales the colors, so masters dim color-only lights. A master also scales a GDTF virtual dimmer before relations multiply its followers, which is why the importer silences virtual dimmers that would apply a master twice.

Relations between two real channels don't run here. The fixture applies them itself, and the 3D visualizer evaluates them through the WASM bridge to show what the fixture will do.

## The bytes `Par 1` sends

The following steps trace `Par 1` at the moment `First playback` finishes fading into `Red` while the programmer holds intensity at 50%:

1. The OFL importer converts mode **4 channel** into one element with four coarse, sequential parameters, an HTP intensity and LTP red, green, and blue, as the profile table above shows.
1. The library command spawns four parameter entities. The patch wizard's route gives them console universe 1, addresses 1 to 4.
1. The compositor merges the layers. The programmer at priority 127 sets intensity to 50%, which is a logical value of 127.5. `First playback` at priority 0 sets intensity to full, red to 255, and green and blue to 0. The programmer's higher priority wins intensity.
1. No intensity master targets the fixture. It has no `VirtualIntensity` and no relations, so `VdimProcessing` changes nothing.
1. `dmx_universes` encodes each value. Intensity normalizes to 0.5, scales to 127.5, and rounds to 128.
1. With no console-to-transport route, the bytes stay in console universe 1, visible in the **Console DMX** panel. After you add a route from console universe 1 to `artnet` universe 1, the composed Art-Net frame for universe 1 carries the same bytes in channels 1 to 4 and zeros elsewhere. It leaves the computer once **Network output** is on in **I/O Transports**.

The bytes in console universe 1 are:

| Channel | Parameter | Logical value | DMX byte |
|---------|-----------|---------------|----------|
| 1 | Intensity | 127.5 | 128 |
| 2 | Red | 255 | 255 |
| 3 | Green | 0 | 0 |
| 4 | Blue | 0 | 0 |

An intensity master at 50% on `Par 1` would halve the intensity to 63.75, which encodes as 64. It wouldn't touch red, green, or blue, because the profile sets `use_grandmaster` only on intensity.

## In the code

| Concept | Where to look |
|---------|---------------|
| Parameter metadata, DMX slots, functions, mode masters, relations | `crates/fixture-model/src/parameter.rs` |
| Relation evaluation and relation scope | `crates/fixture-model/src/evaluation.rs` |
| `Fixture`, `FixtureElement`, element wiring order | `crates/fixtures/src/fixture.rs` |
| `Parameter` component and default values | `crates/fixtures/src/parameter.rs` |
| Library entries, modes, and files that fail to load | `crates/fixture-library/src/manager.rs` |
| Repairing malformed GDTF archives | `crates/fixture-library/src/gdtf_repair.rs` |
| GDTF conversion, slot sharing, and diagnostics | `crates/fixture-library/src/converters/gdtf.rs` |
| GDTF mode masters, relations, nested dimmers, and virtual dimmer master response | `crates/fixture-library/src/converters/gdtf_links.rs` |
| Fixture editor drafts, problems, and saving | `crates/fixture-library/src/editor.rs`, `crates/fixture-library/src/editor/` |
| OFL conversion and `precedence` | `crates/fixture-library/src/converters/ofl.rs` |
| OFL file schema | `crates/open-fixture-library/src/schema.rs` |
| Spawning parameter entities | `crates/fixtures/src/library/instantiate.rs` |
| Fixture store and parameter index | `crates/fixtures/src/data_provider_ext.rs`, `crates/fixtures/src/parameter_index.rs` |
| Route types | `crates/fixtures/src/routes.rs` |
| Route resolution and fixture placement | `crates/fixtures/src/route_resolution.rs` |
| Byte placement in a footprint | `crates/fixtures/src/wire_layout.rs` |
| Validation rules | `crates/fixtures/src/route_validation.rs` |
| Staged patch commands | `crates/fixtures/src/fixture_events/patch.rs` |
| Console universes, direct output buffers, encoding | `crates/fixtures/src/universe.rs` |
| Output frame composition order | `crates/fixtures/src/output_frames.rs` |
| Input and manual channel layers | `crates/fixtures/src/compositor.rs` |
| Applying input frames | `crates/fixtures/src/input_apply.rs` |
| Stale input handling | `crates/fixtures/src/stale_inputs.rs` |
| Combining several senders of one input universe | `crates/io/src/input/source_merge.rs` |
| USB DMX drivers | `crates/output_usb/src/driver.rs`, `udmx.rs`, `usb_pro.rs`, `open_dmx.rs` in the same folder |
| USB discovery and attachment lifetimes | `crates/output_usb/src/service.rs`, `crates/output_usb/src/device_list.rs` |
| Resolving saved USB targets to attached adapters | `crates/output_usb/src/targets.rs`, `crates/output_usb/src/target_alerts.rs` |
| Output transports and target IDs | `crates/io/src/lib.rs` |
| Input signal loss and universe sync settings | `crates/io/src/settings.rs` |
| Intensity masters | `crates/controls/src/masters.rs` |
| Virtual dimmers | `crates/fixtures/src/vdim.rs` |
| Console-side relations | `crates/fixtures/src/relations.rs` |
| Park, written at the end of `VdimProcessing` | `crates/park/src/output.rs` |
| Moving fixtures to another library revision | `crates/fixtures/src/library/instantiate.rs` |
| Patching a whole rig in one change | `crates/fixtures/src/fixture_events/patch.rs` |

## Related topics

- [How a show becomes light](../concepts/show-to-light.md)
- [Priorities and merging](../concepts/priorities-and-merging.md)
- [Concept map](../concepts/concept-map.md)
- [The frame loop](../engine/frame-loop.md)
- [From command to state change](../engine/command-path.md)
- [Crate map](../architecture/crate-map.md)
- [GDTF regression testing](../contributing/gdtf-regression-testing.md)
- [Patch panel](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/docs/src/user-guide/panels/patch.md) in the user manual

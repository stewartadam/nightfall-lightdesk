# 7. The fixture model follows GDTF

- Status: Accepted
- Date: 2026-12-10

## Context

Nightfall reads fixture profiles from two formats, GDTF and the Open Fixture Library (OFL), and ships built-in profiles in the `fixtures` crate. When you patch a fixture, an importer converts the chosen mode into the show's own fixture model, defined in `fixture-model` and `dmx`. The engine, the 3D visualizer, and the web UI work only with that model, never with the source file.

The two formats describe a fixture at different depths:

- GDTF describes geometry, DMX modes, channels split into channel functions, mode masters, relations between channels, wheels, emitters, and physical units. It is an open standard (DIN SPEC 15800), and the fixture editor saves its work as GDTF.
- OFL describes channels and the capabilities of each DMX range, plus switching channels and matrix pixels. It has no relations, no mode masters, and no geometry beyond pixel layout.

The model grew from both formats. Parts of it, such as channel functions, mode masters, relations, channel sets, and DMX breaks, already follow GDTF closely. Other parts use names of their own, so a contributor who knows GDTF has to translate, and an importer that loses information has no standard to measure against.

## Decision

GDTF is the reference for the fixture model:

- When GDTF has a concept, the model uses GDTF's structure and name for it. New fixture features start from the GDTF definition, not from OFL or another console's term.
- OFL and the built-in profiles convert into this model. An OFL concept with no GDTF equivalent is converted into the nearest GDTF shape, or dropped with a documented loss. It doesn't add a second way to say the same thing.
- A concept that GDTF doesn't have, such as a desk-side virtual intensity for lights without a dimmer channel, keeps a Nightfall name, and the docs say it is Nightfall's own.
- Evaluation rules that GDTF leaves open, such as which function wins when ranges overlap and how deep relations may chain, are Nightfall's, and the Developer Guide labels them so.
- The fixture editor saves fixtures as GDTF, so a model change that the editor exposes needs a GDTF representation.

### Where the model differs from GDTF today

This decision doesn't rename anything by itself. These names differ from GDTF today, and each move toward GDTF is its own change:

| Nightfall | GDTF | Difference |
|-----------|------|------------|
| Element | Geometry instance that owns channels | Nightfall flattens the geometry tree into a list of elements. |
| Parameter (`ParameterMetadata`) | DMX channel and its logical channel | One Nightfall parameter merges the two GDTF levels. |
| `Attribute` names, such as `Intensity` and `Red` | Attribute names, such as `Dimmer` and `ColorAdd_R` | The GDTF importer maps names onto a smaller set, and some GDTF names share one Nightfall attribute. |
| `Sequential` DMX slots | None | Exists for OFL, which places channels by order, not by offset. |
| `VirtualIntensity` | None | A Nightfall-only desk-side dimmer. |

### Alternatives considered

- **A format-neutral model with Nightfall's own vocabulary.** The model would not favor either format, but every concept would need a name of its own, contributors would learn a third vocabulary, and the fixture editor would translate on every save.
- **Follow OFL.** OFL names are often easier to read, such as capability for a channel function. OFL can't describe relations, mode masters, or geometry, so the model would still need GDTF concepts for those, with mixed naming.

## Consequences

- Contributors and fixture authors who know GDTF can read the model without a translation table, and the GDTF specification answers most questions about intended behavior.
- Some names read as less familiar to operators than OFL's. The docs explain a GDTF term where it differs from everyday meaning, such as a function being a job a channel does, not a mathematical function.
- The OFL importer loses detail that GDTF can carry, such as capabilities, which it doesn't import as functions today. That loss is a gap in the importer, not a reason to change the model.
- The divergences in the table above are known debt. A change that touches one of them should move it toward GDTF rather than add another Nightfall-only name.

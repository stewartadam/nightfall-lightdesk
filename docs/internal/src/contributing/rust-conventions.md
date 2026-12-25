# Rust conventions

{{#include ../includes/human-review-disclaimer.md}}

Nightfall's Rust crates share a few conventions for naming types, laying out modules, and importing from other crates. Follow them in new code so a type's name tells you what it holds, and so code reads the same from one crate to the next.

## Type name suffixes and prefixes

Some type names end in a suffix or start with a prefix that says how the type relates to another one. Use these names only for the meaning given here:

| Name | Meaning | Example |
|---|---|---|
| `<Type>Descriptor` | A plain struct with public fields that holds everything about a `<Type>`, with every field set. You build a compact or private type from it, or pass it to code that lists or shows things. | `MaterializedTransitionDescriptor` |
| `Partial<Type>` | A `<Type>` with every field optional. An unset field inherits from another value, while a set field overrides it, even when set to zero. | `PartialTransition` |
| `<Owner>Part` | A cue part or another part that the domain names. "Part" here is a noun from the domain, not a suffix about the type. | `CuePart` |

A descriptor and a partial type both mirror another type's fields, but they answer different questions. A descriptor is complete, so you can build the real type from it without looking anything up. A partial type is incomplete on purpose, and you resolve it by layering it over another value. The [timing override chain](../domains/timing.md) shows partial transitions resolving this way.

When a type stores its data in a compact or private form, name the plain struct you build it from `<Type>Descriptor`, not `<Type>Parts`. For example, `MaterializedTransition` packs its durations into integers, and you build one from a `MaterializedTransitionDescriptor` that holds ordinary `Duration` fields. A `Parts` name would read like a domain part such as `CuePart`.

`PartialResult` is an exception that predates this convention. It holds a complete value together with the issues an operation ran into, not a value with optional fields.

### Name identifiers `id` and `uid`

Use `id` for the number an operator sees and types, such as 5 in `clip 5`. Use `uid` for the unique identifier the engine uses internally, which operators don't type or refer to. Don't name either one with a `_number` suffix.

### Derive partial types

Derive a partial type with the `partially` crate's `Partial` derive on the complete type, rather than writing the optional struct by hand. The derive generates `Partial<Type>` and the `apply_some` method that layers it over a complete value. When the web UI needs the partial type, declare its TypeScript shape in `crates/common/src/typeshare.rs`, because typeshare can't read the derived struct.

## Modules

Lay out a module with subfolders as `foo.rs` next to a `foo/` folder. Don't add new `foo/mod.rs` files.

## Imports

Each crate exports its public types through a `prelude` module. Import another workspace crate with a glob of its prelude, such as `use nightfall_fixtures::prelude::*;`, rather than a list of single items. When you add a public type, add it to its crate's prelude.

Import a type from the crate that owns it. Don't re-export a moved type from its old crate to keep old imports working.

## In the code

| Type or file | Role |
|---|---|
| `crates/common/src/transitions.rs` | `Transition`, its derived `PartialTransition`, and `MaterializedTransitionDescriptor` |
| `crates/common/src/typeshare.rs` | TypeScript shapes for derived types that typeshare can't read |
| `crates/cues/src/cue.rs` | `CuePart`, the domain part of a cue |
| `crates/common/src/partial_result.rs` | `PartialResult`, the exception to the `Partial<Type>` naming |

## Related topics

- [Timing and the override chain](../domains/timing.md)
- [Crate map](../architecture/crate-map.md)
- [Writing style](writing-style.md)

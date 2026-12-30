# Summary

[Nightfall Developer Guide](README.md)

# How Nightfall works

- [How a show becomes light](concepts/show-to-light.md)
- [Priorities and merging](concepts/priorities-and-merging.md)
- [Concept map](concepts/concept-map.md)

# How it's built

- [How the pieces fit together](architecture/system-overview.md)
- [How the engine and the web UI talk](architecture/client-protocol.md)
- [Web UI architecture](architecture/web-ui.md)
- [Showfiles and loading a show](architecture/showfiles.md)
- [Crate map](architecture/crate-map.md)
- [Worktree tooling](architecture/worktree-tooling.md)

# Engine internals

- [The frame loop](engine/frame-loop.md)
- [From command to state change](engine/command-path.md)
- [Control layers](engine/control-layers.md)

# Domain deep dives

- [Fixtures, patching, and DMX output](domains/fixtures-and-output.md)
- [The programmer and storing cues](domains/programmer.md)
- [Cues, sequences, and tracking](domains/cues-and-sequences.md)
- [Timing and the override chain](domains/timing.md)

# Feature requirements

- [Laser requirements and design](requirements/lasers.md)
  - [Laser implementation plan](plans/lasers.md)
  - [Laser layer model](plans/laser-layers.md)
  - [Laser feasibility results](plans/laser-feasibility.md)
  - [Laser reference show](plans/laser-reference-show.md)
- [Launch quantize](requirements/launch-quantize.md)
- [Macros](requirements/macros.md)
- [MVR rig import](requirements/mvr-import.md)

# Working on Nightfall

- [Writing style](contributing/writing-style.md)
- [Working in worktrees](contributing/worktrees.md)
- [Rust conventions](contributing/rust-conventions.md)
- [Testing strategy](contributing/testing.md)
- [CI builds](contributing/ci-builds.md)
- [GDTF regression testing](contributing/gdtf-regression-testing.md)
- [Distribution notices](contributing/distribution-notices.md)

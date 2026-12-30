# Four-projector laser rehearsal

{{#include ../includes/human-review-disclaimer.md}}

This is the virtual aerial reference show for [desk playback](lasers.md#phase-2--desk-programming-and-playback). Run it in a disposable show with hardware output disabled. It uses the same group, blueprint, sequence, Step FX, master and Board commands as the rest of the desk. No physical calibration or emission is involved.

## Rig and assets

Patch four **Generic Virtual Laser** RGB fixtures in a row, numbered 1 through 4 from left to right. The automated fixture in `webui/e2e/laser-reference-show.ts` accepts any four consecutive virtual laser IDs and adjusts the selection to match. Reserve IDs 7711 and 7712 in this test show. The fixtures start dark.

1. Create sequence 7711, **Aerial sequence**, with LTP tracking only, manual steps and zero default fades. Set the intensity explicitly on every step.
2. Select `fix 1>4` and run `store group 7711`. Run `red @ 0 green @ 0 blue @ 100`, `store blueprint 7711 filter color`, then `clear values`. The color blueprint is reusable.
3. Create an always-on inhibitive intensity master for group 7711. Set its level to 100%.
4. Record the four steps below. Use `store cue 7711.1` for the first, incrementing the step number each time, and `clear values` after each store. Change each stored cue's trigger from **Follow Previous** to **Manual** before launching the clip.

| Step | Programming | Expected look |
| --- | --- | --- |
| 1 | `group 7711 color @ bp 7711` then `group 7711 @ 100 LayerMode @ 0 Pattern @ 0 zoom @ 50 ScanX @ 50` | Four centered blue fans |
| 2 | `fix 1 @ 100 ScanX @ 75`, `fix 4 @ 100 ScanX @ 25`, `fix 2>3 @ 0` | Mirrored outer pair with the middle dark and blue tracked from step 1 |
| 3 | `group 7711 @ 100 ScanX @ 50`, then `fix 1 zoom @ 20 fade 1`, `fix 2 zoom @ 40 fade 2`, `fix 3 zoom @ 60 fade 3`, `fix 4 zoom @ 80 fade 4` | Staggered spread with different fade lengths |
| 4 | `group 7711 @ 100 Pattern @ 70 zoom @ 50` | Four square tunnels, ready for the rainbow overlay |

## Rotation and color

Use a forward Step FX on all four projectors in the same order. Use the **Beats** timebase, automatic cycle scale and phase waypoints 0 and 1. The endpoint is exclusive, so the offsets are 0°, 90°, 180° and 270°. Each step lasts one beat with a linear transition over its full width.

| Absolute lane | Target percentages in order |
| --- | --- |
| Red | 100, 100, 0, 0, 0, 100 |
| Green | 0, 100, 100, 100, 0, 0 |
| Blue | 0, 0, 0, 100, 100, 100 |
| ScanRotation | 0, 100 |

The RGB lanes loop through six hues. Rotation sweeps one turn in each direction. This exercises whole-projector FX. Independent pattern layers use separate layer IDs and need their own playback tests.

## Operating the Board

Assign clip 7711 to sequence 7711 and clip 7712 to the Step FX. Give the FX the higher priority. Pin both clips to a Board named **Laser rehearsal** as **Aerial sequence** and **Rainbow rotation**.

1. Set the show tempo to 30 BPM and launch quantize to **Bar**. Press **Aerial sequence** partway through a bar. The button should show a pending start until the downbeat. Set quantize to **Off** after the start.
2. Lower the group master to 50%. All four intensities should halve. Return to 100%, override the first projector with `fix 1 Pattern @ 40`, then `clear values` to reveal the underlying blue fan.
3. Send `clip 7711 go` for each next step. Advance from step 3 while the widths are changing to exercise a fade interruption.
4. Press **Rainbow rotation** on step 4. Check for distinct colors across the four tunnels and changing scan angles. Increase tempo to 120 BPM. Stop the overlay and sequence with their Board buttons, then check that all projectors are dark.

The automated helper reads live fixture parameters and Board state. It verifies quantized launch, master scaling, programmer release, the mirrored pair, diverging widths, a transition to the tunnel look, distributed FX and a clean stop and restart.

## Timeline replay

On a silent timeline following internal 30 fps timecode, start the sequence clip at one second and stop it at 30 seconds. Play through the first action and pause. Seek to second 3, then 7, then 3 again. The clip positions should be 2, 6 and 2 seconds respectively. The test compares the complete controls and source clock published to both workers for all four fixtures on the two visits to second 3. A separate geometry test checks that rotating layers produce identical samples at repeated source times while the publication watchdog advances independently.

This check uses the internal timecode source. External timecode reception, physical brightness and the exact path through every intermediate fade still require independent qualification.

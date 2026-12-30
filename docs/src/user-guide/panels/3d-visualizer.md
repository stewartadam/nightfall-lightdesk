# 3D Visualizer

{{#include ../../includes/human-review-disclaimer.md}}

3D Visualizer previews fixture output and scene geometry. Open it from the Command Palette. Patched fixture profiles and placement determine what it can display.

Select fixtures or scene objects and use the available camera and editing controls to inspect the stage. Position and rotation are also available numerically in Patch and Scene Objects, useful when precise placement matters. Properties follows the visualizer's active selection.

Use the visualizer while setting programmer values or previewing cues and FX. Its view is a programming aid; it cannot prove that a physical fixture is correctly addressed, connected, or in the correct mode. Check Console DMX and I/O routing separately before relying on physical output.

If the view does not reflect a look, check Fixtures for live values, confirm intensity and color/shutter requirements, and inspect Masters and Layers. Scene objects come from [Object Library](object-library.md) and are managed in [Scene Objects](scene-objects.md).

## Preview a virtual laser

In [Patch](patch.md), choose **Add fixture**, select **Generic Virtual Laser** and choose **RGB**. The projector uses no DMX channels. When you add several at once, Nightfall places them in a row two meters apart, three meters above the floor.

Open the 3D Visualizer and raise intensity to see a cyan fan. Orbit above the fan to see the sheet of light. Adjust **Zoom** to change its spread and **Red**, **Green** and **Blue** to mix its color.

Try these commands with your own fixture ID in place of 501.

| Command | Result |
| --- | --- |
| `fix 501 @ 100` | Show the default fan at full intensity. |
| `fix 501 Pattern @ 50` | Trace a circle to form a hollow cone. |
| `fix 501 Pattern @ 100` | Draw two separate strokes with a dark gap between them. |
| `fix 501 Pattern @ 0` | Return to the continuous fan. |

The virtual projector only draws a preview. It cannot drive a laser or verify safe beam placement.

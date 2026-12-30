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
| `fix 501 Pattern @ 20` | Draw a vertical sheet. |
| `fix 501 Pattern @ 40` | Draw a two-period sine wave. |
| `fix 501 Pattern @ 50` | Trace a circle to form a hollow cone. |
| `fix 501 Pattern @ 70` | Draw a square tunnel. |
| `fix 501 Pattern @ 100` | Draw two separate strokes with a dark gap between them. |
| `fix 501 Pattern @ 0` | Return to the continuous fan. |
| `fix 501 ScanX @ 50 ScanY @ 50 ScanRotation @ 0` | Center the scan and reset its rotation. |

**ScanX** and **ScanY** steer the scan up to 20 degrees each way. **ScanRotation** covers one turn. The virtual projector only draws a preview. It cannot drive a laser or verify safe beam placement.

## Inspect a pattern

Choose **Laser Designer** in the layout switcher. Select an animated thumbnail to inspect its scan in two dimensions. The inspector starts at 30,000 points per second and a target refresh of 30 Hz, matching the virtual projector. The entire cycle must fit within 1,000 points, including blanked travel back to the start. Turn on the point overlay to inspect the sample distribution.

Try **Circle** at 100 Hz. Only 300 points fit, so the inspector reports **Over budget** and disables **Apply pattern**. Return to 30 Hz. To see how an exclusion changes the path, select **Wave** and enable **Preview exclusion**. The shaded vertical strip blanks the middle of the scan. It blocks **Line** completely.

Turn off the exclusion preview, choose a **Virtual projector** and select **Apply pattern**. This switches that projector to the chosen built-in shape. Intensity, color and aim are unchanged. Close the Designer to return to the previous layout. The inspection rates and example exclusion stay local to the preview and cannot configure output.

## Save and animate a layered look

1. Patch a **Generic Virtual Laser** and open **Laser Designer → Patterns & layers**.
2. Name a pattern, choose **Wave**, set **Scale** to 85% and select **Save pattern**. The pattern belongs to the show. Editing it updates every layer that uses it.
3. Choose a virtual projector. Select the saved wave and click **Add layer** twice. Set the second layer's phase to 90°, speed to 6 rpm and intensity to 65%. The first wave stays still while the second completes a rotation every ten seconds.
4. Check the point budget. It includes blanked moves between layers, with room for the widest separation between shapes that rotate at different speeds. Reduce the number of active layers if the budget is exceeded.
5. Choose **Apply layers** before leaving the Designer. Close the workspace and raise the projector's intensity. Each layer's intensity scales with that master. All layers share the projector's color and aim.

Each projector has one saved stack of up to eight layers. **Apply layers** replaces that stack and sets **LayerMode** in the programmer. An empty stack stays dark. **Apply pattern** in the scan inspector switches back to the built-in selector and keeps the stack available.

When you store a cue with **LayerMode** active, recalling it uses the projector's current stack. Changing the stack affects earlier cues that use it. Rotation runs on the Visualizer's local clock and continues across cue changes. Recalling a cue does not restart rotation. The Designer preview can be at a different point in the cycle.

Remove a pattern's layers and apply the change on each projector before deleting the pattern. If you removed a projector from the patch, clear its retained layers under **Unpatched projectors** to release those references.

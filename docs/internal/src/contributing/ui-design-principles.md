# UI design principles

{{#include ../includes/human-review-disclaimer.md}}

Every visual choice in the web UI must help the operator see where they are, read the current state, or reach the next action. Operators run Nightfall in dark rooms during live shows, often on a small screen, so anything that doesn't serve one of those three jobs costs attention they need for the stage. This page lists the rules that follow from that test and the patterns that break them most often, especially in code drafted with AI help. The [writing style](writing-style.md) page covers the words, and this page covers everything else on screen.

## Give every element a reason

Before you add a border, animation, color, badge, or icon, ask what it tells the operator. A good answer names a state change, a hierarchy, or an action. "It looked too plain without it" isn't a reason, so leave the element out.

A plain screen is a good starting point. Add emphasis only where the operator's eye needs to land first, such as the primary action in a dialog or a fixture that lost its output.

## Start from a shared component

Behavior and appearance live in shared components, never in one panel or dialog. When a screen needs something a shared component doesn't offer, add a variant to the component so every caller gets it. Don't restyle one call site.

The following table lists the components to reach for first, with a link to each one's demo in the design lab:

| Need | Use | Demo |
|------|-----|------|
| An action | `Button`, `ToolbarButton`, or `ToggleToolbarButton` | [Buttons](../design-lab/index.html?component=buttons) |
| A row of panel actions | `PanelToolbar` with `ToolbarSeparator` | [Toolbars](../design-lab/index.html?component=toolbars) |
| A status or metadata label | `Badge` | [Badges](../design-lab/index.html?component=badges) |
| A message that belongs to the content | `Alert` | [Alerts](../design-lab/index.html?component=alerts) |
| Transient feedback after an action | A toast | [Toasts](../design-lab/index.html?component=toasts) |
| Nothing to show yet | `EmptyState` | [Empty states](../design-lab/index.html?component=empty-states) |
| A section the operator can hide | `Collapsible` | [Collapsibles](../design-lab/index.html?component=collapsibles) |
| A modal step or flow | `Dialog` | [Dialogs](../design-lab/index.html?component=dialogs) |
| Tabular data | `Table` or the data grid | [Data grid](../design-lab/index.html?component=data-grid) |

The [shared UI components README](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/components/ui/README.md) and the [buttons guide](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/components/ui/buttons.md) explain each component's options. The [design lab](../design-lab/index.html) shows them all, so check it before you build something new.

## Show state only when it matters

A badge, color change, or indicator is for a state the operator needs to notice, such as **Disconnected**, **Draft**, a failed output, or a clip that is playing. A state that is always true while the app runs, such as being connected or saved, gets no indicator.

- Map a domain state onto a `Badge` tone, such as `warning` or `danger`. Don't pick colors at the call site.
- Animate an indicator only while something is in flight or live, such as a running download, a playing clip, or the beat. Stop the animation when the state ends.
- Respect reduced motion. The shared components already do, so prefer their animations over your own.
- Don't add live-looking telemetry, such as pulsing dots or "Synced" labels, to content that doesn't change.

## Keep color for meaning

Nightfall uses a dark neutral palette and one accent that the operator chooses in preferences. Color draws the eye, so spend it on state and selection.

- Use the palette tokens from `webui/styles/theme.css`, such as `--accent`, `--panel`, `--raised`, `--line`, and `--muted`. Don't add hex values in components.
- Use the accent for selection, focus, and the primary action. Don't hard-code an accent color, because the operator can change it.
- Use flat fills. Don't add gradients, glows, blurred backdrops, or glass effects.
- Treat colors that come from the show, such as fixture colors or color swatches, as data. Show them where the operator needs them, and never as decoration.

## Structure with space, not boxes

Separate content with spacing, dividers, and type size before you reach for a bordered box. A panel full of identical rounded cards makes everything look equally important.

- Don't nest bordered containers inside each other.
- Give the main workspace of a panel, such as the cue list or the timeline, most of the room, and keep secondary details compact.
- Use `PanelToolbar` and `Collapsible` for structure, because they already draw the dividers and headers.
- Don't add decorative tabs, notches, or labels on the edges of containers.

## Use icons and type with purpose

Icons come from Phosphor through `@squidlab/phosphor-solid`. An icon earns its place when it makes an action faster to find, such as a toolbar button, or when it marks a state.

- Don't use emoji in controls, headings, menus, or messages.
- Keep the default icon weight. Change the weight only to show a state.
- Don't put an icon in front of every heading or list item.
- Use the monospace font for values the operator reads character by character, such as DMX addresses, IDs, counts, and timecode. Don't use it for labels or headings.
- Don't add small uppercase "eyebrow" labels above headings, such as `01 // CONFIGURATION`. The heading alone says what the section is.

## Write interface text for the operator

Interface text follows the [voice and wording](writing-style.md#voice-and-wording) rules. Use sentence case and Nightfall's own names for features, which the [concept map](../concepts/concept-map.md) lists. A few rules apply to interface text in particular:

- Describe the operator's task, not how Nightfall works inside. Don't show build tools, frameworks, store or field names, or the instructions the feature was built from. "Save 3 fixtures to the library" is better than "Persist 3 fixture records."
- Label a button with the action it takes, such as **Store cue**. Keep that label when the button is disabled, and explain why near the control, for example in its tooltip. Don't turn the label into an instruction such as "Select fixtures to store."
- Don't add a hint that repeats the button beside it. When a label needs a sentence to make sense, rename the action instead.
- Don't add reassurance or success summaries, such as "Undo puts them back" or "All done!" Close the dialog and let the result show on screen.
- Don't add slogans, greetings, or selling words, such as "seamless," "powerful," or "supercharge."

## Run multi-step actions in a dialog

An action with more than one step gets one entry button in the panel. The steps, such as download, review, and confirm, run inside a task `Dialog`. Don't add two buttons that start variants of the same action. Pick one entry point and let the dialog ask for the choice.

The [dialog presentation README](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/components/ui/dialog/README.md) explains dialog kinds, the footer layout, and how each kind closes.

## Open panel settings from the tab menu

A panel's settings open from **Settings…** in its tab menu, not from a gear in the toolbar. The operator then finds them in the same place on each panel, and the toolbar keeps its room for actions.

To offer the menu item, declare `OPEN_PANEL_SETTINGS_CAPABILITY` in the panel's definition and register a handler for it that opens the settings. Register the handler only while the panel has something to configure. The [web UI architecture](../architecture/web-ui.md) page explains panel capabilities.

## Review checklist

Check a new screen or component against the following table before you open a pull request:

| Check | Passes when | Red flag |
|-------|-------------|----------|
| Reason | Every border, color, animation, and icon shows state, hierarchy, or an action. | Decoration added because the screen looked plain. |
| Shared components | The screen uses shared components, and new behavior went into them. | Restyled buttons, hand-drawn dividers, or a one-off dialog. |
| State | Badges and indicators appear only for states the operator must notice. | A pulsing dot or "Ready" badge on something that never changes. |
| Color | Colors come from theme tokens and the operator's accent. | New hex values, gradients, glows, or blur. |
| Containers | Spacing and type size create the hierarchy. | Cards inside cards, or a grid of identical bordered boxes. |
| Icons and type | Phosphor icons where they speed up an action, monospace only for values. | Emoji, an icon on every heading, monospace eyebrows. |
| Text | Labels name the operator's action in Nightfall's terms. | Internal names, stack details, reassurance, or selling words. |
| Flows | One entry button opens a dialog for multi-step actions. | Several buttons for variants of one action. |
| Settings | Panel settings open from the tab menu. | A settings gear in the panel toolbar. |

If a design choice exists only to show that someone knew how to build it, remove it.

## Related topics

- [Writing style](writing-style.md)
- [Web UI architecture](../architecture/web-ui.md)
- [Shared UI components README](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/webui/components/ui/README.md)

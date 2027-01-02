# Welcome to Nightfall

{{#include includes/human-review-disclaimer.md}}

Nightfall is a lighting controller for building looks, playing cue sequences and effects, and synchronizing lighting with a timeline. Use the 3D Visualizer to work before connecting a lighting rig.

Visit [nightfall.live](https://nightfall.live) for the project and [Downloads](https://nightfall.live/downloads) for available builds. This guide describes the desktop application and its connected web UI. The browser demo runs locally in your browser with a curated show; it does not connect to lighting hardware and is not a substitute for saving a desktop showfile.

Start with [Your first show](user-guide/getting-started.md), then keep the [panel guide](user-guide/panels/index.md) nearby. Flows are experimental and are outside the first-release workflow covered here.

To learn how Nightfall works inside, or to change it, read the [Developer Guide](developer-guide/index.html).

## The working model

1. **Patch fixtures** so Nightfall knows their attributes, modes, and addresses.
2. **Select fixtures** and set values in the **Programmer** to build a look.
3. **Store cues** in a **Sequence** to keep those looks and their transition timing.
4. **Create a Clip** to give a sequence or effect playback controls.
5. **Arrange actions on a Timeline** when playback should follow time.
6. **Save the showfile** to preserve your work.

The programmer is live. Its values can continue to affect output after you store a cue. Clear it before checking playback so you see what the stored cue produces.

## Find your way around

Click the top-toolbar Search icon, or press **Ctrl+Shift+P** (**Cmd+Shift+P** on macOS), to open the Command Palette. Search for a panel by the names in this guide. The palette also finds show objects. Contextual editors such as Cue Editor and Timeline open from their respective lists.

Drag panel tabs to rearrange the workspace, group tabs together, or split an area. Some panels begin collapsed along a window edge; open them from the palette to expand them. Reopen a closed panel from the palette. Layout controls let you save and restore arrangements.

Keep **Properties** open beside the panel you are using. It follows the active panel and its selected object; an empty Properties panel often means there is no applicable selection.

Tables commonly offer search, filters, and a column-visibility menu. If an object appears to be missing, clear the search and filters first. Click an editable cell and press Enter or double-click it to edit; confirm the edit with Enter. Row selection, fixture selection, and the active cell serve different purposes, so watch which rows are highlighted before bulk operations.

## Saving and recovery

Use the application menu's **Save Showfile** action. **Open Showfile** opens the **Showfiles** dialog, which lists saved shows and their available revisions and drafts. Saving records the show; saving a layout alone does not save fixture programming.

When Nightfall asks **Resume your work?**, check the show name and timestamps before choosing.

- **Load Draft** restores your unsaved edits and leaves the saved version unchanged.
- **Keep Saved** opens the saved version. Once it opens, you lose any edits that were only in the draft. Cancelling validation leaves the draft untouched. If Nightfall detects a damaged save, choose **Open draft** in the warning. If the load fails and you return to the recovery prompt, choose **Load Draft**.
- **Manage showfiles** opens the picker so you can create or open another show.

To keep both versions, load the draft and save it under a new name, for example `save recovered-show`. You can also open earlier saves in the showfile picker.

Before a show opens, Nightfall validates its saved files. For a large show this can take a while, and **Open anyway** opens the show without waiting. If the latest save is damaged, a message offers the save before it. If audio, images, or other files the show uses are missing or have changed, the message lists the files, and **Open anyway** opens the show so that you can replace them.

To delete a show, hover its row in **Showfiles** and click the trash icon. The show, its draft, and its earlier saves move to **Recently deleted** at the bottom of the picker, where **Restore** brings them back for 7 days. If another show has taken the name since, Nightfall offers to restore the show under the next free name. **Empty trash** removes deleted shows permanently right away. The show that is currently open cannot be deleted; open another show first.

Shows from earlier versions of Nightfall are converted the first time this version starts. Nightfall asks first, and keeps the originals in **Recently deleted** for 7 days under names such as "Tour, before conversion". Earlier versions of Nightfall cannot open converted shows.

For a display that stops updating, first check the connection indicator. Allow a few seconds for a newly opened UI to connect. See [Status Display](user-guide/panels/status-display.md), [Console](user-guide/panels/console.md), and [Instrumentation](user-guide/panels/instrumentation.md) when diagnosing a problem.

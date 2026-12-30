# I/O Transports

{{#include ../../includes/human-review-disclaimer.md}}

I/O Transports configures the physical transport targets used by patch routing. Open it from the Command Palette.

## Network DMX

**Network input** and **Network output** enable the respective network DMX directions. Add an output target with a unique ID, select its protocol and delivery mode, and enter an IP when that mode requires one. Review the validation/status cell before adding it. The interface summary helps identify the available network adapters.

When several devices send the same input universe, Nightfall combines them the way lighting nodes do instead of following whichever packet arrived last. For sACN, the sender with the highest priority wins, and senders sharing that priority merge highest-takes-precedence per channel. A sender that goes quiet for 2.5 seconds, or stops its stream, drops out so the next one takes over: a backup console at a lower priority takes control when the main console stops. Art-Net carries no priority, so all Art-Net senders on a universe merge highest-takes-precedence, and one that stays quiet for 10 seconds drops out.

Art-Net and sACN targets are destinations for DMX data. Connect them to the appropriate console channels through [Patch](patch.md) DMX routes. A configured target does not by itself route every universe to it. Check send failures and output status when diagnosing a destination.

### Universe sync

Nightfall sends every output universe once per output cycle, one after another. Each node applies its universe as soon as the packet arrives, so a pixel effect spread over several universes can briefly show parts of two different frames. Sync fixes this on nodes that support it. Nightfall sends a sync packet after each cycle, and those nodes hold new data until it arrives, then update all their outputs at once. Turn it on in **Settings > Network > Output**:

- **Art-Net sync** broadcasts an ArtSync packet on the output interface's subnet after each cycle. Art-Net only allows ArtSync as a broadcast, so it doesn't reach nodes behind a router. Nodes without sync support ignore it. A node that supports it goes back to applying data on arrival a few seconds after ArtSync stops.
- **sACN sync** marks sACN data for synchronization on the **sACN sync universe** (1 by default) and sends the sync packet there. Receivers join that universe on their own. Unicast destinations get their own copy of the sync packet.

Leave sync off unless your nodes support it. A receiver that supports sync holds data until the sync packet arrives, so if the network drops sync packets, for example when a switch filters the sync universe's multicast group, its output freezes or stutters.

## External control

**External control** allows remote clients to reach the engine's control interface. It starts off. When enabled, **Interface** defaults to **All**; choose a specific IPv4 network interface to limit where remote clients can connect. Local access through `127.0.0.1` stays available.

Changes apply immediately and connected clients may reconnect. If a selected adapter is missing, the engine stays accessible locally and shows an error instead of opening every interface. These are settings for this computer, separate from the showfile, so loading a show does not enable external control. Enable remote access only on a trusted network.

### Open on another device

While External control is on, the section lists a link for each network address another device can use, such as `http://192.168.1.20:3030/`. Select a link to copy it. Point at the QR code button, or select it on a touch screen, to show a QR code. Scanning it opens Nightfall on the phone or tablet and pairs it in one step, because the code also carries the PIN. A copied link leaves the PIN out, so whoever opens it still has to enter the PIN.

When developing Nightfall, the link points at the Vite dev server, which only accepts other devices when started with `--host`.

### Pairing PIN

A phone, tablet or other computer must enter the **Pairing PIN** shown under External control before it can control the show. The computer running Nightfall never needs it. Each device enters the PIN once: it stays paired, and reconnects on its own after a network drop, until Nightfall restarts. The PIN stays the same until Nightfall restarts or you select **New PIN**, which also signs out every paired device. A backup server and its primary stay paired with each other across restarts and **New PIN**, see [Failover](#failover). After five wrong PINs, a device must wait before trying again, and the wait grows with each further miss.

The PIN keeps casual visitors on your network out; it does not protect against an attacker on it. Nightfall serves other devices over plain HTTP, so anyone who can watch network traffic can capture the PIN or a paired device's session and take control. Use External control only on networks you trust.

## AI agents

**AI agents** lets AI agents such as Claude drive the desk through the Model Context Protocol (MCP). It starts off. Each agent connects with its own token, which you create here:

1. Turn on **AI agents**. The section shows the address agents connect to, such as `http://localhost:3030/mcp`.
1. Select **New token**, name it after the agent or computer that uses it, and choose whether it may change the show. A token without **Allow changes** only reads the show.
1. Select **Create token** and copy the token. Nightfall shows it only once.

**Copy Claude Code command** copies a ready-made command that connects Claude Code on this computer. **Revoke** cuts off one token's agent at once. Turning **AI agents** off stops every agent but keeps the tokens.

An agent's changes are live on the rig, and each one is a step in the [Undo Stack](undo-stack.md) named after its token. Tokens are settings for this computer, separate from the showfile. An agent on another computer also needs **External control** turned on. Its token travels over plain HTTP like the pairing PIN, so use it only on networks you trust. [Working with AI agents](../ai-agents.md) covers scopes, connecting other agents, and working alongside one.

## Failover

A backup server is a second computer running Nightfall that keeps a copy of the show on the primary computer, ready to take over if the primary fails.

To set one up:

1. On the primary, turn on **External control** and note its address and **Pairing PIN**.
1. On the backup, open the **Showfiles** dialog, which also appears when Nightfall starts, and enter the primary's address, such as `192.168.1.20:3030`, under **Follow a primary**. Use the port the primary's backend listens on.
1. Enter the primary's PIN and select **Follow primary**. A primary on the same computer does not need a PIN.

The backup first checks that the primary answers, runs a Nightfall version it can pair with, and accepts the PIN. If it does not, the backup stays as it was and says why, such as a wrong PIN, an address it cannot reach, or which computer to update. Once it accepts, the two computers share a key that keeps them paired with each other, so neither needs a PIN again, even after a restart, a takeover or **New PIN**. Only **Leave the pair** on either computer ends that.

While it follows the primary, the backup:

- Copies the primary's live show, including unsaved changes, within a few seconds of each change.
- Follows what the primary is playing: running clips and their cues, levels and speeds, the tempo and its beat, timeline playback, master levels, faders and the programmer. Clip, fader, master, tempo, timecode and programmer changes made on the primary's screens, keyboard and controllers reach the backup as they happen, and the backup also checks its playback against the primary's about twice a second. After a show change is copied, the backup picks playback up again where the primary is.
- Keeps its timeline audio silent until it takes over.
- Sends sACN one priority below the show's **sACN priority**, so sACN receivers listen to the primary while both are sending, and switch to the backup on their own if the primary's stream stops.
- Mutes Art-Net and USB DMX, which have no priority to let the primary win.
- Shows a banner on every connected device and refuses changes made there, including MIDI and OSC controllers mapped in the show. Panel layouts can still be arranged.
- Copies assets the show uses from outside its folder, such as audio files, fixture profiles and FX modules, so the backup can play them after it takes over.

The backup keeps the copied show, with the audio, fixture files and other assets it uses, in a `failover` folder in its app data folder, apart from its own showfiles. Its working draft and anything saved while it runs the copied show, such as after a takeover, also stay there, so a backup never adds to or overwrites its own showfiles. Saving the copied show under a new name makes it one of this computer's own showfiles.

To take over, select **Take over** in the banner or under **Failover**. The backup stops following the primary and outputs the copied show at the show's own priority on every transport. If the primary is still running, the backup asks it to step down, and within a few seconds it becomes the backup's backup, so the two never keep sending the same universes at the same priority.

To stop being a backup without taking over, select **Leave the pair** in the banner or under **Failover**, or open or create a show from the **Showfiles** dialog. **Leave the pair** closes the copied show without ever sending it and returns to the welcome screen. Opening a show replaces the copied show.

The backup role is a setting for this computer, separate from the showfile, and stays in place after a restart. The two computers stay paired with each other across restarts. If the banner says the primary needs its pairing PIN again, for example because the primary paired a different backup, enter its PIN under **Failover** and select **Pair again**.

When a computer that belongs to a pair starts, it shows a **Failover** dialog instead of asking which show to open. Like the **Failover** section, it lists both computers, the primary and the backup, with **this machine** in place of this computer's address:

- On a backup, the dialog shows its link to the primary, such as waiting for the primary to open a show, and opens Nightfall on its own once the backup holds the primary's show. You can also **Take over**, or **Leave the pair** to return to the welcome screen and open a show of its own.
- On a primary, the dialog shows how its backup is doing. Select **Continue as primary** to open a show, which the backup then follows. If this computer last ran the pair's show, as after a takeover, it opens that show again from the `failover` folder; otherwise it asks which show to open as usual. If the backup took over while this computer was away and should keep the show, select **Follow** with its address instead; no PIN is needed. If the backup took over and is running, this computer steps down on its own and the dialog switches to the backup's view.

**Leave the pair**, in the dialog, the banner or under **Failover**, makes this computer run on its own and forget the other computer and the key they share, so pairing them again needs the PIN. A primary keeps its show open and sending. A backup closes the copied show without sending it and returns to the welcome screen. When the primary leaves, its backup is told within a second and does the same: it leaves the pair, closes the copied show and returns to the welcome screen. When the backup leaves, it tells its primary, which forgets it and keeps running without a backup.

When you take over, the backup keeps playing what the primary was playing. While the backup loads a newly copied show, its banner says it is loading the primary's show.

### Automatic takeover

The backup checks on the primary twice a second. When **Take over automatically** is on, which it is by default, the backup takes over on its own once the primary has not answered for 3 seconds. **Failover** then says when it took over. The setting belongs to the computer and is offered while it is a backup; a primary keeps its setting for whenever it becomes a backup again. If the backup receives sACN on a universe the primary sends, it does not take over while the primary's sACN still arrives, since the primary is then still running and only the network between the two computers failed.

A backup only takes over on its own after it has reached the primary and loaded its show since it last started.

The top of **Failover** lists the pair, one row per role, with **this machine** for this computer and the other computer's name, state and latency, for example `BACKUP Booth Mac: synchronized, 2 ms latency`. A row shows the other computer's address until that computer answers with its name, or when both computers have the same name:

- **Synchronized**: the backup holds the primary's current show and live state.
- **Pending sync**: the backup answers but has not copied the primary's live state recently, as while it loads a show; the time it was last in step follows.
- **Waiting for a show**: the primary has no show open yet.
- **Unreachable**: the other computer does not answer.
- **Also sending as primary**: both computers send output. On the one that should stop, open the **Showfiles** dialog and follow the other as its primary.
- **Incompatible version**: the two computers run Nightfall versions that cannot pair. **Failover** says which computer to update.
- **Standalone**: no backup follows this computer.

Update Nightfall on both computers of a pair together. Most updates change what the two exchange, and versions that cannot pair say so instead of working with data they might misread. While the versions differ, the backup copies nothing from the primary and does not take over on its own, even if the primary then stops. **Take over** still works and sends the last show the backup copied. Once both computers run the same version, the backup follows the primary again without a PIN.

A takeover, and an old primary stepping down, also show a message on every connected device. If a device loses its connection to the primary, the connection message offers **Open the backup**, which opens the backup's address.

When the old primary comes back, the computer that took over asks it to step down within a few seconds. The old primary also checks its backup before sending anything, when it can reach it. Either way, it becomes the backup's backup: it stays silent, refuses changes, and follows the new primary. It needs no PIN for this, since the two still share their key, but it can only reach the new primary while **External control** is on there. To swap the roles back, take over on the old primary.

If the backup itself loses the network, it cannot tell that apart from the primary failing and takes over too. When the network returns, the computer that took over last keeps the show, and the other steps down. Turn off **Take over automatically** if you would rather decide every takeover yourself.

## USB

Choose a detected USB device for an output target, give the target a unique ID, and enable **USB output** when ready. Review Missing device or duplicate-device status before attempting output. If no device is listed, check the physical connection and host access to the device.

Nightfall supports these USB DMX interfaces:

- **uDMX** and compatible clones. The built-in `udmx` target uses the first uDMX it finds.
- **Enttec DMX USB Pro** and compatible clones. These appear as an FTDI USB serial adapter. Add a target for the device; Nightfall checks whether it is a USB Pro before sending DMX to it.
- **Open DMX** dongles (Enttec Open DMX USB and clones such as the DoReMiDi USB-DMX). These also appear as an FTDI USB serial adapter. An FTDI device that does not answer as a USB Pro is driven as Open DMX, so only select one that is a DMX interface, not a generic USB serial cable.

### Adapters on a different port

Nightfall saves each USB output with its adapter's serial number and the USB port it is plugged into. If you move an adapter to another port, output follows it and its status reads **Moved**. Select **Update port** to save the new port.

### Adapters that share a serial number

Some low-cost adapters all report the same serial number. Nightfall tells these adapters apart by the USB port they are plugged into, and the USB section shows a warning naming their ports. To keep each output on the right adapter:

- Assign each adapter to its output while it is plugged into the port you plan to use.
- Keep each adapter in that port. Label the cables if they are easy to swap.

When an output's adapter is not on its saved port and another adapter with the same serial number is plugged in somewhere else, the output stays off and its status reads **Not on its port**. If that adapter belongs to the output, select **Update port**.

If a show has two outputs saved for adapters with the same serial number and only one of them is plugged in, on a port neither output was saved with, Nightfall cannot tell which output it belongs to. Both outputs stay off, their status reads **Choose adapter**, and a notification asks which output the adapter drives. Select the output in the notification, or select **Use adapter** on the output's row in I/O Transports.

Keep physical output off while rehearsing changes that should only affect the visualizer. Test one fixture and destination first, then expand the routing. Use [Console DMX](console-dmx.md) to separate programming problems from transport problems.

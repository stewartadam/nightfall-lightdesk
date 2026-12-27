# Port conflicts at startup

{{#include ../includes/human-review-disclaimer.md}}

The desktop app starts an engine that listens on one port of the computer. When the app can't have that port, it starts no engine, and its window explains why and offers a way forward. The headless server has no window, so it logs the reason and exits.

This page records what the desktop app must do in each case and why. Read it before you change the port check, the dialog, or how the app treats another program on its port.

## Problem

A window reaches its engine through the port. If another program already listens there, a window that connected anyway would show that program's show or fail without a reason. An operator who starts Nightfall twice, or whose earlier instance froze, needs to see what holds the port and how to get it back.

## Users and goals

The following table lists who meets a port conflict and what each needs:

| User | Goal |
|------|------|
| Operator who started Nightfall twice | Learn that another instance is running, and close it from the dialog without losing its unsaved changes. |
| Operator whose earlier instance froze | End the frozen instance from the dialog, knowing that its unsaved changes are lost. |
| Operator with another application on the port | Learn that another application uses the port, so they can quit it. |
| Developer who runs several builds | Never see one build's window show another build's engine. |

## Requirements

### Checking the port

- The window opens to the startup splash before the port is checked, so the dialog appears in the app's own window and theme.
- The app checks the port on every address that `localhost` stands for, because some systems let two programs listen on one port at different addresses.
- A taken port is tried three more times, one second apart, so restarting Nightfall doesn't fail while the old instance closes.
- The app never picks another port on its own. Other devices and saved addresses point at the configured port.
- A free port stays reserved from the check until the engine listens on it, so two instances that start together can't both pass.
- While no engine runs, the window sends nothing to the port.

### Scenarios

The following table lists each case, how to reproduce it with the `port_holder` example, and what the dialog must do:

| Scenario | Reproduce with | Expected behavior |
|----------|----------------|-------------------|
| Another instance that responds | A second `nightfall-headless` or desktop app | **Quit Other Instance** closes it after a confirmation, and this instance starts. |
| Instance that closes slowly | `quits-slowly` | The app waits up to ten seconds for the port, then starts. |
| Instance that can't save its draft | `refuses-to-quit` | The force quit step shows the instance's reason. The instance keeps running until the operator decides. |
| Instance that ignores the quit command | `ignores-quit` | After ten seconds, the force quit step says that it did not respond. |
| Instance that agrees to quit and then hangs | `hangs-while-quitting` | After ten more seconds, the force quit step says that it did not respond. |
| Frozen instance | `kill -STOP <pid>` on a real instance | The app recognizes it by its process name and treats it like one that ignores the quit command. |
| Another application | `web-server`, `other-websocket`, `silent` | The dialog says that another application uses the port and names its process. It offers no way to quit it. |
| Program on every network interface | Any case with `<port> 0.0.0.0` | Same as the case's row. |
| Port that the system refuses | `NIGHTFALL_PORT=81` without privileges | The dialog shows the system's reason. |

[Testing a taken port](https://github.com/stewartadam/nightfall-lightdesk/blob/develop/CONTRIBUTING.md#testing-a-taken-port) in CONTRIBUTING.md explains how to run the example.

### The dialog

- A port that another program holds gets the title **Port conflict**. A port that the system refuses gets **Could not start the Nightfall engine**, with the system's reason below the explanation.
- The body says whether another instance of Nightfall or another application holds the port. A list below it gives the details that help the operator find that program: the port, then the showfile the other instance has open, or the name and process ID of the other application.
- A detail the app can't learn is left out. A frozen instance doesn't name its showfile, and the system doesn't always name the process.
- **Quit** sits alone on the left side of the dialog, apart from the actions that deal with the conflict. On the right are **Quit Other Instance**, when another Nightfall holds the port, and then **Try Again**. **Try Again** is the default action and only ever checks the port again.
- A button whose action is under way keeps its label and shows a spinner. The other actions are disabled until the outcome arrives, except **Quit**.
- The dialog can't be dismissed, because the app has nothing to show without an engine.

### Quitting the other instance

- **Quit Other Instance** asks for confirmation first, because the other instance's lighting output stops.
- The other instance gets the same quit command that its own menu sends, so it saves its draft before it closes. Every version since the first beta understands this command.
- An instance that doesn't quit opens a separate force quit step. The step explains what happened and offers **Cancel** and **Force Quit**. The explanation never appears beside **Try Again**, where it would suggest that **Try Again** asks the instance again.
- **Cancel** returns to the dialog without the explanation. A later attempt shows only its own outcome.
- **Force Quit** ends every program that listens on the port, without letting it save. The step warns that unsaved changes are lost, and it is offered only after the instance had the chance to quit.
- If the system doesn't let the app end the instance, the step shows the system's reason.

### Recognizing Nightfall

- A program is another instance of Nightfall when it sends an engine's first message, or when the process that listens on the port has a name that starts with `nightfall`. The name covers a frozen instance, which sends nothing.
- The other instance names its open showfile in the state it sends when the app asks for a resync, as any client does.
- The app offers to quit or force quit only a program it recognizes as Nightfall. It never ends another application.
- Programs can share a port number on different addresses. Force quit ends only the processes named like Nightfall. When none has such a name, it ends the port's single process, and refuses if several hold the port.
- A window connects only to an engine that accepts the ID of its own launch, so it can't show another instance's show even if the port check is wrong.

## Out of scope

The following items are deliberately left out:

- The dialog in a browser tab. A browser loads the web UI from the engine itself, so it can't open without one.
- Choosing another port from the dialog.
- Naming the other application in the dialog.
- Waiting for an update that the other instance installs when it quits.

## In the code

| Concept | Where to look |
|---------|---------------|
| Port check, retries, and reservation | `crates/websocket/src/port_check.rs` |
| Recognizing, quitting, and force quitting another instance | `crates/websocket/src/other_engine.rs` |
| Start status and the commands the dialog calls | `desktop/app-tauri/src/engine_start.rs` |
| Dialog and its steps | `webui/components/shell/startup/engine-start-dialog.tsx` |
| Status store in the web UI | `webui/lib/desktop-engine-start.ts` |
| Stand-in programs for each scenario | `crates/websocket/examples/port_holder.rs` |
| Browser test of the dialog | `webui/e2e/desktop-startup.spec.ts` |

## Related topics

- [How the pieces fit together](../architecture/system-overview.md#desktop-app)

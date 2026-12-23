# Working with AI agents

{{#include ../includes/human-review-disclaimer.md}}

AI agents such as Claude can drive Nightfall through the Model Context Protocol (MCP). An agent can patch fixtures and import MVR rigs, program looks with the same command line you type, record cues, map MIDI and OSC controls, and run the show by starting clips and setting masters. Everything an agent changes is live on the rig, as if you had done it yourself.

Agent access starts off. You turn it on for this computer and give each agent its own token, which decides what that agent may do.

## Give an agent access

1. Open the **I/O Transports** panel from the Command Palette and turn on **AI agents**.
2. Choose **New token**, name it after the agent or computer that uses it, and choose whether it may change the show.
3. Choose **Create token**. Nightfall shows the token once. Copy it now, because it can't be shown again.

To connect Claude Code on the same computer, choose **Copy Claude Code command** and run the copied command in a terminal. Other agents that connect over HTTP take the endpoint shown under **AI agents**, such as `http://localhost:3030/mcp`, with the token sent as `Authorization: Bearer <token>`.

**Revoke** a token to cut off its agent at once. Turning **AI agents** off stops every agent but keeps the tokens for later.

## What a token allows

A token either only reads the show or also changes it. **Allow changes** decides which when you create the token. It can't be changed later, so create a new token for an agent that needs more.

| Token | What the agent can do |
|-------|-----------------------|
| Read only | See the patch, clips, cues, groups, Blueprints, the programmer, DMX output and controller mappings |
| Allow changes | Everything a read-only token can, plus run playback, program and record cues, patch fixtures, import MVR rigs, and edit MIDI and OSC mappings |

An agent can't save or load shows or quit Nightfall from the command line, and it can undo only its own changes.

## Agents that only run local servers

Some agents only start MCP servers as programs on the same computer and talk to them over standard input and output. `nightfall-cli mcp` connects those agents to the desk: it passes each request on to the running Nightfall and hands the answer back. Nightfall must already be running. Every desktop installer includes `nightfall-cli`; [Command-line tool](command-line.md) says where it is on each system. Give the agent the token in the `NIGHTFALL_AGENT_TOKEN` environment variable.

For example, an agent configured with a JSON list of servers takes an entry like this:

```json
{
  "mcpServers": {
    "nightfall": {
      "command": "nightfall-cli",
      "args": ["mcp"],
      "env": { "NIGHTFALL_AGENT_TOKEN": "<token>" }
    }
  }
}
```

Use the full path to `nightfall-cli` when it isn't on your `PATH`, such as `/Applications/Nightfall.app/Contents/MacOS/nightfall-cli` on macOS. Add `"--url", "<endpoint>"` to the arguments when the desk runs on another computer.

## Working alongside an agent

- An agent edits the same programmer you do. Clear the programmer, or agree who is programming, before handing over.
- Each change an agent makes is one step in the **Undo Stack**, named after its token. The agent can undo its own latest change, and you can undo any of them.
- When an agent learns a MIDI or OSC control, it waits for you to touch the control. While it waits, controllers don't fire their actions, as in mapping mode. Touch the control only after the agent says it is listening.
- An agent that already knows a controller's notes, CCs or OSC addresses can map the whole controller at once, without you touching it. The batch is one step in the **Undo Stack**.
- An agent sets a level once. It doesn't move faders smoothly, so use a clip or cue with a fade for gradual changes.

## When an agent can't connect

- **The token isn't valid.** The token was revoked or mistyped. Create a new one.
- **AI agent access is off.** Turn on **AI agents** in the **I/O Transports** panel.
- **The desk can't be reached.** Check that Nightfall is running. An agent on another computer also needs **External control** turned on so the desk accepts remote connections.

## Related topics

- [Basic command syntax](commands.md)
- [Controllers and keybindings](controller-mapping.md)
- [Patching fixtures with DMX](dmx-patching.md)
- [Undo Stack](panels/undo-stack.md)

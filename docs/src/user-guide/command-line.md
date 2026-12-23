# Command-line tool

{{#include ../includes/human-review-disclaimer.md}}

The `nightfall-cli` command sends commands to a running Nightfall from a terminal. It speaks the same command language as the top-toolbar command input, so you can type commands interactively or pipe a script of commands into it. Every desktop installer includes it, and app updates replace it along with the app.

## Find the tool after installing

Where the installer puts the tool depends on the platform:

| Platform | Location | On `PATH` |
| --- | --- | --- |
| macOS | `/Applications/Nightfall.app/Contents/MacOS/nightfall-cli` | No. Add a link as described below. |
| Windows | `nightfall-cli.exe` in the Nightfall install folder, `%LOCALAPPDATA%\Nightfall` by default | Yes. The installer adds the install folder to your user `PATH`, and uninstalling removes it. Open a new terminal after installing. If your organization blocks PowerShell, add the folder to `PATH` yourself. |
| Linux (`.deb` or `.rpm`) | `/usr/bin/nightfall-cli` | Yes |
| Linux (AppImage) | Inside the AppImage | No. Install the `.deb` or `.rpm` package to use the tool. |

On macOS, link the tool into `/usr/local/bin`, which is on the default `PATH`. The first command creates the folder on Macs that don't have it yet:

```shell
sudo mkdir -p /usr/local/bin
sudo ln -sf /Applications/Nightfall.app/Contents/MacOS/nightfall-cli /usr/local/bin/nightfall-cli
```

The link points into the app, so it keeps working after Nightfall updates itself.

## Send commands

Start Nightfall first. The tool connects to the app on the same computer, on port 3030 unless you changed it.

Run `nightfall-cli` with no arguments to type commands at a prompt. Press Enter to submit a command. Press <kbd>Ctrl</kbd>+<kbd>C</kbd> on an empty line, or <kbd>Ctrl</kbd>+<kbd>D</kbd>, to quit.

To run a script, pipe it into the tool. It submits the commands in order and exits when they're done. If Nightfall rejects a command, the tool stops there, reports the error, and skips the rest:

```shell
printf 'fixture 1 @ 100\nclip 1 start\n' | nightfall-cli
```

If Nightfall listens on another port, set `NIGHTFALL_PORT` for the tool too, for example `NIGHTFALL_PORT=4000 nightfall-cli`.

## Connect AI agents

`nightfall-cli mcp` connects AI agents that only start MCP servers as local programs to a running Nightfall. [Working with AI agents](ai-agents.md) explains how to set one up.

## Related topics

- [Basic command syntax](commands.md)
- [Working with AI agents](ai-agents.md)
- [Console](panels/console.md)

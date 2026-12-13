// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, For, onCleanup, Show } from "solid-js";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../../../components/ui/dialog";
import { Checkbox, Input } from "../../../components/ui/form-controls";
import { ToggleSwitch } from "../../../components/ui/toggle-switch";
import { Button } from "../../../components/ui/visual-language/button";
import { getBackendUrl } from "../../../lib/api";
import { writeClipboardText } from "../../../lib/clipboard";
import {
  commandFailureMessage,
  commandOutputValue,
  commandSucceeded,
} from "../../../lib/command-result";
import { commandClient } from "../../../lib/engine-commands";
import { getLogger } from "../../../lib/logger";
import { useStore } from "../../../lib/use-nanostore";
import { $agentAccessState } from "../../../state/settings";
import {
  AgentScope,
  type AgentTokenCreated,
  type AgentTokenInfo,
} from "../../../types";

const log = getLogger(import.meta.url);

/** Scopes in the order settings list them, with what each lets an agent do. */
const SCOPES: { scope: AgentScope; label: string; description: string }[] = [
  {
    scope: AgentScope.Read,
    label: "Read",
    description: "See the patch, playbacks, cues and other show data",
  },
  {
    scope: AgentScope.Control,
    label: "Control",
    description: "Fire clips and cues, set masters and tempo",
  },
  {
    scope: AgentScope.Program,
    label: "Program",
    description: "Change the programmer and record cues",
  },
  {
    scope: AgentScope.Patch,
    label: "Patch",
    description: "Patch fixtures and edit controller mappings",
  },
];

/** Returns the user-facing names of a token's scopes. */
function scopeNames(scopes: AgentScope[]): string {
  return SCOPES.filter((entry) => scopes.includes(entry.scope))
    .map((entry) => entry.label)
    .join(", ");
}

/** Builds the command that adds this desk to Claude Code with a token. */
function claudeCodeCommand(endpoint: string, token: string): string {
  return `claude mcp add --transport http nightfall ${endpoint} --header "Authorization: Bearer ${token}"`;
}

/** Every scope, which a new token starts with. */
const ALL_SCOPES = SCOPES.map((entry) => entry.scope);

/**
 * Turns AI agent access on or off and manages the tokens agents connect with. Each token
 * names the agent that uses it and the scopes it grants. Its secret is shown once, when it is
 * created, and a token can be revoked at any time.
 */
export function AgentAccessSettings() {
  const state = useStore($agentAccessState);
  const [creating, setCreating] = createSignal(false);
  /** Full URL agents on this computer connect to. */
  const endpoint = () => `${getBackendUrl()}${state().endpoint_path}`;

  return (
    <Show when={state().available}>
      <section class="border-b border-gray-800 p-3" aria-label="AI agents">
        <ToggleSwitch
          label="AI agents"
          ariaLabel="Allow AI agents"
          checked={state().enabled}
          onChange={(enabled) =>
            commandClient.emit("AgentAccessCommand", {
              type: "SetEnabled",
              data: { enabled },
            })
          }
        />
        <p class="mt-2 text-xs text-gray-400">
          Let AI agents such as Claude drive this desk over MCP at{" "}
          <span class="font-mono text-gray-200">{endpoint()}</span>. Each agent
          connects with a token, and its changes are live on the rig.
        </p>
        <Show when={state().enabled}>
          <ul class="mt-2 space-y-2" aria-label="Agent tokens">
            <For each={state().tokens}>
              {(token) => <AgentTokenRow token={token} />}
            </For>
          </ul>
          <Button type="button" class="mt-2" onClick={() => setCreating(true)}>
            New token…
          </Button>
        </Show>
        <Show when={state().error}>
          {(error) => (
            <p class="mt-2 text-xs text-red-300" role="alert">
              {error()}
            </p>
          )}
        </Show>
        <CreateAgentTokenDialog
          isOpen={creating()}
          endpoint={endpoint()}
          onClose={() => setCreating(false)}
        />
      </section>
    </Show>
  );
}

/** One token: its name and scopes, with a button to revoke it. */
function AgentTokenRow(props: { token: AgentTokenInfo }) {
  /** Revokes the token, so agents using it are turned away. */
  const revoke = () =>
    commandClient.emit("AgentAccessCommand", {
      type: "RevokeToken",
      data: { id: props.token.id },
    });

  return (
    <li class="flex items-center justify-between gap-2 rounded bg-gray-900 px-2 py-1.5 text-xs">
      <div class="min-w-0">
        <div class="truncate text-gray-100">{props.token.name}</div>
        <div class="text-gray-400">
          {scopeNames(props.token.scopes) || "No access"}
        </div>
      </div>
      <Button
        type="button"
        size="compact"
        variant="danger"
        aria-label={`Revoke token for ${props.token.name}`}
        onClick={revoke}
      >
        Revoke
      </Button>
    </li>
  );
}

/**
 * Asks for a token's name and scopes and creates it, then shows the secret once with
 * buttons to copy it or a ready-made Claude Code command.
 */
function CreateAgentTokenDialog(props: {
  isOpen: boolean;
  endpoint: string;
  onClose: () => void;
}) {
  const [name, setName] = createSignal("");
  const [scopes, setScopes] = createSignal<AgentScope[]>(ALL_SCOPES);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [secret, setSecret] = createSignal<string | null>(null);
  const [copied, setCopied] = createSignal<string | null>(null);
  let copiedTimer: number | undefined;
  onCleanup(() => window.clearTimeout(copiedTimer));

  /** Closes the dialog and forgets the form and the secret. */
  const close = () => {
    setName("");
    setScopes(ALL_SCOPES);
    setError(null);
    setSecret(null);
    setCopied(null);
    props.onClose();
  };

  /** Adds or removes one scope from the new token. */
  const toggleScope = (scope: AgentScope, checked: boolean) =>
    setScopes((current) =>
      checked
        ? [...current, scope]
        : current.filter((entry) => entry !== scope),
    );

  /** Copies text, marking `key` as copied for a moment. */
  const copy = async (key: string, text: string) => {
    try {
      await writeClipboardText(text);
      setCopied(key);
      window.clearTimeout(copiedTimer);
      copiedTimer = window.setTimeout(() => setCopied(null), 1500);
    } catch (failure) {
      log.warn("Failed to copy to the clipboard", failure);
    }
  };

  /** Creates the token and shows its secret, or shows why the desk refused. */
  const create = async () => {
    setBusy(true);
    setError(null);
    try {
      const result = await commandClient.invoke("AgentAccessCommand", {
        type: "CreateToken",
        data: { name: name(), scopes: scopes() },
      });
      const created = commandOutputValue(result) as
        | AgentTokenCreated
        | undefined;
      if (commandSucceeded(result) && created) {
        setSecret(created.token);
      } else {
        setError(commandFailureMessage(result));
      }
    } catch (failure) {
      log.warn("Failed to create an agent token", failure);
      setError("Could not create the token.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      kind="task"
      isOpen={props.isOpen}
      title="New agent token"
      onDismiss={close}
      onSubmit={() => (secret() ? close() : void create())}
      busy={busy()}
    >
      <Show
        when={secret()}
        fallback={
          <>
            <DialogBody>
              <label class="block text-xs text-gray-400">
                Name
                <Input
                  class="mt-1 w-full"
                  value={name()}
                  placeholder="Claude on this computer"
                  aria-label="Token name"
                  onInput={(event) => setName(event.currentTarget.value)}
                />
              </label>
              <fieldset class="mt-3 space-y-1.5 text-xs">
                <legend class="mb-1 text-gray-400">The agent can</legend>
                <For each={SCOPES}>
                  {(entry) => (
                    <label class="flex items-start gap-2">
                      <Checkbox
                        checked={scopes().includes(entry.scope)}
                        aria-label={entry.label}
                        onChange={(event) =>
                          toggleScope(entry.scope, event.currentTarget.checked)
                        }
                      />
                      <span>
                        <span class="text-gray-100">{entry.label}</span>
                        <span class="block text-gray-400">
                          {entry.description}
                        </span>
                      </span>
                    </label>
                  )}
                </For>
              </fieldset>
              <Show when={error()}>
                {(message) => (
                  <p class="mt-2 text-xs text-red-300" role="alert">
                    {message()}
                  </p>
                )}
              </Show>
            </DialogBody>
            <DialogFooter>
              <DialogCancelButton />
              <Button
                type="button"
                variant="primary"
                disabled={busy() || name().trim() === ""}
                onClick={() => void create()}
              >
                Create token
              </Button>
            </DialogFooter>
          </>
        }
      >
        {(token) => (
          <>
            <DialogBody>
              <p class="text-xs text-gray-400">
                Give this token to the agent now. It is not shown again.
              </p>
              <Input
                class="mt-2 w-full font-mono"
                value={token()}
                readOnly
                aria-label="New token"
                onFocus={(event) => event.currentTarget.select()}
              />
              <div class="mt-2 flex flex-wrap gap-1">
                <Button
                  type="button"
                  size="compact"
                  reserveLabels={["Copy Claude Code command", "Copied"]}
                  aria-label="Copy Claude Code command"
                  onClick={() =>
                    void copy(
                      "command",
                      claudeCodeCommand(props.endpoint, token()),
                    )
                  }
                >
                  {copied() === "command"
                    ? "Copied"
                    : "Copy Claude Code command"}
                </Button>
                <Button
                  type="button"
                  size="compact"
                  reserveLabels={["Copy token", "Copied"]}
                  aria-label="Copy token"
                  onClick={() => void copy("token", token())}
                >
                  {copied() === "token" ? "Copied" : "Copy token"}
                </Button>
              </div>
            </DialogBody>
            <DialogFooter>
              <Button type="button" variant="primary" onClick={close}>
                Done
              </Button>
            </DialogFooter>
          </>
        )}
      </Show>
    </Dialog>
  );
}

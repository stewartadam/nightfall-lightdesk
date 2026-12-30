// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { atom } from "nanostores";
import type { CommandResult, ShowfileCommand } from "../types";
import type { CommandClient } from "./command-client";
import { setStoreAction } from "./nanostore-action";

/** Only the name is visible to the dialog. The original caller waits for the final result. */
export const pendingShowfileOverwrite = atom<string | null>(null);
let decide: ((client?: CommandClient) => void) | undefined;

/** Hold a rejected save until the operator decides. Ignore unrelated or incomplete errors. */
export function requestShowfileOverwrite(
  result: CommandResult,
): Promise<CommandResult> | null {
  const { outcome } = result;
  if (
    outcome.type !== "Failed" ||
    outcome.data.code !== "showfile.overwrite_confirmation_required"
  ) {
    return null;
  }
  const details = outcome.data.details;
  if (
    !details ||
    typeof details !== "object" ||
    !("name" in details) ||
    typeof details.name !== "string" ||
    !details.name ||
    !("approval" in details) ||
    typeof details.approval !== "string" ||
    !details.approval
  ) {
    return null;
  }
  // Never swap a new target under the operator's pointer.
  if (decide) return Promise.resolve(result);
  const { name, approval } = details;
  return new Promise((resolve) => {
    decide = (client) => {
      decide = undefined;
      setStoreAction(pendingShowfileOverwrite, "Close overwrite prompt", null);
      const command: ShowfileCommand = {
        type: "OverwriteShowfile",
        data: { name, approval },
      };
      resolve(client ? client.invoke("ShowfileCommand", command) : result);
    };
    setStoreAction(pendingShowfileOverwrite, "Confirm show overwrite", name);
  });
}

/** Close the dialog without retrying, including when the backend session ends. */
export function cancelShowfileOverwrite(): void {
  decide?.();
}

/** Send the exact approved retry once through the active transport. */
export function confirmShowfileOverwrite(client: CommandClient): void {
  decide?.(client);
}

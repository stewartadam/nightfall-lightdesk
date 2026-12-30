// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { DockviewApi } from "dockview";
import { bestEffortPersistentAtom } from "../../lib/best-effort-persistent-atom";
import { activateStoredLayout } from "../../lib/layout-activation";
import {
  createNamedLayout,
  deleteNamedLayout,
} from "../../lib/layout-management";
import {
  getShowfilePanelLayouts,
  getStoredLayout,
} from "../../lib/layoutStorage";
import { activeLayoutId } from "../../state/layout-switcher";

/** Name of the shared layout every lesson starts from, kept apart from the user's own layouts. */
export const LESSON_LAYOUT_NAME = "Lesson";

/**
 * Remembers which layout the guide created, so a user's own layout that happens to share
 * the name is never rebuilt.
 */
const lessonLayoutId = bestEffortPersistentAtom<string | null>(
  "nightfall.guide.v1.lessonLayoutId",
  null,
  { encode: (value) => value ?? undefined, decode: (value) => value || null },
);

/** Finds the visible layout the guide created for lessons, if this showfile still has it. */
export function findLessonLayoutId(): string | undefined {
  const id = lessonLayoutId.get();
  return id && getStoredLayout(id)?.shown_in_switcher ? id : undefined;
}

/** Picks a layout name for lessons that doesn't collide with an existing layout. */
function availableLessonLayoutName(): string {
  const names = new Set(getShowfilePanelLayouts().map((layout) => layout.name));
  let name = LESSON_LAYOUT_NAME;
  for (let index = 2; names.has(name); index += 1)
    name = `${LESSON_LAYOUT_NAME} ${index}`;
  return name;
}

/**
 * Creates the layout lessons run in and remembers it as the guide's own.
 * It is transient, so a show saved mid-lesson never stores it.
 */
async function createLessonLayout(api: DockviewApi): Promise<string | null> {
  const layout = await createNamedLayout(api, availableLessonLayoutName(), {
    blank: true,
    transient: true,
  });
  if (!layout) return null;
  lessonLayoutId.set(layout.id);
  return layout.id;
}

/**
 * Switches to the Lesson layout and rebuilds it in the default arrangement, creating it on first use.
 * The user's layout keeps its own arrangement and stays available in the layout switcher.
 * Returns the layout that was active before, or null when the switch failed.
 */
export async function enterLessonLayout(
  api: DockviewApi,
  resetLayout: () => boolean,
): Promise<{ previousLayoutId: string | null } | null> {
  const previousLayoutId = activeLayoutId.get();
  const lessonId = findLessonLayoutId() ?? (await createLessonLayout(api));
  if (!lessonId) return null;
  if (!(await activateStoredLayout(api, lessonId, { reset: true })))
    return null;
  if (!resetLayout()) return null;
  return { previousLayoutId };
}

/**
 * Picks a layout of the user's own to leave the Lesson layout for when the one they came from
 * is unknown or was deleted: the first saved layout shown in the switcher.
 */
export function fallbackReturnLayoutId(): string | undefined {
  return getShowfilePanelLayouts().find(
    (layout) => layout.shown_in_switcher && !layout.transient,
  )?.id;
}

/** Switches back to the layout the user had before starting lessons, if it still exists. */
export async function leaveLessonLayout(
  api: DockviewApi,
  layoutId: string,
): Promise<boolean> {
  if (!getStoredLayout(layoutId)) return false;
  return activateStoredLayout(api, layoutId);
}

/**
 * Deletes the Lesson layout once the user has left it, so finished lessons leave nothing behind
 * in the layout switcher. Leaves it in place while it is still showing.
 */
export async function removeLessonLayout(): Promise<void> {
  const id = findLessonLayoutId();
  if (!id || id === activeLayoutId.get()) return;
  if (await deleteNamedLayout(id)) lessonLayoutId.set(null);
}

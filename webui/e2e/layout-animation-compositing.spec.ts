// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { CDPSession, Page } from "@playwright/test";
import { prepareFreshBackendShowfile } from "./backend-showfile";
import { expect, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

test.setTimeout(90_000);

// Chromium CompositorAnimations::FailureReason values are persisted in tracing.
const FILTER_MOVES_PIXELS = 1 << 12;

type TraceEvent = {
  name: string;
  ph?: string;
  id2?: { local?: string };
  args?: { data?: { compositeFailed?: number; nodeName?: string } };
};

/**
 * Slides the active workspace in from the right while tracing Chromium's
 * compositor decisions. Returns whether an animation started on that
 * workspace and the compositing failure flags Chromium reported for it; a
 * composited animation reports none, or only zeros. `layout` uses the app's
 * layout entrance; `filter` animates `blur(0)` to `none` alongside the slide, like the
 * tw-animate-css 1.4 keyframes did, which Chromium refuses to composite
 * wherever it checks compositing at all. A constant filter would not do:
 * Chromium ignores properties whose value never changes.
 */
async function traceSlide(
  page: Page,
  cdp: CDPSession,
  events: TraceEvent[],
  variant: "layout" | "filter",
) {
  events.length = 0;
  await cdp.send("Tracing.start", {
    categories: "devtools.timeline,blink.animations",
  });
  await page.evaluate(async (variant) => {
    const { createLayoutEntrance } = (
      await window.__nightfallHarness.load("app")
    ).layoutEntrance;
    const element = document.querySelector<HTMLElement>(
      '[data-workspace-active="true"]',
    )!;
    await Promise.all(
      element
        .getAnimations()
        .map((animation) => animation.finished.catch(() => {})),
    );
    let animation: Animation;
    let dispose: () => void;
    if (variant === "layout") {
      ({ animation, dispose } = createLayoutEntrance(element, 1)!);
    } else {
      animation = element.animate(
        [
          { transform: "translateX(32px)", filter: "blur(0)" },
          { transform: "translateX(0)", filter: "none" },
        ],
        {
          duration: 220,
          easing: "cubic-bezier(0.2,0,0.2,1)",
          fill: "backwards",
        },
      );
      dispose = () => animation.cancel();
    }
    // Restart on a fresh frame so the trace records the compositor decision.
    animation.pause();
    animation.currentTime = 0;
    await new Promise(requestAnimationFrame);
    animation.play();
    // Hold the main thread mid-slide so a main-thread animation would stall.
    await new Promise<void>((resolve) =>
      setTimeout(() => {
        const until = performance.now() + 120;
        while (performance.now() < until) {
          /* Controlled rendering contention. */
        }
        resolve();
      }, 50),
    );
    await animation.finished;
    dispose();
  }, variant);
  const complete = new Promise<void>((resolve) =>
    cdp.once("Tracing.tracingComplete", () => resolve()),
  );
  await cdp.send("Tracing.end");
  await complete;
  // Chromium names the target only on an animation's begin event, so follow
  // each animation id from its begin event to the decisions reported later.
  const targets = new Map<string | undefined, string | undefined>();
  const failures: number[] = [];
  let started = false;
  for (const event of events) {
    if (event.name !== "Animation") continue;
    if (event.ph === "b") {
      const nodeName = event.args?.data?.nodeName;
      targets.set(event.id2?.local, nodeName);
      started ||= nodeName?.includes("nf-layout-workspace") === true;
    }
    const flags = event.args?.data?.compositeFailed;
    if (
      flags !== undefined &&
      targets.get(event.id2?.local)?.includes("nf-layout-workspace")
    )
      failures.push(flags);
  }
  return { started, failures };
}

/**
 * Verifies through Chromium tracing that the layout recall slide, built on the
 * shared tw-animate-css entrance, runs on the compositor, so it stays smooth
 * while the main thread is busy. A `blur(0)` slide first proves that this
 * Chromium reports compositing failures; builds that skip the check, such as
 * software-composited Linux containers, cannot tell the two apart, so the test
 * skips there.
 */
test("keeps layout slides composited", async ({
  page,
  backendSlot,
  browserName,
}) => {
  test.skip(
    browserName !== "chromium",
    "Compositor failure flags are exposed by Chromium tracing.",
  );
  await prepareFreshBackendShowfile(backendSlot.backendPort);
  await page.goto("/?startup:draftRecovery=false");
  await waitForDockviewApp(page);
  const cdp = await page.context().newCDPSession(page);
  const events: TraceEvent[] = [];
  cdp.on("Tracing.dataCollected", ({ value }) =>
    events.push(...(value as unknown as TraceEvent[])),
  );
  const filter = await traceSlide(page, cdp, events, "filter");
  test.skip(
    !filter.failures.some((flags) => (flags & FILTER_MOVES_PIXELS) !== 0),
    "This Chromium does not report filter compositing failures.",
  );
  // Chromium reports later slides on the same workspace as incompatible with
  // the finished one, so give the layout entrance a fresh workspace.
  await page.reload();
  await waitForDockviewApp(page);
  const layout = await traceSlide(page, cdp, events, "layout");
  expect(layout.started).toBe(true);
  expect(layout.failures.filter((flags) => flags !== 0)).toEqual([]);
});

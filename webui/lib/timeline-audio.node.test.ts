// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { getBackendUrl } from "./api";
import { API_BASE } from "./api-path";
import {
  configureActiveShowfileUrl,
  resolveShowfileResourceUrl,
  setShowMedia,
} from "./showfile-resources";
import { resolveTimelineAudioUrl } from "./timeline-audio";

/** An unknown logical name never turns into a file URL. */
test("native audio uses only the current publication", () => {
  configureActiveShowfileUrl(null);
  const name = "timeline-audio/test.wav";
  const path = `${API_BASE}/showfiles/current/assets/${"a".repeat(64)}`;
  setShowMedia({ [name]: path });
  assert.equal(
    resolveTimelineAudioUrl(name),
    new URL(path, getBackendUrl()).href,
  );
  setShowMedia({});
  assert.equal(resolveTimelineAudioUrl(name), "");
});

/** Embedded audio uses the identical relative-resource resolution path. */
test("resolveTimelineAudioUrl uses the fetched embedded showfile URL", () => {
  configureActiveShowfileUrl("https://foo.example/bar/showfile.json");
  assert.equal(
    resolveTimelineAudioUrl("timeline-audio/abc123/42-track.mp3"),
    "https://foo.example/bar/timeline-audio/abc123/42-track.mp3",
  );
});

/** Showfile resource resolution rejects paths that escape their owning folder. */
test("resolveShowfileResourceUrl rejects non-relative paths", () => {
  assert.throws(
    () =>
      resolveShowfileResourceUrl(
        "../referenced-audio.wav",
        undefined,
        "https://foo.example/bar/showfile.json",
      ),
    /Invalid showfile resource path/,
  );
  assert.throws(
    () =>
      resolveShowfileResourceUrl(
        "https://other.example/audio.wav",
        undefined,
        "https://foo.example/bar/showfile.json",
      ),
    /Invalid showfile resource path/,
  );
  assert.throws(
    () =>
      resolveShowfileResourceUrl(
        "%2e%2e/referenced-audio.wav",
        undefined,
        "https://foo.example/bar/showfile.json",
      ),
    /Invalid showfile resource path/,
  );
});

// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { unzipSync } from "fflate";
import { mount } from "./p3-direct";

const log = (message) => self.postMessage({ message });
console.error = (...args) => log(args.join(" ").slice(0, 450));
const audio = "timeline-audio/098145c1934b4ed6b20078df6c6da180/lofi.mp3";
const show = "nightfall-demo.nightfall-show";
const folder = (dir, key) => dir.getDirectoryHandle(key, { create: true });
async function seed(dir, path, data) {
  const parts = path.split("/");
  const name = parts.pop();
  for (const part of parts) dir = await folder(dir, part);
  const writer = await (
    await dir.getFileHandle(name, { create: true })
  ).createWritable();
  await writer.write(data);
  await writer.close();
}
/** Resolve the selected revision outside the measured guest calls. */
async function revision(dir) {
  const saved = await dir.getDirectoryHandle(show);
  const index = JSON.parse(
    await (await (await saved.getFileHandle("history.json")).getFile()).text(),
  );
  const revisions = await saved.getDirectoryHandle("revisions");
  const head = index.saved.at(-1);
  const manifest = JSON.parse(
    await (await (await revisions.getFileHandle(head)).getFile()).text(),
  );
  const id = manifest.assets[audio];
  if (!id) throw Error("revision missing audio");
  const assets = await saved.getDirectoryHandle("assets");
  return { head, id, file: await (await assets.getFileHandle(id)).getFile() };
}

/** Separate one-time conversion from edits to an existing revision-backed show. */
async function run({ root, phase }) {
  const revised = import.meta.revised;
  if (!revised && phase === "convert") return;
  const verify = phase === "verify";
  const base = await folder(await navigator.storage.getDirectory(), root);
  const dir = await folder(base, "data");
  if (phase === (revised ? "convert" : "edit")) {
    const response = await fetch("./show.gz");
    if (!response.ok) throw Error("missing demo");
    await seed(dir, `${show}/showfile.json.gz`, await response.arrayBuffer());
    await seed(dir, `${show}/${audio}`, new Uint8Array(16 << 20).fill(37));
    // The revision validator requires both tracks named by the bundled snapshot.
    if (revised)
      await seed(
        dir,
        `${show}/timeline-audio/87db6c536c244243894b725cef5e6301/rap.mp3`,
        Uint8Array.of(42),
      );
  }
  let reads = {};
  let writes = {};
  const drain = mount(
    dir,
    {
      /** Count guest payload bytes independently from the verification reads. */
      onRead(path, n) {
        reads[path] = (reads[path] ?? 0) + n;
      },
      /** Include temporary paths and digest-named assets in the accounting. */
      onWrite(path, n) {
        writes[path] = (writes[path] ?? 0) + n;
      },
    },
    await folder(base, "tmp"),
  );
  /** Include pending host writes in the measured duration. */
  async function step(name, fn) {
    reads = {};
    writes = {};
    log(name);
    const start = performance.now();
    const result = await fn();
    await drain();
    log(
      JSON.stringify({
        phase,
        name,
        ms: performance.now() - start,
        reads,
        writes,
      }),
    );
    return result;
  }
  const { runtime: engine } = await import("./out/engine/engine.js");
  const session = await step(verify ? "reload" : "open", () => engine.boot());
  const command = (module, type, data) =>
    engine.command(
      session,
      JSON.stringify({ module, command: { type, data } }),
    );
  const request = (method, path, body = "") =>
    engine.request(
      session,
      JSON.stringify({ method, path: `/api/showfiles/current/${path}` }),
      new TextEncoder().encode(body),
    );
  if (phase === "convert") {
    await step("convert", () => command("ShowfileCommand", "SaveShowfile"));
    await revision(dir);
    return;
  }
  if (!verify) {
    const before = revised && (await revision(dir));
    await step("cue 1.1 to 1.5", () =>
      command("CueCommand", "RenameCue", {
        sequence_id: 1,
        cue_id: 1,
        new_sequence_id: 1,
        new_cue_id: 5,
      }),
    );
    await step("save", () => command("ShowfileCommand", "SaveShowfile"));
    if (revised) {
      const after = await revision(dir);
      if (before.head === after.head || before.id !== after.id)
        throw Error("cue save must create a revision and reuse the track");
      for (const path of [...Object.keys(reads), ...Object.keys(writes)]) {
        if (path.includes("/assets/") || path.includes("/timeline-audio/"))
          throw Error(`cue save touched media: ${path}`);
      }
    }
  } else {
    const raw = await step("read saved snapshot", () =>
      request("GET", "showfile.json"),
    );
    const snapshot = JSON.parse(new TextDecoder().decode(raw));
    const cue = snapshot.cues.find(
      (c) => c.identifiers.uid === "34a3af80539c4ddc97d3c2e50606cbe3",
    );
    if (cue?.identifiers.id !== 5)
      throw Error(`cue mismatch ${JSON.stringify(cue?.identifiers)}`);
    const file = revised
      ? (await revision(dir)).file
      : await (
          await (
            await (
              await (
                await dir.getDirectoryHandle(show)
              ).getDirectoryHandle("timeline-audio")
            ).getDirectoryHandle(audio.split("/")[1])
          ).getFileHandle("lofi.mp3")
        ).getFile();
    if (
      file.size !== 16 << 20 ||
      !new Uint8Array(await file.arrayBuffer()).every((x) => x === 37)
    )
      throw Error("audio mismatch");
    log("verified cue and 16 MiB media");
    const gdtf = await fetch("./probe.gdtf");
    if (!gdtf.ok) throw Error("missing GDTF");
    const content = Array.from(new Uint8Array(await gdtf.arrayBuffer()));
    await step("GDTF", () =>
      command("FixtureLibraryCommand", "UploadFixture", {
        filename: "probe.gdtf",
        content,
      }),
    );
    const zip = await step("export", () =>
      request(
        "POST",
        "export",
        JSON.stringify({ name: "tour", policy: "showfileReferences" }),
      ),
    );
    const files = unzipSync(zip);
    const media = files[`tour.nightfall-show/${audio}`];
    if (media?.length !== 16 << 20 || !media.every((x) => x === 37))
      throw Error(`bad exported media ${Object.keys(files)}`);
    const exported = JSON.parse(
      new TextDecoder().decode(files["tour.nightfall-show/showfile.json"]),
    );
    if (
      !exported.cues.some(
        (c) =>
          c.identifiers.uid === cue.identifiers.uid && c.identifiers.id === 5,
      )
    )
      throw Error("bad exported cue");
    const fixture = await (
      await (
        await dir.getDirectoryHandle("fixtures")
      ).getFileHandle("probe.gdtf")
    ).getFile();
    if (
      fixture.size !== content.length ||
      !new Uint8Array(await fixture.arrayBuffer()).every(
        (x, i) => content[i] === x,
      )
    )
      throw Error("GDTF mismatch");
    log("verified uploaded GDTF, ZIP cue and media bytes");
  }
}
self.onmessage = ({ data }) =>
  run(data).then(
    () => self.postMessage({ done: true }),
    async (e) => {
      await new Promise((r) => setTimeout(r, 10));
      self.postMessage({
        error:
          String(e) +
          " " +
          JSON.stringify(e?.payload) +
          " " +
          e?.stack?.slice(0, 400),
      });
    },
  );

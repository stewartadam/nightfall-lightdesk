// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { gunzipSync, unzipSync } from "fflate";
import { loadBindgen } from "./bindgen-engine";
import { loadP1 } from "./p1-engine";
import { mount } from "./p3-direct";
import { operations } from "./paths";
import { benchmark, runtimeFixture } from "./responsiveness";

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
  return {
    head,
    id,
    snapshot: manifest.snapshot_sha256,
    file: await (await assets.getFileHandle(id)).getFile(),
  };
}

/** Confirm the selected immutable snapshot and track agree with the expected save. */
async function verifyRevision(dir, after, expectedCue = 5) {
  const snapshots = await (
    await dir.getDirectoryHandle(show)
  ).getDirectoryHandle("snapshots");
  const file = await (await snapshots.getFileHandle(after.snapshot)).getFile();
  const json = gunzipSync(new Uint8Array(await file.arrayBuffer()));
  savedCue(json, expectedCue);
  await verifyAudio(after.file);
}

/** Check the cue by stable identity, regardless of snapshot ordering. */
function savedCue(raw, expected = 5) {
  const snapshot = JSON.parse(new TextDecoder().decode(raw));
  const cue = snapshot.cues.find(
    (c) => c.identifiers.uid === "34a3af80539c4ddc97d3c2e50606cbe3",
  );
  if (cue?.identifiers.id !== expected)
    throw Error(`cue mismatch ${JSON.stringify(cue?.identifiers)}`);
  return cue;
}

/** Compare every byte of the original asset outside the timed interval. */
async function verifyAudio(file) {
  if (
    file.size !== 16 << 20 ||
    !new Uint8Array(await file.arrayBuffer()).every((x) => x === 37)
  )
    throw Error("audio mismatch");
}

/** Materialize every file before loading the memory adapter, which patches browser prototypes. */
async function snapshotTree(dir, prefix = "") {
  const files = [];
  for await (const [name, entry] of dir.entries()) {
    const path = prefix + name;
    if (entry.kind === "directory") {
      files.push([path, null], ...(await snapshotTree(entry, `${path}/`)));
    } else {
      files.push([path, await (await entry.getFile()).arrayBuffer()]);
    }
  }
  return files;
}

/** Use an isolated copy of the converted fixture without touching OPFS during the control. */
async function memoryCopy(base) {
  const files = await snapshotTree(base);
  const { default: getRoot } = await import(
    "native-file-system-adapter/src/getOriginPrivateDirectory.js"
  );
  const copy = await getRoot(
    import("native-file-system-adapter/src/adapters/memory.js"),
  );
  for (const [path, data] of files) {
    if (data) await seed(copy, path, data);
    else {
      let dir = copy;
      for (const part of path.split("/")) dir = await folder(dir, part);
    }
  }
  return copy;
}

/** The memory library lacks move. Publish an immutable Blob, then unlink its old name. */
async function moveInMemory(src, from, dst, to) {
  const file = await (await src.getFileHandle(from)).getFile();
  await seed(dst, to, file);
  await src.removeEntry(from);
}

/** Observe both hosts' suspending imports without changing the returned promise. */
async function loadEngine(host, dir, io, tmp, json) {
  const { sample } = io;
  const compile = WebAssembly.compileStreaming;
  /** Capture streaming compilation including overlapping download of the main module. */
  WebAssembly.compileStreaming = async (source) => {
    const start = performance.now();
    const module = await compile(source);
    sample("compileStreaming", performance.now() - start);
    return module;
  };
  const Original = WebAssembly.Suspending;
  if (host !== "bindgen")
    WebAssembly.Suspending = new Proxy(Original, {
      /** Wrap each generated import when the component is instantiated. */
      construct(target, [fn]) {
        /** Time both synchronous results and promises, including missing file probes. */
        return new target(function measuredImport(...args) {
          const start = performance.now();
          const result = fn.apply(this, args);
          if (result instanceof Promise) {
            /** Observe settlement without throwing on rejected imports. */
            const done = () => sample("jspiPromise", performance.now() - start);
            result.then(done, done);
          } else sample("jspiImmediate");
          return result;
        });
      },
    });
  try {
    if (host === "bindgen")
      return { engine: await loadBindgen(json), drain: () => {} };
    if (host === "p1" || host === "p1-sync" || host === "p1-json")
      return await loadP1(dir, io, tmp, host !== "p1", json);
    if (host !== "p3" && host !== "p3-sync") throw Error("Unknown WASI host");
    const drain = mount(dir, io, tmp);
    return { drain, engine: (await import("./out/engine/engine.js")).runtime };
  } finally {
    if (host !== "bindgen") WebAssembly.Suspending = Original;
    WebAssembly.compileStreaming = compile;
  }
}

/** Separate one-time conversion from edits to an existing revision-backed show. */
async function run({
  root,
  phase,
  host,
  cacheDirectories,
  parity,
  smallTrack,
  interrupt,
  expectedCue,
}) {
  const revised = import.meta.revised;
  if (!revised && phase === "convert") return;
  const verify = phase === "verify";
  const disk = await folder(await navigator.storage.getDirectory(), root);
  const memory = phase === "memory";
  const base = memory ? await memoryCopy(disk) : disk;
  const dir = await folder(base, "data");
  const runtime = phase === "demo" || phase === "large";
  const bindgen = host === "bindgen";
  const fromJson = bindgen || host === "p1-json";
  if (fromJson && !runtime)
    throw Error("The in-memory demo requires a runtime workload");
  let fixture;
  let json;
  if (runtime || phase === (revised ? "convert" : "edit")) {
    const response = await fetch("./show.gz");
    if (!response.ok) throw Error("missing demo");
    const raw = await response.arrayBuffer();
    if (runtime) fixture = runtimeFixture(raw, phase);
    if (fromJson)
      json = new TextDecoder().decode(
        gunzipSync(new Uint8Array(fixture.bytes)),
      );
    else {
      await seed(dir, `${show}/showfile.json.gz`, fixture?.bytes ?? raw);
      const trackBytes = runtime && smallTrack ? 1 : 16 << 20;
      await seed(dir, `${show}/${audio}`, new Uint8Array(trackBytes).fill(37));
      // The revision validator requires both tracks named by the bundled snapshot.
      if (revised)
        await seed(
          dir,
          `${show}/timeline-audio/87db6c536c244243894b725cef5e6301/rap.mp3`,
          Uint8Array.of(42),
        );
    }
  }
  let reads = {};
  let writes = {};
  let calls = {};
  let waits = {};
  let publications = {};
  /** Count host operations and accumulate potentially overlapping waits. */
  function sample(operation, ms = 0) {
    calls[operation] = (calls[operation] ?? 0) + 1;
    if (ms) waits[operation] = (waits[operation] ?? 0) + ms;
  }
  const tmp = await folder(base, "tmp");
  let staged;
  /** Suspend the real rename import on either side of the single OPFS move. */
  async function interruptMove(src, from, dst, to) {
    const file = await src.getFileHandle(from);
    if (to !== "history.json") return file.move(dst, to);
    const candidate = await (await file.getFile()).text();
    if (JSON.parse(candidate).draft) {
      await file.move(dst, to);
      staged = candidate;
      return;
    }
    if (interrupt === "after") await file.move(dst, to);
    if (interrupt === "during") void file.move(dst, to);
    self.postMessage({ boundary: interrupt, staged, candidate, reads, writes });
    // The test either closes this tab or terminates this worker.
    await new Promise(() => {});
  }
  const loadStart = performance.now();
  const { engine, drain } = await loadEngine(
    host,
    dir,
    {
      moveFile: memory ? moveInMemory : interrupt ? interruptMove : undefined,
      syncHandles: host === "p3-sync",
      cacheDirectories,
      sample,
      /** Track stream or descriptor completion before moving each temporary file. */
      onPublication(event, path) {
        if (!path.includes("/.tmp")) return;
        publications[path] ??= [];
        publications[path].push(event);
      },
      /** Count guest payload bytes independently from the verification reads. */
      onRead(path, n) {
        reads[path] = (reads[path] ?? 0) + n;
      },
      /** Include temporary paths and digest-named assets in the accounting. */
      onWrite(path, n) {
        writes[path] = (writes[path] ?? 0) + n;
      },
    },
    tmp,
    json,
  );
  const loadMs = performance.now() - loadStart;
  const compileMs = waits.compileStreaming;
  /** Include pending host writes in the measured duration. */
  async function step(name, fn) {
    reads = {};
    writes = {};
    calls = {};
    waits = {};
    publications = {};
    log(name);
    performance.mark(`probe-start/${phase}/${name}`);
    const start = performance.now();
    const result = await fn();
    const returned = performance.now();
    await drain();
    const end = performance.now();
    performance.mark(`probe-end/${phase}/${name}`);
    log(
      JSON.stringify({
        phase,
        host,
        name,
        profile: import.meta.profile,
        cacheDirectories,
        ms: end - start,
        drainMs: end - returned,
        calls,
        waits,
        publications,
        stages: typeof result === "string" ? JSON.parse(result) : undefined,
        reads,
        writes,
      }),
    );
    return result;
  }
  const session = await step(verify ? "reload" : "open", () => engine.boot());
  const command = (module, type, data) =>
    bindgen
      ? engine.command(session, module, type, data)
      : engine.command(
          session,
          JSON.stringify({ module, command: { type, data } }),
        );
  if (runtime) {
    const report = await benchmark(engine, session, command, fixture, () => {
      reads = {};
      writes = {};
      calls = {};
      return () => {
        if (
          Object.keys(reads).length ||
          Object.keys(writes).length ||
          calls.jspiPromise
        )
          throw Error(
            `Unexpected storage or suspension: ${JSON.stringify({ reads, writes, calls })}`,
          );
      };
    });
    const wasm = performance
      .getEntriesByType("resource")
      .find((entry) => entry.name.endsWith(".wasm"));
    log(
      JSON.stringify({
        runtime: phase,
        host,
        loadMs,
        compileMs,
        wasmBytes: wasm?.encodedBodySize,
        fetchMs: wasm?.duration,
        ...report,
      }),
    );
    return;
  }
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
  if (phase === "recover") {
    const selected = await revision(dir);
    await verifyRevision(dir, selected, expectedCue);
    const raw = await step("read saved snapshot", () =>
      request("GET", "showfile.json"),
    );
    savedCue(raw, expectedCue);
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
      await verifyRevision(dir, after);
    }
  } else {
    const raw = await step("read saved snapshot", () =>
      request("GET", "showfile.json"),
    );
    const cue = savedCue(raw);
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
    await verifyAudio(file);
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
    if (parity) {
      // Alternate back to the saved ID after every pair. Exclude the first four edits.
      for (let i = 0; i < 14; i++) {
        await step(`repeat ${i}`, () =>
          command("CueCommand", "RenameCue", {
            sequence_id: 1,
            cue_id: i % 2 ? 1 : 5,
            new_sequence_id: 1,
            new_cue_id: i % 2 ? 5 : 1,
          }),
        );
        if (
          i >= 4 &&
          (Object.keys(reads).length ||
            Object.keys(writes).length ||
            calls.jspiPromise)
        )
          throw Error("Repeated edit touched storage or suspended");
      }
    }
  }
}
/** Race worker teardown against a single move without booting the engine each time. */
async function raceIndex({ root, candidate }) {
  const dir = await folder(await navigator.storage.getDirectory(), root);
  await seed(dir, "pending", new TextEncoder().encode(candidate));
  const { move } = operations({
    /** Notify the parent as soon as Chromium has received the move request. */
    async moveFile(src, from, dst, to) {
      const file = await src.getFileHandle(from);
      const pending = file.move(dst, to);
      self.postMessage({ boundary: "during" });
      await pending;
    },
  });
  await move(dir, "pending", dir, "history.json");
}

/** Keep the lock in the worker that owns the handles, through the last operation. */
async function session(data) {
  if (!data.exclusive) return run(data);
  return navigator.locks.request(
    data.root,
    { mode: "exclusive", ifAvailable: true },
    async (lock) => {
      if (!lock) throw Error("writer busy");
      if (data.phase === "race") return raceIndex(data);
      await run(data);
    },
  );
}
self.onmessage = ({ data }) =>
  session(data).then(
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

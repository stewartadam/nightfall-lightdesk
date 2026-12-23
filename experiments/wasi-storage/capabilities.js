// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

const results = {};

/** Preserve failures per operation, including unsupported APIs and storage errors. */
async function check(name, operation) {
  try {
    await operation();
    results[name] = "ok";
  } catch (error) {
    results[name] = String(error);
  }
}

/** Exercise each capability on the same kind of dedicated worker as P1. */
async function probe() {
  await check("root", () => navigator.storage.getDirectory());
  await check("jspi", async () => {
    // (module (import "m" "f" (func $f (result i32))) (func (export "g") (result i32) call $f))
    const bytes = new Uint8Array([
      0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 127, 2, 7, 1, 1, 109, 1,
      102, 0, 0, 3, 2, 1, 0, 7, 5, 1, 1, 103, 0, 1, 10, 6, 1, 4, 0, 16, 0, 11,
    ]);
    const { instance } = await WebAssembly.instantiate(bytes, {
      m: { f: new WebAssembly.Suspending(async () => 42) },
    });
    if ((await WebAssembly.promising(instance.exports.g)()) !== 42)
      throw Error("wrong resumed value");
  });
  await check("writer", async () => {
    const root = await navigator.storage.getDirectory();
    const file = await root.getFileHandle("track", { create: true });
    const writer = await file.createSyncAccessHandle({ mode: "readwrite" });
    try {
      if (writer.write(Uint8Array.of(42)) !== 1) throw Error("short write");
      writer.flush();
    } finally {
      writer.close();
    }
  });
  await check("readers", async () => {
    const root = await navigator.storage.getDirectory();
    const file = await root.getFileHandle("track", { create: true });
    const handles = [];
    let stage;
    try {
      for (let i = 0; i < 2; i++) {
        stage = `open reader ${i + 1}`;
        const reader = await file.createSyncAccessHandle({ mode: "read-only" });
        handles.push(reader);
        stage = `read reader ${i + 1}`;
        const data = new Uint8Array(1);
        if (reader.read(data) !== 1 || data[0] !== 42)
          throw Error("read mismatch");
      }
    } catch (error) {
      throw Error(`${stage}: ${error}`);
    } finally {
      for (const handle of handles) handle.close();
    }
  });
  await check("move", async () => {
    const root = await navigator.storage.getDirectory();
    const file = await root.getFileHandle("pending", { create: true });
    if (typeof file.move !== "function")
      throw Error("missing FileSystemFileHandle.move");
    await root.getFileHandle("index", { create: true });
    const writer = await file.createSyncAccessHandle();
    try {
      writer.write(Uint8Array.of(65));
      writer.flush();
    } finally {
      writer.close();
    }
    await file.move(root, "index");
    const index = await root.getFileHandle("index");
    if ((await (await index.getFile()).text()) !== "A")
      throw Error("replacement mismatch");
  });
  await check("lock", () =>
    navigator.locks.request("probe", async () => {
      self.postMessage({ ...results, lock: "ok" });
      await new Promise(() => {});
    }),
  );
  self.postMessage(results);
}

void probe();

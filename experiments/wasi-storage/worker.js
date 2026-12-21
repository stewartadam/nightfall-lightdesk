// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import * as p1 from "@bytecodealliance/preview1-shim";
import * as p3 from "@bytecodealliance/preview3-shim/filesystem";
import { direct } from "./direct";
import { mount } from "./p3-direct";

// Count actual storage API traffic separately from Rust's logical file operations.
const io = { read: 0, written: 0 };
const diagnostics = [];
const report = console.error;
console.error = (...args) => {
  diagnostics.push(args.join(" "));
  report(...args);
};
const writable = FileSystemWritableFileStream.prototype;
const write = writable.write;
writable.write = function (data) {
  io.written += data.byteLength ?? data.length;
  return write.call(this, data);
};
const read = Blob.prototype.arrayBuffer;
Blob.prototype.arrayBuffer = function () {
  io.read += this.size;
  return read.call(this);
};

/** Trace the minimal case or order the sequential probe's opens after pending writes. */
function observeWrites(wait) {
  const proto = p3.types.Descriptor.prototype;
  const { openAt, writeViaStream } = proto;
  let pending;
  proto.writeViaStream = function (...args) {
    if (!wait) diagnostics.push("write started");
    pending = writeViaStream.apply(this, args);
    if (!wait) pending.then(() => diagnostics.push("write completed"));
    return pending;
  };
  proto.openAt = async function (...args) {
    if (wait) await pending;
    else diagnostics.push(`open ${args[1]}`);
    return openAt.apply(this, args);
  };
}

/** Use a fresh worker and module per pass to rule out in-memory persistence. */
async function test({ target, root, revision }) {
  const dir = await (await navigator.storage.getDirectory()).getDirectoryHandle(
    root,
    { create: true },
  );
  let loaded = 0;
  if (target === "direct") {
    await direct(dir, io);
  } else if (target === "p3-direct") {
    mount(dir, io);
    await (await import("./out/p3/guest.js")).run.run();
  } else {
    const api = target === "p1" ? p1 : p3;
    const adapter = new api.OpfsFilesystemAdapter();
    const cap = await api.loadOpfsCapability(dir);
    loaded = io.read;
    if (target === "p1") {
      const wasi = new p1.WASIShim({
        filesystem: { adapter, preopens: { "/data": cap } },
      });
      const { instance } = await WebAssembly.instantiateStreaming(
        fetch("./p1.wasm"),
        wasi.getImportObject(),
      );
      if (wasi.start(instance) !== 0) throw Error("P1 guest failed");
    } else {
      p3._clearPreopens();
      p3._addPreopenWithAdapter("/data", adapter, cap);
      if (target === "ordered" || target === "minimal")
        observeWrites(target === "ordered");
      const guest =
        target === "minimal"
          ? await import("./out/minimal/guest.js")
          : target === "fixed"
            ? await import("./out/fixed/guest.js")
            : await import("./out/p3/guest.js");
      try {
        await guest.run.run();
      } catch (error) {
        // Give the component's asynchronous stderr stream a turn to deliver Rust diagnostics.
        await new Promise((resolve) => setTimeout(resolve, 0));
        throw error;
      }
    }
    await adapter.dispose();
  }
  const folder =
    target === "minimal" ? dir : await dir.getDirectoryHandle("show");
  const value = await (
    await (await folder.getFileHandle("snapshot")).getFile()
  ).text();
  if (value !== String(target === "minimal" ? 1 : revision))
    throw Error(`wrong revision ${value}`);
  return { target, revision, loaded, ...io, diagnostics };
}
self.onmessage = ({ data }) =>
  test(data).then(postMessage.bind(self), (e) =>
    postMessage({
      target: data.target,
      error: String(e),
      diagnostics,
      trace: e?.stack?.slice(0, 170),
    }),
  );

// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { mount } from "../p3-direct.js";

/** Run one history phase and record ordering independently for each temporary file. */
self.onmessage = async ({ data }) => {
  const io = { written: 0, read: 0 };
  const publications = new Map();
  /** Keep the actual event sequence so missing sync calls cannot pass silently. */
  io.onPublication = (event, path) => {
    if (!publications.has(path)) publications.set(path, []);
    publications.get(path).push(event);
  };
  const messages = [];
  const trace = (s) => {
    messages.push(s);
    if (messages.length > 15) messages.shift();
  };
  io.trace = trace;
  const write = FileSystemWritableFileStream.prototype.write;
  FileSystemWritableFileStream.prototype.write = function (b) {
    io.written += b.byteLength ?? b.length;
    return write.call(this, b);
  };
  const read = Blob.prototype.arrayBuffer;
  Blob.prototype.arrayBuffer = function () {
    io.read += this.size;
    return read.call(this);
  };
  console.error = (...args) => trace(args.join(" "));
  try {
    const root = await (
      await navigator.storage.getDirectory()
    ).getDirectoryHandle(data, { create: true });
    const drain = mount(root, io);
    await (await import("./guest/guest.js")).run.run();
    await drain();
    postMessage({
      written: io.written,
      read: io.read,
      publications: Object.fromEntries(publications),
    });
  } catch (e) {
    await new Promise((r) => setTimeout(r, 50));
    postMessage({ error: String(e), messages });
  }
};

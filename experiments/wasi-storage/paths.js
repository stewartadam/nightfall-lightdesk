// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Resolve paths and move staged files with the same directory cache on both hosts. */
export function operations(io) {
  /** Time individual host waits without including guest work between stream chunks. */
  function timed(operation, promise) {
    if (!io.sample) return promise;
    const start = performance.now();
    /** Observe settlement without delaying the guest or swallowing errors. */
    const done = () => io.sample(operation, performance.now() - start);
    Promise.resolve(promise).then(done, done);
    return promise;
  }
  // Keys are parent handles, so the same relative path in /tmp and /data cannot alias.
  const directories = new Map();
  /** Cache only successful parent lookups during one sequential guest operation. */
  async function parent(directory, path) {
    const parts = path.split("/").filter((p) => p && p !== ".");
    if (parts.includes("..")) throw { tag: "not-permitted" };
    const name = parts.pop();
    for (const part of parts) {
      const children = directories.get(directory);
      const cached = children?.get(part);
      if (cached) {
        io.sample?.("directoryHit");
        directory = cached;
        continue;
      }
      const child = await timed(
        "directoryHandle",
        directory.getDirectoryHandle(part),
      );
      if (io.cacheDirectories) {
        if (children) children.set(part, child);
        else directories.set(directory, new Map([[part, child]]));
      }
      directory = child;
    }
    return [directory, name];
  }
  /** Move each child separately when a directory cannot be renamed atomically. */
  async function move(src, from, dst, to) {
    let source;
    try {
      source = await src.getDirectoryHandle(from);
    } catch (e) {
      if (e.name !== "TypeMismatchError") throw e;
      if (io.moveFile) return io.moveFile(src, from, dst, to);
      return (await src.getFileHandle(from)).move(dst, to);
    }
    const folder = await dst.getDirectoryHandle(to, { create: true });
    const names = [];
    for await (const key of source.keys()) names.push(key);
    for (const key of names) await move(source, key, folder, key);
    await src.removeEntry(from);
  }
  return { timed, directories, parent, move };
}

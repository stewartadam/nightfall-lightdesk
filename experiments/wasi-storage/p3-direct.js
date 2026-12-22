// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { preopens, types } from "@bytecodealliance/preview3-shim/filesystem";

const ok = { tag: "ok", val: undefined };

/** Minimal P3 filesystem for this trusted test only. One worker hosts one guest. */
export function mount(root, io, tmp) {
  /** Time individual host waits without including guest work between stream chunks. */
  function timed(operation, promise) {
    if (!io.sample) return promise;
    const start = performance.now();
    /** Observe settlement without delaying the guest or swallowing errors. */
    const done = () => io.sample(operation, performance.now() - start);
    Promise.resolve(promise).then(done, done);
    return promise;
  }
  const pending = new Map();
  const drain = async () => Promise.all([...pending.values()]);
  // Keys are parent handles, so the same relative path in /tmp and /data cannot alias.
  const directories = new Map();
  function translate(e) {
    const tag = {
      NotFoundError: "no-entry",
      TypeMismatchError: "not-directory",
      InvalidModificationError: "not-empty",
    }[e.name];
    if (tag) throw { tag };
    throw e;
  }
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
  const ids = new Map();
  class FileDescriptor extends types.Descriptor {
    constructor(handle, flags = {}, path = "/data") {
      super();
      this.handle = handle;
      this.flags = flags;
      this.path = path;
    }
    [Symbol.dispose]() {}
    async readlinkAt(path) {
      await this.statAt({}, path);
      throw { tag: "invalid" };
    }
    async getType() {
      return (await this.stat()).type;
    }
    /** Wait for OPFS close. The guest must release its stream writer first. */
    async sync() {
      await timed("sync", pending.get(this.path));
      io.onPublication?.("sync", this.path);
    }
    async syncData() {
      await this.sync();
    }
    async advise() {}
    async setSize(size) {
      const stream = await this.handle.createWritable({
        keepExistingData: true,
      });
      await stream.truncate(Number(size));
      await stream.close();
    }
    async getFlags() {
      return this.flags;
    }
    async metadataHash() {
      const name = this.path;
      if (!ids.has(name)) ids.set(name, BigInt(ids.size + 1));
      return { upper: ids.get(name), lower: (await this.stat()).size };
    }
    async metadataHashAt(flags, path) {
      return (await this.openAt(flags, path, {}, {})).metadataHash();
    }
    async stat() {
      const directory = this.handle.kind === "directory";
      return {
        type: { tag: directory ? "directory" : "regular-file" },
        size: directory ? 0n : BigInt((await this.handle.getFile()).size),
        linkCount: 1n,
      };
    }
    async statAt(flags, path) {
      return (await this.openAt(flags, path, {}, {})).stat();
    }
    async openAt(_pathFlags, path, options, flags) {
      io.sample?.("open");
      io.trace?.(`open ${path}`);
      const full = `${this.path}/${path}`;
      await pending.get(full);
      if (path === "." || !path)
        return new FileDescriptor(this.handle, flags, this.path);
      try {
        const [dir, key] = await parent(this.handle, path);
        if (options.directory)
          return new FileDescriptor(
            await dir.getDirectoryHandle(key),
            flags,
            full,
          );
        let file;
        try {
          file = await timed(
            "fileHandle",
            dir.getFileHandle(key, { create: !!options.create }),
          );
        } catch (e) {
          if (e.name === "TypeMismatchError")
            return new FileDescriptor(
              await dir.getDirectoryHandle(key),
              flags,
              full,
            );
          throw e;
        }
        return new FileDescriptor(
          file,
          {
            ...flags,
            truncate: options.truncate,
          },
          full,
        );
      } catch (e) {
        translate(e);
      }
    }
    writeViaStream(data, offset) {
      io.sample?.("writeStream");
      io.trace?.(`write ${this.path}`);
      const write = Promise.resolve(pending.get(this.path)).then(() =>
        this.write(data, offset),
      );
      pending.set(this.path, write);
      return write;
    }
    async write(data, offset) {
      const stream = await timed(
        "createWritable",
        this.handle.createWritable({
          keepExistingData: !this.flags.truncate,
        }),
      );
      this.flags.truncate = false;
      try {
        await stream.seek(Number(offset));
        for (;;) {
          const result = await timed("guestChunk", data.read({ count: 65536 }));
          if (result == null || result.done) break;
          const value = result.value ?? result;
          const chunk =
            typeof value === "number"
              ? Uint8Array.of(value)
              : new Uint8Array(value);
          await timed("write", stream.write(chunk));
          io.onWrite?.(this.path, chunk.length);
        }
        await timed("close", stream.close());
        io.onPublication?.("close", this.path);
        io.trace?.(`closed ${this.path}`);
        return ok;
      } catch (e) {
        await stream.abort().catch(() => {});
        throw e;
      }
    }
    readViaStream(offset) {
      io.sample?.("readStream");
      io.trace?.(`read ${this.path}`);
      const file = this.handle;
      const path = this.path;
      const stream = new ReadableStream(
        {
          async start(controller) {
            const blob = await file.getFile();
            let pos = Number(offset);
            this.read = async () => {
              if (pos >= blob.size) return controller.close();
              const bytes = await timed(
                "read",
                blob.slice(pos, pos + 65536).arrayBuffer(),
              );
              io.onRead?.(path, bytes.byteLength);
              pos += bytes.byteLength;
              controller.enqueue(new Uint8Array(bytes));
            };
          },
          pull() {
            return this.read();
          },
        },
        { highWaterMark: 0 },
      );
      return [stream, Promise.resolve(ok)];
    }
    readDirectory() {
      const dir = this.handle;
      return [
        new ReadableStream({
          async start(controller) {
            for await (const [name, h] of dir.entries())
              controller.enqueue({
                name,
                type: { tag: h.kind === "file" ? "regular-file" : "directory" },
              });
            controller.close();
          },
        }),
        Promise.resolve(ok),
      ];
    }
    async createDirectoryAt(name) {
      try {
        const [dir, key] = await parent(this.handle, name);
        // A request for "." resolves to the already open directory.
        if (!key) throw { tag: "exist" };
        await dir.getDirectoryHandle(key, { create: true });
      } catch (e) {
        translate(e);
      }
    }
    async unlinkFileAt(name) {
      try {
        const [dir, key] = await parent(this.handle, name);
        await dir.removeEntry(key);
        directories.clear();
      } catch (e) {
        translate(e);
      }
    }
    async removeDirectoryAt(name) {
      await this.unlinkFileAt(name);
    }
    async renameAt(from, dest, to) {
      io.onPublication?.("rename", `${this.path}/${from}`);
      io.trace?.(`rename ${from} to ${to}`);
      await timed("renameDrain", drain());
      try {
        const [src, key] = await parent(this.handle, from);
        const [dst, target] = await parent(dest.handle, to);
        await timed("move", move(src, key, dst, target));
      } catch (e) {
        translate(e);
      } finally {
        // A recursive fallback may have moved some children before failing.
        directories.clear();
      }
      io.rename = "file moves";
    }
  }
  preopens.getDirectories = () => [
    [new FileDescriptor(root), "/data"],
    ...(tmp ? [[new FileDescriptor(tmp, {}, "/tmp"), "/tmp"]] : []),
  ];
  /** End the command without retaining handles across independent guest calls. */
  return async () => {
    try {
      await drain();
    } finally {
      directories.clear();
    }
  };
}

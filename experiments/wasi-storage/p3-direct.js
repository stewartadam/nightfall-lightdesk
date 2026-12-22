// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { preopens, types } from "@bytecodealliance/preview3-shim/filesystem";

import { operations } from "./paths";

const ok = { tag: "ok", val: undefined };

/** Minimal P3 filesystem for this trusted test only. One worker hosts one guest. */
export function mount(root, io, tmp) {
  const { timed, directories, parent, move } = operations(io);
  const pending = new Map();
  const drain = async () => Promise.all([...pending.values()]);
  function translate(e) {
    const tag = {
      NotFoundError: "no-entry",
      TypeMismatchError: "not-directory",
      InvalidModificationError: "not-empty",
    }[e.name];
    if (tag) throw { tag };
    throw e;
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
    /** Keep the component stream protocol identical across both OPFS transports. */
    async write(data, offset) {
      if (io.syncHandles) {
        const handle = await timed(
          "accessHandle",
          this.handle.createSyncAccessHandle(),
        );
        try {
          if (this.flags.truncate) handle.truncate(0);
          this.flags.truncate = false;
          let at = Number(offset);
          for await (const chunk of this.chunks(data)) {
            const start = performance.now();
            const n = handle.write(chunk, { at });
            io.sample("write", performance.now() - start);
            if (n !== chunk.length) throw Error("Short OPFS write");
            io.onWrite(this.path, n);
            at += n;
          }
          handle.flush();
        } finally {
          handle.close();
        }
        io.onPublication("close", this.path);
        return ok;
      }
      const stream = await timed(
        "createWritable",
        this.handle.createWritable({
          keepExistingData: !this.flags.truncate,
        }),
      );
      this.flags.truncate = false;
      try {
        await stream.seek(Number(offset));
        for await (const chunk of this.chunks(data)) {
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
    /** Count time spent materializing bytes separately from waiting for guest data. */
    async *chunks(data) {
      for (;;) {
        const result = await timed("guestChunk", data.read({ count: 65536 }));
        if (result == null || result.done) return;
        const value = result.value ?? result;
        const start = performance.now();
        const chunk =
          typeof value === "number"
            ? Uint8Array.of(value)
            : new Uint8Array(value);
        io.sample?.("chunkCopy", performance.now() - start);
        yield chunk;
      }
    }
    /** Acquire on first pull and release immediately after the last byte or cancellation. */
    syncReader(offset) {
      const { handle: file, path } = this;
      let at = Number(offset);
      let handle;
      let cancelled = false;
      /** Release the shared read lock even after a failed read. */
      function close() {
        handle?.close();
        handle = undefined;
      }
      return new ReadableStream(
        {
          /** Supply one bounded chunk under guest backpressure. */
          async pull(controller) {
            try {
              handle ??= await timed(
                "accessHandle",
                file.createSyncAccessHandle({ mode: "read-only" }),
              );
              if (cancelled) return close();
              const remaining = handle.getSize() - at;
              if (remaining > 0) {
                const bytes = new Uint8Array(Math.min(65536, remaining));
                const start = performance.now();
                const n = handle.read(bytes, { at });
                io.sample("read", performance.now() - start);
                if (!n) throw Error("Short OPFS read");
                io.onRead(path, n);
                controller.enqueue(bytes.subarray(0, n));
                at += n;
                if (n < remaining) return;
              }
              close();
              controller.close();
            } catch (e) {
              close();
              throw e;
            }
          },
          /** An in-flight acquisition also checks this flag before reading. */
          cancel() {
            cancelled = true;
            close();
          },
        },
        { highWaterMark: 0 },
      );
    }
    readViaStream(offset) {
      io.sample?.("readStream");
      if (io.syncHandles) return [this.syncReader(offset), Promise.resolve(ok)];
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
      io.trace?.(`rename ${from} to ${to}`);
      await timed("renameDrain", drain());
      try {
        const [src, key] = await parent(this.handle, from);
        const [dst, target] = await parent(dest.handle, to);
        io.onPublication?.("rename", `${this.path}/${from}`);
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

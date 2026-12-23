// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { WASIShim } from "@bytecodealliance/preview1-shim";

import { operations } from "./paths";

/** Run the small command-line probe with worker-only synchronous file handles. */
export async function direct(root, io) {
  const { guest } = await instantiateP1(root, io);
  await WebAssembly.promising(guest._start)();
}

/** Provide the filesystem subset used by the trusted Rust probes only. */
export async function instantiateP1(root, io, tmp, sync = true, source) {
  const { timed, directories, parent, move } = operations(io);
  const preopens = { "/data": {} };
  const descriptors = new Map([[3, { dir: root, path: "/data" }]]);
  if (tmp) {
    preopens["/tmp"] = {};
    descriptors.set(4, { dir: tmp, path: "/tmp" });
  }
  const wasi = new WASIShim({ sandbox: { preopens } });
  const imports = wasi.getImportObject();
  const host = imports.wasi_snapshot_preview1;
  const ids = new Map();
  let next = 10;
  let memory;
  const bytes = (ptr, len) => new Uint8Array(memory.buffer, ptr, len);
  const view = () => new DataView(memory.buffer);
  const u32 = (p, n) => view().setUint32(p, n, true);
  const u64 = (p, n) => view().setBigUint64(p, BigInt(n), true);
  const name = (p, l) => new TextDecoder().decode(bytes(p, l));

  /** Map expected filesystem probes to Preview 1 errno values. */
  const suspend = (fn) =>
    new WebAssembly.Suspending(async (...args) => {
      try {
        return (await fn(...args)) ?? 0;
      } catch (error) {
        if (error.name === "NotFoundError") return 44;
        if (error.name === "TypeMismatchError") return 54;
        if (error.name === "InvalidModificationError") return 55;
        throw error;
      }
    });
  /** Retain the absolute name for byte attribution and stable per-worker file IDs. */
  async function resolve(fd, p, l) {
    const base = descriptors.get(fd);
    const path = name(p, l);
    const [dir, key] = await parent(base.dir, path);
    return [dir, key, key ? `${base.path}/${path}` : base.path];
  }
  /** Write the 64-byte Preview 1 filestat record. */
  function stat(p, path, size, dir = false) {
    if (!ids.has(path)) ids.set(path, ids.size + 1);
    bytes(p, 64).fill(0);
    u64(p + 8, ids.get(path));
    u32(p + 16, dir ? 3 : 4);
    u64(p + 24, 1);
    u64(p + 32, size);
  }
  host.path_filestat_get = suspend(async (fd, _flags, p, l, out) => {
    const [dir, key, path] = await resolve(fd, p, l);
    if (!key) return stat(out, path, 0, true);
    try {
      const entry = await dir.getFileHandle(key);
      stat(out, path, (await entry.getFile()).size);
    } catch (e) {
      if (e.name !== "TypeMismatchError") throw e;
      stat(out, path, 0, true);
    }
  });
  host.path_create_directory = suspend(async (fd, p, l) => {
    const [dir, key] = await resolve(fd, p, l);
    if (!key) return 20;
    await dir.getDirectoryHandle(key, { create: true });
  });
  host.path_open = suspend(
    async (fd, _flags, p, l, oflags, rights, _inherit, _fflags, out) => {
      io.sample?.("open");
      const [dir, key, path] = await resolve(fd, p, l);
      const entry = { path, pos: 0 };
      if (!key || oflags & 2) {
        entry.dir = key ? await dir.getDirectoryHandle(key) : dir;
      } else {
        if ((oflags & 5) === 5) {
          try {
            await dir.getFileHandle(key);
            return 20;
          } catch (e) {
            if (e.name !== "NotFoundError") throw e;
          }
        }
        let file;
        try {
          file = await timed(
            "fileHandle",
            dir.getFileHandle(key, { create: !!(oflags & 1) }),
          );
        } catch (e) {
          if (e.name !== "TypeMismatchError") throw e;
          entry.dir = await dir.getDirectoryHandle(key);
        }
        if (file && sync) {
          entry.handle = await timed(
            "accessHandle",
            file.createSyncAccessHandle({
              mode: rights & 64n ? "readwrite" : "read-only",
            }),
          );
          if (oflags & 8) entry.handle.truncate(0);
        } else if (file && rights & 64n) {
          entry.writer = await timed(
            "createWritable",
            file.createWritable({ keepExistingData: !(oflags & 8) }),
          );
          entry.size = oflags & 8 ? 0 : (await file.getFile()).size;
        } else if (file) {
          entry.blob = await file.getFile();
          entry.size = entry.blob.size;
        }
      }
      descriptors.set(next, entry);
      u32(out, next++);
    },
  );
  /** Keep stdio and preopens on the shim, and avoid suspending synchronous OPFS calls. */
  function override(op, fn, asyncFile = false) {
    const original = host[op];
    /** Dispatch only descriptors created by path_open. */
    const dispatch = (fd, ...args) => {
      if (fd < 10) return original(fd, ...args);
      const entry = descriptors.get(fd);
      if (!entry) return 8;
      return fn(entry, ...args, fd) ?? 0;
    };
    host[op] = asyncFile && !sync ? suspend(dispatch) : dispatch;
  }
  override("fd_filestat_get", (entry, out) =>
    stat(
      out,
      entry.path,
      entry.handle?.getSize() ?? entry.size ?? 0,
      !!entry.dir,
    ),
  );
  override("fd_fdstat_get", (entry, out) => {
    bytes(out, 24).fill(0);
    u32(out, entry.dir ? 3 : 4);
  });
  override("fd_seek", (entry, offset, whence, out) => {
    const end = whence === 2 ? (entry.handle?.getSize() ?? entry.size) : 0;
    entry.pos = Number(offset) + (whence === 1 ? entry.pos : end);
    u64(out, entry.pos);
  });
  /** Publish stream writes at sync or close. The probe never writes again after sync. */
  function publish(entry) {
    if (entry.writer) {
      const writer = entry.writer;
      entry.writer = undefined;
      return timed("close", writer.close());
    }
    if (entry.dirty) {
      entry.handle.flush();
      entry.dirty = false;
    }
  }
  /** Record synchronization only when the OPFS flush or stream close succeeds. */
  function synchronize(entry) {
    const closing = publish(entry);
    if (closing)
      return closing.then(() => io.onPublication?.("sync", entry.path));
    io.onPublication?.("sync", entry.path);
  }
  override("fd_sync", synchronize, true);
  override("fd_datasync", synchronize, true);
  override(
    "fd_close",
    (entry, fd) => {
      descriptors.delete(fd);
      const closing = publish(entry);
      entry.handle?.close();
      if (closing)
        return closing.then(() => io.onPublication?.("close", entry.path));
      io.onPublication?.("close", entry.path);
    },
    true,
  );
  /** Use fresh views in case the guest grew memory since its last call. */
  function vector(p) {
    return bytes(view().getUint32(p, true), view().getUint32(p + 4, true));
  }
  for (const reading of [true, false]) {
    const op = reading ? "read" : "write";
    /** Record bytes at the guest boundary, excluding direct verification reads. */
    function account(entry, n) {
      if (reading) io.onRead?.(entry.path, n);
      else io.onWrite?.(entry.path, n);
      if (!tmp) io[reading ? "read" : "written"] += n;
      entry.pos += n;
    }
    /** Complete all vectors before resuming Rust. */
    function transfer(entry, p, count, out) {
      let total = 0;
      for (let i = 0; i < count; i++) {
        const slice = vector(p + i * 8);
        const start = performance.now();
        const n = entry.handle[op](slice, { at: entry.pos });
        io.sample?.(op, performance.now() - start);
        if (!reading) entry.dirty = true;
        account(entry, n);
        total += n;
        if (n < slice.length) break;
      }
      u32(out, total);
    }
    /** Match the Blob and writable stream APIs used by the P3 adapter. */
    async function stream(entry, p, count, out) {
      let total = 0;
      for (let i = 0; i < count; i++) {
        const slice = vector(p + i * 8);
        let n = slice.length;
        if (reading) {
          const data = await timed(
            op,
            entry.blob.slice(entry.pos, entry.pos + n).arrayBuffer(),
          );
          slice.set(new Uint8Array(data));
          n = data.byteLength;
        } else {
          await timed(
            op,
            entry.writer.write({
              type: "write",
              position: entry.pos,
              data: slice.slice(),
            }),
          );
          entry.size = Math.max(entry.size, entry.pos + n);
        }
        account(entry, n);
        total += n;
        if (n < slice.length) break;
      }
      u32(out, total);
    }
    override(`fd_${op}`, sync ? transfer : stream, true);
  }
  host.fd_readdir = suspend(async (fd, p, len, cookie, out) => {
    let i = 0,
      used = 0;
    for await (const [key, entry] of descriptors.get(fd).dir.entries()) {
      if (++i <= cookie) continue;
      const encoded = new TextEncoder().encode(key);
      if (used + 24 + encoded.length > len)
        throw Error("probe directory too large");
      u64(p + used, i);
      u64(p + used + 8, i);
      u32(p + used + 16, encoded.length);
      u32(p + used + 20, entry.kind === "directory" ? 3 : 4);
      bytes(p + used + 24, encoded.length).set(encoded);
      used += 24 + encoded.length;
    }
    u32(out, used);
  });
  for (const op of ["path_unlink_file", "path_remove_directory"]) {
    host[op] = suspend(async (fd, p, l) => {
      const [dir, key] = await resolve(fd, p, l);
      await dir.removeEntry(key);
      directories.clear();
    });
  }
  host.path_rename = suspend(async (fd, p, l, to, q, m) => {
    const [dir, key, path] = await resolve(fd, p, l);
    const [dest, target] = await resolve(to, q, m);
    io.onPublication?.("rename", path);
    try {
      await timed("move", move(dir, key, dest, target));
      io.rename = "file moves";
    } finally {
      directories.clear();
    }
  });
  const module = await WebAssembly.compileStreaming(
    source ?? fetch("./p1.wasm"),
  );
  const instance = await WebAssembly.instantiate(module, imports);
  memory = instance.exports.memory;
  wasi.initialize({ exports: { memory } });
  return { guest: instance.exports, drain: () => directories.clear() };
}

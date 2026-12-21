// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { WASIShim } from "@bytecodealliance/preview1-shim";

// Deliberately limited to the trusted Rust probe, never load arbitrary guests here.
export async function direct(root, io) {
  const wasi = new WASIShim({ sandbox: { preopens: { "/data": {} } } });
  const imports = wasi.getImportObject();
  const host = imports.wasi_snapshot_preview1;
  const descriptors = new Map([[3, { dir: root }]]);
  let next = 10;
  let memory;
  const bytes = (ptr, len) => new Uint8Array(memory.buffer, ptr, len);
  const view = () => new DataView(memory.buffer);
  const u32 = (p, n) => view().setUint32(p, n, true);
  const u64 = (p, n) => view().setBigUint64(p, BigInt(n), true);
  const name = (p, l) => new TextDecoder().decode(bytes(p, l));
  const suspend = (fn) =>
    new WebAssembly.Suspending(async (...args) => {
      try {
        await fn(...args);
        return 0;
      } catch (error) {
        if (error.name === "NotFoundError") return 44;
        throw error;
      }
    });
  async function resolve(fd, p, l) {
    const parts = name(p, l)
      .split("/")
      .filter((v) => v && v !== ".");
    let dir = descriptors.get(fd).dir;
    if (parts.includes("..")) throw Error("outside test root");
    while (parts.length > 1) dir = await dir.getDirectoryHandle(parts.shift());
    return [dir, parts[0]];
  }
  function stat(p, size, dir = false) {
    bytes(p, 64).fill(0);
    u32(p + 16, dir ? 3 : 4);
    u64(p + 24, 1);
    u64(p + 32, size);
  }
  host.path_filestat_get = suspend(async (fd, _flags, p, l, out) => {
    const [dir, key] = await resolve(fd, p, l);
    try {
      const entry = await dir.getFileHandle(key);
      stat(out, (await entry.getFile()).size);
    } catch (e) {
      if (e.name !== "TypeMismatchError") throw e;
      stat(out, 0, true);
    }
  });
  host.path_create_directory = suspend(async (fd, p, l) => {
    const [dir, key] = await resolve(fd, p, l);
    await dir.getDirectoryHandle(key, { create: true });
  });
  host.path_open = suspend(
    async (fd, _flags, p, l, oflags, _base, _inherit, _fflags, out) => {
      const [dir, key] = await resolve(fd, p, l);
      let entry;
      if (!key || oflags & 2) {
        entry = { dir: key ? await dir.getDirectoryHandle(key) : dir };
      } else {
        const file = await dir.getFileHandle(key, { create: !!(oflags & 1) });
        const handle = await file.createSyncAccessHandle();
        if (oflags & 8) handle.truncate(0);
        entry = { handle, pos: 0 };
      }
      descriptors.set(next, entry);
      u32(out, next++);
    },
  );
  for (const op of [
    "fd_read",
    "fd_write",
    "fd_filestat_get",
    "fd_seek",
    "fd_close",
    "fd_fdstat_get",
  ]) {
    const original = host[op];
    host[op] = (fd, ...args) => {
      const entry = descriptors.get(fd);
      if (!entry || fd === 3) return original(fd, ...args);
      const [a, b, c] = args;
      const { handle } = entry;
      if (op === "fd_close") {
        handle?.flush();
        handle?.close();
        descriptors.delete(fd);
      } else if (op === "fd_filestat_get")
        stat(a, handle?.getSize() ?? 0, !!entry.dir);
      else if (op === "fd_fdstat_get") {
        bytes(a, 24).fill(0);
        u32(a, entry.dir ? 3 : 4);
      } else if (op === "fd_seek") {
        entry.pos =
          Number(a) + (b === 2 ? handle.getSize() : b === 1 ? entry.pos : 0);
        u64(c, entry.pos);
      } else {
        let total = 0;
        for (let i = 0; i < b; i++) {
          const slice = bytes(
            view().getUint32(a + i * 8, true),
            view().getUint32(a + i * 8 + 4, true),
          );
          const reading = op === "fd_read";
          const n = handle[reading ? "read" : "write"](slice, {
            at: entry.pos,
          });
          io[reading ? "read" : "written"] += n;
          total += n;
          entry.pos += n;
          if (n < slice.length) break;
        }
        u32(c, total);
      }
      return 0;
    };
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
    });
  }
  host.path_rename = suspend(async (fd, p, l, to, q, m) => {
    const [dir, key] = await resolve(fd, p, l);
    const [dest, target] = await resolve(to, q, m);
    const folder = await dir.getDirectoryHandle(key);
    if (typeof folder.move === "function") {
      await folder.move(dest, target);
      io.rename = "move";
    } else {
      // Test a flat snapshot folder only. File moves do not give atomic directory swaps.
      const replacement = await dest.getDirectoryHandle(target, {
        create: true,
      });
      for await (const [child, file] of folder.entries())
        await file.move(replacement, child);
      await dir.removeEntry(key);
      io.rename = "file moves";
    }
  });
  const { instance } = await WebAssembly.instantiateStreaming(
    fetch("./p1.wasm"),
    imports,
  );
  memory = instance.exports.memory;
  wasi.initialize({ exports: { memory } });
  await WebAssembly.promising(instance.exports._start)();
}

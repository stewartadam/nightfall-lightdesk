// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  Errno,
  Filetype,
  type WASIImports,
  WasiError,
} from "@bytecodealliance/preview1-shim";
import type { DemoFiles } from "./demo-opfs";

type File = Awaited<ReturnType<DemoFiles["open"]>>;
type Entry = {
  path: string;
  file?: File;
  rights?: bigint;
  append?: boolean;
  names?: FileSystemHandle[];
};

const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
const encoder = new TextEncoder();
const CREATE = 1;
const DIRECTORY = 2;
const EXCLUSIVE = 4;
const TRUNCATE = 8;
const WRITE = 1n << 6n;
const READ = 1n << 1n;

/** Return storage failures to Rust so the normal save and recovery paths can handle them. */
function errno(error: unknown): number {
  if (error instanceof WasiError) return error.errno;
  if (error instanceof RangeError) return Errno.Inval;
  if (error instanceof DOMException) {
    switch (error.name) {
      case "NotFoundError":
        return Errno.Noent;
      case "TypeMismatchError":
        return Errno.Notdir;
      case "InvalidModificationError":
        return Errno.Exist;
      case "InvalidStateError":
      case "NoModificationAllowedError":
        return Errno.Busy;
      case "QuotaExceededError":
        return Errno.Nospc;
      case "NotAllowedError":
      case "SecurityError":
        return Errno.Acces;
      default:
        return Errno.Io;
    }
  }
  throw error;
}

/** Suspend only calls that need asynchronous directory or handle operations. */
function suspend<A extends unknown[]>(
  operation: (...args: A) => Promise<void>,
): (...args: A) => number {
  const { Suspending } = WebAssembly as typeof WebAssembly & {
    Suspending: new (
      fn: (...args: A) => Promise<number>,
    ) => (...args: A) => number;
  };
  if (!Suspending) throw new Error("Browser storage requires WebAssembly JSPI");
  return new Suspending(async (...args) => {
    try {
      await operation(...args);
      return Errno.Success;
    } catch (error) {
      return errno(error);
    }
  });
}

/** Keep synchronous reads, writes and descriptor operations off the promise queue. */
function sync<A extends unknown[]>(
  operation: (...args: A) => number,
): (...args: A) => number {
  return (...args) => {
    try {
      return operation(...args);
    } catch (error) {
      return errno(error);
    }
  };
}

/**
 * Bind the history crate's Preview 1 calls to a single preopen at fd 3.
 * The trusted guest runs one operation at a time under withDemoStorage.
 * Retain the shim's stdio, preopen discovery, clocks and randomness.
 */
export function mountDemoFiles(
  files: DemoFiles,
  shim: WASIImports,
  memory: () => WebAssembly.Memory,
): WASIImports {
  const descriptors = new Map<number, Entry>([[3, { path: "" }]]);
  let next = 4;
  const ids = new Map<string, number>();
  let nextId = 1;

  /** Keep directory listings and metadata consistent across temporary-file publication. */
  function inode(name: string) {
    const id = ids.get(name);
    if (id !== undefined) return id;
    const allocated = nextId++;
    ids.set(name, allocated);
    return allocated;
  }

  /** Reacquire views after guest allocations that may have grown linear memory. */
  function bytes(start: number, size: number) {
    return new Uint8Array(memory().buffer, start >>> 0, size >>> 0);
  }

  /** Write a Preview 1 little-endian word. */
  function word(offset: number, value: number) {
    new DataView(memory().buffer).setUint32(offset, value, true);
  }

  /** Encode file lengths, offsets and cookies without truncating them to 32 bits. */
  function wide(offset: number, value: number | bigint) {
    new DataView(memory().buffer).setBigUint64(offset, BigInt(value), true);
  }

  /** Reject unknown descriptors instead of delegating them to the shim's memory store. */
  function entry(fd: number) {
    const result = descriptors.get(fd);
    if (!result) throw new WasiError(Errno.Badf);
    return result;
  }

  /** Keep lookups beneath their directory descriptor and canonicalize Rust's dot paths. */
  function path(fd: number, start: number, length: number) {
    const dir = entry(fd);
    if (dir.file) throw new WasiError(Errno.Notdir);
    let name: string;
    try {
      name = decoder.decode(bytes(start, length));
    } catch {
      throw new WasiError(Errno.Ilseq);
    }
    if (!name) throw new WasiError(Errno.Noent);
    const parts = name.split("/");
    if (name.startsWith("/") || parts.includes("..") || /[\\\0]/.test(name))
      throw new WasiError(Errno.Notcapable);
    return [dir.path, ...parts].filter((p) => p && p !== ".").join("/");
  }

  /** Encode the filestat fields used by Rust's metadata and same-file checks. */
  function stat(out: number, name: string, directory: boolean, size: number) {
    bytes(out, 64).fill(0);
    wide(out + 8, inode(name));
    word(out + 16, directory ? Filetype.Directory : Filetype.Regular);
    wide(out + 24, 1);
    wide(out + 32, size);
  }

  /** Transfer directly between OPFS and guest iovecs, including short reads at EOF. */
  function transfer(read: boolean): WASIImports["fd_read"] {
    return sync((fd, vectors, count, out) => {
      if (fd < 3)
        return (read ? shim.fd_read : shim.fd_write)(fd, vectors, count, out);
      const { file, rights, append } = entry(fd);
      if (!file) return Errno.Isdir;
      if (!((rights ?? 0n) & (read ? READ : WRITE))) return Errno.Badf;
      if (append && !read) file.seek(file.size());
      const view = new DataView(memory().buffer);
      let total = 0;
      for (let i = 0; i < count; i++) {
        const offset = vectors + i * 8;
        const buffer = bytes(
          view.getUint32(offset, true),
          view.getUint32(offset + 4, true),
        );
        const n = read ? file.read(buffer) : file.write(buffer);
        total += n;
        if (n < buffer.length) break;
      }
      word(out, total);
      return Errno.Success;
    });
  }

  /** Directory entries are already settled when their mutation promises resolve. */
  const flush: WASIImports["fd_sync"] = sync((fd) => {
    const { file, rights } = entry(fd);
    if (file && rights && rights & WRITE) file.sync();
    return Errno.Success;
  });

  /** Match unlink and rmdir separately even though OPFS supplies only removeEntry. */
  function remove(directory: boolean): WASIImports["path_unlink_file"] {
    return suspend(async (fd, p, len) => {
      const name = path(fd, p, len);
      if (!name) throw new WasiError(Errno.Busy);
      try {
        await files.remove(name, directory);
        ids.delete(name);
      } catch (error) {
        if (error instanceof DOMException) {
          if (error.name === "InvalidModificationError")
            throw new WasiError(Errno.Notempty);
          if (error.name === "TypeMismatchError" && !directory)
            throw new WasiError(Errno.Isdir);
        }
        throw error;
      }
    });
  }

  return {
    ...shim,
    // Never send unsupported path mutations to the shim's empty preopen.
    path_symlink: () => Errno.Notsup,
    path_readlink: () => Errno.Notsup,
    path_filestat_set_times: () => Errno.Notsup,
    /** Create only a fresh directory, including for final revision publication. */
    path_create_directory: suspend(async (fd, p, len) => {
      await files.mkdir(path(fd, p, len));
    }),
    /** Inspect files without reading the underlying media. */
    path_filestat_get: suspend(async (fd, _flags, p, len, out) => {
      const name = path(fd, p, len);
      const info = await files.stat(name);
      stat(out, name, info.directory, info.size);
    }),
    /** Open directories and files under one root, respecting create-new and truncate. */
    path_open: suspend(
      async (fd, _, p, len, flags, rights, _inherit, fdflags, out) => {
        const name = path(fd, p, len);
        const writable = Boolean(rights & WRITE);
        const create = Boolean(flags & CREATE);
        const item: Entry = {
          path: name,
          rights,
          append: Boolean(fdflags & 1),
        };
        if (!writable && (create || flags & TRUNCATE))
          throw new WasiError(Errno.Acces);
        if (create && flags & EXCLUSIVE) await files.requireMissing(name);
        if (!name || flags & DIRECTORY) {
          if (writable) throw new WasiError(Errno.Isdir);
          await files.directory(name);
        } else {
          try {
            item.file = await files.open(
              name,
              create ? "create" : writable ? "write" : "read",
            );
          } catch (error) {
            if (
              !(
                error instanceof DOMException &&
                error.name === "TypeMismatchError"
              )
            )
              throw error;
            await files.directory(name);
            if (writable) throw new WasiError(Errno.Isdir);
          }
          if (item.file && flags & TRUNCATE) {
            try {
              item.file.truncate(0);
            } catch (error) {
              item.file.close();
              throw error;
            }
          }
        }
        descriptors.set(next, item);
        word(out, next++);
      },
    ),
    /** Publish with a single file move. Directory moves are unsupported. */
    path_rename: suspend(async (fd, p, len, target, q, size) => {
      const from = path(fd, p, len);
      const to = path(target, q, size);
      if (!from || !to) throw new WasiError(Errno.Busy);
      await files.move(from, to);
      const id = ids.get(from);
      ids.delete(from);
      if (id === undefined) ids.delete(to);
      else ids.set(to, id);
    }),
    path_link: () => Errno.Notsup,
    path_remove_directory: remove(true),
    path_unlink_file: remove(false),
    fd_read: transfer(true),
    fd_write: transfer(false),
    fd_sync: flush,
    fd_datasync: flush,
    /** Release a shared reader reference or the exclusive writer. */
    fd_close: sync((fd) => {
      if (fd < 3) return shim.fd_close(fd);
      const { file } = entry(fd);
      descriptors.delete(fd);
      file?.close();
      return Errno.Success;
    }),
    /** Report the selected access rights and append flag. */
    fd_fdstat_get: sync((fd, out) => {
      if (fd <= 3) return shim.fd_fdstat_get(fd, out);
      const item = entry(fd);
      bytes(out, 24).fill(0);
      word(out, item.file ? Filetype.Regular : Filetype.Directory);
      if (item.append) bytes(out + 2, 1)[0] = 1;
      wide(out + 8, item.rights ?? 0n);
      return Errno.Success;
    }),
    /** Report an open descriptor's current length. */
    fd_filestat_get: sync((fd, out) => {
      if (fd < 3) return shim.fd_filestat_get(fd, out);
      const { path, file } = entry(fd);
      stat(out, path, !file, file?.size() ?? 0);
      return Errno.Success;
    }),
    /** Apply checked absolute, relative or end-relative seeks. */
    fd_seek: sync((fd, delta, whence, out) => {
      const { file } = entry(fd);
      if (!file || whence < 0 || whence > 2) return Errno.Inval;
      const base = whence === 0 ? 0 : whence === 1 ? file.tell() : file.size();
      file.seek(Number(BigInt(base) + delta));
      wide(out, file.tell());
      return Errno.Success;
    }),
    /** Keep a stable listing per descriptor while Rust removes entries during iteration. */
    fd_readdir: suspend(async (fd, buffer, length, cookie, out) => {
      const dir = entry(fd);
      if (dir.file) throw new WasiError(Errno.Notdir);
      if (!dir.names || cookie === 0n) {
        const handle = await files.directory(dir.path);
        const iterable = handle as FileSystemDirectoryHandle & {
          values(): AsyncIterable<FileSystemHandle>;
        };
        dir.names = [];
        for await (const child of iterable.values()) dir.names.push(child);
      }
      let used = 0;
      for (let i = Number(cookie); i < dir.names.length; i++) {
        const child = dir.names[i];
        const name = encoder.encode(child.name);
        const offset = buffer + used;
        if (used + 24 > length) {
          bytes(offset, length - used).fill(0);
          used = length;
          break;
        }
        wide(offset, i + 1);
        wide(
          offset + 8,
          inode(dir.path ? `${dir.path}/${child.name}` : child.name),
        );
        word(offset + 16, name.length);
        word(
          offset + 20,
          child.kind === "directory" ? Filetype.Directory : Filetype.Regular,
        );
        used += 24;
        const n = Math.min(name.length, length - used);
        bytes(offset + 24, n).set(name.subarray(0, n));
        used += n;
        if (used === length) break;
      }
      word(out, used);
    }),
  };
}

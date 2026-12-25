// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Worker-only methods missing from the window DOM declarations. */
interface SyncFile extends FileSystemFileHandle {
  /** Open a synchronous handle on this file from the dedicated engine worker. */
  createSyncAccessHandle(options?: {
    mode: "read-only" | "readwrite";
  }): Promise<SyncHandle>;
  /** Replace the destination after all handles to the staged file have closed. */
  move(directory: FileSystemDirectoryHandle, name: string): Promise<void>;
}

/** Operations needed by synchronous WASI descriptors. */
interface SyncHandle {
  /** Copy a bounded range without changing any other descriptor's offset. */
  read(buffer: Uint8Array, options: { at: number }): number;
  /** Write a bounded range of an exclusively held file. */
  write(buffer: Uint8Array, options: { at: number }): number;
  /** Release the browser's file lock. */
  close(): void;
  /** Wait for successful persistence before publishing a temporary file. */
  flush(): void;
  /** Return the current file length. */
  getSize(): number;
  /** Change a writable file's length. */
  truncate(length: number): void;
}

interface OpenFile {
  handle: Promise<SyncHandle>;
  writable: boolean;
  references: number;
}

/** Resolve only canonical relative paths. The path also keys the shared reader table. */
async function parent(root: FileSystemDirectoryHandle, path: string) {
  const parts = path.split("/");
  if (
    parts.some(
      (part) => !part || part === "." || part === ".." || /[\\\0]/.test(part),
    )
  )
    throw new TypeError("Expected a canonical path under the demo root");
  const name = parts.pop()!;
  let dir = root;
  for (const part of parts) dir = await dir.getDirectoryHandle(part);
  return { dir, name };
}

/** Own the OPFS handles for one session, including opens still in progress. */
export class DemoFiles {
  private readonly files = new Map<string, OpenFile>();
  private readonly moves = new Map<string, Promise<void>>();
  private readonly root: FileSystemDirectoryHandle;
  private stopped = false;

  /** Bind file names to this session's private root. */
  constructor(root: FileSystemDirectoryHandle) {
    this.root = root;
  }

  /** Resolve the mount itself or a directory below it for one serialized guest call. */
  async directory(path: string) {
    if (this.stopped) throw new Error("Demo storage closed");
    if (!path) return this.root;
    const { dir, name } = await parent(this.root, path);
    return dir.getDirectoryHandle(name);
  }

  /** Inspect a file without opening another handle or reading its payload. */
  async stat(path: string) {
    if (this.stopped) throw new Error("Demo storage closed");
    if (!path) return { directory: true, size: 0 };
    const open = this.files.get(path);
    if (open) return { directory: false, size: (await open.handle).getSize() };
    const { dir, name } = await parent(this.root, path);
    try {
      const file = await dir.getFileHandle(name);
      return { directory: false, size: (await file.getFile()).size };
    } catch (error) {
      if (
        !(error instanceof DOMException && error.name === "TypeMismatchError")
      )
        throw error;
      return { directory: true, size: 0 };
    }
  }

  /** The root lock and serialized guest calls make the existence check exclusive. */
  async requireMissing(path: string) {
    try {
      await this.stat(path);
    } catch (error) {
      if (error instanceof DOMException && error.name === "NotFoundError")
        return;
      throw error;
    }
    throw new DOMException("Entry exists", "InvalidModificationError");
  }

  /** Refuse an existing directory even though OPFS create would silently reuse it. */
  async mkdir(path: string) {
    await this.requireMissing(path);
    const { dir, name } = await parent(this.root, path);
    await dir.getDirectoryHandle(name, { create: true });
  }

  /** Check the entry kind before using OPFS's combined, nonrecursive removal API. */
  async remove(path: string, directory: boolean) {
    if (this.stopped || this.files.has(path) || this.moves.has(path))
      throw new DOMException("File is busy", "InvalidStateError");
    const { dir, name } = await parent(this.root, path);
    if (directory) await dir.getDirectoryHandle(name);
    else await dir.getFileHandle(name);
    await dir.removeEntry(name);
  }

  /** Resolve the actual handle only once for overlapping reads of the same path. */
  private async acquire(path: string, writable: boolean, create: boolean) {
    const { dir, name } = await parent(this.root, path);
    const file = (await dir.getFileHandle(name, { create })) as SyncFile;
    return file.createSyncAccessHandle({
      mode: writable ? "readwrite" : "read-only",
    });
  }

  /** Give each guest descriptor an independent cursor and share only immutable readers. */
  async open(path: string, mode: "read" | "write" | "create") {
    if (this.stopped) throw new Error("Demo storage closed");
    if (this.moves.has(path))
      throw new DOMException("File is moving", "InvalidStateError");
    const writable = mode !== "read";
    let entry = this.files.get(path);
    if (entry && (entry.writable || writable))
      throw new DOMException("File is busy", "InvalidStateError");
    if (!entry) {
      entry = {
        handle: this.acquire(path, writable, mode === "create"),
        writable,
        references: 0,
      };
      this.files.set(path, entry);
    }
    entry.references++;
    let handle: SyncHandle;
    try {
      handle = await entry.handle;
    } catch (error) {
      if (this.files.get(path) === entry) this.files.delete(path);
      throw error;
    }
    if (this.stopped) throw new Error("Demo storage closed");
    let closed = false;
    let position = 0;
    /** Reject use after close, especially while another reader still holds the file. */
    const check = (writing = false) => {
      if (closed || this.stopped) throw new Error("Descriptor closed");
      if (writing && !writable) throw new Error("Read-only descriptor");
    };
    return {
      /** Move only this descriptor's position. */
      seek(offset: number) {
        check();
        if (!Number.isSafeInteger(offset) || offset < 0)
          throw new RangeError("Invalid offset");
        position = offset;
      },
      /** Report the current logical position. */
      tell() {
        check();
        return position;
      },
      /** Read up to the destination size from this descriptor's cursor. */
      read(destination: Uint8Array) {
        check();
        const size = handle.read(destination, { at: position });
        position += size;
        return size;
      },
      /** Advance by the actual number of bytes written, including partial writes. */
      write(source: Uint8Array) {
        check(true);
        const size = handle.write(source, { at: position });
        position += size;
        return size;
      },
      /** Report the current length without reading the contents. */
      size() {
        check();
        return handle.getSize();
      },
      /** Apply the guest's explicit truncation request. */
      truncate(length: number) {
        check(true);
        handle.truncate(length);
      },
      /** Propagate failures to the guest before it can publish a new revision. */
      sync() {
        check(true);
        handle.flush();
      },
      /** Release the physical reader only when its last descriptor closes. */
      close: () => {
        if (closed || this.stopped) return;
        closed = true;
        if (--entry.references === 0) {
          this.files.delete(path);
          handle.close();
        }
      },
    };
  }

  /** Publish a closed staging file in one OPFS operation. No copy or delete fallback. */
  async move(from: string, to: string) {
    if (this.stopped) throw new Error("Demo storage closed");
    if ([from, to].some((path) => this.files.has(path) || this.moves.has(path)))
      throw new DOMException("File is busy", "InvalidStateError");
    const pending = this.publish(from, to);
    this.moves.set(from, pending);
    this.moves.set(to, pending);
    try {
      await pending;
    } finally {
      this.moves.delete(from);
      this.moves.delete(to);
    }
  }

  /** Keep both names reserved until the browser settles the move. */
  private async publish(from: string, to: string) {
    const [source, destination] = await Promise.all([
      parent(this.root, from),
      parent(this.root, to),
    ]);
    const file = (await source.dir.getFileHandle(source.name)) as SyncFile;
    await file.move(destination.dir, destination.name);
  }

  /** Close leaked descriptors and wait for outstanding acquisitions before releasing ownership. */
  async shutdown() {
    this.stopped = true;
    const pending = [...this.files.values()].map((entry) => entry.handle);
    this.files.clear();
    await Promise.allSettled(this.moves.values());
    for (const result of await Promise.allSettled(pending)) {
      if (result.status === "fulfilled") result.value.close();
    }
  }
}

/** Take the lock before touching OPFS. Only one same-origin worker may own a root. */
export async function withDemoStorage<T>(
  name: string,
  run: (files: DemoFiles) => Promise<T>,
): Promise<T> {
  return navigator.locks.request(
    `nightfall-demo:${name}`,
    { ifAvailable: true, mode: "exclusive" },
    async (lock) => {
      if (!lock) throw new Error("Demo storage is in use in another tab");
      const root = await (
        await navigator.storage.getDirectory()
      ).getDirectoryHandle(name, { create: true });
      const files = new DemoFiles(root);
      try {
        return await run(files);
      } finally {
        await files.shutdown();
      }
    },
  );
}

// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  Directory,
  type Inode,
  PreopenDirectory,
  SyncOPFSFile,
  File as WasiFile,
} from "@bjorn3/browser_wasi_shim";
import { isGzip } from "./gzip-bounded";
import { getLogger } from "./logger";

const log = getLogger(import.meta.url);

/** OPFS folder that holds the demo's data directory. */
const STORAGE_ROOT_NAME = "nightfall";
/** Web Lock that keeps a second demo tab from opening the same OPFS files. */
const STORAGE_LOCK_NAME = "nightfall-demo-storage";
/** Show folder the demo opens, seeded from the bundled show on first visit. */
export const DEMO_SHOW_NAME = "nightfall-demo";
const DEMO_SHOW_FOLDER = `${DEMO_SHOW_NAME}.nightfall-show`;
const SHOWFILE_NAME = "showfile.json.gz";

/** A file or folder as it was last written to OPFS. */
type PersistedEntry = { kind: "file"; inode: SyncOPFSFile } | { kind: "dir" };

/** A synchronous OPFS file handle, which only dedicated workers can open. */
type SyncAccessHandle = SyncOPFSFile["handle"];

/**
 * Open a sync access handle on `file`. The web UI compiles against the window DOM types,
 * which leave this worker-only method out.
 */
async function openSyncAccessHandle(
  file: FileSystemFileHandle,
): Promise<SyncAccessHandle> {
  const syncFile = file as FileSystemFileHandle & {
    createSyncAccessHandle(): Promise<SyncAccessHandle>;
  };
  // A worker that was just terminated may not have released its handle yet.
  for (let attempt = 1; ; attempt++) {
    try {
      return await syncFile.createSyncAccessHandle();
    } catch (error) {
      const locked =
        error instanceof DOMException &&
        error.name === "NoModificationAllowedError";
      if (!locked || attempt >= 20) throw error;
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  }
}

/**
 * The demo engine's data directory, backed by the origin private file system (OPFS).
 *
 * WASI file calls are synchronous but opening an OPFS file is not, so every stored file is
 * opened ahead of time with a sync access handle and handed to the engine as a
 * `SyncOPFSFile`. Reads and writes to those files go straight to OPFS. Files and folders the
 * engine creates, renames or deletes change only the in-memory tree until `flush` writes
 * those changes to OPFS, between engine ticks.
 */
export interface DemoStorage {
  /** Preopened directories for the engine: the data directory and an in-memory `/tmp`. */
  preopens: PreopenDirectory[];
  /** Write tree changes made since the last flush to OPFS. */
  flush(): Promise<void>;
  /** Close every sync access handle and release the storage lock. */
  close(): void;
}

/**
 * How long to wait for the storage lock. Reset demo terminates the previous worker, whose
 * lock and file handles the browser releases shortly after; another open tab keeps them.
 */
const STORAGE_LOCK_WAIT_MS = 3000;

/**
 * Take the demo storage lock for the rest of this worker's life, or return `false` when
 * another tab still holds it after a short wait.
 */
function acquireStorageLock(): Promise<boolean> {
  if (!navigator.locks) return Promise.resolve(false);
  return new Promise((resolve) => {
    navigator.locks
      .request(
        STORAGE_LOCK_NAME,
        { signal: AbortSignal.timeout(STORAGE_LOCK_WAIT_MS) },
        () => {
          resolve(true);
          return new Promise<void>(() => {});
        },
      )
      .catch(() => resolve(false));
  });
}

/** Write `bytes` to `name` in `dir`, replacing any existing content. */
async function writeOpfsFile(
  dir: FileSystemDirectoryHandle,
  name: string,
  bytes: Uint8Array,
): Promise<SyncAccessHandle> {
  const file = await dir.getFileHandle(name, { create: true });
  const handle = await openSyncAccessHandle(file);
  handle.truncate(0);
  handle.write(bytes, { at: 0 });
  handle.flush();
  return handle;
}

/**
 * Return `bytes` gzip-compressed. A server that sends the bundled `.gz` show with
 * `Content-Encoding: gzip` hands `fetch` the inflated JSON, but the engine reads show folders
 * as gzip.
 */
async function ensureGzip(bytes: Uint8Array): Promise<Uint8Array> {
  if (isGzip(bytes)) return bytes;
  const stream = new Blob([bytes as BlobPart])
    .stream()
    .pipeThrough(new CompressionStream("gzip"));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** Seed the bundled demo show when OPFS holds no copy of it yet. */
async function seedDemoShow(
  root: FileSystemDirectoryHandle,
  fetchShowfileGz: () => Promise<Uint8Array>,
): Promise<void> {
  const showDir = await root.getDirectoryHandle(DEMO_SHOW_FOLDER, {
    create: true,
  });
  try {
    await showDir.getFileHandle(SHOWFILE_NAME);
    return;
  } catch {
    // Missing: seed it below.
  }
  const handle = await writeOpfsFile(
    showDir,
    SHOWFILE_NAME,
    await ensureGzip(await fetchShowfileGz()),
  );
  handle.close();
  log.info("Seeded the demo show into browser storage");
}

/**
 * Walk an OPFS folder into a shim directory tree, opening a sync access handle for every
 * file, and record each path as persisted.
 */
async function loadOpfsTree(
  dir: FileSystemDirectoryHandle,
  prefix: string,
  persisted: Map<string, PersistedEntry>,
): Promise<Map<string, Inode>> {
  const contents = new Map<string, Inode>();
  for await (const [name, handle] of dir.entries()) {
    const path = `${prefix}${name}`;
    if (handle.kind === "directory") {
      const children = await loadOpfsTree(handle, `${path}/`, persisted);
      contents.set(name, new Directory(children));
      persisted.set(path, { kind: "dir" });
    } else {
      const inode = new SyncOPFSFile(await openSyncAccessHandle(handle));
      contents.set(name, inode);
      persisted.set(path, { kind: "file", inode });
    }
  }
  return contents;
}

/** List every path in a shim directory tree, parents before children. */
function walkTree(
  dir: Directory,
  prefix = "",
  out = new Map<string, Inode>(),
): Map<string, Inode> {
  for (const [name, inode] of dir.contents) {
    const path = `${prefix}${name}`;
    out.set(path, inode);
    if (inode instanceof Directory) walkTree(inode, `${path}/`, out);
  }
  return out;
}

/** Split a storage path into its parent folder path and entry name. */
function splitPath(path: string): [string, string] {
  const slash = path.lastIndexOf("/");
  return slash < 0 ? ["", path] : [path.slice(0, slash), path.slice(slash + 1)];
}

/** Find the shim directory at `path` in the tree rooted at `root`. */
function treeDirectory(root: Directory, path: string): Directory {
  let dir = root;
  for (const part of path ? path.split("/") : []) {
    const next = dir.contents.get(part);
    if (!(next instanceof Directory)) {
      throw new Error(`storage path ${path} is not a folder`);
    }
    dir = next;
  }
  return dir;
}

/** Copy a sync-access-handle file's bytes into memory. */
function readSyncFile(inode: SyncOPFSFile): Uint8Array {
  const bytes = new Uint8Array(inode.handle.getSize());
  inode.handle.read(bytes, { at: 0 });
  return bytes;
}

/**
 * Open the demo's OPFS data directory, seeding the demo show on first visit.
 *
 * With `reset`, everything the demo stored is deleted first. Returns `null` when the browser
 * has no OPFS, or another tab already runs the demo against the same storage; the demo then
 * runs its show from memory without saving.
 */
export async function openDemoStorage(
  fetchShowfileGz: () => Promise<Uint8Array>,
  reset = false,
): Promise<DemoStorage | null> {
  if (!navigator.storage?.getDirectory) return null;
  if (!(await acquireStorageLock())) {
    log.warn("Another tab holds the demo's browser storage");
    return null;
  }
  const persisted = new Map<string, PersistedEntry>();
  /** Close every sync access handle opened so far. */
  const close = (): void => {
    for (const entry of persisted.values()) {
      if (entry.kind === "file") entry.inode.handle.close();
    }
    persisted.clear();
  };
  let root: FileSystemDirectoryHandle;
  let dataDir: PreopenDirectory;
  try {
    const opfs = await navigator.storage.getDirectory();
    if (reset) {
      await opfs
        .removeEntry(STORAGE_ROOT_NAME, { recursive: true })
        .catch(() => undefined);
    }
    root = await opfs.getDirectoryHandle(STORAGE_ROOT_NAME, { create: true });
    await seedDemoShow(root, fetchShowfileGz);
    void navigator.storage.persist?.();
    dataDir = new PreopenDirectory(
      "/nightfall",
      await loadOpfsTree(root, "", persisted),
    );
  } catch (error) {
    close();
    throw error;
  }
  const tmpDir = new PreopenDirectory("/tmp", new Map());

  /** Resolve the OPFS folder handle at `path`, creating missing folders. */
  const opfsDirectory = async (
    path: string,
    create = true,
  ): Promise<FileSystemDirectoryHandle> => {
    let dir = root;
    for (const part of path ? path.split("/") : []) {
      dir = await dir.getDirectoryHandle(part, { create });
    }
    return dir;
  };

  /**
   * Remove `path` from OPFS, ignoring entries an earlier removal already took or whose
   * parent is now a file.
   */
  const removeOpfsEntry = async (path: string): Promise<void> => {
    const [parent, name] = splitPath(path);
    try {
      await (await opfsDirectory(parent, false)).removeEntry(name, {
        recursive: true,
      });
    } catch (error) {
      const gone =
        error instanceof DOMException &&
        (error.name === "NotFoundError" || error.name === "TypeMismatchError");
      if (!gone) throw error;
    }
  };

  /**
   * Bring OPFS in line with the shim tree.
   *
   * Handles of files the engine moved or deleted are read into memory where still needed,
   * then closed so their OPFS entries can be removed. Folders and in-memory files then get
   * written, and each written file is swapped back to a sync access handle.
   */
  const flush = async (): Promise<void> => {
    const current = walkTree(dataDir.dir);
    const pathOf = new Map<Inode, string>();
    for (const [path, inode] of current) pathOf.set(inode, path);
    // Every file under a moved or deleted folder has a stale path too, so closing file
    // handles here covers folder changes as well. A file replaced by another file is
    // overwritten in place, and paths that are gone are removed only after the new files
    // are written, so an interrupted flush never leaves a show folder without its show.
    const kindChangedPaths: string[] = [];
    const gonePaths: string[] = [];
    for (const [path, entry] of persisted) {
      const now = current.get(path);
      const unchanged =
        entry.kind === "file" ? now === entry.inode : now instanceof Directory;
      if (unchanged) continue;
      persisted.delete(path);
      if (now === undefined) gonePaths.push(path);
      else if (now instanceof Directory !== (entry.kind === "dir")) {
        kindChangedPaths.push(path);
      }
      if (entry.kind !== "file") continue;
      const movedPath = pathOf.get(entry.inode);
      if (movedPath !== undefined) {
        const [parent, name] = splitPath(movedPath);
        const copy = new WasiFile(readSyncFile(entry.inode));
        treeDirectory(dataDir.dir, parent).contents.set(name, copy);
        current.set(movedPath, copy);
      }
      entry.inode.handle.close();
    }
    for (const path of kindChangedPaths) await removeOpfsEntry(path);
    for (const [path, inode] of current) {
      if (persisted.has(path)) continue;
      const [parent, name] = splitPath(path);
      if (inode instanceof Directory) {
        await opfsDirectory(path);
        persisted.set(path, { kind: "dir" });
      } else if (inode instanceof WasiFile) {
        const handle = await writeOpfsFile(
          await opfsDirectory(parent),
          name,
          inode.data,
        );
        const synced = new SyncOPFSFile(handle);
        treeDirectory(dataDir.dir, parent).contents.set(name, synced);
        persisted.set(path, { kind: "file", inode: synced });
      }
    }
    for (const entry of persisted.values()) {
      if (entry.kind === "file") entry.inode.handle.flush();
    }
    for (const path of gonePaths) await removeOpfsEntry(path);
  };

  return {
    preopens: [dataDir, tmpDir],
    flush,
    close,
  };
}

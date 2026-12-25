// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { withDemoStorage } from "../../lib/demo-opfs";

/** Use real dedicated-worker handles, including a leaked reader on abrupt teardown. */
self.onmessage = async ({ data: { root, action } }) => {
  try {
    const result = await withDemoStorage(root, async (files) => {
      const name = "draft.json";
      if (action === "stage" || action === "publish") {
        const directory = await (
          await navigator.storage.getDirectory()
        ).getDirectoryHandle(root);
        const revisions = await directory.getDirectoryHandle("revisions", {
          create: true,
        });
        const revision = await revisions.getDirectoryHandle("save", {
          create: true,
        });
        if (action === "stage") {
          await revisions.getDirectoryHandle(".tmp", { create: true });
          for (const part of ["showfile.json.gz", "manifest.json"]) {
            const file = await files.open(`revisions/.tmp/${part}`, "create");
            file.write(new TextEncoder().encode(part));
            file.sync();
            file.close();
          }
          await files.move(
            "revisions/.tmp/showfile.json.gz",
            "revisions/save/showfile.json.gz",
          );
          self.postMessage("staged");
          await new Promise(() => {});
        }
        try {
          await revision.getFileHandle("manifest.json");
          throw new Error("Partial revision was published");
        } catch (error) {
          if (
            !(error instanceof DOMException && error.name === "NotFoundError")
          )
            throw error;
        }
        await files.move(
          "revisions/.tmp/manifest.json",
          "revisions/save/manifest.json",
        );
        return Promise.all(
          ["showfile.json.gz", "manifest.json"].map(async (part) => {
            const file = await revision.getFileHandle(part);
            return (await file.getFile()).text();
          }),
        );
      }
      if (action === "hold" || action === "replace") {
        const file = await files.open("pending", "create");
        file.truncate(0);
        file.write(
          new Uint8Array(action === "hold" ? [10, 20, 30, 40] : [5, 6]),
        );
        file.sync();
        file.close();
        await files.move("pending", name);
        if (action === "replace") return "saved";
        await files.open(name, "read");
        self.postMessage("ready");
        await new Promise(() => {});
      }
      if (action === "verify") {
        const reader = await files.open(name, "read");
        const bytes = new Uint8Array(reader.size());
        reader.read(bytes);
        reader.close();
        return [...bytes];
      }
      const [a, b] = await Promise.all([
        files.open(name, "read"),
        files.open(name, "read"),
      ]);
      const first = new Uint8Array(2);
      const second = new Uint8Array(2);
      const remaining = new Uint8Array(2);
      a.read(first);
      b.seek(2);
      b.read(second);
      b.close();
      let busy = false;
      let readonly = false;
      try {
        await files.open(name, "write");
      } catch (error) {
        busy =
          error instanceof DOMException && error.name === "InvalidStateError";
      }
      try {
        a.write(first);
      } catch (error) {
        readonly =
          error instanceof Error && error.message === "Read-only descriptor";
      }
      a.read(remaining);
      a.close();
      return {
        first: [...first],
        second: [...second],
        remaining: [...remaining],
        busy,
        readonly,
      };
    });
    self.postMessage(result);
  } catch (error) {
    self.postMessage(String(error));
  }
};

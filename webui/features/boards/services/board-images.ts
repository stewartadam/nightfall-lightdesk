// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { getLogger } from "../../../lib/logger";
import { resolveShowfileResourceUrl } from "../../../lib/showfile-resources";

const log = getLogger(import.meta.url);

/** File types the image picker offers; the backend checks the contents again. */
export const BOARD_IMAGE_ACCEPT =
  "image/png,image/jpeg,image/webp,image/gif,image/svg+xml,.png,.jpg,.jpeg,.webp,.gif,.svg";

/** Folder of the open show that holds button images. */
const BOARD_IMAGE_DIR = "board-images";

/**
 * Returns the URL of a stored button image, or `undefined` when no show is mounted yet.
 *
 * Image IDs are content hashes, so the URL needs no revision to stay fresh.
 */
export function boardImageUrl(image: string): string | undefined {
  try {
    return (
      resolveShowfileResourceUrl(`${BOARD_IMAGE_DIR}/${image}`) || undefined
    );
  } catch (error) {
    log.debug("Board image URL unavailable", { image, error });
    return undefined;
  }
}

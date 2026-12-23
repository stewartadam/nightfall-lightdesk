// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { BrowserEngine } from "./base.js";

export { default } from "./base.js";

/** Pass the same prepared demo JSON to the unmodified release bindings. */
export function create(id, json) {
  return new BrowserEngine(id, json);
}

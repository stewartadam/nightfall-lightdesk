// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Shares the HTTP API prefix with Node test helpers without importing
 * browser runtime code.
 */

/** Callers append a route that starts with a slash. */
export const API_BASE = "/api/v1";

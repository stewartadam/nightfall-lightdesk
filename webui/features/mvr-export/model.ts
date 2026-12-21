// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

export type Category = "fixtures" | "scenery";
export interface Row {
  uid: string;
  id: number;
  name: string;
  category: string;
  profile: string | null;
  patch: string[];
  issue: string | null;
}
export interface Review {
  session: string;
  fixtures: Row[];
  scenery: Row[];
  profiles: Record<
    string,
    { name: string; original: boolean; error: string | null }
  >;
  groups: { name: string; members: string[] }[];
}
export interface Settings {
  enabled: Record<Category, boolean>;
  selected: Record<Category, string[] | null>;
  patch: boolean;
  generate: boolean;
  overrides: Record<string, boolean>;
}

/** Null means all, including future additions. Explicit lists survive renumbering. */
export function defaults(): Settings {
  return {
    enabled: { fixtures: true, scenery: true },
    selected: { fixtures: null, scenery: null },
    patch: true,
    generate: true,
    overrides: {},
  };
}

/** Ignore stale objects and malformed local preferences when reopening a show. */
export function restore(raw: string | null, review: Review): Settings {
  const result = defaults();
  if (!raw) return result;
  try {
    const stored: Settings = JSON.parse(raw);
    for (const category of ["fixtures", "scenery"] as const) {
      result.enabled[category] = stored.enabled[category] !== false;
      if (Array.isArray(stored.selected[category])) {
        const saved = new Set(stored.selected[category]);
        result.selected[category] = review[category]
          .map((row) => row.uid)
          .filter((uid) => saved.has(uid));
      }
    }
    result.patch = stored.patch !== false;
    result.generate = stored.generate !== false;
    for (const key of Object.keys(review.profiles)) {
      if (typeof stored.overrides?.[key] === "boolean")
        result.overrides[key] = stored.overrides[key];
    }
    return result;
  } catch {
    return defaults();
  }
}

/** Apply a bulk edit once. Group membership has no authority over later edits. */
export function edit(
  rows: Row[],
  selection: string[] | null,
  members: string[],
  include: boolean,
): string[] | null {
  const ids = new Set(selection ?? rows.map((row) => row.uid));
  for (const id of members)
    if (include) ids.add(id);
    else ids.delete(id);
  const next = rows.map((row) => row.uid).filter((id) => ids.has(id));
  return next.length === rows.length ? null : next;
}

/** Derive the download and all diagnostics from the same enabled subset. */
export function plan(review: Review, settings: Settings) {
  /** Resolve top-level switches independently from the stored item selections. */
  const selected = (key: Category) => {
    const members = settings.selected[key];
    if (!settings.enabled[key]) return [];
    if (!members) return review[key];
    const ids = new Set(members);
    return review[key].filter((row) => ids.has(row.uid));
  };
  const fixtures = selected("fixtures");
  const scenery = selected("scenery");
  const counts = new Map<string, number>();
  for (const row of fixtures)
    if (row.profile)
      counts.set(row.profile, (counts.get(row.profile) ?? 0) + 1);
  const issues: string[] = [];
  const omit: string[] = [];
  const profiles = Array.from(counts, ([key, count]) => {
    const profile = review.profiles[key];
    const generate =
      !profile.error && (settings.overrides[key] ?? settings.generate);
    if (!profile.original) {
      if (!generate) omit.push(key);
      issues.push(
        profile.name +
          " — " +
          (generate
            ? "Generated GDTF uses generic geometry and linear functions."
            : (profile.error ? `${profile.error}. ` : "") +
              "Match this type in the receiving application."),
      );
    }
    return { ...profile, key, count, generate };
  });
  for (const row of [...fixtures, ...scenery]) {
    if (row.issue && (!row.profile || settings.patch))
      issues.push(`${row.name || row.id} — ${row.issue}`);
  }
  const unpatched = fixtures.filter(
    (row) => !row.patch.length && !row.issue,
  ).length;
  if (settings.patch && unpatched)
    issues.push(`${unpatched} unpatched fixture(s) will have no DMX address.`);
  return {
    issues,
    profiles,
    request: {
      session: review.session,
      fixtures: fixtures.map((r) => r.uid),
      scenery: scenery.map((r) => r.uid),
      patch: settings.patch,
      omit,
    },
  };
}

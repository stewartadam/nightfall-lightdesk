// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { computed, type ReadableAtom } from "nanostores";
import type { Accessor } from "solid-js";
import { useShallowStore } from "../../../lib/use-shallow-store";
import {
  clips,
  cues,
  macros,
  masters,
  sequences,
  timelines,
} from "../../../state/appStores";
import type * as types from "../../../types";
import { type ActionTargetNames, normalizeActionUid } from "./action-catalog";

/** Identifies one object that an action argument can reference. */
export interface ActionTargetOption {
  /** Normalized UID stored in action arguments. */
  uid: string;
  /** Numeric console ID used for ordering and display. */
  id: number;
  /** Display label including the console ID. */
  label: string;
}

/**
 * Returns the selectable objects of one object kind, in console ID order.
 *
 * Returns undefined for kinds this client cannot list, such as faders, which are typed as
 * an index, or kinds registered by a backend plugin this client does not know.
 */
export type ActionTargetOptions = (
  kind: types.ActionObjectKind,
) => readonly ActionTargetOption[] | undefined;

/** How an argument of one object kind stores the object it addresses. */
export type ActionObjectAddressing = "uid" | "index";

/** How this client lists and names the objects of one object kind. */
type ObjectKindTargets =
  | {
      /** Objects stored as UID strings and chosen from a list. */
      addressedBy: "uid";
      /** Selectable objects in console ID order. */
      options: ReadableAtom<ActionTargetOption[]>;
      /** Display labels keyed by normalized UID. */
      labels: ReadableAtom<ReadonlyMap<string, string>>;
    }
  | {
      /** Objects stored as one-based indexes and typed as a number. */
      addressedBy: "index";
      /** Noun shown before the index, such as "Fader". */
      noun: string;
    };

/** Converts store records with identifiers into sorted picker options. */
function toOptions(
  records: Iterable<{
    identifiers: { uid: string; id: number; label: string };
  }>,
): ActionTargetOption[] {
  return Array.from(records, (record) => ({
    uid: normalizeActionUid(record.identifiers.uid),
    id: record.identifiers.id,
    label: `${record.identifiers.id}: ${record.identifiers.label}`,
  })).sort((left, right) => left.id - right.id);
}

/** Returns whether two option lists name the same targets in the same order. */
function sameOptions(
  left: readonly ActionTargetOption[],
  right: readonly ActionTargetOption[],
): boolean {
  return (
    left.length === right.length &&
    left.every(
      (option, index) =>
        option.uid === right[index].uid &&
        option.id === right[index].id &&
        option.label === right[index].label,
    )
  );
}

/**
 * Derives one shared option list from a backend store.
 *
 * Backend stores change for many reasons that leave identities untouched (playback state,
 * cue timings), so the previous list is kept when the targets are unchanged and subscribers
 * are only notified when a target is added, removed, renumbered, or renamed.
 */
function targetOptionsStore<Value>(
  source: ReadableAtom<Value>,
  records: (value: Value) => Iterable<{
    identifiers: { uid: string; id: number; label: string };
  }>,
): ReadableAtom<ActionTargetOption[]> {
  let previous: ActionTargetOption[] = [];
  return computed(source, (value) => {
    const next = toOptions(records(value));
    if (!sameOptions(previous, next)) previous = next;
    return previous;
  });
}

/**
 * Builds the targets of a kind whose objects are stored by UID, listing and naming them
 * from one backend store.
 */
function uidTargets<Value>(
  source: ReadableAtom<Value>,
  records: (value: Value) => Iterable<{
    identifiers: { uid: string; id: number; label: string };
  }>,
): ObjectKindTargets {
  const options = targetOptionsStore(source, records);
  const labels = computed(
    options,
    (list) => new Map(list.map((option) => [option.uid, option.label])),
  );
  return { addressedBy: "uid", options, labels };
}

/**
 * Builds the cue targets, named `sequence.cue: label` because cue numbers are scoped to
 * their sequence, and ordered by sequence then cue number.
 *
 * A cue in no sequence keeps its bare number. The previous list is kept while identities
 * are unchanged, as {@link targetOptionsStore} does.
 */
function cueTargets(): ObjectKindTargets {
  let previous: ActionTargetOption[] = [];
  const options = computed([cues, sequences], (cueMap, sequenceMap) => {
    const sequenceIdByCue = new Map<string, number>();
    for (const sequence of Object.values(sequenceMap)) {
      for (const step of sequence.steps) {
        const uid = normalizeActionUid(step);
        if (!sequenceIdByCue.has(uid)) {
          sequenceIdByCue.set(uid, sequence.identifiers.id);
        }
      }
    }
    const next = Object.values(cueMap)
      .map((cue) => {
        const uid = normalizeActionUid(cue.identifiers.uid);
        const sequenceId = sequenceIdByCue.get(uid);
        const number =
          sequenceId === undefined
            ? String(cue.identifiers.id)
            : `${sequenceId}.${cue.identifiers.id}`;
        return {
          option: {
            uid,
            id: cue.identifiers.id,
            label: `${number}: ${cue.identifiers.label}`,
          },
          sequenceId: sequenceId ?? Number.POSITIVE_INFINITY,
        };
      })
      .sort(
        (left, right) =>
          left.sequenceId - right.sequenceId ||
          left.option.id - right.option.id,
      )
      .map(({ option }) => option);
    if (!sameOptions(previous, next)) previous = next;
    return previous;
  });
  const labels = computed(
    options,
    (list) => new Map(list.map((option) => [option.uid, option.label])),
  );
  return { addressedBy: "uid", options, labels };
}

/**
 * Object kinds this client can pick and name, keyed by the name the owning backend plugin
 * registers (for example `CLIP_OBJECT_KIND` in the clips crate).
 *
 * A kind missing here still works: pickers fall back to a text field and stored values are
 * shown as they are.
 */
const objectKindTargets: Readonly<Record<string, ObjectKindTargets>> = {
  clip: uidTargets(clips, (value) =>
    Object.values(value).map(([clip]) => clip),
  ),
  master: uidTargets(masters, Object.values),
  timeline: uidTargets(timelines, Object.values),
  cue: cueTargets(),
  macro: uidTargets(macros, Object.values),
  fader: { addressedBy: "index", noun: "Fader" },
};

/** Returns how arguments of an object kind store their object, if this client knows the kind. */
export function actionObjectAddressing(
  kind: types.ActionObjectKind,
): ActionObjectAddressing | undefined {
  return objectKindTargets[kind]?.addressedBy;
}

/**
 * Builds a name lookup that reads each UID kind's label map through the given accessor.
 *
 * Index kinds are named by their noun and index, and unknown kinds by their raw value.
 */
function namesFrom(
  read: (
    labels: ReadableAtom<ReadonlyMap<string, string>>,
  ) => Accessor<ReadonlyMap<string, string>>,
): ActionTargetNames {
  const labelReaders = new Map<string, Accessor<ReadonlyMap<string, string>>>();
  for (const [kind, targets] of Object.entries(objectKindTargets)) {
    if (targets.addressedBy === "uid") {
      labelReaders.set(kind, read(targets.labels));
    }
  }
  return (kind, value) => {
    const targets = objectKindTargets[kind];
    if (!targets) return String(value);
    if (targets.addressedBy === "index") return `${targets.noun} ${value}`;
    return labelReaders.get(kind)?.().get(normalizeActionUid(value));
  };
}

/**
 * Builds display-name lookups over the targets currently in the backend stores.
 *
 * Unlike {@link useActionTargetNames}, this reads each store once without tracking changes,
 * for describing actions outside a reactive scope such as in a command's completion.
 */
export function actionTargetNamesSnapshot(): ActionTargetNames {
  return namesFrom((labels) => {
    const snapshot = labels.get();
    return () => snapshot;
  });
}

/**
 * Tracks the objects action arguments can reference, reactive to backend stores.
 *
 * The option lists are derived once and shared by every consumer, so mounting many
 * consumers costs one subscription per listed kind instead of a copy of every clip and cue.
 */
export function useActionTargetOptions(): ActionTargetOptions {
  const readers = new Map<string, Accessor<readonly ActionTargetOption[]>>();
  for (const [kind, targets] of Object.entries(objectKindTargets)) {
    if (targets.addressedBy === "uid") {
      readers.set(kind, useShallowStore(targets.options));
    }
  }
  return (kind) => readers.get(kind)?.();
}

/**
 * Builds reactive display-name lookups over the targets in the backend stores.
 *
 * Every mappable control uses these, so the lookups share module-level label maps rather
 * than mirroring the clip and cue stores per component.
 */
export function useActionTargetNames(): ActionTargetNames {
  return namesFrom(useShallowStore);
}

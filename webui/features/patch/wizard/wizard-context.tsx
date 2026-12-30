// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  createContext,
  createMemo,
  createSignal,
  type ParentComponent,
  useContext,
} from "solid-js";
import {
  computeFixtureChannelCount,
  libraryDefinitionId,
} from "../../../lib/fixture-service";
import { getLogger } from "../../../lib/logger";
import { useStore } from "../../../lib/use-nanostore";
import { useSharedStore } from "../../../lib/use-shared-store";
import { fixtureProfile, fixtures } from "../../../state/appStores";
import type { ConsolePatchProblem } from "../model/console-patch-allocation";
import {
  type PatchWizardFieldValidity,
  type PatchWizardNumberFields,
  patchFixtureCount,
  validatePatchWizardFields,
} from "../model/patch-wizard-fields";

const log = getLogger(import.meta.url);

export type WizardStep =
  | "fixture-selection"
  | "mode-selection"
  | "configure"
  | "review";

const WIZARD_STEPS: WizardStep[] = [
  "fixture-selection",
  "mode-selection",
  "configure",
  "review",
];

const STEP_LABELS: Record<WizardStep, string> = {
  "fixture-selection": "Fixture",
  "mode-selection": "Mode",
  configure: "Configure",
  review: "Review",
};

/**
 * Wizard selections. The numeric fields hold whatever number the user typed (null when blank),
 * so invalid entries stay visible and block Next until corrected; see
 * {@link validatePatchWizardFields}.
 */
export interface PatchWizardState extends PatchWizardNumberFields {
  fixtureDefinitionId: string | null;
  fixtureMode: string | null;
  assignConsoleDmx: boolean;
  label: string;
  morphFixtureIds: number[];
}

const initialState: PatchWizardState = {
  fixtureDefinitionId: null,
  fixtureMode: null,
  assignConsoleDmx: true,
  universeId: null,
  startAddress: null,
  quantity: 1,
  firstFixtureId: null,
  label: "",
  morphFixtureIds: [],
};

interface OpenPatchWizardOptions {
  morphFixtureIds?: number[];
}

interface PatchWizardContextValue {
  isOpen: () => boolean;
  openWizard: (options?: OpenPatchWizardOptions) => void;
  closeWizard: () => void;
  currentStep: () => WizardStep;
  currentStepIndex: () => number;
  stepCount: () => number;
  stepLabel: (step: WizardStep) => string;
  allSteps: () => WizardStep[];
  goToStep: (step: WizardStep) => void;
  goToNextStep: () => void;
  goToPreviousStep: () => void;
  canGoNext: () => boolean;
  canGoPrevious: () => boolean;
  isLastStep: () => boolean;
  isFirstStep: () => boolean;
  state: () => PatchWizardState;
  /** One past the highest fixture ID in the show, suggested for the first new fixture. */
  nextFixtureId: () => number;
  /** ID the first new fixture receives: the user's choice, or the suggested next ID. */
  baseFixtureId: () => number;
  /** Whether each typed number on the configure step is usable. */
  fieldValidity: () => PatchWizardFieldValidity;
  /** Number of fixtures to create, or null while the typed quantity is invalid. */
  fixtureQuantity: () => number | null;
  /** First new fixture ID that an existing fixture already uses, if any. */
  fixtureIdConflict: () => number | undefined;
  updateState: (updates: Partial<PatchWizardState>) => void;
  resetState: () => void;
  /** First reason the configured console patch cannot be applied, set by the configure step. */
  patchProblem: () => ConsolePatchProblem | null;
  setPatchProblem: (problem: ConsolePatchProblem | null) => void;
}

const PatchWizardContext = createContext<PatchWizardContextValue>();

export const PatchWizardProvider: ParentComponent = (props) => {
  const [isOpen, setIsOpen] = createSignal(false);
  const [currentStep, setCurrentStep] =
    createSignal<WizardStep>("fixture-selection");
  const [draft, setState] = createSignal<PatchWizardState>({ ...initialState });
  const $profile = useStore(fixtureProfile);
  /** Only suppress address assignment for the matching profile, keeping the user's choice on Back. */
  const state = createMemo(() => {
    const current = draft();
    if (!isOpen() || !current.assignConsoleDmx) return current;
    const profile = $profile();
    if (
      profile?.fixture &&
      libraryDefinitionId(profile.info) === current.fixtureDefinitionId &&
      profile.fixture.mode === current.fixtureMode &&
      computeFixtureChannelCount(profile.fixture) === 0
    ) {
      return { ...current, assignConsoleDmx: false };
    }
    return current;
  });
  const [patchProblem, setPatchProblem] =
    createSignal<ConsolePatchProblem | null>(null);
  const $fixtures = useSharedStore(fixtures);

  /**
   * Suggests numbering new fixtures after the highest ID in the show, so none are overwritten.
   * Reads the show only while the wizard is open, since the provider is always mounted.
   */
  const nextFixtureId = createMemo(() =>
    isOpen()
      ? Object.values($fixtures()).reduce(
          (highest, fixture) => Math.max(highest, fixture.identifiers.id),
          0,
        ) + 1
      : 1,
  );

  /** Checks every typed number on the configure step against its allowed range. */
  const fieldValidity = createMemo(() => validatePatchWizardFields(state()));

  /** The number of fixtures this run affects: the morph selection, or the typed quantity when valid. */
  const fixtureQuantity = createMemo(() => patchFixtureCount(state()));

  /** Resolves the first new fixture's ID from the user's choice, falling back to the suggestion. */
  const baseFixtureId = createMemo(() =>
    fieldValidity().firstFixtureId
      ? (state().firstFixtureId ?? nextFixtureId())
      : nextFixtureId(),
  );

  /** Finds the first new fixture ID already used in the show, which Finish would overwrite. */
  const fixtureIdConflict = createMemo(() => {
    const quantity = fixtureQuantity();
    if (!isOpen() || state().morphFixtureIds.length > 0 || quantity === null) {
      return undefined;
    }
    const existing = new Set(
      Object.values($fixtures()).map((fixture) => fixture.identifiers.id),
    );
    const first = baseFixtureId();
    return Array.from({ length: quantity }, (_, index) => first + index).find(
      (id) => existing.has(id),
    );
  });

  /** Returns the step sequence for either patching new fixtures or morphing existing ones. */
  const activeSteps = createMemo<WizardStep[]>(() =>
    state().morphFixtureIds.length > 0
      ? ["fixture-selection", "mode-selection", "review"]
      : WIZARD_STEPS,
  );

  const currentStepIndex = createMemo(() =>
    activeSteps().indexOf(currentStep()),
  );

  const stepCount = () => activeSteps().length;

  const allSteps = () => activeSteps();

  const stepLabel = (step: WizardStep) => STEP_LABELS[step];

  const isFirstStep = createMemo(() => currentStepIndex() === 0);
  const isLastStep = createMemo(
    () => currentStepIndex() === activeSteps().length - 1,
  );

  const canGoNext = createMemo(() => {
    const step = currentStep();
    const s = state();

    switch (step) {
      case "fixture-selection":
        return s.fixtureDefinitionId !== null;
      case "mode-selection":
        return s.fixtureMode !== null;
      case "configure": {
        const valid = fieldValidity();
        if (
          !valid.quantity ||
          !valid.firstFixtureId ||
          fixtureIdConflict() !== undefined
        ) {
          return false;
        }
        if (!s.assignConsoleDmx) return true;
        return valid.universe && valid.startAddress && patchProblem() === null;
      }
      case "review":
        return true;
      default:
        return false;
    }
  });

  const canGoPrevious = createMemo(() => !isFirstStep());

  /** Open the wizard with optional existing fixture IDs to update in place. */
  const openWizard = (options: OpenPatchWizardOptions = {}) => {
    log.info("Opening patch wizard");
    const morphFixtureIds = options.morphFixtureIds ?? [];
    setCurrentStep("fixture-selection");
    setState({
      ...initialState,
      assignConsoleDmx: morphFixtureIds.length === 0,
      quantity: morphFixtureIds.length || initialState.quantity,
      morphFixtureIds,
    });
    setPatchProblem(null);
    setIsOpen(true);
  };

  const closeWizard = () => {
    log.info("Closing patch wizard");
    setIsOpen(false);
  };

  const goToStep = (step: WizardStep) => {
    const steps = activeSteps();
    const targetIndex = steps.indexOf(step);
    if (targetIndex >= 0 && targetIndex <= steps.length - 1) {
      log.trace(`Navigating to step: ${step}`);
      setCurrentStep(step);
    }
  };

  const goToNextStep = () => {
    if (!isLastStep() && canGoNext()) {
      const steps = activeSteps();
      const nextIndex = currentStepIndex() + 1;
      setCurrentStep(steps[nextIndex]);
      log.trace(`Moving to next step: ${steps[nextIndex]}`);
    }
  };

  const goToPreviousStep = () => {
    if (!isFirstStep()) {
      const steps = activeSteps();
      const prevIndex = currentStepIndex() - 1;
      setCurrentStep(steps[prevIndex]);
      log.trace(`Moving to previous step: ${steps[prevIndex]}`);
    }
  };

  const updateState = (updates: Partial<PatchWizardState>) => {
    setState((prev) => ({ ...prev, ...updates }));
  };

  const resetState = () => {
    setState({ ...initialState });
    setCurrentStep("fixture-selection");
  };

  const value: PatchWizardContextValue = {
    isOpen,
    openWizard,
    closeWizard,
    currentStep,
    currentStepIndex,
    stepCount,
    stepLabel,
    allSteps,
    goToStep,
    goToNextStep,
    goToPreviousStep,
    canGoNext,
    canGoPrevious,
    isLastStep,
    isFirstStep,
    state,
    nextFixtureId,
    baseFixtureId,
    fieldValidity,
    fixtureQuantity,
    fixtureIdConflict,
    updateState,
    resetState,
    patchProblem,
    setPatchProblem,
  };

  return (
    <PatchWizardContext.Provider value={value}>
      {props.children}
    </PatchWizardContext.Provider>
  );
};

export const usePatchWizard = () => {
  const ctx = useContext(PatchWizardContext);
  if (!ctx) {
    throw new Error("usePatchWizard must be used within PatchWizardProvider");
  }
  return ctx;
};

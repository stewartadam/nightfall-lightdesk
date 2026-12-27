// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Post-processing setup for visualizer.
 * Configures bloom effect for enhanced lighting visuals.
 */

import { bloom } from "three/addons/tsl/display/BloomNode.js";
import { fxaa } from "three/addons/tsl/display/FXAANode.js";
import { gaussianBlur } from "three/addons/tsl/display/GaussianBlurNode.js";
import { outline } from "three/addons/tsl/display/OutlineNode.js";
import {
  Fn,
  float,
  fwidth,
  int,
  luminance,
  min,
  mix,
  pass,
  renderOutput,
  smoothstep,
  uniform,
  uv,
  vec2,
  vec3,
  vec4,
} from "three/tsl";
import type { Camera, Node, Object3D } from "three/webgpu";
import {
  Color,
  NodeMaterial,
  QuadMesh,
  RenderPipeline,
  Scene,
  UnsignedByteType,
  type WebGPURenderer,
} from "three/webgpu";
import {
  DEFAULT_VISUALIZER_LOOK,
  exposureScale,
  sanitizeVisualizerLook,
  type VisualizerLook,
} from "../look";
import { GpuBudget, type GpuBudgetSample } from "./gpu-budget";
import { advanceHaze, disposeHazeMedium } from "./haze-medium";
import {
  createOpticalRenderContext,
  type OpticalRenderContext,
} from "./optical-render-context";
import { OpticalSurfaceLighting } from "./optical-surface-lighting";
import { syncOutlineProxyVisibility } from "./outline-proxies";

/** Share of the blurred atmosphere added back as multiply scattered light, at Haze 1. */
const HAZE_HALO_WEIGHT = 0.35;
/** Haze setting above which the halo stops strengthening, so thick haze does not wash out. */
const HAZE_HALO_MAX_HAZE = 1.5;
/** Gaussian sigma of the halo blur, in taps. */
const HAZE_HALO_SIGMA = 5;
/**
 * Atmosphere texels between halo blur taps at the full atmosphere resolution; with the sigma
 * this sets the halo's reach, kept constant on screen as the GPU budget rescales the atmosphere.
 */
const HAZE_HALO_TAP_SPACING = 2;
/** Atmosphere resolution scale at which the halo taps sit HAZE_HALO_TAP_SPACING texels apart. */
const HAZE_HALO_REFERENCE_SCALE = 0.5;
/** Resolution of the halo blur relative to the atmosphere; the halo has no fine detail. */
const HAZE_HALO_RESOLUTION = 0.5;

/** Post-processing configuration */
export interface PostProcessingConfig {
  /** Bloom strength (default: 0.8) */
  bloomStrength: number;
  /** Bloom radius (default: 0.85) */
  bloomRadius: number;
  /** Bloom threshold (default: 0.8) */
  bloomThreshold: number;
  /** Selection outline intensity multiplier */
  outlineStrength: number;
  /** Selection outline edge thickness */
  outlineThickness: number;
  /** Selection outline glow amount */
  outlineGlow: number;
  /** Selection outline visible edge color */
  outlineVisibleColor: string;
  /** Selection outline hidden edge color */
  outlineHiddenColor: string;
  /** Edit-selection outline intensity multiplier */
  editSelectionOutlineStrength: number;
  /** Edit-selection outline edge thickness */
  editSelectionOutlineThickness: number;
  /** Edit-selection outline glow amount */
  editSelectionOutlineGlow: number;
  /** Edit-selection outline visible edge color */
  editSelectionOutlineVisibleColor: string;
  /** Edit-selection outline hidden edge color */
  editSelectionOutlineHiddenColor: string;
  /** Programmer-value outline intensity multiplier */
  programmerValueOutlineStrength: number;
  /** Programmer-value outline edge thickness */
  programmerValueOutlineThickness: number;
  /** Programmer-value outline glow amount */
  programmerValueOutlineGlow: number;
  /** Programmer-value outline visible edge color */
  programmerValueOutlineVisibleColor: string;
  /** Programmer-value outline hidden edge color */
  programmerValueOutlineHiddenColor: string;
  /** Active span outline intensity multiplier */
  activeSpanOutlineStrength: number;
  /** Active span outline edge thickness */
  activeSpanOutlineThickness: number;
  /** Active span outline glow amount */
  activeSpanOutlineGlow: number;
  /** Active span outline visible edge color */
  activeSpanOutlineVisibleColor: string;
  /** Active span outline hidden edge color */
  activeSpanOutlineHiddenColor: string;
}

export const defaultPostProcessingConfig: PostProcessingConfig = {
  bloomStrength: 0.8,
  bloomRadius: 0.85,
  bloomThreshold: 0.8,
  outlineStrength: 1.4,
  outlineThickness: 1.2,
  outlineGlow: 0.0,
  outlineVisibleColor: "#ffffff",
  outlineHiddenColor: "#9ca3af",
  editSelectionOutlineStrength: 1.8,
  editSelectionOutlineThickness: 1.6,
  editSelectionOutlineGlow: 0.02,
  editSelectionOutlineVisibleColor: "#facc15",
  editSelectionOutlineHiddenColor: "#ca8a04",
  programmerValueOutlineStrength: 2.2,
  programmerValueOutlineThickness: 1.8,
  programmerValueOutlineGlow: 0.04,
  programmerValueOutlineVisibleColor: "#ef4444",
  programmerValueOutlineHiddenColor: "#991b1b",
  activeSpanOutlineStrength: 3.2,
  activeSpanOutlineThickness: 2.0,
  activeSpanOutlineGlow: 0.08,
  activeSpanOutlineVisibleColor: "#ffffff",
  activeSpanOutlineHiddenColor: "#9ca3af",
};

/** State for post-processing effects */
export interface PostProcessingState {
  renderer: WebGPURenderer;
  scene: Scene;
  camera: Camera;
  /** Adapts soft-effect resolution and optional shadow refreshes to measured frame cost. */
  gpuBudget: GpuBudget;
  /** Only selected cell proxies participate in scene projection and outline depth passes. */
  visibleOutlineProxies: Set<Object3D>;
  /** Every outline pass's live selection, re-read before each render so in-place edits take effect. */
  outlineSelections: Object3D[][];
  /** Clustered optical surface shading for beams that light scene surfaces. */
  surfaceLighting: OpticalSurfaceLighting;
  volumePass: ReturnType<typeof pass>;
  postProcessing: RenderPipeline;
  scenePass: ReturnType<typeof pass>;
  /** Display conversion and outline compositing precede FXAA edge filtering to preserve HDR coverage. */
  displayPass: ReturnType<typeof pass>;
  displayMaterial: NodeMaterial;
  /** Spreads bright pixels into a glow. */
  bloomPass: ReturnType<typeof bloom>;
  /** Wide blur of the atmosphere standing in for multiple scattering around beams. */
  hazeHalo: ReturnType<typeof gaussianBlur>;
  /** Halo tap spacing in atmosphere texels, rescaled with the atmosphere's resolution. */
  hazeHaloTapSpacing: ReturnType<typeof uniform<"float">>;
  /** Resources shared with emitter batches, including the live haze multiplier. */
  opticalContext: OpticalRenderContext;
  /** Linear scale applied to scene light before tone mapping; 1 leaves the image unchanged. */
  exposure: ReturnType<typeof uniform<"float">>;
  /** The look last applied; bloom strength is the configured strength scaled by its bloom value. */
  look: VisualizerLook;
  /** Renderer hooks replaced by this pipeline, restored when it is disposed. */
  replacedRendererHooks: {
    lighting: WebGPURenderer["lighting"];
    renderObjectFunction: ReturnType<WebGPURenderer["getRenderObjectFunction"]>;
  };
  outlinePass: ReturnType<typeof outline>;
  editSelectionOutlinePass: ReturnType<typeof outline>;
  programmerValueOutlinePass: ReturnType<typeof outline>;
  activeSpanOutlinePass: ReturnType<typeof outline>;
  config: PostProcessingConfig;
}

/**
 * Reads the atmosphere through a 3×3 tent filter over its own texels, which holds at every
 * resolution scale the GPU budget picks. Four bilinear taps half a texel off centre weigh the
 * neighbourhood 1-2-1 on each axis, enough to average away the per-pixel ray-march jitter
 * while keeping beam edges within about one atmosphere texel.
 */
function smoothedAtmosphere(volumePass: ReturnType<typeof pass>): Node<"vec4"> {
  const atmosphere = volumePass.getTextureNode("output");
  const halfTexel = vec2(0.5).div(
    vec2(atmosphere.size(int(0)) as Node<"ivec2">),
  );
  const coordinates = uv();
  return atmosphere
    .sample(coordinates.add(halfTexel.mul(vec2(-1, -1))))
    .add(atmosphere.sample(coordinates.add(halfTexel.mul(vec2(1, -1)))))
    .add(atmosphere.sample(coordinates.add(halfTexel.mul(vec2(-1, 1)))))
    .add(atmosphere.sample(coordinates.add(halfTexel)))
    .mul(0.25);
}

/**
 * Light scattered more than once around a beam, as a wide blur of the atmosphere added back.
 * Single scattering alone leaves beams with the hard edge of their aperture; in real haze the
 * twice-scattered light softens that edge into a glow whose strength grows with the haze, so
 * the blur is weighted by the Haze setting on top of the haze already in the atmosphere.
 * Surfaces stay out of it, so gobos projected on them keep their edges.
 */
function createHazeHalo(
  volumePass: ReturnType<typeof pass>,
  hazeScattering: Node<"float">,
): {
  halo: Node<"vec4">;
  blur: ReturnType<typeof gaussianBlur>;
  tapSpacing: ReturnType<typeof uniform<"float">>;
} {
  const tapSpacing = uniform(HAZE_HALO_TAP_SPACING);
  const blur = gaussianBlur(
    volumePass.getTextureNode("output"),
    vec2(tapSpacing),
    HAZE_HALO_SIGMA,
    { resolutionScale: HAZE_HALO_RESOLUTION },
  );
  return {
    halo: blur.mul(
      min(hazeScattering, HAZE_HALO_MAX_HAZE).mul(HAZE_HALO_WEIGHT),
    ),
    blur,
    tapSpacing,
  };
}

/**
 * Creates the bloom pass over the lit scene with a bright pass that integrates each
 * pixel's footprint, so thin HDR emitters cannot fall between reduced-resolution samples.
 */
function createBloomPass(
  litColor: Node<"vec4">,
  sceneColor: ReturnType<ReturnType<typeof pass>["getTextureNode"]>,
  volumePass: ReturnType<typeof pass>,
  config: PostProcessingConfig,
): ReturnType<typeof bloom> {
  const bloomPass = bloom(
    litColor,
    config.bloomStrength,
    config.bloomRadius,
    config.bloomThreshold,
  );
  const atmosphereColor = volumePass.getTextureNode("output");
  // BloomNode hands this function its input evaluated at the current UV only. Integrating
  // the footprint needs samples at offset UVs, and the input is a sum of two passes rather
  // than one samplable texture, so both source textures are resampled here directly.
  bloomPass.highPassFn = Fn(
    ({
      threshold,
      smoothWidth,
    }: Parameters<typeof bloomPass.highPassFn>[0]) => {
      const coordinates = uv();
      const footprint = fwidth(coordinates);
      const filtered = vec4(0).toVar();
      for (const y of [-0.25, 0.25]) {
        for (const x of [-0.25, 0.25]) {
          const sampleUV = coordinates.add(footprint.mul(vec2(x, y)));
          filtered.addAssign(
            sceneColor
              .sample(sampleUV)
              .add(atmosphereColor.sample(sampleUV))
              .mul(0.25),
          );
        }
      }
      return mix(
        vec4(0),
        filtered,
        smoothstep(
          threshold,
          threshold.add(smoothWidth),
          luminance(filtered.rgb),
        ),
      );
    },
  );
  return bloomPass;
}

/**
 * Returns a configured CSS color as components in the display's output color space, for
 * compositing after the output transform where working-space (linear) values would be wrong.
 */
export function displayColorComponents(
  css: string,
  outputColorSpace: string,
): { r: number; g: number; b: number } {
  const components = { r: 0, g: 0, b: 0 };
  new Color(css).getRGB(components, outputColorSpace);
  return components;
}

/** Builds a display-space color node for an outline composited after the output transform. */
function displayColor(css: string, outputColorSpace: string): Node<"vec3"> {
  const { r, g, b } = displayColorComponents(css, outputColorSpace);
  return vec3(r, g, b);
}

/**
 * Lays one outline pass over display-space color: hidden edges first, then visible edges, each
 * covering the image with its exact configured color where its edge mask (scaled by `strength`)
 * saturates.
 */
function compositeOutline(
  base: Node<"vec3">,
  outlineNode: ReturnType<typeof outline>,
  visibleColor: Node<"vec3">,
  hiddenColor: Node<"vec3">,
  strength: number,
): Node<"vec3"> {
  const behind = mix(
    base,
    hiddenColor,
    outlineNode.hiddenEdge.mul(strength).saturate(),
  );
  return mix(
    behind,
    visibleColor,
    outlineNode.visibleEdge.mul(strength).saturate(),
  );
}

/**
 * Create the post-processing pipeline: the scene and atmosphere
 * passes, bloom, the FXAA display conversion, and the selection outlines.
 */
export function createPostProcessing(
  renderer: WebGPURenderer,
  scene: Scene,
  camera: Camera,
  options?: {
    selectedObjects?: Object3D[];
    editSelectionObjects?: Object3D[];
    programmerValueObjects?: Object3D[];
    activeSpanObjects?: Object3D[];
    configOverrides?: Partial<PostProcessingConfig>;
    /** Scene-pass MSAA sample count; `0` renders single-sampled for coverage comparisons. */
    sceneSamples?: number;
  },
): PostProcessingState {
  const replacedRendererHooks = {
    lighting: renderer.lighting,
    renderObjectFunction: renderer.getRenderObjectFunction(),
  };
  /** Outline passes install their own draw callback; the beauty pass skips invisible selection proxies. */
  renderer.setRenderObjectFunction(
    (...args: Parameters<WebGPURenderer["renderObject"]>) => {
      if (args[0].userData.visualizerOutlineOnly === true) return;
      renderer.renderObject(...args);
    },
  );
  const surfaceLighting = new OpticalSurfaceLighting();
  renderer.lighting = surfaceLighting;
  const config = {
    ...defaultPostProcessingConfig,
    ...options?.configOverrides,
  };

  // Preserve subpixel emitter coverage while keeping the atmospheric integration single-sampled.
  const scenePass = pass(scene, camera, {
    samples: options?.sceneSamples ?? 4,
  });
  scenePass.getTexture("output").name = "scene";
  const scenePassColor = scenePass.getTextureNode("output");
  const opticalContext = createOpticalRenderContext(
    scene,
    scenePass.getViewZNode(),
    {
      surfaceLighting: true,
      goboAtlas: surfaceLighting.goboAtlas,
      shadows: surfaceLighting.shadows,
    },
  );
  const volumePass = pass(opticalContext.scene, camera, {
    samples: 0,
  });
  volumePass.getTexture("output").name = "atmosphere";
  const hazeHalo = createHazeHalo(volumePass, opticalContext.haze.scattering);
  const litColor = scenePassColor
    .add(smoothedAtmosphere(volumePass))
    .add(hazeHalo.halo);
  const bloomPass = createBloomPass(
    litColor,
    scenePassColor,
    volumePass,
    config,
  );

  // Create separate outline passes for programmer, edit, and active-span state.
  const outlinePass = outline(scene, camera, {
    selectedObjects: options?.selectedObjects ?? [],
    edgeThickness: float(config.outlineThickness),
    edgeGlow: float(config.outlineGlow),
  });
  const editSelectionOutlinePass = outline(scene, camera, {
    selectedObjects: options?.editSelectionObjects ?? [],
    edgeThickness: float(config.editSelectionOutlineThickness),
    edgeGlow: float(config.editSelectionOutlineGlow),
  });
  const programmerValueOutlinePass = outline(scene, camera, {
    selectedObjects: options?.programmerValueObjects ?? [],
    edgeThickness: float(config.programmerValueOutlineThickness),
    edgeGlow: float(config.programmerValueOutlineGlow),
  });
  const activeSpanOutlinePass = outline(scene, camera, {
    selectedObjects: options?.activeSpanObjects ?? [],
    edgeThickness: float(config.activeSpanOutlineThickness),
    edgeGlow: float(config.activeSpanOutlineGlow),
  });
  // Create post-processing whose HDR light is tone mapped before outlines are composited, so
  // configured outline colors reach the display unchanged by exposure or tone curves.
  const postProcessing = new RenderPipeline(renderer);
  const exposure = uniform(1);
  const display = renderOutput(
    litColor.add(bloomPass).mul(vec4(vec3(exposure), 1)),
    renderer.toneMapping,
    renderer.outputColorSpace,
  );
  const outputColorSpace = renderer.outputColorSpace;
  let outlined: Node<"vec3"> = display.rgb;
  for (const [outlineNode, visible, hidden, strength] of [
    [
      outlinePass,
      config.outlineVisibleColor,
      config.outlineHiddenColor,
      config.outlineStrength,
    ],
    [
      editSelectionOutlinePass,
      config.editSelectionOutlineVisibleColor,
      config.editSelectionOutlineHiddenColor,
      config.editSelectionOutlineStrength,
    ],
    [
      programmerValueOutlinePass,
      config.programmerValueOutlineVisibleColor,
      config.programmerValueOutlineHiddenColor,
      config.programmerValueOutlineStrength,
    ],
    [
      activeSpanOutlinePass,
      config.activeSpanOutlineVisibleColor,
      config.activeSpanOutlineHiddenColor,
      config.activeSpanOutlineStrength,
    ],
  ] as const) {
    outlined = compositeOutline(
      outlined,
      outlineNode,
      displayColor(visible, outputColorSpace),
      displayColor(hidden, outputColorSpace),
      strength,
    );
  }
  // The display transform is already applied above.
  postProcessing.outputColorTransform = false;
  const displayMaterial = new NodeMaterial();
  displayMaterial.fragmentNode = vec4(outlined, display.a);
  const quad = new QuadMesh(displayMaterial);
  const displayScene = new Scene();
  displayScene.add(quad);
  const displayPass = pass(displayScene, quad.camera, {
    samples: 0,
    type: UnsignedByteType,
    depthBuffer: false,
  });
  postProcessing.outputNode = fxaa(displayPass.getTextureNode("output"));

  const state: PostProcessingState = {
    renderer,
    scene,
    camera,
    gpuBudget: new GpuBudget(),
    visibleOutlineProxies: new Set(),
    surfaceLighting,
    volumePass,
    postProcessing,
    scenePass,
    displayPass,
    displayMaterial,
    bloomPass,
    hazeHalo: hazeHalo.blur,
    hazeHaloTapSpacing: hazeHalo.tapSpacing,
    opticalContext,
    exposure,
    look: DEFAULT_VISUALIZER_LOOK,
    replacedRendererHooks,
    outlinePass,
    editSelectionOutlinePass,
    programmerValueOutlinePass,
    activeSpanOutlinePass,
    outlineSelections: [
      outlinePass.selectedObjects,
      editSelectionOutlinePass.selectedObjects,
      programmerValueOutlinePass.selectedObjects,
      activeSpanOutlinePass.selectedObjects,
    ],
    config,
  };
  syncOutlineProxyVisibility(
    state.outlineSelections,
    state.visibleOutlineProxies,
  );
  return state;
}

/** Update objects receiving the programmer-selection outline. */
export function setOutlineSelectedObjects(
  state: PostProcessingState,
  selectedObjects: Object3D[],
): void {
  state.outlinePass.selectedObjects = selectedObjects;
  state.outlineSelections[0] = selectedObjects;
}

/** Update objects receiving the panel edit-selection outline. */
export function setEditSelectionOutlineSelectedObjects(
  state: PostProcessingState,
  selectedObjects: Object3D[],
): void {
  state.editSelectionOutlinePass.selectedObjects = selectedObjects;
  state.outlineSelections[1] = selectedObjects;
}

/** Update objects receiving the programmer-value outline. */
export function setProgrammerValueOutlineSelectedObjects(
  state: PostProcessingState,
  selectedObjects: Object3D[],
): void {
  state.programmerValueOutlinePass.selectedObjects = selectedObjects;
  state.outlineSelections[2] = selectedObjects;
}

/** Update objects receiving the prominent active-span outline. */
export function setActiveSpanOutlineSelectedObjects(
  state: PostProcessingState,
  selectedObjects: Object3D[],
): void {
  state.activeSpanOutlinePass.selectedObjects = selectedObjects;
  state.outlineSelections[3] = selectedObjects;
}

/**
 * Update bloom parameters at runtime.
 */
export function updateBloomConfig(
  state: PostProcessingState,
  config: Partial<PostProcessingConfig>,
): void {
  if (config.bloomStrength !== undefined) {
    state.bloomPass.strength.value = config.bloomStrength * state.look.bloom;
  }
  if (config.bloomRadius !== undefined) {
    state.bloomPass.radius.value = config.bloomRadius;
  }
  // Note: threshold is set at creation time and can't be updated dynamically
  // in the current Three.js bloom implementation

  Object.assign(state.config, config);
}

/**
 * Applies exposure, haze, haze variation and bloom to the running pipeline. Each is a uniform the next
 * frame reads, so no shader or pass is rebuilt.
 */
export function applyVisualizerLook(
  state: PostProcessingState,
  look: VisualizerLook,
): void {
  const next = sanitizeVisualizerLook(look);
  state.look = next;
  state.exposure.value = exposureScale(next.exposureEv);
  state.opticalContext.haze.scattering.value = next.haze;
  state.opticalContext.haze.variation.value = next.hazeVariation;
  state.bloomPass.strength.value = state.config.bloomStrength * next.bloom;
}

/** Allocates and compiles GPU work needed before the first frame, such as shadow maps. */
export async function preparePostProcessing(
  state: PostProcessingState,
): Promise<void> {
  await state.surfaceLighting.shadows.prepare(state.renderer);
}

/**
 * Render the scene with post-processing.
 */
export function renderWithPostProcessing(
  state: PostProcessingState,
  gpu?: GpuBudgetSample,
  updateMs = 0,
): void {
  const started = performance.now();
  const scale = state.gpuBudget.observe(gpu, started);
  advanceHaze(state.opticalContext.haze, started / 1000);
  // Preserve native-resolution geometry; only the soft effects trade pixels for GPU headroom.
  if (state.volumePass.getResolutionScale() !== scale) {
    state.volumePass.setResolutionScale(scale);
    state.hazeHaloTapSpacing.value =
      (HAZE_HALO_TAP_SPACING * scale) / HAZE_HALO_REFERENCE_SCALE;
  }
  if (state.bloomPass.getResolutionScale() !== scale)
    state.bloomPass.setResolutionScale(scale);
  state.surfaceLighting.shadows.update(
    state.renderer,
    state.scene,
    state.camera,
    started,
    state.gpuBudget.canRefreshShadows(updateMs, started),
    state.gpuBudget.shadowRefreshIntervalMs,
  );
  // Selections are edited in place and fixtures rebuilt while selected, so proxies follow every frame.
  syncOutlineProxyVisibility(
    state.outlineSelections,
    state.visibleOutlineProxies,
  );
  state.postProcessing.render();
  state.gpuBudget.recordRender(performance.now() - started, updateMs);
}

/**
 * Releases every pass's targets and materials, including resources not owned by RenderPipeline,
 * and hands the renderer back its previous lighting and object-draw hooks.
 */
export function disposePostProcessing(
  state: PostProcessingState | null | undefined,
): void {
  if (!state) return;
  const { renderer, replacedRendererHooks } = state;
  if (renderer.lighting === state.surfaceLighting)
    renderer.lighting = replacedRendererHooks.lighting;
  renderer.setRenderObjectFunction(replacedRendererHooks.renderObjectFunction);
  state.surfaceLighting.dispose();
  disposeHazeMedium(state.opticalContext.haze);
  state.outlinePass.dispose();
  state.editSelectionOutlinePass.dispose();
  state.programmerValueOutlinePass.dispose();
  state.activeSpanOutlinePass.dispose();
  state.bloomPass.dispose();
  state.hazeHalo.dispose();
  state.volumePass.dispose();
  state.scenePass.dispose();
  state.displayPass.dispose();
  state.displayMaterial.dispose();
  state.postProcessing.dispose();
}

// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * Adds a link to the user manual beside mdBook's built-in repository link. The docs site publishes this guide under
 * internal/ beside the manual, so the manual's index sits one level above this guide's root.
 */
(() => {
  const buttons = document.querySelector(".menu-bar .right-buttons");
  if (!buttons) return;

  const manual = document.createElement("a");
  manual.href = `${path_to_root}../index.html`;
  manual.title = "User manual";
  manual.setAttribute("aria-label", "User manual");

  // mdBook 0.5 draws toolbar icons as inline Font Awesome SVGs, so the manual icon does too.
  const SVG = "http://www.w3.org/2000/svg";
  const icon = document.createElement("span");
  icon.className = "fa-svg";
  icon.setAttribute("aria-hidden", "true");
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", "0 0 448 512");
  const path = document.createElementNS(SVG, "path");
  // Font Awesome Free 6.2.0 "book" (CC BY 4.0), the same icon set mdBook bundles.
  path.setAttribute(
    "d",
    "M96 0C43 0 0 43 0 96V416c0 53 43 96 96 96H384h32c17.7 0 32-14.3 32-32s-14.3-32-32-32V384c17.7 0 32-14.3 32-32V32c0-17.7-14.3-32-32-32H384 96zm0 384H352v64H96c-17.7 0-32-14.3-32-32s14.3-32 32-32zm32-240c0-8.8 7.2-16 16-16H336c8.8 0 16 7.2 16 16s-7.2 16-16 16H144c-8.8 0-16-7.2-16-16zm16 48H336c8.8 0 16 7.2 16 16s-7.2 16-16 16H144c-8.8 0-16-7.2-16-16s7.2-16 16-16z",
  );
  svg.append(path);
  icon.append(svg);
  manual.append(icon);
  buttons.prepend(manual);
})();

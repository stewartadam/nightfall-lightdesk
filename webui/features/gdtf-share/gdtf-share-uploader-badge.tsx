// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { SealCheckIcon } from "@squidlab/phosphor-solid/seal-check";
import { UserIcon } from "@squidlab/phosphor-solid/user";
import { Badge } from "../../components/ui/badge";
import type { GdtfShareFixture } from "../../types";
import { uploaderDescription, uploaderName } from "./format";

export interface GdtfShareUploaderBadgeProps {
  /** The GDTF Share revision whose uploader to show. */
  fixture: Pick<GdtfShareFixture, "manufacturer_upload" | "creator">;
  /** Test id of the badge. */
  "data-testid"?: string;
}

/**
 * Labels who uploaded a GDTF Share revision, as GDTF Share asks every client to: a green
 * seal for the manufacturer's own files, and the username of anyone else, so a
 * manufacturer profile stands apart from a community one at a glance. The tooltip spells
 * out the uploader kind and the account name.
 */
export function GdtfShareUploaderBadge(props: GdtfShareUploaderBadgeProps) {
  return (
    <Badge
      tone={props.fixture.manufacturer_upload ? "success" : "neutral"}
      appearance="soft"
      icon={props.fixture.manufacturer_upload ? SealCheckIcon : UserIcon}
      title={uploaderDescription(props.fixture)}
      data-uploader={
        props.fixture.manufacturer_upload ? "manufacturer" : "user"
      }
      data-testid={props["data-testid"]}
    >
      {uploaderName(props.fixture)}
    </Badge>
  );
}

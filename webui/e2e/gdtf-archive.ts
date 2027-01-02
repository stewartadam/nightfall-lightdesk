// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { storedZip } from "./archive-fixture";

/** What the generated GDTF fixture is called and which fixture type it is. */
export interface TestGdtfFixture {
  manufacturer: string;
  model: string;
  fixtureTypeId: string;
  /** Text of the archive's latest `Revision` entry; none is written when left out. */
  revision?: string;
  /** Texts of earlier `Revision` entries, oldest first, written before `revision`. */
  history?: string[];
  /** Makes the dimmer 16-bit, so the "Standard" mode takes two channels instead of one. */
  wideDimmer?: boolean;
  /** Optional mesh entries for the body model. */
  resources?: Record<string, Buffer>;
}

/** Escapes `text` for use inside a double-quoted XML attribute. */
function escapeXml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/"/g, "&quot;");
}

/**
 * Returns the fixture library's fingerprint of `bytes` (64-bit FNV-1a in hex), which a
 * stand-in install reports so the UI can find the entry the archive becomes.
 */
export function libraryAssetEtag(bytes: Uint8Array): string {
  let hash = 0xcbf29ce484222325n;
  for (const byte of bytes) {
    hash ^= BigInt(byte);
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return hash.toString(16).padStart(16, "0");
}

/**
 * Builds a minimal GDTF archive for `fixture`: a cube body with one wash beam and a single
 * one-channel dimmer mode named "Standard" (two channels with `wideDimmer`), enough for the
 * library to list and preview it, plus revision entries for `fixture.history` and
 * `fixture.revision`.
 */
export function testGdtfArchive(fixture: TestGdtfFixture): Buffer {
  const revisions = [
    ...(fixture.history ?? []),
    ...(fixture.revision === undefined ? [] : [fixture.revision]),
  ];
  const revisionsXml = revisions.length
    ? `<Revisions>${revisions
        .map(
          (text, index) =>
            `<Revision Text="${escapeXml(text)}" Date="2024-01-${String(index + 1).padStart(2, "0")}T00:00:00" UserID="0"/>`,
        )
        .join("")}</Revisions>\n`
    : "";
  const dimmer = fixture.wideDimmer
    ? { offset: "1,2", from: "0/2" }
    : { offset: "1", from: "0/1" };
  const identity = `Name="${fixture.model}" ShortName="${fixture.model}" LongName="${fixture.model}" Manufacturer="${fixture.manufacturer}"`;
  const identityMatrix = "{1,0,0,0}{0,1,0,0}{0,0,1,0}{0,0,0,1}";
  const xml = `<?xml version="1.0" encoding="UTF-8"?>
<GDTF DataVersion="1.2">
<FixtureType ${identity} Description="End-to-end test fixture" FixtureTypeID="${fixture.fixtureTypeId}" RefFT="" Thumbnail="">
<AttributeDefinitions>
<FeatureGroups>
<FeatureGroup Name="Dimmer" Pretty="Dimmer"><Feature Name="Dimmer"/></FeatureGroup>
</FeatureGroups>
<Attributes>
<Attribute Name="Dimmer" Pretty="Dim" Feature="Dimmer.Dimmer" PhysicalUnit="LuminousIntensity"/>
</Attributes>
</AttributeDefinitions>
<Wheels/>
<PhysicalDescriptions><Emitters/><DMXProfiles/></PhysicalDescriptions>
<Models>
<Model Name="Body" Length="0.3" Width="0.3" Height="0.3" PrimitiveType="Cube"${fixture.resources ? ' File="Body"' : ""}/>
</Models>
<Geometries>
<Geometry Name="Body" Model="Body" Position="${identityMatrix}">
<Beam Name="Beam" Position="${identityMatrix}" LampType="LED" BeamType="Wash" BeamAngle="25" FieldAngle="30" LuminousFlux="1000" ColorTemperature="6000" BeamRadius="0.05"/>
</Geometry>
</Geometries>
<DMXModes>
<DMXMode Name="Standard" Geometry="Body">
<DMXChannels>
<DMXChannel DMXBreak="1" Offset="${dimmer.offset}" Highlight="None" Geometry="Beam">
<LogicalChannel Attribute="Dimmer" Snap="No" Master="None">
<ChannelFunction Name="Dimmer" Attribute="Dimmer" DMXFrom="${dimmer.from}" Default="${dimmer.from}" PhysicalFrom="0" PhysicalTo="1"/>
</LogicalChannel>
</DMXChannel>
</DMXChannels>
<Relations/>
<FTMacros/>
</DMXMode>
</DMXModes>
${revisionsXml}</FixtureType>
</GDTF>
`;
  return storedZip({ "description.xml": xml, ...fixture.resources });
}

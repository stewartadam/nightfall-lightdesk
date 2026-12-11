// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/** Table for the CRC-32 checksum zip entries carry. */
const CRC_TABLE = Array.from({ length: 256 }, (_, index) => {
  let value = index;
  for (let bit = 0; bit < 8; bit++) {
    value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
  }
  return value >>> 0;
});

/** Computes the CRC-32 of `bytes`, as zip archives record it. */
function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

/** Packs one uncompressed file into a zip archive, which is all a GDTF file needs. */
function storedZip(name: string, content: Uint8Array): Buffer {
  const fileName = Buffer.from(name, "utf8");
  const crc = crc32(content);
  const local = Buffer.alloc(30);
  local.writeUInt32LE(0x04034b50, 0);
  local.writeUInt16LE(20, 4);
  local.writeUInt32LE(crc, 14);
  local.writeUInt32LE(content.length, 18);
  local.writeUInt32LE(content.length, 22);
  local.writeUInt16LE(fileName.length, 26);
  const central = Buffer.alloc(46);
  central.writeUInt32LE(0x02014b50, 0);
  central.writeUInt16LE(20, 4);
  central.writeUInt16LE(20, 6);
  central.writeUInt32LE(crc, 16);
  central.writeUInt32LE(content.length, 20);
  central.writeUInt32LE(content.length, 24);
  central.writeUInt16LE(fileName.length, 28);
  const centralOffset = local.length + fileName.length + content.length;
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(central.length + fileName.length, 12);
  end.writeUInt32LE(centralOffset, 16);
  return Buffer.concat([local, fileName, content, central, fileName, end]);
}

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
  /**
   * Adds subtractive cyan, magenta and yellow flags (GDTF `ColorSub_C/M/Y`) after the
   * dimmer, each resting open at 0, so the fixture mixes color like a CMY spot.
   */
  cmy?: boolean;
}

/** The subtractive color flags `cmy` adds, in channel order. */
const CMY_ATTRIBUTES = [
  { name: "ColorSub_C", pretty: "C" },
  { name: "ColorSub_M", pretty: "M" },
  { name: "ColorSub_Y", pretty: "Y" },
];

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
 * one-channel dimmer mode named "Standard" (two channels with `wideDimmer`, plus three CMY
 * channels with `cmy`), enough for the library to list and preview it, plus revision entries
 * for `fixture.history` and `fixture.revision`.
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
  const cmy = fixture.cmy ? CMY_ATTRIBUTES : [];
  const firstCmyOffset = fixture.wideDimmer ? 3 : 2;
  const colorFeatureXml = cmy.length
    ? `<FeatureGroup Name="Color" Pretty="Color"><Feature Name="Color"/></FeatureGroup>\n`
    : "";
  const cmyAttributesXml = cmy
    .map(
      ({ name, pretty }) =>
        `<Attribute Name="${name}" Pretty="${pretty}" Feature="Color.Color" PhysicalUnit="ColorComponent"/>\n`,
    )
    .join("");
  const cmyChannelsXml = cmy
    .map(
      (
        { name },
        index,
      ) => `<DMXChannel DMXBreak="1" Offset="${firstCmyOffset + index}" Highlight="None" Geometry="Beam">
<LogicalChannel Attribute="${name}" Snap="No" Master="None">
<ChannelFunction Name="${name}" Attribute="${name}" DMXFrom="0/1" Default="0/1" PhysicalFrom="0" PhysicalTo="1"/>
</LogicalChannel>
</DMXChannel>
`,
    )
    .join("");
  const identity = `Name="${fixture.model}" ShortName="${fixture.model}" LongName="${fixture.model}" Manufacturer="${fixture.manufacturer}"`;
  const identityMatrix = "{1,0,0,0}{0,1,0,0}{0,0,1,0}{0,0,0,1}";
  const xml = `<?xml version="1.0" encoding="UTF-8"?>
<GDTF DataVersion="1.2">
<FixtureType ${identity} Description="End-to-end test fixture" FixtureTypeID="${fixture.fixtureTypeId}" RefFT="" Thumbnail="">
<AttributeDefinitions>
<FeatureGroups>
<FeatureGroup Name="Dimmer" Pretty="Dimmer"><Feature Name="Dimmer"/></FeatureGroup>
${colorFeatureXml}</FeatureGroups>
<Attributes>
<Attribute Name="Dimmer" Pretty="Dim" Feature="Dimmer.Dimmer" PhysicalUnit="LuminousIntensity"/>
${cmyAttributesXml}</Attributes>
</AttributeDefinitions>
<Wheels/>
<PhysicalDescriptions><Emitters/><DMXProfiles/></PhysicalDescriptions>
<Models>
<Model Name="Body" Length="0.3" Width="0.3" Height="0.3" PrimitiveType="Cube"/>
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
${cmyChannelsXml}</DMXChannels>
<Relations/>
<FTMacros/>
</DMXMode>
</DMXModes>
${revisionsXml}</FixtureType>
</GDTF>
`;
  return storedZip("description.xml", Buffer.from(xml, "utf8"));
}

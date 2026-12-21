// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! MVR 1.6 export of fixtures and model instances grouped into layers.

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Seek, Write};

use quick_xml::{
    Writer,
    events::{BytesDecl, BytesText, Event},
};
use uuid::Uuid;
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{
    archive::SCENE_DESCRIPTION,
    prelude::{FixtureAddress, Transform},
};

/// A layer with a persistent identity. Empty layers are omitted.
pub struct Layer {
    /// Stable layer UUID.
    pub uuid: Uuid,
    /// Display label.
    pub name: String,
    /// Objects in export order.
    pub objects: Vec<Object>,
}

/// A placed fixture or model.
pub struct Object {
    /// Identity used for updates in receiving applications.
    pub uuid: Uuid,
    /// Label shown by the recipient.
    pub name: String,
    /// World matrix in millimetres, Z up.
    pub matrix: Transform,
    /// Type-specific fields.
    pub kind: Kind,
}

/// Object payload supported by the flat scene writer.
pub enum Kind {
    /// A fixture with zero or more patched DMX breaks.
    Fixture {
        /// Console fixture number.
        id: u32,
        /// GDTF file name, even when matching externally.
        spec: String,
        /// Whether to package the definition.
        embed: bool,
        /// Exact DMX mode name.
        mode: String,
        /// Zero-based breaks with one-based addresses.
        addresses: Vec<FixtureAddress>,
    },
    /// A truss with a model resource.
    Truss(String),
    /// A support with a model resource.
    Support(String),
    /// General scenery with a model resource.
    SceneObject(String),
}

/// Writes a complete archive, calling `copy` once per distinct embedded resource.
/// The caller can stream large assets directly into the archive. Discard the sink on error.
pub fn write<W: Write + Seek>(
    sink: W,
    provider: &str,
    version: &str,
    layers: &[Layer],
    mut copy: impl FnMut(&str, &mut dyn Write) -> io::Result<()>,
) -> io::Result<W> {
    let mut resources = BTreeMap::new();
    let mut ids = HashSet::new();
    for layer in layers.iter().filter(|l| !l.objects.is_empty()) {
        validate_node(layer.uuid, &layer.name, &mut ids)?;
        for object in &layer.objects {
            validate_node(object.uuid, &object.name, &mut ids)?;
            let (name, embed) = match &object.kind {
                Kind::Fixture {
                    spec, embed, mode, ..
                } => {
                    validate_text(mode)?;
                    (spec, *embed)
                }
                Kind::Truss(file) | Kind::Support(file) | Kind::SceneObject(file) => (file, true),
            };
            validate_text(name)?;
            if name.is_empty()
                || name.starts_with('.')
                || name.ends_with([' ', '.'])
                || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
                || name.chars().any(char::is_control)
                || name.eq_ignore_ascii_case(SCENE_DESCRIPTION)
            {
                return Err(invalid("unsafe MVR resource name"));
            }
            if let Some(previous) = resources.insert(name.to_lowercase(), (name, embed))
                && previous != (name, embed)
            {
                return Err(invalid("conflicting resource names or embedding choices"));
            }
        }
    }
    if ids.is_empty() {
        return Err(invalid("no objects to export"));
    }
    validate_text(provider)?;
    validate_text(version)?;
    let mut zip = ZipWriter::new(sink);
    let options = SimpleFileOptions::default();
    zip.start_file(SCENE_DESCRIPTION, options)?;
    let mut xml = Writer::new(&mut zip);
    xml.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
    xml.create_element("GeneralSceneDescription")
        .with_attributes([
            ("verMajor", "1"),
            ("verMinor", "6"),
            ("provider", provider),
            ("providerVersion", version),
        ])
        .write_inner_content(|xml| {
            xml.create_element("UserData").write_empty()?;
            xml.create_element("Scene").write_inner_content(|xml| {
                xml.create_element("Layers").write_inner_content(|xml| {
                    for layer in layers.iter().filter(|l| !l.objects.is_empty()) {
                        xml.create_element("Layer")
                            .with_attribute(("uuid", layer.uuid.to_string().as_str()))
                            .with_attribute(("name", layer.name.as_str()))
                            .write_inner_content(|xml| {
                                xml.create_element("ChildList").write_inner_content(|xml| {
                                    for object in &layer.objects {
                                        object.write_xml(xml)?;
                                    }
                                    Ok(())
                                })?;
                                Ok(())
                            })?;
                    }
                    Ok(())
                })?;
                xml.create_element("AUXData").write_empty()?;
                Ok(())
            })?;
            Ok(())
        })?;
    for (name, embed) in resources.values() {
        if *embed {
            zip.start_file(name.as_str(), options)?;
            copy(name, &mut zip)?;
        }
    }
    Ok(zip.finish()?)
}

/// Marks an invalid input independently of sink and asset I/O errors.
fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

/// Rejects characters that cannot be escaped in XML 1.0.
fn validate_text(text: &str) -> io::Result<()> {
    if text.chars().all(|c| matches!(c, '\t' | '\r' | '\n' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)) {
        Ok(())
    } else {
        Err(invalid("invalid XML character"))
    }
}

/// Ensures all layer and object IDs are unambiguous.
fn validate_node(uuid: Uuid, name: &str, ids: &mut HashSet<Uuid>) -> io::Result<()> {
    if uuid.is_nil() || !ids.insert(uuid) {
        return Err(invalid("missing or duplicate MVR UUID"));
    }
    validate_text(name)
}

impl Object {
    /// Writes the common identity and world transform before the payload.
    fn write_xml<W: Write>(&self, xml: &mut Writer<W>) -> io::Result<()> {
        let tag = match self.kind {
            Kind::Fixture { .. } => "Fixture",
            Kind::Truss(_) => "Truss",
            Kind::Support(_) => "Support",
            Kind::SceneObject(_) => "SceneObject",
        };
        if !self
            .matrix
            .axes
            .iter()
            .flatten()
            .chain(&self.matrix.origin)
            .all(|n| n.is_finite())
        {
            return Err(invalid("invalid object matrix"));
        }
        let matrix = self.matrix.to_string();
        xml.create_element(tag)
            .with_attribute(("uuid", self.uuid.to_string().as_str()))
            .with_attribute(("name", self.name.as_str()))
            .write_inner_content(|xml| {
                xml.create_element("Matrix")
                    .write_text_content(BytesText::new(&matrix))?;
                match &self.kind {
                    Kind::Fixture {
                        id,
                        spec,
                        mode,
                        addresses,
                        ..
                    } => {
                        let number = id.to_string();
                        for (name, value) in [
                            ("GDTFSpec", spec.as_str()),
                            ("GDTFMode", mode.as_str()),
                            ("FixtureID", &number),
                            ("FixtureIDNumeric", &number),
                            ("UnitNumber", "0"),
                        ] {
                            xml.create_element(name)
                                .write_text_content(BytesText::new(value))?;
                        }
                        xml.create_element("Addresses").write_inner_content(|xml| {
                            let mut breaks = HashSet::new();
                            for entry in addresses {
                                if !breaks.insert(entry.dmx_break) {
                                    return Err(invalid("duplicate DMX break"));
                                }
                                let absolute = match entry.address {
                                    None => 0,
                                    Some(a) if a.universe > 0 && (1..=512).contains(&a.channel) => {
                                        a.absolute()
                                    }
                                    _ => return Err(invalid("invalid DMX address")),
                                };
                                xml.create_element("Address")
                                    .with_attribute(("break", entry.dmx_break.to_string().as_str()))
                                    .write_text_content(BytesText::new(&absolute.to_string()))?;
                            }
                            Ok(())
                        })?;
                    }
                    Kind::Truss(file) | Kind::Support(file) | Kind::SceneObject(file) => {
                        xml.create_element("Geometries")
                            .write_inner_content(|xml| {
                                xml.create_element("Geometry3D")
                                    .with_attribute(("fileName", file.as_str()))
                                    .write_empty()?;
                                Ok(())
                            })?;
                    }
                }
                Ok(())
            })?;
        Ok(())
    }
}

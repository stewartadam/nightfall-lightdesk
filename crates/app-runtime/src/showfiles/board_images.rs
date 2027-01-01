// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Images shown on board buttons: upload normalization and storage in the show folder.
//!
//! Images are stored once per content under `board-images/<sha256>.<ext>`, so the same picture
//! used on many buttons is one file and its name never changes while it exists.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

/// Largest file accepted before normalizing, so a phone photo still uploads.
pub(super) const BOARD_IMAGE_UPLOAD_LIMIT_BYTES: usize = 5 * 1024 * 1024;

/// Largest SVG stored as is; vector icons are far smaller, and big ones slow every client.
const BOARD_IMAGE_SVG_LIMIT_BYTES: usize = 512 * 1024;

/// Longest side, in pixels, of a stored raster image: a large button at twice pixel density.
pub(crate) const BOARD_IMAGE_MAX_SIDE: u32 = 256;

/// Largest side, in pixels, of an upload the server agrees to decode.
const BOARD_IMAGE_MAX_DECODED_SIDE: u32 = 8192;

/// Most memory one upload may take while decoding.
const BOARD_IMAGE_MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;

/// Turns uploaded bytes into what is stored: SVG text as is, any raster image as a PNG whose
/// longest side is at most [`BOARD_IMAGE_MAX_SIDE`]. Returns the bytes and their extension.
///
/// Animated images keep only their first frame.
pub(crate) fn normalize_board_image(bytes: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    if looks_like_svg(bytes) {
        if bytes.len() > BOARD_IMAGE_SVG_LIMIT_BYTES {
            return Err("SVG images can be at most 512 KB".to_string());
        }
        return Ok((bytes.to_vec(), "svg"));
    }

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("could not read the image: {error}"))?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif)
    ) {
        return Err("use a PNG, JPEG, WebP, GIF or SVG image".to_string());
    }
    // A tiny, highly compressed file can still claim huge dimensions; refuse those before
    // allocating their pixels.
    let mut limits = Limits::default();
    limits.max_image_width = Some(BOARD_IMAGE_MAX_DECODED_SIDE);
    limits.max_image_height = Some(BOARD_IMAGE_MAX_DECODED_SIDE);
    limits.max_alloc = Some(BOARD_IMAGE_MAX_DECODED_BYTES);
    reader.limits(limits);
    let read_error = |error: image::ImageError| format!("could not read the image: {error}");
    let mut decoder = reader.into_decoder().map_err(read_error)?;
    // Phone photos store their rotation separately from the pixels.
    let orientation = decoder.orientation().map_err(read_error)?;
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(read_error)?;
    decoded.apply_orientation(orientation);
    if decoded.width() > BOARD_IMAGE_MAX_SIDE || decoded.height() > BOARD_IMAGE_MAX_SIDE {
        decoded = decoded.thumbnail(BOARD_IMAGE_MAX_SIDE, BOARD_IMAGE_MAX_SIDE);
    }
    let mut png = Vec::new();
    decoded
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|error| format!("could not convert the image: {error}"))?;
    Ok((png, "png"))
}

/// Returns whether the bytes are SVG markup: UTF-8 text whose first element is `<svg`, after
/// any XML declaration, doctype or comments.
fn looks_like_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("<svg") {
            return after
                .starts_with(|next: char| next.is_whitespace() || next == '>' || next == '/');
        }
        let skipped = if rest.starts_with("<?") {
            rest.find("?>").map(|end| end + 2)
        } else if rest.starts_with("<!--") {
            rest.find("-->").map(|end| end + 3)
        } else if rest.starts_with("<!") {
            // A doctype may carry an internal subset in brackets, as editors such as
            // Illustrator write it; it ends at the `>` after the closing bracket.
            match (rest.find('['), rest.find('>')) {
                (Some(open), Some(close)) if open < close => rest[open..]
                    .find("]")
                    .and_then(|end| rest[open + end..].find('>').map(|gt| open + end + gt + 1)),
                (_, close) => close.map(|end| end + 1),
            }
        } else {
            None
        };
        match skipped {
            Some(end) => rest = rest[end..].trim_start(),
            None => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;

    use super::*;

    /// Encodes a solid image of the given size in `format`.
    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([200, 40, 40, 255]),
        ));
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), format)
            .expect("test image should encode");
        bytes
    }

    /// Large photos shrink to the stored size, keep their aspect ratio and become PNG.
    #[test]
    fn raster_images_are_downscaled_to_png() {
        let (png, extension) =
            normalize_board_image(&encoded(1024, 512, ImageFormat::Jpeg)).expect("normalizes");
        assert_eq!(extension, "png");
        let stored = image::load_from_memory_with_format(&png, ImageFormat::Png)
            .expect("stored image is a PNG");
        assert_eq!((stored.width(), stored.height()), (256, 128));
    }

    /// Small images keep their size so icons stay crisp.
    #[test]
    fn small_images_keep_their_size() {
        let (png, _) =
            normalize_board_image(&encoded(48, 32, ImageFormat::Png)).expect("normalizes");
        let stored = image::load_from_memory(&png).expect("stored image decodes");
        assert_eq!((stored.width(), stored.height()), (48, 32));
    }

    /// SVG markup is stored as is, while other text and oversized SVGs are refused.
    #[test]
    fn svg_is_kept_and_other_text_refused() {
        let svg = br#"<?xml version="1.0"?><!-- icon --><svg xmlns="http://www.w3.org/2000/svg"/>"#;
        assert_eq!(normalize_board_image(svg), Ok((svg.to_vec(), "svg")));
        let illustrator = br#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "x" [
	<!ENTITY ns_svg "http://www.w3.org/2000/svg">
]><svg xmlns="&ns_svg;"/>"#;
        assert!(normalize_board_image(illustrator).is_ok());
        assert!(normalize_board_image(b"<svgx>text</svgx>").is_err());
        assert!(normalize_board_image(b"<html><svg/></html>").is_err());
        assert!(normalize_board_image(b"not an image").is_err());
        let huge = format!("<svg>{}</svg>", " ".repeat(BOARD_IMAGE_SVG_LIMIT_BYTES));
        assert!(normalize_board_image(huge.as_bytes()).is_err());
    }

    /// Formats outside the supported list are refused even when the decoder knows them.
    #[test]
    fn unsupported_formats_are_refused() {
        let tiff_header = b"II*\0\x08\0\0\0";
        let error = normalize_board_image(tiff_header).expect_err("refused");
        assert!(error.contains("PNG, JPEG"), "{error}");
    }
}

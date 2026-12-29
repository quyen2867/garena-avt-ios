//! Turns any photo Android hands to us into a square, upload-ready avatar.

use crate::error::{AvatarError, CoreResult};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader};
use std::io::Cursor;

pub const TARGET_SIZE: u32 = 512;
pub const TARGET_SIZE_USIZE: usize = TARGET_SIZE as usize;
pub const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_INPUT_PIXELS: u64 = 24_000_000;
const JPEG_QUALITY: u8 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparedFormat {
    Jpeg,
    Png,
}

impl PreparedFormat {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PreparedImage {
    pub bytes: Vec<u8>,
    pub format: PreparedFormat,
}

/// Decodes, auto-rotates, center-crops to a square, resizes to 512x512 and
/// re-encodes the image in a format accepted by Garena.
pub fn prepare_avatar(input: &[u8]) -> CoreResult<PreparedImage> {
    if input.is_empty() {
        return Err(AvatarError::UnsupportedFormat);
    }
    if input.len() > MAX_INPUT_BYTES {
        return Err(AvatarError::ImageTooLarge);
    }

    let reader = reader_for(input)?;
    let source_format = reader.format().ok_or(AvatarError::UnsupportedFormat)?;
    if !is_supported_format(source_format) {
        return Err(AvatarError::UnsupportedFormat);
    }
    let (source_width, source_height) = reader.into_dimensions().map_err(map_decode_error)?;
    let pixels = u64::from(source_width) * u64::from(source_height);
    if source_width == 0 || source_height == 0 || pixels > MAX_INPUT_PIXELS {
        return Err(if pixels > MAX_INPUT_PIXELS {
            AvatarError::ImageTooLarge
        } else {
            AvatarError::InvalidImage
        });
    }

    // Decode a second time so we can ask the decoder for its EXIF orientation.
    let reader = reader_for(input)?;
    let mut decoder = reader.into_decoder().map_err(map_decode_error)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(map_decode_error)?;
    image.apply_orientation(orientation);

    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Err(AvatarError::InvalidImage);
    }

    // Match the original JS tool: center crop by the shortest side on integer
    // pixel boundaries, then a bilinear (triangle) resize to 512 pixels.
    let side = width.min(height);
    let left = (width - side) / 2;
    let top = (height - side) / 2;
    let cropped = image.crop_imm(left, top, side, side);
    let resized = cropped.resize_exact(TARGET_SIZE, TARGET_SIZE, FilterType::Triangle);

    let keep_alpha = image.color().has_alpha() && source_format != ImageFormat::Jpeg;
    let use_png = source_format == ImageFormat::Png || keep_alpha;
    if use_png {
        let mut output = Cursor::new(Vec::new());
        resized
            .write_to(&mut output, ImageFormat::Png)
            .map_err(map_encode_error)?;
        let bytes = output.into_inner();
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(AvatarError::ImageTooLarge);
        }
        Ok(PreparedImage {
            bytes,
            format: PreparedFormat::Png,
        })
    } else {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
        encoder.encode_image(&resized).map_err(map_encode_error)?;
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(AvatarError::ImageTooLarge);
        }
        Ok(PreparedImage {
            bytes,
            format: PreparedFormat::Jpeg,
        })
    }
}

fn reader_for(input: &[u8]) -> CoreResult<ImageReader<Cursor<&[u8]>>> {
    ImageReader::new(Cursor::new(input))
        .with_guessed_format()
        .map_err(|_| AvatarError::InvalidImage)
}

fn is_supported_format(format: ImageFormat) -> bool {
    matches!(
        format,
        ImageFormat::Jpeg
            | ImageFormat::Png
            | ImageFormat::WebP
            | ImageFormat::Gif
            | ImageFormat::Bmp
    )
}

fn map_decode_error(error: ImageError) -> AvatarError {
    match error {
        ImageError::Unsupported(_) => AvatarError::UnsupportedFormat,
        ImageError::Limits(_) => AvatarError::ImageTooLarge,
        ImageError::IoError(_) | ImageError::Decoding(_) | ImageError::Parameter(_) => {
            AvatarError::InvalidImage
        }
        ImageError::Encoding(_) => AvatarError::InvalidImage,
    }
}

fn map_encode_error(error: ImageError) -> AvatarError {
    AvatarError::Internal(format!("could not encode avatar: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_square(image: &PreparedImage) {
        let decoded = image::load_from_memory(&image.bytes).expect("decode output");
        assert_eq!(
            (decoded.width(), decoded.height()),
            (TARGET_SIZE, TARGET_SIZE)
        );
    }

    #[test]
    fn square_png_stays_png() {
        let prepared = prepare_avatar(include_bytes!("../tests/fixtures/avatar_512.png")).unwrap();
        assert_eq!(prepared.format, PreparedFormat::Png);
        assert_square(&prepared);
    }

    #[test]
    fn landscape_jpeg_is_center_cropped_and_becomes_square() {
        let prepared =
            prepare_avatar(include_bytes!("../tests/fixtures/photo_800x600.jpg")).unwrap();
        assert_eq!(prepared.format, PreparedFormat::Jpeg);
        assert_square(&prepared);
    }

    #[test]
    fn png_with_alpha_keeps_png_and_alpha() {
        let prepared = prepare_avatar(include_bytes!("../tests/fixtures/alpha_512.png")).unwrap();
        assert_eq!(prepared.format, PreparedFormat::Png);
        let decoded = image::load_from_memory(&prepared.bytes).unwrap();
        assert!(decoded.color().has_alpha());
    }

    #[test]
    fn rejects_non_image_input() {
        assert_eq!(
            prepare_avatar(b"this is definitely not an image").unwrap_err(),
            AvatarError::UnsupportedFormat
        );
    }
}

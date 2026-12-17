//! Image bytes: content-type checks and thumbnails, shared by the HTTP
//! handlers and the in-process worker adapters.

use std::io::Cursor;

use image::{ImageFormat, ImageReader};

use super::{ALLOWED_CONTENT_TYPES, normalize_content_type};

/// Maximum image size in bytes (100 MB)
pub const MAX_IMAGE_SIZE: usize = 100 * 1024 * 1024;

/// Thumbnail max dimension (width or height)
const THUMBNAIL_MAX_DIM: u32 = 200;
const MAX_IMAGE_PIXELS: u64 = 40_000_000;

/// Validate content type is allowed
pub fn is_valid_content_type(content_type: &str) -> bool {
    ALLOWED_CONTENT_TYPES.contains(&normalize_content_type(content_type).as_str())
}

/// Validate uploaded bytes are a real image matching declared content type.
pub fn validate_image_bytes(data: &[u8], content_type: &str) -> bool {
    let expected_format = match format_from_content_type(content_type) {
        Some(format) => format,
        None => return false,
    };

    image::guess_format(data).is_ok_and(|format| format == expected_format)
}

/// Detect image format from content type
fn format_from_content_type(content_type: &str) -> Option<ImageFormat> {
    match normalize_content_type(content_type).as_str() {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::WebP),
        _ => None,
    }
}

/// Generate thumbnail from image data
pub fn generate_thumbnail(data: &[u8], content_type: &str) -> Option<(Vec<u8>, String)> {
    let format = format_from_content_type(content_type)?;

    // Load image with allocation limits to avoid decompression bombs.
    //
    // - max_alloc binds the decoder's working memory to MAX_IMAGE_PIXELS * 4 bytes
    //   (assumes RGBA8, the worst case for the formats we accept).
    // - max_image_width/height cap any single dimension well below the area
    //   implied by MAX_IMAGE_PIXELS so an extreme aspect ratio (e.g. 1 x 4B)
    //   is rejected at header parse before allocation work happens.
    let max_dim = (MAX_IMAGE_PIXELS as f64).sqrt() as u32;
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_dim);
    limits.max_image_height = Some(max_dim);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 4);
    reader.limits(limits);
    let img = reader.decode().ok()?;

    // Resize to thumbnail
    let thumbnail = img.thumbnail(THUMBNAIL_MAX_DIM, THUMBNAIL_MAX_DIM);

    // Encode as JPEG for smaller size (thumbnails don't need transparency)
    let mut output = Cursor::new(Vec::new());
    thumbnail.write_to(&mut output, ImageFormat::Jpeg).ok()?;

    Some((output.into_inner(), "image/jpeg".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_from_content_type() {
        assert!(matches!(
            format_from_content_type("image/png"),
            Some(ImageFormat::Png)
        ));
        assert!(matches!(
            format_from_content_type("image/jpeg"),
            Some(ImageFormat::Jpeg)
        ));
        assert!(matches!(
            format_from_content_type("image/gif"),
            Some(ImageFormat::Gif)
        ));
        assert!(matches!(
            format_from_content_type("image/webp"),
            Some(ImageFormat::WebP)
        ));
        assert!(format_from_content_type("image/svg+xml").is_none());
    }
}

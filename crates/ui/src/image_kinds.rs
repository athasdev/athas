//! Which files the app can draw as an image, in one place: the viewer, an image diff, the
//! Markdown preview and the agent's attachments each had their own list, and they disagreed — a
//! `.tiff` diffed as an image but opened in the hex viewer, and an `.avif` did the reverse.
//!
//! The answer is what GPUI can decode, so nothing here claims a format the app would then fail
//! to draw. A file the agent may *attach* is a wider question and `agent_ui::mentions` answers
//! it from the MIME type it sends.

use std::path::Path;

/// The format GPUI decodes a file with, by its extension (no dot, any case).
pub fn format_for_extension(extension: &str) -> Option<gpui::ImageFormat> {
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => gpui::ImageFormat::Png,
        "jpg" | "jpeg" => gpui::ImageFormat::Jpeg,
        "webp" => gpui::ImageFormat::Webp,
        "gif" => gpui::ImageFormat::Gif,
        "svg" => gpui::ImageFormat::Svg,
        "bmp" => gpui::ImageFormat::Bmp,
        "tif" | "tiff" => gpui::ImageFormat::Tiff,
        "ico" => gpui::ImageFormat::Ico,
        "pbm" | "ppm" | "pgm" => gpui::ImageFormat::Pnm,
        _ => return None,
    })
}

/// The format GPUI decodes the file at `path` with.
pub fn format_for_path(path: &Path) -> Option<gpui::ImageFormat> {
    format_for_extension(path.extension()?.to_str()?)
}

/// Whether the app can draw this file as an image.
pub fn is_image(path: &Path) -> bool {
    format_for_path(path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_answer_for_every_surface() {
        assert!(is_image(Path::new("a/b.PNG")));
        assert!(is_image(Path::new("a/b.tiff")));
        assert!(is_image(Path::new("a/b.svg")));
        assert!(!is_image(Path::new("a/b.avif")), "GPUI cannot decode AVIF, so nothing may offer to draw it");
        assert!(!is_image(Path::new("a/b.rs")));
        assert!(!is_image(Path::new("b")));
        assert_eq!(format_for_extension("JPEG"), Some(gpui::ImageFormat::Jpeg));
    }
}

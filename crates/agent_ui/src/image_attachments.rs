use std::{
    io::{Cursor, Read},
    path::PathBuf,
};

use ai_providers::message::{HOSTED_IMAGE_TYPES, HOSTED_MAX_IMAGE_BYTES, HOSTED_MAX_IMAGES, HOSTED_MAX_TOTAL_IMAGE_BYTES};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{AppContext as _, Context};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder, imageops::FilterType};

use crate::{
    mentions::{self, Attachment},
    session_view::SessionView,
};

const DEFAULT_TARGET: usize = 5 * 1024 * 1024;
const MAX_SOURCE: usize = 64 * 1024 * 1024;

pub(crate) enum Source {
    Clipboard(gpui::Image),
    File(PathBuf, &'static str),
}

fn budget(hosted: bool, attachments: &[Attachment]) -> Result<usize> {
    if !hosted {
        return Ok(DEFAULT_TARGET);
    }
    let mut remaining = HOSTED_MAX_TOTAL_IMAGE_BYTES;
    let mut count = 0;
    for item in attachments {
        if let Attachment::Image { data, .. } = item {
            count += 1;
            let padding = data.len() - data.trim_end_matches('=').len();
            remaining = remaining.saturating_sub((data.len() * 3 / 4).saturating_sub(padding));
        }
    }
    ensure!(count < HOSTED_MAX_IMAGES, "Athas AI accepts up to {HOSTED_MAX_IMAGES} images per message.");
    ensure!(remaining > 0, "Remove an image to make room in this message.");
    Ok(remaining.min(HOSTED_MAX_IMAGE_BYTES))
}

impl Source {
    fn prepare(self, index: usize, limit: usize) -> Result<Attachment> {
        let (mut name, mut media_type, mut bytes) = match self {
            Self::Clipboard(image) => {
                (format!("Pasted image {index}.{}", image.format.extension()), image.format.mime_type().to_string(), image.bytes)
            }
            Self::File(path, mime) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let mut bytes = Vec::new();
                std::fs::File::open(path)?.take(MAX_SOURCE as u64 + 1).read_to_end(&mut bytes)?;
                (name, mime.to_string(), bytes)
            }
        };
        ensure!(bytes.len() <= MAX_SOURCE, "Choose an image smaller than 64 MB.");
        ensure!(!bytes.is_empty(), "The image is empty.");
        if bytes.len() > limit || (limit != DEFAULT_TARGET && !HOSTED_IMAGE_TYPES.contains(&media_type.as_str())) {
            let (encoded, format) = optimize(&bytes, limit)?;
            bytes = encoded;
            media_type = format.to_mime_type().into();
            let stem = std::path::Path::new(&name).file_stem().unwrap_or_default().to_string_lossy();
            name = format!("{stem}.{}", if format == ImageFormat::Png { "png" } else { "jpg" });
        }
        Ok(Attachment::Image { name, media_type, data: STANDARD.encode(bytes) })
    }
}

fn optimize(bytes: &[u8], limit: usize) -> Result<(Vec<u8>, ImageFormat)> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let animated = match reader.format() {
        Some(ImageFormat::Gif) => true,
        Some(ImageFormat::WebP) => image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?.has_animation(),
        Some(ImageFormat::Png) => image::codecs::png::PngDecoder::new(Cursor::new(bytes))?.is_apng()?,
        _ => false,
    };
    ensure!(!animated, "Choose a smaller GIF or animation, or attach a still frame.");
    let mut decoder = reader.into_decoder()?;
    ensure!(decoder.total_bytes() <= 192 * 1024 * 1024, "The image dimensions are too large. Try cropping it first.");
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let transparent = image.color().has_alpha() && image.as_rgba8().is_none_or(|rgba| rgba.pixels().any(|p| p[3] < 255));
    if !transparent {
        image = DynamicImage::ImageRgb8(image.into_rgb8());
    }
    loop {
        let mut out = Vec::new();
        if transparent {
            image.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)?;
            if out.len() <= limit {
                return Ok((out, ImageFormat::Png));
            }
        } else {
            for quality in [93, 84] {
                out.clear();
                JpegEncoder::new_with_quality(&mut out, quality).encode_image(&image)?;
                if out.len() <= limit {
                    return Ok((out, ImageFormat::Jpeg));
                }
            }
        }
        let edge = image.width().max(image.height());
        ensure!(edge > 512, "Remove another image or crop this one to fit the message.");
        let scale = (limit as f64 / out.len() as f64).sqrt().clamp(0.5, 0.9);
        let next = ((edge as f64 * scale) as u32).max(512);
        image = image.resize(next, next, FilterType::Triangle);
    }
}

impl SessionView {
    pub(crate) fn attach_image(&mut self, image: gpui::Image, cx: &mut Context<Self>) {
        self.enqueue_image(Source::Clipboard(image), cx);
    }

    pub(crate) fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if let Some(mime) = mentions::image_media_type(&path) {
                self.enqueue_image(Source::File(path, mime), cx);
            } else if path.is_file() {
                self.add_attachment(Attachment::File(path));
            }
        }
        cx.notify();
    }

    fn enqueue_image(&mut self, source: Source, cx: &mut Context<Self>) {
        if let Some(queue) = &mut self.pending_images {
            queue.push_back(source);
            return;
        }
        self.pending_images = Some(Default::default());
        self.prepare_image(source, cx);
    }

    fn prepare_image(&mut self, source: Source, cx: &mut Context<Self>) {
        let hosted = crate::builtin::is_builtin(&self.info.agent)
            && crate::builtin::session_provider(crate::intelligence::task_provider(settings::get(cx), "agent"), &self.transcript).provider_id
                == ai_providers::catalog::ATHAS;
        let limit = budget(hosted, &self.attachments);
        let index = self.attachments.iter().filter(|item| matches!(item, Attachment::Image { .. })).count() + 1;
        let task = cx.background_spawn(async move { source.prepare(index, limit?) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(attachment) => this.add_attachment(attachment),
                    Err(error) => {
                        notifications::error(cx, "Could not attach image", Some(error.to_string().into()));
                    }
                }
                if let Some(next) = this.pending_images.as_mut().and_then(|queue| queue.pop_front()) {
                    this.prepare_image(next, cx);
                } else {
                    this.pending_images = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(image: DynamicImage) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn pasted_screenshot_over_five_mib_keeps_its_resolution() {
        let mut seed = 1u32;
        let pixels = image::RgbImage::from_fn(1920, 1080, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
        });
        let bytes = png(DynamicImage::ImageRgb8(pixels));
        assert!(bytes.len() > DEFAULT_TARGET);
        let source = Source::Clipboard(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes));
        let Attachment::Image { name, media_type, data } = source.prepare(1, DEFAULT_TARGET).unwrap() else { panic!() };
        assert_eq!(name, "Pasted image 1.jpg");
        assert_eq!(media_type, "image/jpeg");
        let result = STANDARD.decode(data).unwrap();
        assert!(result.len() <= DEFAULT_TARGET);
        let decoded = image::load_from_memory(&result).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1920, 1080));
    }

    #[test]
    fn file_original_is_untouched_and_transparency_survives_resizing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.png");
        let pixels = image::RgbaImage::from_fn(1200, 800, |x, y| image::Rgba([x as u8, y as u8, (x * y) as u8, 128]));
        let bytes = png(DynamicImage::ImageRgba8(pixels));
        std::fs::write(&path, &bytes).unwrap();
        let file = || Source::File(path.clone(), "image/png");
        let Attachment::Image { data, .. } = file().prepare(1, DEFAULT_TARGET).unwrap() else { panic!() };
        assert_eq!(STANDARD.decode(data).unwrap(), bytes);
        let limit = bytes.len() - 1;
        let Attachment::Image { media_type, data, .. } = file().prepare(1, limit).unwrap() else { panic!() };
        assert_eq!(media_type, "image/png");
        let result = STANDARD.decode(data).unwrap();
        assert!(result.len() <= limit);
        assert!(image::load_from_memory(&result).unwrap().color().has_alpha());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn hosted_budget_counts_decoded_images_and_padding() {
        let image = |n| Attachment::Image { name: "shot".into(), media_type: "image/png".into(), data: STANDARD.encode(vec![0u8; n]) };
        assert_eq!(budget(true, &[]).unwrap(), HOSTED_MAX_IMAGE_BYTES);
        let images = [image(1_499_999), image(1)];
        assert_eq!(budget(true, &images).unwrap(), 750_000);
        assert_eq!(budget(false, &images).unwrap(), DEFAULT_TARGET);
        assert!(budget(true, &[image(1_500_000), image(750_000)]).is_err());
        assert!(budget(true, &vec![image(1); HOSTED_MAX_IMAGES]).is_err());
        assert!(optimize(b"invalid", 32).is_err());
    }
}

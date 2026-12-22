//! Makes previews and thumbnails, and caches thumbnails on disk.

use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::io::Cursor;
use std::path::PathBuf;

pub const THUMB_SIDE: u32 = 320;
pub const THUMB_SOURCE_CAP: i64 = 64_000_000;
pub const PREVIEW_SIDE: u32 = 4096;
const RAW_LIMIT: usize = 25_000_000;
const CACHE_LIMIT: u64 = 300_000_000;

pub struct Picture {
    pub mime: String,
    pub bytes: Vec<u8>,
}

impl Picture {
    pub fn data_url(&self) -> String {
        let body = base64::engine::general_purpose::STANDARD.encode(&self.bytes);
        format!("data:{};base64,{body}", self.mime)
    }
}

pub fn content_type(name: &str) -> String {
    mime_guess::from_path(name)
        .first_or_octet_stream()
        .essence_str()
        .to_string()
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_lowercase();
    head.contains("<svg")
}

fn format_of(bytes: &[u8], key: &str) -> Option<ImageFormat> {
    image::guess_format(bytes)
        .ok()
        .or_else(|| ImageFormat::from_path(key).ok())
}

/// Image type, if the app can show it without converting.
fn browser_mime(bytes: &[u8], key: &str) -> Option<&'static str> {
    match image::guess_format(bytes) {
        Ok(ImageFormat::Png) => return Some("image/png"),
        Ok(ImageFormat::Jpeg) => return Some("image/jpeg"),
        Ok(ImageFormat::Gif) => return Some("image/gif"),
        Ok(ImageFormat::WebP) => return Some("image/webp"),
        Ok(ImageFormat::Bmp) => return Some("image/bmp"),
        Ok(ImageFormat::Ico) => return Some("image/x-icon"),
        Ok(ImageFormat::Avif) => return Some("image/avif"),
        _ => {}
    }
    (looks_like_svg(bytes) && key.to_lowercase().ends_with(".svg")).then_some("image/svg+xml")
}

/// Reads an image and turns it the right way up.
fn decode(bytes: &[u8], key: &str) -> Result<DynamicImage, String> {
    let format = format_of(bytes, key).ok_or("this is not an image format the app can read")?;
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .map_err(|e| format!("cannot read this image: {e}"))?;
    let orientation = decoder.orientation().ok();
    let mut picture =
        DynamicImage::from_decoder(decoder).map_err(|e| format!("cannot read this image: {e}"))?;
    if let Some(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    Ok(picture)
}

/// PNG for images with transparency, JPEG for the rest.
fn encode(picture: &DynamicImage, quality: u8) -> Result<Picture, String> {
    let mut bytes = Vec::new();
    let mime = if picture.color().has_alpha() {
        DynamicImage::ImageRgba8(picture.to_rgba8())
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .map_err(|e| format!("cannot render this image: {e}"))?;
        "image/png"
    } else {
        JpegEncoder::new_with_quality(&mut bytes, quality)
            .encode_image(&picture.to_rgb8())
            .map_err(|e| format!("cannot render this image: {e}"))?;
        "image/jpeg"
    };
    Ok(Picture { mime: mime.to_string(), bytes })
}

fn shrink(picture: DynamicImage, side: u32) -> DynamicImage {
    if picture.width() <= side && picture.height() <= side {
        picture
    } else {
        picture.thumbnail(side, side)
    }
}

/// Small image for the gallery.
pub fn thumbnail(bytes: Vec<u8>, key: &str) -> Result<Picture, String> {
    match decode(&bytes, key) {
        Ok(picture) => encode(&shrink(picture, THUMB_SIDE), 82),
        Err(error) => match browser_mime(&bytes, key) {
            Some(mime) if bytes.len() <= RAW_LIMIT => Ok(Picture { mime: mime.to_string(), bytes }),
            _ => Err(error),
        },
    }
}

/// Large image for the preview pane. Converted only when needed.
pub fn preview(bytes: Vec<u8>, key: &str) -> Result<Picture, String> {
    if bytes.len() <= RAW_LIMIT {
        if let Some(mime) = browser_mime(&bytes, key) {
            return Ok(Picture { mime: mime.to_string(), bytes });
        }
    }
    encode(&shrink(decode(&bytes, key)?, PREVIEW_SIDE), 90)
}

fn cache_dir() -> Result<PathBuf, String> {
    let dir = crate::store::data_dir()?.join("thumbs");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn cache_path(id: &str) -> Result<PathBuf, String> {
    Ok(cache_dir()?.join(crate::etag::md5_hex(id.as_bytes())))
}

/// Loads a saved thumbnail.
pub fn cached(id: &str, key: &str) -> Option<Picture> {
    let bytes = std::fs::read(cache_path(id).ok()?).ok()?;
    let mime = browser_mime(&bytes, key)?.to_string();
    Some(Picture { mime, bytes })
}

/// Saves a thumbnail for next time.
pub fn remember(id: &str, picture: &Picture) {
    let Ok(path) = cache_path(id) else { return };
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &picture.bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Deletes the oldest thumbnails when the cache gets too big.
pub fn prune_cache() {
    let Ok(dir) = cache_dir() else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= CACHE_LIMIT {
        return;
    }
    files.sort_by_key(|f| f.0);
    for (_, size, path) in files {
        if total <= CACHE_LIMIT / 2 {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes_of(picture: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        picture.write_to(&mut Cursor::new(&mut out), format).unwrap();
        out
    }

    #[test]
    fn thumbnails_are_small_whatever_the_source_size() {
        let big = DynamicImage::new_rgb8(2000, 1000);
        let thumb = thumbnail(bytes_of(&big, ImageFormat::Png), "big.png").unwrap();
        assert_eq!(thumb.mime, "image/jpeg");
        let back = image::load_from_memory(&thumb.bytes).unwrap();
        assert_eq!((back.width(), back.height()), (320, 160));
    }

    #[test]
    fn transparency_survives() {
        let clear = DynamicImage::new_rgba8(10, 10);
        assert_eq!(thumbnail(bytes_of(&clear, ImageFormat::Png), "a.png").unwrap().mime, "image/png");
    }

    #[test]
    fn game_textures_become_something_the_webview_can_show() {
        let picture = DynamicImage::new_rgba8(64, 64);
        for (format, key) in [(ImageFormat::Tga, "a.tga"), (ImageFormat::Tiff, "a.tiff")] {
            assert_eq!(preview(bytes_of(&picture, format), key).unwrap().mime, "image/png", "{key}");
        }
    }

    #[test]
    fn the_real_format_wins_over_the_file_name() {
        let jpeg = bytes_of(&DynamicImage::new_rgb8(8, 8), ImageFormat::Jpeg);
        assert_eq!(preview(jpeg, "wrong.png").unwrap().mime, "image/jpeg");
    }

    #[test]
    fn svg_is_passed_through_and_rubbish_is_refused() {
        let svg = b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec();
        assert_eq!(thumbnail(svg, "a.svg").unwrap().mime, "image/svg+xml");
        assert!(thumbnail(b"not an image".to_vec(), "a.png").is_err());
    }

    #[test]
    fn uploads_get_a_real_content_type() {
        assert_eq!(content_type("My | Folder/a.PNG"), "image/png");
        assert_eq!(content_type("a.zip"), "application/zip");
        assert_eq!(content_type("a.unknownext"), "application/octet-stream");
    }
}

//! Read-only file decoding. Called only on the preview worker.
use std::{io::Read, path::Path};

pub(super) mod animation;
use std::sync::atomic::AtomicBool;

const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_PIXELS: usize = 8 * 1024 * 1024;
const MAX_DIMENSION: u32 = 16_384;
const FILE_TOO_LARGE: &str = "File exceeds the 16 MiB preview limit";
const NOT_REGULAR: &str = "Preview requires a regular file (no symbolic links)";

#[derive(Debug)]
pub(super) enum Content {
    Text(String),
    Animation(animation::Animation),
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

pub(crate) fn gif_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

pub(crate) fn is_preview_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "gif"]
                .iter()
                .any(|v| ext.eq_ignore_ascii_case(v))
        })
}

#[cfg(test)]
pub(super) fn load_workspace(root: &Path, relative: &Path) -> Result<Content, String> {
    load_workspace_job(root, relative, &AtomicBool::new(false))
}

pub(super) fn load_workspace_job(
    root: &Path,
    relative: &Path,
    cancelled: &AtomicBool,
) -> Result<Content, String> {
    if !root.is_absolute() || !relative.to_str().is_some_and(crate::remote_files::valid) {
        return Err("Invalid workspace image path".into());
    }
    let file = crate::platform::workspace_files::read(root, relative)
        .map_err(|error| format!("Cannot read workspace file: {error}"))?;
    let read_error = |error| format!("Cannot read file: {error}");
    let metadata = file.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err(NOT_REGULAR.into());
    }
    if metadata.len() > MAX_FILE_BYTES as u64 {
        return Err(FILE_TOO_LARGE.into());
    }
    // An actively written file may grow after the metadata check.
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(FILE_TOO_LARGE.into());
    }
    if bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || relative
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
    {
        return animation::decode(&bytes, cancelled);
    }
    decode(bytes)
}

pub(super) fn decode_remote_gif(bytes: &[u8], cancelled: &AtomicBool) -> Result<Content, String> {
    if bytes.len() > crate::protocol::files::IMAGE_TOTAL_LIMIT {
        return Err("Remote image exceeds the 10 MiB preview limit".into());
    }
    animation::decode(bytes, cancelled)
}

pub(crate) enum RemoteImage {
    Encoded(String),
    Bytes(Vec<u8>),
    Gif(Vec<u8>),
}

pub(super) fn decode_remote(encoded: &str) -> Result<Content, String> {
    use crate::protocol::files::{IMAGE_BASE64_LIMIT, IMAGE_LIMIT};
    use base64::{engine::general_purpose::STANDARD, Engine};
    if encoded.len() > IMAGE_BASE64_LIMIT {
        return Err("Remote image exceeds preview limit".into());
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "Invalid image encoding")?;
    if bytes.len() > IMAGE_LIMIT {
        return Err("Remote image exceeds preview limit".into());
    }
    decode_remote_bytes(bytes)
}

pub(super) fn decode_remote_bytes(bytes: Vec<u8>) -> Result<Content, String> {
    if bytes.len() > crate::protocol::files::IMAGE_TOTAL_LIMIT {
        return Err("Remote image exceeds the 10 MiB preview limit".into());
    }
    match decode(bytes)? {
        Content::Text(_) => Err("Expected a PNG or JPEG image".into()),
        image => Ok(image),
    }
}

fn decode(bytes: Vec<u8>) -> Result<Content, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return decode_png(&bytes);
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        return decode_jpeg(&bytes);
    }
    if bytes.len() > MAX_TEXT_BYTES {
        return Err("Expected PNG, JPEG or UTF-8 text up to 2 MiB".into());
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| "Unsupported format: expected UTF-8 text, PNG or JPEG")?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("Cannot preview binary data or terminal control characters".into());
    }
    Ok(Content::Text(text))
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || width as usize * height as usize > MAX_PIXELS
    {
        return Err("Image exceeds preview limits (8 MiPixels or 16384 per side)".into());
    }
    Ok(())
}

fn decode_png(bytes: &[u8]) -> Result<Content, String> {
    let mut decoder = png::Decoder::new_with_limits(
        bytes,
        png::Limits {
            bytes: MAX_FILE_BYTES,
        },
    );
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let invalid = |error| format!("Cannot decode PNG: {error}");
    let header = decoder.read_header_info().map_err(invalid)?;
    validate_dimensions(header.width, header.height)?;
    let mut reader = decoder.read_info().map_err(invalid)?;
    if reader.info().animation_control.is_some() {
        return Err("Animated PNG preview is unsupported".into());
    }
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut data).map_err(invalid)?;
    reader.finish().map_err(invalid)?;
    let rgba = match info.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::Rgb => rgb_to_rgba(&data),
        png::ColorType::Grayscale => gray_to_rgba(&data),
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return Err("Unexpanded PNG palette".into()),
    };
    Ok(Content::Image {
        width: info.width,
        height: info.height,
        rgba,
    })
}

fn decode_jpeg(bytes: &[u8]) -> Result<Content, String> {
    let mut decoder = jpeg_decoder::Decoder::new(bytes);
    decoder.set_max_decoding_buffer_size(MAX_PIXELS * 4);
    let invalid = |error| format!("Cannot decode JPEG: {error}");
    decoder.read_info().map_err(invalid)?;
    let info = decoder.info().ok_or("Missing JPEG dimensions")?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    validate_dimensions(width, height)?;
    let rgba = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => rgb_to_rgba(&decoder.decode().map_err(invalid)?),
        jpeg_decoder::PixelFormat::L8 => gray_to_rgba(&decoder.decode().map_err(invalid)?),
        _ => return Err("JPEG preview requires 8-bit grayscale or RGB".into()),
    };
    Ok(Content::Image {
        width,
        height,
        rgba,
    })
}

fn gray_to_rgba(data: &[u8]) -> Vec<u8> {
    data.iter().flat_map(|&g| [g, g, g, 255]).collect()
}

fn rgb_to_rgba(data: &[u8]) -> Vec<u8> {
    data.chunks_exact(3)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use std::{fs, io::Write as _};

    #[test]
    fn preview_reads_original_text_and_rejects_non_files_and_oversized_files() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let name = format!("herdr-preview-{}", std::process::id());
        let relative = Path::new(&name);
        let path = root.join(relative);
        let mut file = fs::File::create_new(&path).unwrap();
        let text = format!("\t  例子 🐧  \r\n\n{}  \n", "long line".repeat(2_000));
        file.write_all(text.as_bytes()).unwrap();
        assert!(matches!(load_workspace(&root, relative), Ok(Content::Text(s)) if s == text));
        for invalid in [path.as_path(), Path::new("../file")] {
            assert_eq!(
                load_workspace(&root, invalid).unwrap_err(),
                "Invalid workspace image path"
            );
        }
        file.set_len(MAX_FILE_BYTES as u64 + 1).unwrap();
        drop(file);
        assert_eq!(load_workspace(&root, relative).unwrap_err(), FILE_TOO_LARGE);
        fs::remove_file(&path).unwrap();
        assert!(load_workspace(&root, relative).is_err());
        fs::create_dir(&path).unwrap();
        assert!(load_workspace(&root, relative)
            .unwrap_err()
            .contains("regular file"));
        fs::remove_dir(&path).unwrap();
    }

    #[test]
    fn preview_rejects_binary_invalid_utf8_and_terminal_control_sequences() {
        for bytes in [b"\x00".as_slice(), b"\xff", b"\x1b[31m", b"\xc2\x9b31m"] {
            assert!(decode(bytes.to_vec()).is_err());
        }
        assert!(decode(vec![b'x'; MAX_TEXT_BYTES + 1]).is_err());
    }

    #[test]
    fn preview_png_preserves_alpha_and_rejects_truncation_and_oversized_headers() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(png::ColorType::GrayscaleAlpha);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[17, 128, 42, 255]).unwrap();
        }
        assert!(matches!(
            decode(bytes.clone()),
            Ok(Content::Image { width: 2, height: 1, rgba }) if rgba == [17, 17, 17, 128, 42, 42, 42, 255]
        ));
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        assert!(matches!(decode_remote(&encoded), Ok(Content::Image { .. })));
        assert!(decode_remote("dGV4dA==").is_err());
        assert!(decode_remote("!").is_err());
        assert!(
            decode_remote(&"A".repeat(crate::protocol::files::IMAGE_BASE64_LIMIT + 1)).is_err()
        );
        bytes.truncate(bytes.len() - 12);
        assert!(decode(bytes).is_err());

        let mut header = Vec::new();
        let encoder = png::Encoder::new(&mut header, 4_096, 4_096);
        drop(encoder.write_header().unwrap());
        assert!(decode(header).unwrap_err().contains("exceeds"));
    }

    #[test]
    fn preview_decodes_jpeg_by_signature_and_rejects_corruption() {
        // A one-pixel red image generated with ImageMagick.
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(concat!(
                "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkI",
                "CQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/2wBDAQMDAwQDBAgEBAgQCwkLEBAQEBAQ",
                "EBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBD/wAARCAABAAED",
                "AREAAhEBAxEB/8QAFAABAAAAAAAAAAAAAAAAAAAACP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/xAAVAQEB",
                "AAAAAAAAAAAAAAAAAAAHCf/EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAMAwEAAhEDEQA/ADoDFU3/2Q==",
            ))
            .unwrap();
        assert!(matches!(
            decode(bytes),
            Ok(Content::Image { width: 1, height: 1, rgba })
                if matches!(rgba.as_slice(), [250..=255, 0..=5, 0..=5, 255])
        ));
        assert!(decode(vec![0xff, 0xd8, 0xff]).unwrap_err().contains("JPEG"));
    }
}

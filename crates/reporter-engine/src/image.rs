use base64::Engine as _;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

#[derive(Debug)]
pub struct ImageData {
    pub format: ImageFormat,
    pub bytes: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

/// Larger images are refused: a small file can decode to a very large bitmap.
const MAX_PIXELS: u64 = 50_000_000;

impl ImageData {
    pub fn new(bytes: Arc<Vec<u8>>) -> Result<Self, String> {
        let (format, decoded) = if bytes.starts_with(b"\x89PNG") {
            (ImageFormat::Png, krilla::image::Image::from_png(bytes.clone().into(), true))
        } else if bytes.starts_with(&[0xff, 0xd8]) {
            (ImageFormat::Jpeg, krilla::image::Image::from_jpeg(bytes.clone().into(), true))
        } else {
            return Err("only PNG and JPEG images are supported".into());
        };
        let (width, height) = decoded.map_err(|e| format!("the image cannot be read: {e}"))?.size();
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(format!("an image of {width} x {height} pixels is not supported"));
        }
        Ok(ImageData { format, bytes, width, height })
    }

    pub fn from_data_uri(uri: &str) -> Result<Self, String> {
        let (header, body) = uri.split_once(',').ok_or("the data URI has no content")?;
        if !header.ends_with(";base64") {
            return Err("the data URI must be base64".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body.trim())
            .map_err(|_| "the data URI is not valid base64")?;
        Self::new(Arc::new(bytes))
    }
}

//! Platform-neutral scanner API. The Windows implementation lives in [`wia`].

use std::fmt;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use image::DynamicImage;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod wia;

/// A scanner the user can pick.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannerInfo {
    /// Opaque driver-specific device id.
    pub id: String,
    /// Human-readable name, e.g. "HP Color LaserJet MFP M281cdw (eSCL)".
    pub name: String,
}

/// What the flatbed of a scanner can do.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Supported resolutions in DPI, ascending.
    pub resolutions: Vec<u32>,
    pub color_modes: Vec<ColorMode>,
    /// Usable glass area in inches.
    pub bed_width_in: f64,
    pub bed_height_in: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Color,
    Grayscale,
}

/// A rectangle on the scanner glass, in inches from the glass origin
/// (the reference corner marked on the glass).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub x_in: f64,
    pub y_in: f64,
    pub width_in: f64,
    pub height_in: f64,
}

#[derive(Debug, Clone)]
pub struct ScanRequest {
    pub device_id: String,
    pub dpi: u32,
    pub color: ColorMode,
    /// Area to scan. It is clipped to the glass if it extends past it.
    pub region: Region,
}

#[derive(Debug)]
pub enum ScanError {
    Cancelled,
    Failed(String),
}

impl ScanError {
    pub fn msg(message: impl Into<String>) -> Self {
        ScanError::Failed(message.into())
    }
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScanError::Cancelled => f.write_str("Scan cancelled."),
            ScanError::Failed(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ScanError {}

/// Lists the scanners Windows knows about. The most capable driver comes first.
pub fn list_scanners() -> Result<Vec<ScannerInfo>, ScanError> {
    #[cfg(windows)]
    {
        wia::list_scanners()
    }
    #[cfg(not(windows))]
    {
        Err(unsupported())
    }
}

/// Reads the flatbed capabilities of a scanner.
pub fn capabilities(device_id: &str) -> Result<Capabilities, ScanError> {
    #[cfg(windows)]
    {
        wia::capabilities(device_id)
    }
    #[cfg(not(windows))]
    {
        let _ = device_id;
        Err(unsupported())
    }
}

/// Scans `request.region` of the flatbed and returns the decoded image.
///
/// Blocks until the scan finishes. `on_progress` receives 0–100 and may be called
/// from another thread. Setting `cancel` aborts the transfer.
pub fn scan(
    request: &ScanRequest,
    on_progress: impl Fn(u8) + Send + Sync + 'static,
    cancel: Arc<AtomicBool>,
) -> Result<DynamicImage, ScanError> {
    #[cfg(windows)]
    {
        let scanned = wia::scan(request.clone(), Arc::new(on_progress), cancel)?;
        let image = decode(&scanned.bytes)?;
        Ok(match scanned.crop {
            Some(rect) => crop(&image, rect),
            None => image,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (request, on_progress, cancel);
        Err(unsupported())
    }
}

#[cfg(not(windows))]
fn unsupported() -> ScanError {
    ScanError::msg("Scanning is only supported on Windows.")
}

/// Decodes the bytes a driver delivered (BMP, PNG, JPEG or TIFF).
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, ScanError> {
    if bytes.is_empty() {
        return Err(ScanError::msg("The scanner returned no image data."));
    }
    match image::load_from_memory(bytes) {
        Ok(img) => Ok(img),
        Err(err) => {
            // Some drivers hand over a bare DIB (BITMAPINFOHEADER + pixels) without the
            // BITMAPFILEHEADER. Add the header and try again.
            if let Some(bmp) = dib_to_bmp(bytes) {
                if let Ok(img) = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp) {
                    return Ok(img);
                }
            }
            Err(ScanError::msg(format!("Could not read the scanned image: {err}")))
        }
    }
}

/// Cuts `[x, y, width, height]` out of `image`, clipped to what the driver delivered.
#[cfg_attr(not(windows), allow(dead_code))]
fn crop(image: &DynamicImage, [x, y, w, h]: [u32; 4]) -> DynamicImage {
    let x = x.min(image.width().saturating_sub(1));
    let y = y.min(image.height().saturating_sub(1));
    let w = w.clamp(1, image.width() - x);
    let h = h.clamp(1, image.height() - y);
    image.crop_imm(x, y, w, h)
}

fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    if !(40..=124).contains(&header_size) {
        return None;
    }
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?) as u32;
    let mut colors = u32::from_le_bytes(dib[32..36].try_into().ok()?);
    if colors == 0 && bit_count <= 8 {
        colors = 1 << bit_count;
    }
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    // BI_BITFIELDS with a plain BITMAPINFOHEADER is followed by three color masks.
    let masks = if compression == 3 && header_size == 40 { 12 } else { 0 };
    let pixel_offset = 14 + header_size + masks + colors * 4;
    let total = 14 + dib.len() as u32;

    let mut bmp = Vec::with_capacity(total as usize);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&total.to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&pixel_offset.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_bare_dib() {
        // 2x1 24-bit DIB: one red and one blue pixel, rows padded to 4 bytes.
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
        dib.extend_from_slice(&2i32.to_le_bytes()); // width
        dib.extend_from_slice(&1i32.to_le_bytes()); // height
        dib.extend_from_slice(&1u16.to_le_bytes()); // planes
        dib.extend_from_slice(&24u16.to_le_bytes()); // bit count
        dib.extend_from_slice(&[0; 24]); // compression .. important colors
        dib.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0, 0]); // BGR BGR + 2 pad
        let img = decode(&dib).expect("decode").to_rgb8();
        assert_eq!(img.dimensions(), (2, 1));
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 0, 255]);
    }

    #[test]
    fn crops_inside_what_was_delivered() {
        let image = DynamicImage::ImageRgb8(image::RgbImage::new(619, 825));
        // Bottom half of a letter page at 75 DPI from an origin-anchored scan.
        let half = crop(&image, [0, 413, 620, 413]);
        assert_eq!((half.width(), half.height()), (619, 412));
        let inside = crop(&image, [10, 20, 30, 40]);
        assert_eq!((inside.width(), inside.height()), (30, 40));
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"definitely not an image").is_err());
        assert!(decode(&[]).is_err());
    }
}

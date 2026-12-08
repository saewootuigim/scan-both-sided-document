//! Page geometry and compositing: two half-page scans become one page.
//!
//! Both scans cover the same area of the glass: the upper half of the page, measured
//! from the glass origin (the reference corner). The first scan (the front) becomes the
//! top half of the page, the second (the back) the bottom half, so the card goes in the
//! same spot both times.

use image::imageops::{self, FilterType};
use image::{DynamicImage, Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::scanner::{ColorMode, Region};

const WHITE: Rgb<u8> = Rgb([255, 255, 255]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaperSize {
    Letter,
    A4,
}

impl PaperSize {
    /// Width and height in inches.
    pub fn size_in(self) -> (f64, f64) {
        match self {
            PaperSize::Letter => (8.5, 11.0),
            PaperSize::A4 => (210.0 / 25.4, 297.0 / 25.4),
        }
    }

    /// Width and height in PDF points (1/72 in).
    pub fn size_pt(self) -> (f64, f64) {
        let (w, h) = self.size_in();
        (w * 72.0, h * 72.0)
    }

    /// Width and height in pixels at `dpi`.
    pub fn size_px(self, dpi: u32) -> (u32, u32) {
        let (w, h) = self.size_in();
        ((w * dpi as f64).round() as u32, (h * dpi as f64).round() as u32)
    }

    /// The area of the glass every scan covers: a half page next to the reference corner.
    pub fn scan_region(self) -> Region {
        let (width, height) = self.size_in();
        Region { x_in: 0.0, y_in: 0.0, width_in: width, height_in: height / 2.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Half {
    Top,
    Bottom,
}

impl Half {
    /// Rows of the page covered by this half at `dpi`: (first row, number of rows).
    pub fn rows(self, paper: PaperSize, dpi: u32) -> (u32, u32) {
        let (_, height) = paper.size_px(dpi);
        let mid = height / 2;
        match self {
            Half::Top => (0, mid),
            Half::Bottom => (mid, height - mid),
        }
    }
}

/// One scanned half, as it came from the scanner.
#[derive(Debug, Clone)]
pub struct HalfScan {
    pub image: DynamicImage,
    pub dpi: u32,
    pub color: ColorMode,
}

/// A finished page ready for export.
#[derive(Debug, Clone)]
pub struct Page {
    pub image: DynamicImage,
    pub dpi: u32,
    pub paper: PaperSize,
}

/// Renders one half as a white strip of page width at `dpi`, with the scan on it.
///
/// The scan is scaled to `dpi` if needed, cropped to the strip, and centered horizontally
/// (scanners whose glass is narrower than the paper leave equal margins on both sides).
pub fn render_half(scan: &HalfScan, half: Half, paper: PaperSize, dpi: u32, filter: FilterType) -> RgbImage {
    let (page_w, _) = paper.size_px(dpi);
    let (_, strip_h) = half.rows(paper, dpi);
    let mut strip = RgbImage::from_pixel(page_w, strip_h, WHITE);

    let mut img = scan.image.to_rgb8();
    if scan.dpi != dpi && scan.dpi > 0 {
        let scale = dpi as f64 / scan.dpi as f64;
        let w = ((img.width() as f64 * scale).round() as u32).max(1);
        let h = ((img.height() as f64 * scale).round() as u32).max(1);
        img = imageops::resize(&img, w, h, filter);
    }

    let w = img.width().min(page_w);
    let h = img.height().min(strip_h);
    let visible = imageops::crop_imm(&img, 0, 0, w, h).to_image();
    let x = (page_w - w) / 2;
    imageops::replace(&mut strip, &visible, x as i64, 0);
    strip
}

/// Stacks the halves into one page. Missing halves stay white.
/// Returns `None` if neither half has been scanned.
pub fn compose_page(top: Option<&HalfScan>, bottom: Option<&HalfScan>, paper: PaperSize) -> Option<Page> {
    let scans: Vec<&HalfScan> = [top, bottom].into_iter().flatten().collect();
    let dpi = scans.iter().map(|s| s.dpi).max()?;
    let (page_w, page_h) = paper.size_px(dpi);
    let mut page = RgbImage::from_pixel(page_w, page_h, WHITE);

    for (half, scan) in [(Half::Top, top), (Half::Bottom, bottom)] {
        if let Some(scan) = scan {
            let strip = render_half(scan, half, paper, dpi, FilterType::Lanczos3);
            let (y, _) = half.rows(paper, dpi);
            imageops::replace(&mut page, &strip, 0, y as i64);
        }
    }

    let grayscale = scans.iter().all(|s| s.color == ColorMode::Grayscale);
    let image = if grayscale {
        DynamicImage::ImageLuma8(imageops::grayscale(&page))
    } else {
        DynamicImage::ImageRgb8(page)
    };
    Some(Page { image, dpi, paper })
}

/// Width of the on-screen preview of a half, in pixels.
pub const PREVIEW_WIDTH: u32 = 1100;

/// Small JPEG of one half laid out exactly as it will appear on the page.
pub fn preview_jpeg(scan: &HalfScan, half: Half, paper: PaperSize) -> Result<Vec<u8>, String> {
    let (page_w_in, _) = paper.size_in();
    let preview_dpi = ((PREVIEW_WIDTH as f64 / page_w_in).round() as u32).min(scan.dpi).max(1);
    let strip = render_half(scan, half, paper, preview_dpi, FilterType::Triangle);
    crate::export::encode_jpeg(&DynamicImage::ImageRgb8(strip), preview_dpi, 82)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, rgb: [u8; 3], dpi: u32, color: ColorMode) -> HalfScan {
        HalfScan { image: DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb(rgb))), dpi, color }
    }

    #[test]
    fn page_sizes() {
        assert_eq!(PaperSize::Letter.size_px(300), (2550, 3300));
        assert_eq!(PaperSize::A4.size_px(300), (2480, 3508));
        let (w, h) = PaperSize::A4.size_pt();
        assert!((w - 595.28).abs() < 0.01 && (h - 841.89).abs() < 0.01);
    }

    #[test]
    fn halves_cover_the_page_exactly() {
        for paper in [PaperSize::Letter, PaperSize::A4] {
            for dpi in [75, 150, 200, 300, 600] {
                let (_, h) = paper.size_px(dpi);
                let (t0, th) = Half::Top.rows(paper, dpi);
                let (b0, bh) = Half::Bottom.rows(paper, dpi);
                assert_eq!(t0, 0);
                assert_eq!(t0 + th, b0);
                assert_eq!(b0 + bh, h);
            }
        }
    }

    #[test]
    fn scans_cover_the_upper_half_of_the_glass() {
        let letter = PaperSize::Letter.scan_region();
        assert_eq!(letter, Region { x_in: 0.0, y_in: 0.0, width_in: 8.5, height_in: 5.5 });
        let a4 = PaperSize::A4.scan_region();
        assert_eq!((a4.x_in, a4.y_in), (0.0, 0.0));
        assert!((a4.width_in - 210.0 / 25.4).abs() < 1e-9);
        assert!((a4.height_in - 148.5 / 25.4).abs() < 1e-9);
    }

    #[test]
    fn a_scan_fills_either_half_of_the_page() {
        // The same upper-half scan lands at the top or the bottom of the page.
        for paper in [PaperSize::Letter, PaperSize::A4] {
            let region = paper.scan_region();
            let px = |inches: f64| (inches * 300.0).round() as u32;
            let scan = solid(px(region.width_in), px(region.height_in), [9, 99, 199], 300, ColorMode::Color);
            let page = compose_page(None, Some(&scan), paper).unwrap().image.to_rgb8();
            let (w, h) = paper.size_px(300);
            let (y0, _) = Half::Bottom.rows(paper, 300);
            assert_eq!(page.get_pixel(w / 2, y0 - 1).0, [255, 255, 255]);
            assert_eq!(page.get_pixel(w / 2, y0).0, [9, 99, 199]);
            assert_eq!(page.get_pixel(w - 1, h - 1).0, [9, 99, 199]);
        }
    }

    #[test]
    fn composes_front_on_top_and_back_on_bottom() {
        let top = solid(2550, 1650, [200, 0, 0], 300, ColorMode::Color);
        let bottom = solid(2550, 1650, [0, 0, 200], 300, ColorMode::Color);
        let page = compose_page(Some(&top), Some(&bottom), PaperSize::Letter).unwrap();
        let img = page.image.to_rgb8();
        assert_eq!(img.dimensions(), (2550, 3300));
        assert_eq!(img.get_pixel(10, 10).0, [200, 0, 0]);
        assert_eq!(img.get_pixel(10, 1649).0, [200, 0, 0]);
        assert_eq!(img.get_pixel(10, 1650).0, [0, 0, 200]);
        assert_eq!(img.get_pixel(2549, 3299).0, [0, 0, 200]);
    }

    #[test]
    fn narrow_scans_are_centered_and_oversized_scans_cropped() {
        // An A4-width glass (2480 px) on letter paper (2550 px) leaves 35 px each side.
        let top = solid(2480, 1700, [0, 120, 0], 300, ColorMode::Color);
        let page = compose_page(Some(&top), None, PaperSize::Letter).unwrap();
        let img = page.image.to_rgb8();
        assert_eq!(img.get_pixel(34, 100).0, [255, 255, 255]);
        assert_eq!(img.get_pixel(35, 100).0, [0, 120, 0]);
        assert_eq!(img.get_pixel(2514, 100).0, [0, 120, 0]);
        assert_eq!(img.get_pixel(2515, 100).0, [255, 255, 255]);
        // The extra 50 rows must not spill into the (empty, white) bottom half.
        assert_eq!(img.get_pixel(100, 1650).0, [255, 255, 255]);
    }

    #[test]
    fn mixed_resolutions_use_the_highest() {
        let top = solid(1275, 825, [10, 10, 10], 150, ColorMode::Color);
        let bottom = solid(2550, 1650, [20, 20, 20], 300, ColorMode::Color);
        let page = compose_page(Some(&top), Some(&bottom), PaperSize::Letter).unwrap();
        assert_eq!(page.dpi, 300);
        assert_eq!(page.image.width(), 2550);
        assert_eq!(page.image.to_rgb8().get_pixel(1000, 1000).0, [10, 10, 10]);
    }

    #[test]
    fn grayscale_only_when_every_half_is_grayscale() {
        let gray = solid(100, 100, [50, 50, 50], 75, ColorMode::Grayscale);
        let color = solid(100, 100, [50, 50, 50], 75, ColorMode::Color);
        let page = compose_page(Some(&gray), Some(&gray), PaperSize::A4).unwrap();
        assert!(matches!(page.image, DynamicImage::ImageLuma8(_)));
        let page = compose_page(Some(&gray), Some(&color), PaperSize::A4).unwrap();
        assert!(matches!(page.image, DynamicImage::ImageRgb8(_)));
        assert!(compose_page(None, None, PaperSize::Letter).is_none());
    }

    #[test]
    fn preview_is_a_page_width_jpeg() {
        let scan = solid(2550, 1650, [1, 2, 3], 300, ColorMode::Color);
        let jpeg = preview_jpeg(&scan, Half::Top, PaperSize::Letter).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap();
        // 1100 px / 8.5 in rounds to 129 DPI.
        assert_eq!(img.width(), PaperSize::Letter.size_px(129).0);
        assert_eq!(img.height(), Half::Top.rows(PaperSize::Letter, 129).1);
    }
}

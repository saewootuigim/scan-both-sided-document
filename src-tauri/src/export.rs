//! Encoding the finished page as PDF, PNG or JPEG.

use std::io::Write;

use image::codecs::jpeg::{JpegEncoder, PixelDensity};
use image::DynamicImage;
use serde::{Deserialize, Serialize};

use crate::compose::Page;

/// JPEG quality used for saved files and for the image inside PDFs.
const JPEG_QUALITY: u8 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Pdf,
    Png,
    Jpeg,
}

impl OutputFormat {
    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Pdf => "pdf",
            OutputFormat::Png => "png",
            OutputFormat::Jpeg => "jpg",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            OutputFormat::Pdf => "PDF document",
            OutputFormat::Png => "PNG image",
            OutputFormat::Jpeg => "JPEG image",
        }
    }

    /// Extensions accepted in the save dialog filter.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            OutputFormat::Pdf => &["pdf"],
            OutputFormat::Png => &["png"],
            OutputFormat::Jpeg => &["jpg", "jpeg"],
        }
    }
}

/// Encodes the page. PNG and JPEG carry the DPI so they print at true size.
pub fn encode(page: &Page, format: OutputFormat) -> Result<Vec<u8>, String> {
    match format {
        OutputFormat::Jpeg => encode_jpeg(&page.image, page.dpi, JPEG_QUALITY),
        OutputFormat::Png => encode_png(&page.image, page.dpi),
        OutputFormat::Pdf => {
            let jpeg = encode_jpeg(&page.image, page.dpi, JPEG_QUALITY)?;
            let gray = matches!(page.image, DynamicImage::ImageLuma8(_));
            let (w_pt, h_pt) = page.paper.size_pt();
            let created = chrono::Local::now().format("%Y%m%d%H%M%S").to_string();
            Ok(pdf_with_jpeg(&jpeg, page.image.width(), page.image.height(), gray, w_pt, h_pt, &created))
        }
    }
}

pub fn encode_jpeg(image: &DynamicImage, dpi: u32, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder.set_pixel_density(PixelDensity::dpi(dpi.min(u16::MAX as u32) as u16));
    match image {
        DynamicImage::ImageLuma8(_) | DynamicImage::ImageRgb8(_) => encoder.encode_image(image),
        other => encoder.encode_image(&DynamicImage::ImageRgb8(other.to_rgb8())),
    }
    .map_err(|e| format!("Could not encode JPEG: {e}"))?;
    Ok(out)
}

pub fn encode_png(image: &DynamicImage, dpi: u32) -> Result<Vec<u8>, String> {
    let (color, data) = match image {
        DynamicImage::ImageLuma8(img) => (png::ColorType::Grayscale, img.as_raw().clone()),
        other => (png::ColorType::Rgb, other.to_rgb8().into_raw()),
    };
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, image.width(), image.height());
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let pixels_per_meter = (dpi as f64 / 0.0254).round() as u32;
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: pixels_per_meter,
            yppu: pixels_per_meter,
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder.write_header().map_err(|e| format!("Could not encode PNG: {e}"))?;
        writer.write_image_data(&data).map_err(|e| format!("Could not encode PNG: {e}"))?;
    }
    Ok(out)
}

/// Builds a one-page PDF whose page is filled by a JPEG image.
pub fn pdf_with_jpeg(
    jpeg: &[u8],
    width_px: u32,
    height_px: u32,
    gray: bool,
    page_w_pt: f64,
    page_h_pt: f64,
    created: &str,
) -> Vec<u8> {
    let w = format!("{page_w_pt:.2}");
    let h = format!("{page_h_pt:.2}");
    let color_space = if gray { "/DeviceGray" } else { "/DeviceRGB" };
    let content = format!("q\n{w} 0 0 {h} 0 0 cm\n/Im0 Do\nQ\n");

    let mut pdf: Vec<u8> = Vec::with_capacity(jpeg.len() + 2048);
    let mut offsets: Vec<usize> = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut object = |pdf: &mut Vec<u8>, body: &[u8]| {
        offsets.push(pdf.len());
        let _ = writeln!(pdf, "{} 0 obj", offsets.len());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    };

    object(&mut pdf, b"<< /Type /Catalog /Pages 2 0 R >>");
    object(&mut pdf, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    object(
        &mut pdf,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] \
             /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
        )
        .as_bytes(),
    );
    let mut image_obj = format!(
        "<< /Type /XObject /Subtype /Image /Width {width_px} /Height {height_px} \
         /ColorSpace {color_space} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
        jpeg.len()
    )
    .into_bytes();
    image_obj.extend_from_slice(jpeg);
    image_obj.extend_from_slice(b"\nendstream");
    object(&mut pdf, &image_obj);
    object(
        &mut pdf,
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()).as_bytes(),
    );
    object(
        &mut pdf,
        format!("<< /Producer (Scan Up Then Bottom) /CreationDate (D:{created}) >>").as_bytes(),
    );

    let xref_at = pdf.len();
    let count = offsets.len() + 1;
    let _ = write!(pdf, "xref\n0 {count}\n0000000000 65535 f \n");
    for offset in &offsets {
        let _ = writeln!(pdf, "{offset:010} 00000 n ");
    }
    let _ = write!(
        pdf,
        "trailer\n<< /Size {count} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref_at}\n%%EOF\n"
    );
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::PaperSize;
    use image::{GrayImage, Luma, Rgb, RgbImage};

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    #[test]
    fn pdf_xref_points_at_every_object() {
        let jpeg = encode_jpeg(&DynamicImage::ImageRgb8(RgbImage::from_pixel(85, 110, Rgb([9, 9, 9]))), 10, 80).unwrap();
        let pdf = pdf_with_jpeg(&jpeg, 85, 110, false, 612.0, 792.0, "20260101000000");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));

        // Work on raw bytes: the binary JPEG would shift offsets in a lossy UTF-8 string.
        let tail_at = pdf.windows(10).rposition(|w| w == b"startxref\n").unwrap() + 10;
        let tail = std::str::from_utf8(&pdf[tail_at..]).unwrap();
        let startxref: usize = tail.lines().next().unwrap().parse().unwrap();
        assert_eq!(&pdf[startxref..startxref + 4], b"xref");

        let xref = std::str::from_utf8(&pdf[startxref..]).unwrap();
        let entries: Vec<usize> = xref
            .lines()
            .skip(3) // "xref", "0 7", free entry
            .take(6)
            .map(|l| {
                assert_eq!(l.len() + 1, 20, "xref entries must be 20 bytes");
                l[..10].parse().unwrap()
            })
            .collect();
        for (i, offset) in entries.iter().enumerate() {
            let expected = format!("{} 0 obj", i + 1);
            assert_eq!(&pdf[*offset..*offset + expected.len()], expected.as_bytes());
        }

        // The image stream holds the JPEG verbatim and its /Length is right.
        let start = find(&pdf, b"stream\n").unwrap() + 7;
        assert_eq!(&pdf[start..start + jpeg.len()], &jpeg[..]);
        assert_eq!(&pdf[start + jpeg.len()..start + jpeg.len() + 10], b"\nendstream");
        assert!(find(&pdf, format!("/Length {}", jpeg.len()).as_bytes()).is_some());
        assert!(find(&pdf, b"/MediaBox [0 0 612.00 792.00]").is_some());
    }

    #[test]
    fn encodes_every_format_with_page_size() {
        for (paper, gray) in [(PaperSize::Letter, false), (PaperSize::A4, true)] {
            let (w, h) = paper.size_px(20);
            let image = if gray {
                DynamicImage::ImageLuma8(GrayImage::from_pixel(w, h, Luma([128])))
            } else {
                DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb([10, 20, 30])))
            };
            let page = Page { image, dpi: 20, paper };

            let png = encode(&page, OutputFormat::Png).unwrap();
            assert_eq!(image::load_from_memory(&png).unwrap().width(), w);

            let jpg = encode(&page, OutputFormat::Jpeg).unwrap();
            assert_eq!(image::load_from_memory(&jpg).unwrap().height(), h);

            let pdf = String::from_utf8_lossy(&encode(&page, OutputFormat::Pdf).unwrap()).to_string();
            let cs = if gray { "/DeviceGray" } else { "/DeviceRGB" };
            assert!(pdf.contains(cs));
            let (wp, hp) = paper.size_pt();
            assert!(pdf.contains(&format!("/MediaBox [0 0 {wp:.2} {hp:.2}]")));
        }
    }
}

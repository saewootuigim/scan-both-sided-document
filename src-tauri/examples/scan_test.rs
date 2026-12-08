//! Hardware smoke test without the UI: scans the upper half of the glass twice (front,
//! then back) and writes the combined page as PDF, PNG and JPEG. When run in a terminal it
//! waits for Enter between the scans so you can turn the card over.
//!
//!     cargo run --example scan_test -- [dpi] [letter|a4] [scanner-name-filter] [color|grayscale]
//!
//! Example: `cargo run --example scan_test -- 150 letter escl`

use std::io::{IsTerminal, Write};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use scan_up_then_bottom_lib::compose::{self, Half, HalfScan, PaperSize};
use scan_up_then_bottom_lib::export::{self, OutputFormat};
use scan_up_then_bottom_lib::scanner::{self, ColorMode, ScanRequest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dpi: u32 = args.first().and_then(|a| a.parse().ok()).unwrap_or(75);
    let paper = match args.get(1).map(|s| s.to_ascii_lowercase()) {
        Some(p) if p == "a4" => PaperSize::A4,
        _ => PaperSize::Letter,
    };
    let filter = args.get(2).cloned().unwrap_or_default().to_lowercase();
    let color = match args.get(3).map(|s| s.to_ascii_lowercase()) {
        Some(c) if c.starts_with("gr") => ColorMode::Grayscale,
        _ => ColorMode::Color,
    };

    let scanners = scanner::list_scanners()?;
    for s in &scanners {
        println!("found  {}  [{}]", s.name, s.id);
    }
    let device = scanners
        .iter()
        .find(|s| s.name.to_lowercase().contains(&filter))
        .ok_or("no matching scanner")?;
    println!("using  {}", device.name);
    println!("caps   {:?}", scanner::capabilities(&device.id)?);

    let mut halves = Vec::new();
    for half in [Half::Top, Half::Bottom] {
        if half == Half::Bottom && std::io::stdin().is_terminal() {
            print!("Turn the card over, then press Enter to scan the back... ");
            std::io::stdout().flush()?;
            std::io::stdin().read_line(&mut String::new())?;
        }
        let started = Instant::now();
        let request = ScanRequest { device_id: device.id.clone(), dpi, color, region: paper.scan_region() };
        println!("scan   {half:?} region {:?}", request.region);
        let image = scanner::scan(
            &request,
            move |p| {
                print!("\r       {half:?}: {p:3}%");
                let _ = std::io::stdout().flush();
            },
            Arc::new(AtomicBool::new(false)),
        )?;
        println!(
            "\n       {half:?}: {} x {} px ({:?}) in {:.1}s",
            image.width(),
            image.height(),
            image.color(),
            started.elapsed().as_secs_f32()
        );
        halves.push(HalfScan { image, dpi, color });
    }

    let page = compose::compose_page(Some(&halves[0]), Some(&halves[1]), paper).ok_or("compose failed")?;
    println!("page   {} x {} px at {} DPI ({:?})", page.image.width(), page.image.height(), page.dpi, paper);
    let out_dir = std::env::temp_dir().join("scan_up_then_bottom_test");
    std::fs::create_dir_all(&out_dir)?;
    for format in [OutputFormat::Pdf, OutputFormat::Png, OutputFormat::Jpeg] {
        let path = out_dir.join(format!("combined.{}", format.extension()));
        let bytes = export::encode(&page, format)?;
        std::fs::write(&path, &bytes)?;
        println!("wrote  {} ({} KB)", path.display(), bytes.len() / 1024);
    }
    Ok(())
}

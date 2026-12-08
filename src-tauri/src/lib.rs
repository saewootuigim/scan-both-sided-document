//! Tauri backend: scans the front of a card into the top half of a page and the back
//! into the bottom half, then saves the combined page as PDF, PNG or JPEG.

pub mod compose;
pub mod export;
pub mod scanner;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use compose::{Half, HalfScan, PaperSize};
use export::OutputFormat;
use scanner::{Capabilities, ColorMode, ScanError, ScanRequest, ScannerInfo};

/// The scanned halves of the page being built.
type Snapshot = (Option<Arc<HalfScan>>, Option<Arc<HalfScan>>);

#[derive(Default)]
struct Halves {
    top: Option<Arc<HalfScan>>,
    bottom: Option<Arc<HalfScan>>,
}

impl Halves {
    fn slot(&mut self, half: Half) -> &mut Option<Arc<HalfScan>> {
        match half {
            Half::Top => &mut self.top,
            Half::Bottom => &mut self.bottom,
        }
    }
}

#[derive(Default)]
struct AppState {
    halves: Mutex<Halves>,
    busy: AtomicBool,
    cancel: Arc<AtomicBool>,
}

impl AppState {
    fn halves(&self) -> MutexGuard<'_, Halves> {
        self.halves.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn snapshot(&self) -> Result<Snapshot, String> {
        let halves = self.halves();
        if halves.top.is_none() && halves.bottom.is_none() {
            return Err("Nothing to save yet. Scan the front and back first.".into());
        }
        Ok((halves.top.clone(), halves.bottom.clone()))
    }
}

/// Marks the scanner busy for as long as it lives.
struct BusyGuard<'a>(&'a AtomicBool);

impl<'a> BusyGuard<'a> {
    fn acquire(flag: &'a AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| BusyGuard(flag))
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanProgress {
    half: Half,
    /// "connecting", "scanning" or "processing".
    stage: &'static str,
    percent: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HalfPreview {
    half: Half,
    /// JPEG data URL of the half exactly as laid out on the page.
    preview: String,
    width_px: u32,
    height_px: u32,
    dpi: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedFile {
    path: String,
}

/// Runs blocking work off the async runtime and flattens both error layers into a string.
async fn blocking<T, E>(f: impl FnOnce() -> Result<T, E> + Send + 'static) -> Result<T, String>
where
    T: Send + 'static,
    E: ToString + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------
// Scanner commands
// ---------------------------------------------------------------------------------------

#[tauri::command]
async fn list_scanners() -> Result<Vec<ScannerInfo>, String> {
    blocking(scanner::list_scanners).await
}

#[tauri::command]
async fn scanner_capabilities(device_id: String) -> Result<Capabilities, String> {
    blocking(move || scanner::capabilities(&device_id)).await
}

#[tauri::command]
async fn scan_half(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: String,
    half: Half,
    paper: PaperSize,
    dpi: u32,
    color: ColorMode,
) -> Result<HalfPreview, String> {
    let _busy = BusyGuard::acquire(&state.busy).ok_or("A scan is already in progress.")?;
    state.cancel.store(false, Ordering::SeqCst);
    let cancel = state.cancel.clone();

    let emit = move |stage: &'static str, percent: u8| {
        let _ = app.emit("scan-progress", ScanProgress { half, stage, percent });
    };
    emit("connecting", 0);

    let (scan, jpeg) = blocking(move || -> Result<_, ScanError> {
        let request = ScanRequest { device_id, dpi, color, region: paper.scan_region() };
        let progress = emit.clone();
        let image = scanner::scan(&request, move |percent| progress("scanning", percent), cancel)?;
        emit("processing", 100);
        let scan = HalfScan { image, dpi, color };
        let jpeg = compose::preview_jpeg(&scan, half, paper).map_err(ScanError::msg)?;
        Ok((scan, jpeg))
    })
    .await?;

    let result = HalfPreview {
        half,
        preview: format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)),
        width_px: scan.image.width(),
        height_px: scan.image.height(),
        dpi,
    };
    *state.halves().slot(half) = Some(Arc::new(scan));
    Ok(result)
}

#[tauri::command]
fn cancel_scan(state: State<'_, AppState>) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn clear_half(state: State<'_, AppState>, half: Half) {
    *state.halves().slot(half) = None;
}

#[tauri::command]
fn clear_all(state: State<'_, AppState>) {
    *state.halves() = Halves::default();
}

#[tauri::command]
fn swap_halves(state: State<'_, AppState>) {
    let mut halves = state.halves();
    let Halves { top, bottom } = &mut *halves;
    std::mem::swap(top, bottom);
}

// ---------------------------------------------------------------------------------------
// Saving
// ---------------------------------------------------------------------------------------

fn default_file_name(format: OutputFormat) -> String {
    format!("Scan {}.{}", chrono::Local::now().format("%Y-%m-%d %H-%M-%S"), format.extension())
}

/// A path in `folder` that does not exist yet, e.g. "Scan 2026-12-08 11-15-30 (2).pdf".
fn unique_path(folder: &Path, format: OutputFormat) -> PathBuf {
    let name = default_file_name(format);
    let candidate = folder.join(&name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = name.trim_end_matches(&format!(".{}", format.extension())).to_string();
    (2..)
        .map(|n| folder.join(format!("{stem} ({n}).{}", format.extension())))
        .find(|p| !p.exists())
        .expect("an unused file name")
}

fn write_page(
    path: &Path,
    top: Option<Arc<HalfScan>>,
    bottom: Option<Arc<HalfScan>>,
    paper: PaperSize,
    format: OutputFormat,
) -> Result<SavedFile, String> {
    let page = compose::compose_page(top.as_deref(), bottom.as_deref(), paper).ok_or("Nothing to save yet.")?;
    let bytes = export::encode(&page, format)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    Ok(SavedFile { path: path.display().to_string() })
}

#[tauri::command]
fn default_folder(app: AppHandle) -> String {
    app.path()
        .document_dir()
        .or_else(|_| app.path().home_dir())
        .map(|dir| dir.join("Scans"))
        .unwrap_or_else(|_| PathBuf::from("Scans"))
        .display()
        .to_string()
}

/// Saves into `folder` with an automatic, timestamped file name.
#[tauri::command]
async fn save_document(
    state: State<'_, AppState>,
    folder: String,
    paper: PaperSize,
    format: OutputFormat,
) -> Result<SavedFile, String> {
    let (top, bottom) = state.snapshot()?;
    blocking(move || {
        let path = unique_path(Path::new(&folder), format);
        write_page(&path, top, bottom, paper, format)
    })
    .await
}

/// Asks for a file name first. Returns `None` if the user cancels the dialog.
#[tauri::command]
async fn save_document_as(
    app: AppHandle,
    state: State<'_, AppState>,
    folder: String,
    paper: PaperSize,
    format: OutputFormat,
) -> Result<Option<SavedFile>, String> {
    let (top, bottom) = state.snapshot()?;
    blocking(move || {
        let mut dialog = app
            .dialog()
            .file()
            .set_title("Save scanned page")
            .add_filter(format.description(), format.extensions())
            .set_file_name(default_file_name(format));
        if Path::new(&folder).is_dir() {
            dialog = dialog.set_directory(&folder);
        }
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        let Some(picked) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let mut path = picked.into_path().map_err(|e| e.to_string())?;
        let has_extension = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| format.extensions().iter().any(|x| x.eq_ignore_ascii_case(e)));
        if !has_extension {
            let name = format!("{}.{}", path.file_name().unwrap_or_default().to_string_lossy(), format.extension());
            path.set_file_name(name);
        }
        write_page(&path, top, bottom, paper, format).map(Some)
    })
    .await
}

#[tauri::command]
async fn choose_folder(app: AppHandle, current: String) -> Result<Option<String>, String> {
    blocking(move || -> Result<_, String> {
        let mut dialog = app.dialog().file().set_title("Choose where to save scans");
        if Path::new(&current).is_dir() {
            dialog = dialog.set_directory(&current);
        }
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        Ok(match dialog.blocking_pick_folder() {
            Some(folder) => Some(folder.into_path().map_err(|e| e.to_string())?.display().to_string()),
            None => None,
        })
    })
    .await
}

#[tauri::command]
fn open_file(app: AppHandle, path: String) -> Result<(), String> {
    app.opener().open_path(path, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn show_in_folder(app: AppHandle, path: String) -> Result<(), String> {
    app.opener().reveal_item_in_dir(path).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            list_scanners,
            scanner_capabilities,
            scan_half,
            cancel_scan,
            clear_half,
            clear_all,
            swap_halves,
            default_folder,
            save_document,
            save_document_as,
            choose_folder,
            open_file,
            show_in_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}

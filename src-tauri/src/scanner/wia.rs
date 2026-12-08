//! Scanner access through Windows Image Acquisition (WIA).
//!
//! This uses the WIA 1.0 interfaces (`IWiaDevMgr`, `IWiaItem`, `IWiaDataTransfer`).
//! They reach every scanner, both classic WIA 1.0 drivers and WIA 2.0 drivers (through
//! Windows' compatibility layer). The WIA 2.0 `IWiaDevMgr2` does not list some drivers at
//! all, notably Windows' built-in eSCL ("AirScan") driver for network MFPs, which is the
//! one that reports an HP M281's full letter-width glass.
//!
//! Every call runs on its own short-lived thread in the COM multithreaded apartment,
//! so callers never deal with COM initialization or apartment rules (Tauri's main
//! thread is an STA owned by WebView2).

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{implement, Interface, BSTR, PWSTR};
use windows::Win32::Devices::ImageAcquisition::*;
use windows::Win32::Foundation::{E_FAIL, S_FALSE};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PROPSPEC, PROPSPEC_0, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
    PRSPEC_PROPID,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, STGMEDIUM,
    STGMEDIUM_0, TYMED_FILE,
};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::System::Variant::{
    VARENUM, VT_BSTR, VT_I2, VT_I4, VT_INT, VT_LPWSTR, VT_UI2, VT_UI4, VT_UINT, VT_VECTOR,
};

use super::{Capabilities, ColorMode, Region, ScanError, ScanRequest, ScannerInfo};

/// STI device types (high word of `WIA_DIP_DEV_TYPE`) that are not scanners.
const STI_DEVICE_TYPE_CAMERA: u32 = 2;
const STI_DEVICE_TYPE_VIDEO: u32 = 3;
/// Common resolutions offered when a driver reports a range instead of a list.
const COMMON_DPI: [u32; 9] = [75, 100, 150, 200, 240, 300, 400, 600, 1200];

type Progress = Arc<dyn Fn(u8) + Send + Sync>;

// ---------------------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------------------

pub fn list_scanners() -> Result<Vec<ScannerInfo>, ScanError> {
    on_com_thread(|| unsafe {
        let manager = device_manager()?;
        let devices = manager
            .EnumDeviceInfo(WIA_DEVINFO_ENUM_LOCAL as i32)
            .map_err(|e| wia_error("Could not list scanners", e))?;

        let mut found: Vec<(u8, ScannerInfo)> = Vec::new();
        loop {
            let mut slot: [Option<IWiaPropertyStorage>; 1] = [None];
            let mut fetched = 0u32;
            if devices.Next(1, slot.as_mut_ptr(), &mut fetched).is_err() || fetched == 0 {
                break;
            }
            let Some(props) = slot[0].take() else { break };

            let Some(id) = read_string(&props, WIA_DIP_DEV_ID) else { continue };
            let dev_type = read_i32(&props, WIA_DIP_DEV_TYPE).unwrap_or(0);
            let sti_type = (dev_type as u32 >> 16) & 0xFFFF;
            if sti_type == STI_DEVICE_TYPE_CAMERA || sti_type == STI_DEVICE_TYPE_VIDEO {
                continue;
            }
            let name = read_string(&props, WIA_DIP_DEV_NAME).unwrap_or_default();
            let desc = read_string(&props, WIA_DIP_DEV_DESC).unwrap_or_default();

            // Windows often exposes one network MFP through two drivers. The eSCL driver
            // reports the true glass size (the WSD one may report only A4 width), so rank it first.
            let (rank, driver) = if id.to_ascii_lowercase().contains("\\escl\\") {
                (0, "eSCL".to_string())
            } else if desc.contains("WSD") {
                (1, "WSD".to_string())
            } else {
                (1, if desc != name { desc.clone() } else { String::new() })
            };
            let base = if name.is_empty() { desc } else { name };
            let name = if driver.is_empty() { base } else { format!("{base} · {driver}") };
            found.push((rank, ScannerInfo { id, name }));
        }
        found.sort_by_key(|(rank, _)| *rank);
        Ok(found.into_iter().map(|(_, info)| info).collect())
    })
}

pub fn capabilities(device_id: &str) -> Result<Capabilities, ScanError> {
    let device_id = device_id.to_string();
    on_com_thread(move || unsafe {
        let manager = device_manager()?;
        let device = Flatbed::open(&manager, &device_id)?;
        let props = &device.props;

        let mut resolutions: Vec<u32> = match constraint(props, WIA_IPS_XRES) {
            Some(Constraint::List(values)) => values.into_iter().filter(|v| *v > 0).map(|v| v as u32).collect(),
            Some(Constraint::Range { min, max, step }) => COMMON_DPI
                .into_iter()
                .filter(|&r| {
                    let r = r as i32;
                    r >= min && r <= max && (step <= 1 || (r - min) % step == 0)
                })
                .collect(),
            None => read_i32(props, WIA_IPS_XRES).map(|v| vec![v as u32]).unwrap_or_default(),
        };
        resolutions.sort_unstable();
        resolutions.dedup();

        let color_modes = match constraint(props, WIA_IPA_DATATYPE) {
            Some(Constraint::List(values)) => {
                let mut modes = Vec::new();
                if values.contains(&(WIA_DATA_COLOR as i32)) {
                    modes.push(ColorMode::Color);
                }
                if values.contains(&(WIA_DATA_GRAYSCALE as i32)) {
                    modes.push(ColorMode::Grayscale);
                }
                modes
            }
            _ => vec![ColorMode::Color, ColorMode::Grayscale],
        };

        let (bed_width_in, bed_height_in) = device.bed_size_in();
        Ok(Capabilities { resolutions, color_modes, bed_width_in, bed_height_in })
    })
}

/// The image file a driver delivered.
pub struct Scanned {
    pub bytes: Vec<u8>,
    /// Pixel rectangle `[x, y, width, height]` to cut out of the image, set when a
    /// larger area had to be scanned than was asked for.
    pub crop: Option<[u32; 4]>,
}

/// Devices whose driver fails on areas that don't start at the top-left of the glass
/// (HP's WSD driver does, for many offsets). They get an area from the origin instead.
static ORIGIN_ONLY: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn scan(request: ScanRequest, on_progress: Progress, cancel: Arc<AtomicBool>) -> Result<Scanned, ScanError> {
    on_com_thread(move || unsafe {
        let manager = device_manager()?;
        let region = request.region;
        let offset = region.x_in > 0.0 || region.y_in > 0.0;
        let origin_only = || ORIGIN_ONLY.lock().unwrap_or_else(|p| p.into_inner());

        if !offset || !origin_only().contains(&request.device_id) {
            let device = Flatbed::open(&manager, &request.device_id)?;
            device.configure(&request, region)?;
            match device.transfer(&on_progress, &cancel) {
                Err(TransferError::Driver(e)) if offset && e.code() == E_FAIL => {
                    origin_only().push(request.device_id.clone());
                }
                result => return Ok(Scanned { bytes: result?, crop: None }),
            }
        }

        let device = Flatbed::open(&manager, &request.device_id)?;
        let from_origin = Region {
            x_in: 0.0,
            y_in: 0.0,
            width_in: region.x_in + region.width_in,
            height_in: region.y_in + region.height_in,
        };
        device.configure(&request, from_origin)?;
        let bytes = device.transfer(&on_progress, &cancel)?;
        let px = |inches: f64| (inches * request.dpi as f64).round().max(0.0) as u32;
        let crop = [px(region.x_in), px(region.y_in), px(region.width_in), px(region.height_in)];
        Ok(Scanned { bytes, crop: Some(crop) })
    })
}

// ---------------------------------------------------------------------------------------
// Device handling
// ---------------------------------------------------------------------------------------

struct Flatbed {
    root_props: Option<IWiaPropertyStorage>,
    item: IWiaItem,
    props: IWiaPropertyStorage,
}

impl Flatbed {
    unsafe fn open(manager: &IWiaDevMgr, device_id: &str) -> Result<Self, ScanError> {
        let root = manager
            .CreateDevice(&BSTR::from(device_id))
            .map_err(|e| wia_error("Could not connect to the scanner", e))?;
        let root_props: Option<IWiaPropertyStorage> = root.cast().ok();

        // Devices with a glass and a document feeder choose the source on the root item.
        if let Some(p) = &root_props {
            let _ = write_i32(p, WIA_DPS_DOCUMENT_HANDLING_SELECT, FLATBED as i32);
        }

        let item = find_scan_item(&root)?;
        let props: IWiaPropertyStorage = item
            .cast()
            .map_err(|e| wia_error("The scanner does not expose its settings", e))?;
        Ok(Flatbed { root_props, item, props })
    }

    /// Glass size in inches, taken from the most specific property the driver offers.
    unsafe fn bed_size_in(&self) -> (f64, f64) {
        let thousandths = |props: &IWiaPropertyStorage, id: u32| {
            read_i32(props, id).filter(|v| *v > 0).map(|v| v as f64 / 1000.0)
        };
        let from_root = |id: u32| self.root_props.as_ref().and_then(|p| thousandths(p, id));
        let from_extent = |extent_id: u32, res_id: u32| {
            let max = match constraint(&self.props, extent_id)? {
                Constraint::Range { max, .. } => max,
                Constraint::List(v) => *v.iter().max()?,
            };
            let res = read_i32(&self.props, res_id).filter(|r| *r > 0)?;
            Some(max as f64 / res as f64)
        };

        let width = from_root(WIA_DPS_HORIZONTAL_BED_SIZE)
            .or_else(|| thousandths(&self.props, WIA_IPS_MAX_HORIZONTAL_SIZE))
            .or_else(|| from_extent(WIA_IPS_XEXTENT, WIA_IPS_XRES))
            .unwrap_or(8.5);
        let height = from_root(WIA_DPS_VERTICAL_BED_SIZE)
            .or_else(|| thousandths(&self.props, WIA_IPS_MAX_VERTICAL_SIZE))
            .or_else(|| from_extent(WIA_IPS_YEXTENT, WIA_IPS_YRES))
            .unwrap_or(11.69);
        (width, height)
    }

    unsafe fn configure(&self, request: &ScanRequest, region: Region) -> Result<(), ScanError> {
        let props = &self.props;
        let dpi = request.dpi as i32;

        let (data_type, depth) = match request.color {
            ColorMode::Color => (WIA_DATA_COLOR, 24),
            ColorMode::Grayscale => (WIA_DATA_GRAYSCALE, 8),
        };
        write_i32(props, WIA_IPA_DATATYPE, data_type as i32)
            .map_err(|e| wia_error("The scanner does not support this color mode", e))?;
        // Most drivers derive the bit depth from the data type; setting it is best effort.
        let _ = write_i32(props, WIA_IPA_DEPTH, depth);

        write_i32(props, WIA_IPS_XRES, dpi)
            .and_then(|_| write_i32(props, WIA_IPS_YRES, dpi))
            .map_err(|e| wia_error(&format!("The scanner does not support {dpi} DPI"), e))?;

        // Extent limits depend on the resolution, so read them only after setting it.
        let (min_w, max_w) = limits(props, WIA_IPS_XEXTENT);
        let (min_h, max_h) = limits(props, WIA_IPS_YEXTENT);
        let px = |inches: f64| (inches * request.dpi as f64).round() as i32;
        let w =px(region.width_in).clamp(min_w, max_w);
        let h = px(region.height_in).clamp(min_h, max_h);
        let x = px(region.x_in).clamp(0, (max_w - w).max(0));
        let y = px(region.y_in).clamp(0, (max_h - h).max(0));

        // Reset the origin so that any extent is valid, size the area, then move it.
        // Drivers may shrink the extent when the position changes (the eSCL driver does,
        // and by more than needed), so the size is written again once it is in place.
        let set_region = || -> windows::core::Result<()> {
            write_i32(props, WIA_IPS_XPOS, 0)?;
            write_i32(props, WIA_IPS_YPOS, 0)?;
            write_i32(props, WIA_IPS_XEXTENT, w)?;
            write_i32(props, WIA_IPS_YEXTENT, h)?;
            write_i32(props, WIA_IPS_XPOS, x)?;
            write_i32(props, WIA_IPS_YPOS, y)?;
            write_i32(props, WIA_IPS_XEXTENT, w.min(limits(props, WIA_IPS_XEXTENT).1))?;
            write_i32(props, WIA_IPS_YEXTENT, h.min(limits(props, WIA_IPS_YEXTENT).1))
        };
        set_region().map_err(|e| wia_error("The scanner rejected the scan area", e))?;
        if std::env::var_os("WIA_DEBUG").is_some() {
            let get = |id| read_i32(props, id).unwrap_or(-1);
            eprintln!(
                "[wia] area wanted {w}x{h}+{x}+{y}, driver has {}x{}+{}+{}",
                get(WIA_IPS_XEXTENT),
                get(WIA_IPS_YEXTENT),
                get(WIA_IPS_XPOS),
                get(WIA_IPS_YPOS)
            );
        }

        let _ = write_i32(props, WIA_IPA_TYMED, TYMED_FILE.0);
        Ok(())
    }

    /// Transfers the image into a temporary file created by WIA and returns its bytes.
    unsafe fn transfer(&self, on_progress: &Progress, cancel: &Arc<AtomicBool>) -> Result<Vec<u8>, TransferError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(ScanError::Cancelled.into());
        }
        let transfer: IWiaDataTransfer = self
            .item
            .cast()
            .map_err(|e| wia_error("The scanner does not support image transfers", e))?;
        let callback: IWiaDataCallback =
            DataCallback { on_progress: on_progress.clone(), cancel: cancel.clone() }.into();

        let mut medium = STGMEDIUM {
            tymed: TYMED_FILE.0 as u32,
            u: STGMEDIUM_0 { lpszFileName: PWSTR::null() },
            pUnkForRelease: ManuallyDrop::new(None),
        };
        let result = transfer.idtGetData(&mut medium, &callback);
        let file = medium.u.lpszFileName;

        // Read the file (if any) before releasing the medium, which deletes it.
        let bytes = if result.is_ok() && !file.is_null() {
            let path = file.to_string().unwrap_or_default();
            Some(std::fs::read(&path).map_err(|e| ScanError::msg(format!("Could not read the scanned image: {e}"))))
        } else {
            None
        };
        if !file.is_null() {
            ReleaseStgMedium(&mut medium);
        }

        if cancel.load(Ordering::SeqCst) {
            return Err(ScanError::Cancelled.into());
        }
        result.map_err(TransferError::Driver)?;
        match bytes {
            Some(Ok(bytes)) if !bytes.is_empty() => Ok(bytes),
            Some(Err(e)) => Err(e.into()),
            _ => Err(ScanError::msg("The scanner finished without sending an image.").into()),
        }
    }
}

enum TransferError {
    /// The driver failed the transfer; kept raw so the caller can decide to retry.
    Driver(windows::core::Error),
    Other(ScanError),
}

impl From<ScanError> for TransferError {
    fn from(error: ScanError) -> Self {
        TransferError::Other(error)
    }
}

impl From<TransferError> for ScanError {
    fn from(error: TransferError) -> Self {
        match error {
            TransferError::Driver(e) => wia_error("Scanning failed", e),
            TransferError::Other(e) => e,
        }
    }
}

/// Picks the child item to scan from: the flatbed if the driver names one, otherwise
/// the first transferable image item that isn't a feeder.
unsafe fn find_scan_item(root: &IWiaItem) -> Result<IWiaItem, ScanError> {
    let children = root
        .EnumChildItems()
        .map_err(|e| wia_error("Could not read the scanner's sources", e))?;

    let mut best: Option<(u8, IWiaItem)> = None;
    loop {
        let mut slot: [Option<IWiaItem>; 1] = [None];
        let mut fetched = 0u32;
        if children.Next(1, slot.as_mut_ptr(), &mut fetched).is_err() || fetched == 0 {
            break;
        }
        let Some(child) = slot[0].take() else { break };

        let item_type = child.GetItemType().unwrap_or(0) as u32;
        let transferable = item_type & (WiaItemTypeImage | WiaItemTypeTransfer) != 0;
        let name = child
            .cast::<IWiaPropertyStorage>()
            .ok()
            .and_then(|p| read_string(&p, WIA_IPA_ITEM_NAME))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let rank = if name.contains("flatbed") || name.contains("platen") {
            0
        } else if name.contains("feeder") || name.contains("adf") || name.contains("film") {
            3
        } else if transferable {
            1
        } else {
            2
        };
        if best.as_ref().map_or(true, |(r, _)| rank < *r) {
            best = Some((rank, child));
        }
    }
    best.map(|(_, item)| item)
        .ok_or_else(|| ScanError::msg("This scanner has no flatbed (glass) to scan from."))
}

// ---------------------------------------------------------------------------------------
// Transfer callback
// ---------------------------------------------------------------------------------------

#[implement(IWiaDataCallback)]
struct DataCallback {
    on_progress: Progress,
    cancel: Arc<AtomicBool>,
}

impl IWiaDataCallback_Impl for DataCallback_Impl {
    fn BandedDataCallback(
        &self,
        message: i32,
        _status: i32,
        percent_complete: i32,
        _offset: i32,
        _length: i32,
        _reserved: i32,
        _res_length: i32,
        _buffer: *mut u8,
    ) -> windows::core::Result<()> {
        match message as u32 {
            IT_MSG_STATUS | IT_MSG_DATA => (self.on_progress)(percent_complete.clamp(0, 100) as u8),
            IT_MSG_TERMINATION => (self.on_progress)(100),
            _ => {}
        }
        if self.cancel.load(Ordering::SeqCst) {
            // Returning S_FALSE asks WIA to cancel the transfer.
            return Err(windows::core::Error::from_hresult(S_FALSE));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------
// Property helpers
// ---------------------------------------------------------------------------------------

/// Owned PROPVARIANT that is cleared (and its memory freed) on drop.
#[derive(Default)]
struct PropVar(PROPVARIANT);

impl Drop for PropVar {
    fn drop(&mut self) {
        unsafe {
            let _ = PropVariantClear(&mut self.0);
        }
    }
}

impl PropVar {
    fn inner(&self) -> &PROPVARIANT_0_0 {
        unsafe { &self.0.Anonymous.Anonymous }
    }

    fn as_i32(&self) -> Option<i32> {
        let v = self.inner();
        unsafe {
            match v.vt {
                VT_I4 | VT_INT => Some(v.Anonymous.lVal),
                VT_UI4 | VT_UINT => Some(v.Anonymous.ulVal as i32),
                VT_I2 => Some(v.Anonymous.iVal as i32),
                VT_UI2 => Some(v.Anonymous.uiVal as i32),
                _ => None,
            }
        }
    }

    fn as_string(&self) -> Option<String> {
        let v = self.inner();
        unsafe {
            match v.vt {
                VT_BSTR => Some(v.Anonymous.bstrVal.to_string()),
                VT_LPWSTR if !v.Anonymous.pwszVal.is_null() => v.Anonymous.pwszVal.to_string().ok(),
                _ => None,
            }
        }
    }

    fn as_i32_vec(&self) -> Option<Vec<i32>> {
        let v = self.inner();
        if v.vt != VARENUM(VT_VECTOR.0 | VT_I4.0) && v.vt != VARENUM(VT_VECTOR.0 | VT_UI4.0) {
            return None;
        }
        unsafe {
            let cal = v.Anonymous.cal;
            if cal.pElems.is_null() {
                return Some(Vec::new());
            }
            Some(std::slice::from_raw_parts(cal.pElems, cal.cElems as usize).to_vec())
        }
    }
}

fn propspec(id: u32) -> PROPSPEC {
    PROPSPEC { ulKind: PRSPEC_PROPID, Anonymous: PROPSPEC_0 { propid: id } }
}

unsafe fn read_prop(props: &IWiaPropertyStorage, id: u32) -> Option<PropVar> {
    let spec = [propspec(id)];
    let mut value = PropVar::default();
    props.ReadMultiple(1, spec.as_ptr(), &mut value.0).ok()?;
    Some(value)
}

unsafe fn read_i32(props: &IWiaPropertyStorage, id: u32) -> Option<i32> {
    read_prop(props, id)?.as_i32()
}

unsafe fn read_string(props: &IWiaPropertyStorage, id: u32) -> Option<String> {
    read_prop(props, id)?.as_string()
}

unsafe fn write_i32(props: &IWiaPropertyStorage, id: u32, value: i32) -> windows::core::Result<()> {
    let spec = [propspec(id)];
    // A plain VT_I4 owns no memory, so it needs no PropVariantClear.
    let var = PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_I4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 { lVal: value },
            }),
        },
    };
    props.WriteMultiple(1, spec.as_ptr(), &var, WIA_IPA_FIRST)
}

enum Constraint {
    Range { min: i32, max: i32, step: i32 },
    List(Vec<i32>),
}

unsafe fn constraint(props: &IWiaPropertyStorage, id: u32) -> Option<Constraint> {
    let spec = [propspec(id)];
    let mut flags = 0u32;
    let mut value = PropVar::default();
    props.GetPropertyAttributes(1, spec.as_ptr(), &mut flags, &mut value.0).ok()?;
    let values = value.as_i32_vec()?;
    if flags & WIA_PROP_RANGE != 0 && values.len() > WIA_RANGE_STEP as usize {
        Some(Constraint::Range {
            min: values[WIA_RANGE_MIN as usize],
            max: values[WIA_RANGE_MAX as usize],
            step: values[WIA_RANGE_STEP as usize],
        })
    } else if flags & WIA_PROP_LIST != 0 && values.len() > WIA_LIST_COUNT as usize {
        let count = values[WIA_LIST_COUNT as usize].max(0) as usize;
        let start = WIA_LIST_VALUES as usize;
        Some(Constraint::List(values.get(start..(start + count).min(values.len()))?.to_vec()))
    } else {
        None
    }
}

/// (min, max) allowed for an extent property; permissive defaults if the driver doesn't say.
unsafe fn limits(props: &IWiaPropertyStorage, id: u32) -> (i32, i32) {
    match constraint(props, id) {
        Some(Constraint::Range { min, max, .. }) if max >= min => (min.max(1), max),
        Some(Constraint::List(v)) if !v.is_empty() => (*v.iter().min().unwrap(), *v.iter().max().unwrap()),
        _ => (1, i32::MAX),
    }
}

// ---------------------------------------------------------------------------------------
// COM plumbing and errors
// ---------------------------------------------------------------------------------------

fn on_com_thread<T, F>(f: F) -> Result<T, ScanError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ScanError> + Send + 'static,
{
    std::thread::Builder::new()
        .name("wia".into())
        .spawn(move || {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_err() {
                return Err(ScanError::msg(format!("Could not initialize COM (0x{:08X}).", hr.0 as u32)));
            }
            // All COM objects live inside `f`, so they are released before CoUninitialize.
            let result = f();
            unsafe { CoUninitialize() };
            result
        })
        .map_err(|e| ScanError::msg(format!("Could not start the scanner thread: {e}")))?
        .join()
        .map_err(|_| ScanError::msg("The scanner thread crashed."))?
}

unsafe fn device_manager() -> Result<IWiaDevMgr, ScanError> {
    CoCreateInstance(&WiaDevMgr, None, CLSCTX_LOCAL_SERVER)
        .map_err(|e| wia_error("Could not reach the Windows scanner service (WIA)", e))
}

fn wia_error(context: &str, error: windows::core::Error) -> ScanError {
    let code = error.code().0 as u32;
    let reason = match code {
        0x8021_0002 => "Paper jam.",
        0x8021_0003 => "No document detected.",
        0x8021_0005 => "The scanner is offline. Make sure the printer is on and connected to the network.",
        0x8021_0006 => "The scanner is busy. Wait for the current job to finish and try again.",
        0x8021_0007 => "The scanner is warming up. Try again in a moment.",
        0x8021_0008 => "The scanner needs attention. Check the printer's control panel.",
        0x8021_000A => "Could not communicate with the scanner. Check that it is on and connected.",
        0x8021_000D => "The scanner is locked or in use by another application.",
        0x8021_0015 => "The scanner is not available. Make sure it is on and connected.",
        0x8021_0016 => "The scanner lid or cover is open.",
        0x8007_0005 => "Access was denied by the scanner service.",
        0x8007_06BA => "The Windows Image Acquisition (WIA) service is not running.",
        _ => "",
    };
    let detail = if reason.is_empty() { error.message().trim().to_string() } else { reason.to_string() };
    if detail.is_empty() {
        ScanError::msg(format!("{context} (error 0x{code:08X})."))
    } else {
        ScanError::msg(format!("{context}: {detail} (0x{code:08X})"))
    }
}

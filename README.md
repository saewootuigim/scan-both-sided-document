# Scan Up Then Bottom

**Quick start on Windows:** extract the entire GitHub ZIP (or clone the repository),
then double-click **`Scan Up Then Bottom.exe`** in this folder. This is the portable
Windows x64 app: no installer, Rust, C++ Build Tools, or build step is needed.
You can also use **`Start Scan Up Then Bottom.cmd`** beside it. Windows 10/11 and
the WebView2 runtime are required. You can copy the executable to another folder
and run it by itself; settings are stored in your Windows user profile.

A small Windows app for scanning both sides of a card (driver's license, ID, insurance
card…) onto **one page**: the **front** goes on the **top half** of the page and the
**back** on the **bottom half**. The page is saved as PDF, PNG or JPEG, in Letter or A4 size.

You put the card in the **same spot** on the glass for both scans, so there's no need
to line it up with the middle of the glass.

It's built with [Tauri 2](https://v2.tauri.app): a plain HTML/CSS/JavaScript front end
(`src/`) and a Rust back end (`src-tauri/`) that talks to the scanner through Windows
Image Acquisition (WIA). It was tested with an HP Color LaserJet Pro MFP M281cdw on the
network.

---

## What you need

| What | Why | Required? |
|------|-----|-----------|
| **Windows 10 or 11** | The scanner code uses Windows Image Acquisition (WIA). | Yes |
| **A scanner with a glass (flatbed)** and a WIA driver | Most USB and network scanners and printer-scanners have one. Network scanners added in Windows Settings work too. | Yes |
| **Microsoft C++ Build Tools** | Rust uses Microsoft's C++ linker and the Windows SDK on Windows. | Yes, to build |
| **Rust** (1.80 or newer) | Compiles the app. Tauri itself is a Rust library that Cargo downloads automatically. | Yes, to build |
| **WebView2 runtime** | Displays the app window. It's already part of Windows 10 (version 1803 and later) and Windows 11. | Yes (usually already installed) |
| **Git** | Downloads this repository. You can also use *Code › Download ZIP* on GitHub. | Optional |
| **Tauri CLI** | Builds an installer (`setup.exe`). It isn't needed to run the app or build a plain `.exe`. | Optional |
| **Node.js** | Only needed to run the Tauri CLI with `npx`. The app has no JavaScript build step and no npm packages. | Optional |

### How to get them

The quickest way is `winget`, which comes with Windows 10 and 11. Open **PowerShell**
or **Command Prompt** and run the commands below. Each one also has a website link if
you'd rather download an installer by hand.

1. **Microsoft C++ Build Tools** ([download page](https://visualstudio.microsoft.com/visual-cpp-build-tools/)).
   If you use the installer, tick **Desktop development with C++**.

   ```powershell
   winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
   ```

2. **Rust** ([rustup.rs](https://rustup.rs)). Keep the default options when asked.

   ```powershell
   winget install --id Rustlang.Rustup
   ```

   Then **close and reopen the terminal** and check that it works:

   ```powershell
   rustc --version
   cargo --version
   ```

3. **WebView2 runtime.** Skip this unless you're on an old Windows 10 build
   ([download page](https://developer.microsoft.com/microsoft-edge/webview2/)).

   ```powershell
   winget install --id Microsoft.EdgeWebView2Runtime
   ```

4. **Git** (optional, [git-scm.com](https://git-scm.com/download/win)):

   ```powershell
   winget install --id Git.Git
   ```

5. **Node.js** (optional, only for building an installer with `npx`, [nodejs.org](https://nodejs.org)):

   ```powershell
   winget install --id OpenJS.NodeJS.LTS
   ```

More detail on Tauri's requirements is in the [Tauri prerequisites guide](https://v2.tauri.app/start/prerequisites/).
This app only needs the Windows part of it.

---

## Get the code

```powershell
git clone https://github.com/saewootuigim/pdf_merge.git
cd pdf_merge
```

## Run the program

For the portable app, double-click `Scan Up Then Bottom.exe` in the repository's
base folder. It is ready to run immediately after cloning or extracting the ZIP.
If WebView2 is missing, install it using the instructions above.

To run from source instead (requires the build tools listed above):

```powershell
cd src-tauri
cargo run --release
```

The first build downloads the Rust dependencies and compiles everything, which takes a
few minutes. Later runs start in seconds.

### Build a standalone program

```powershell
cd src-tauri
cargo build --release
```

This creates `src-tauri\target\release\scan-up-then-bottom.exe`. The front end is built
into it, so you can copy that one file anywhere (for example to your Desktop) and run it.
The target PC needs only Windows and WebView2.

### Build an installer (optional)

The installer adds a Start-menu entry and an uninstaller. Run this from the repository
folder (not `src-tauri`), using either method.

With Node.js:

```powershell
npx @tauri-apps/cli@2 build --bundles nsis
```

Without Node.js (installs the Tauri CLI through Cargo, once):

```powershell
cargo install tauri-cli --version "^2" --locked
cargo tauri build --bundles nsis
```

The installer is written to `src-tauri\target\release\bundle\nsis\`.

---

## How to use it

### Where to place the card

Both scans cover the **same area**: the half of the glass next to the **corner mark**.
Every flatbed has an arrow or triangle marking one corner of the glass. The scanned area
is half a page: 8.5 × 5.5 in for Letter, or 210 × 148.5 mm for A4. Anywhere inside it
works, but tucking the card into the corner is easiest.

```
  corner mark
   ◤──────────────────────────────┐
   │ ┌──────────┐                 │
   │ │   card   │                 │
   │ │ face down│   scanned area  │   ← both scans use this half
   │ └──────────┘                 │
   ├ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─┤
   │                              │
   │                              │
   │          not scanned         │
   │                              │
   │                              │
   └──────────────────────────────┘
              scanner glass
```

The app shows the same picture under **Where to place it**, with the area for the
current step shaded.

### Steps

1. Put the **front** of the card **face down** on the glass, next to the corner mark.
   Close the lid and click **Scan front**. The scan appears in the **top half** of the
   page preview.
2. **Turn the card over** and put it back in the **same spot**, back side down. Click
   **Scan back**. The scan appears in the **bottom half**.
3. Click **Save**.

Other controls:

* Hover over a half of the preview to **Rescan** it or remove it.
* **Swap halves** exchanges the front and the back.
* **New document** starts over.
* **Enter** runs the next step. **Esc** cancels a scan.

### Where the saved file goes

**Save** writes the page to the folder shown under **Save to**. That's
`Documents\Scans` unless you change it with **Change…**, and the folder is created if
needed. Files are named by date and time, for example `Scan 2026-12-08 14-30-05.pdf`.
After saving, click **Open** to view the file or **Show in folder** to find it.

* **Save as…** lets you choose the file name and location each time.
* Tick **Save automatically once both sides are scanned** to skip the Save click.

### Settings

The app remembers these between sessions.

| Setting    | Default | Options |
|------------|---------|---------|
| Paper size | Letter  | Letter, A4 |
| Resolution | 300 DPI | Whatever the scanner offers (75–1200 DPI on the M281) |
| Color      | Color   | Color, Grayscale |
| File type  | PDF     | PDF, PNG, JPG |
| Save to    | `Documents\Scans` | Any folder |

Saved files keep their real size: the PDF page is Letter or A4, and PNG and JPEG files
store their DPI, so everything prints at actual size.

---

## Scanners

The scanner list shows every scanner Windows has a **WIA** driver for. That includes
USB scanners and network scanners added under **Settings › Bluetooth & devices ›
Printers & scanners**. Click the refresh button next to the list after adding one.

* **TWAIN-only scanners** don't appear. A few older or professional scanners ship only a
  TWAIN driver. If a scanner doesn't show up in Windows' own *Windows Scan* or *Windows
  Fax and Scan* apps, it won't show up here either.
* **Scanners without a glass** (sheet feeder only) aren't a good fit, because the app
  relies on scanning the same spot on the glass twice.
* **Network printer-scanners** are often listed twice, once for each Windows driver:
  * **… · eSCL** (listed first and picked by default). Use this one: it reports the full
    glass size.
  * **… · WSD** may report only an A4-wide glass (8.27 in), which leaves a thin white
    strip at the edge of a Letter page.

### Troubleshooting

* **No scanner in the list:** make sure the scanner is on and reachable, and that it
  appears in Windows Settings under *Printers & scanners*. Then click refresh.
* **Cancel takes a few seconds:** some drivers (including eSCL) only notice a cancel
  once the scanner finishes its current pass.
* **The progress bar just slides back and forth:** the eSCL driver reports progress only
  at the end of a scan, so the bar can't show a percentage.

---

## For developers

### Tests

```powershell
cd src-tauri
cargo test --lib
```

These cover the page layout, PDF/PNG/JPEG encoding and image decoding. There is also a
hardware smoke test that scans twice without the UI and writes
`combined.pdf/.png/.jpg` to `%TEMP%\scan_up_then_bottom_test`. It waits for Enter
between the two scans so you can turn the card over.

```powershell
cargo run --example scan_test -- [dpi] [letter|a4] [scanner-name-filter] [color|grayscale]
cargo run --example scan_test -- 300 letter escl
```

Set the environment variable `WIA_DEBUG=1` to print the scan area the driver was given.

### Project layout

```
src/                     front end (no build step)
  index.html, styles.css, main.js
src-tauri/
  tauri.conf.json        window, security and installer settings
  src/lib.rs             Tauri commands: scan, save, folders, open/reveal
  src/scanner/mod.rs     platform-neutral scanner API, image decoding
  src/scanner/wia.rs     WIA 1.0 implementation (device list, settings, transfer)
  src/compose.rs         paper sizes, scan area, page composition, previews
  src/export.rs          PDF, PNG and JPEG output
  examples/scan_test.rs  hardware smoke test
```

### Notes on the scanner code

* It uses the WIA **1.0** API (`IWiaDevMgr`) on purpose. It reaches both WIA 1.0 and
  WIA 2.0 drivers. The WIA 2.0 device manager doesn't list Windows' built-in eSCL
  driver, which is the only one that sees the M281's full glass.
* Each WIA call runs on its own short-lived thread in the COM multithreaded apartment.
* The eSCL driver shrinks the scan height when the scan origin moves, so the app writes
  the size again after setting the position.
* The WSD driver rejects some scan areas that don't start at the corner. In that case
  the app scans from the corner and crops. The app normally scans from the corner
  anyway, so this only matters if the scan area is changed.

"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

const PAPER = {
  letter: { label: "Letter", size: "8.5 × 11 in", w: 8.5, h: 11 },
  a4: { label: "A4", size: "210 × 297 mm", w: 210 / 25.4, h: 297 / 25.4 },
};
const SIDE = { top: "front", bottom: "back" };
/** Offered until the scanner reports its own list. */
const FALLBACK_DPI = [75, 150, 200, 300, 600];
const DPI_NOTES = { 75: "draft", 150: "fast", 300: "recommended", 600: "fine detail" };
const DEFAULTS = {
  scannerId: null,
  paper: "letter",
  dpi: 300,
  color: "color",
  format: "pdf",
  folder: null,
  autosave: false,
};

const settings = loadSettings();
const state = {
  scanners: [],
  caps: null,
  loadingScanners: false,
  halves: { top: null, bottom: null },
  busy: false,
  scanning: null,
  unsaved: false,
  saved: null,
};

const ui = {
  scanner: $("scanner"),
  refresh: $("refresh"),
  scannerNote: $("scanner-note"),
  paper: $("paper"),
  dpi: $("dpi"),
  color: $("color"),
  format: $("format"),
  folder: $("folder"),
  changeFolder: $("change-folder"),
  autosave: $("autosave"),
  scanTop: $("scan-top"),
  scanBottom: $("scan-bottom"),
  save: $("save"),
  saveAs: $("save-as"),
  progress: $("progress"),
  progressText: $("progress-text"),
  progressBar: $("progress-bar"),
  cancel: $("cancel"),
  saved: $("saved"),
  savedName: $("saved-name"),
  savedFolder: $("saved-folder"),
  openFile: $("open-file"),
  showFolder: $("show-folder"),
  error: $("error"),
  errorText: $("error-text"),
  errorClose: $("error-close"),
  pageLabel: $("page-label"),
  page: $("page"),
  swap: $("swap"),
  clear: $("clear"),
  glass: $("glass-diagram"),
  glassText: $("glass-text"),
  confirm: $("confirm"),
};

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

function loadSettings() {
  let stored = {};
  try {
    stored = JSON.parse(localStorage.getItem("settings") || "{}") || {};
  } catch {
    stored = {};
  }
  const s = { ...DEFAULTS, ...stored };
  if (!PAPER[s.paper]) s.paper = DEFAULTS.paper;
  if (!["color", "grayscale"].includes(s.color)) s.color = DEFAULTS.color;
  if (!["pdf", "png", "jpeg"].includes(s.format)) s.format = DEFAULTS.format;
  if (!Number.isFinite(s.dpi)) s.dpi = DEFAULTS.dpi;
  return s;
}

function persist() {
  localStorage.setItem("settings", JSON.stringify(settings));
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/** "top", "bottom" or "save": what Enter (and the highlighted button) does next. */
function nextStep() {
  if (!state.halves.top) return "top";
  if (!state.halves.bottom) return "bottom";
  return "save";
}

function hasScans() {
  return Boolean(state.halves.top || state.halves.bottom);
}

function render() {
  const busy = state.busy;
  const next = nextStep();
  const canScan = !busy && !state.loadingScanners && Boolean(ui.scanner.value);

  ui.scanner.disabled = busy || state.loadingScanners || state.scanners.length === 0;
  ui.refresh.disabled = busy || state.loadingScanners;
  for (const el of [ui.paper, ui.dpi, ui.color, ui.format, ui.changeFolder, ui.autosave]) el.disabled = busy;

  ui.scanTop.disabled = !canScan;
  ui.scanBottom.disabled = !canScan;
  ui.save.disabled = busy || !hasScans();
  ui.saveAs.disabled = busy || !hasScans();
  ui.swap.disabled = busy || !hasScans();
  ui.clear.disabled = busy || !hasScans();

  ui.scanTop.classList.toggle("next", next === "top");
  ui.scanBottom.classList.toggle("next", next === "bottom");
  ui.save.classList.toggle("next", next === "save" && state.unsaved);
  for (const [button, half] of [
    [ui.scanTop, "top"],
    [ui.scanBottom, "bottom"],
  ]) {
    const done = Boolean(state.halves[half]);
    button.classList.toggle("done", done);
    button.querySelector(".badge").textContent = done ? "✓" : half === "top" ? "1" : "2";
    button.querySelector("strong").textContent = `${done ? "Rescan" : "Scan"} ${SIDE[half]}`;
  }

  const paper = PAPER[settings.paper];
  ui.page.style.setProperty("--ratio", (paper.w / paper.h).toFixed(4));
  ui.pageLabel.textContent = `${paper.label} · ${paper.size}`;
  renderHalf("top");
  renderHalf("bottom");
  renderGlass();

  ui.folder.textContent = settings.folder || "";
  ui.folder.title = settings.folder || "";

  ui.saved.hidden = !state.saved;
  if (state.saved) {
    const parts = state.saved.split(/[\\/]/);
    ui.savedName.textContent = parts.pop();
    ui.savedFolder.textContent = parts.join("\\");
  }
}

function renderHalf(half) {
  const el = $(`half-${half}`);
  const scan = state.halves[half];
  const img = el.querySelector("img");
  if (scan) {
    if (img.getAttribute("src") !== scan.preview) img.src = scan.preview;
    img.hidden = false;
  } else {
    img.removeAttribute("src");
    img.hidden = true;
  }
  el.classList.toggle("filled", Boolean(scan));
  el.classList.toggle("next", !scan && nextStep() === half);
  el.classList.toggle("scanning", state.scanning === half);
  el.querySelector(".chip").textContent = scan
    ? `${capitalize(SIDE[half])} · ${scan.dpi} DPI`
    : "";
  for (const b of el.querySelectorAll(".actions button")) b.disabled = state.busy;
}

/** Draws the glass with the area both scans cover and the card in it. */
function renderGlass() {
  const caps = state.caps;
  const bedW = caps?.bedWidthIn > 0 ? caps.bedWidthIn : 8.5;
  const bedH = caps?.bedHeightIn > 0 ? caps.bedHeightIn : 11.69;
  const paper = PAPER[settings.paper];
  const zoneW = Math.min(paper.w, bedW);
  const zoneH = Math.min(paper.h / 2, bedH);
  const s = 16;
  const pad = 6;
  const next = state.scanning || nextStep();
  const active = next === "save" ? null : next;

  // Both sides go in the same spot: the half of the glass next to the corner mark.
  const card = active
    ? `<rect class="g-card" x="${pad + 0.35 * s}" y="${pad + 0.35 * s}" width="${3.375 * s}" height="${2.125 * s}" rx="4"/>`
    : "";
  const label = active ? capitalize(SIDE[active]) : "Scan area";
  const below = (zoneH + bedH) / 2;

  const width = bedW * s + pad * 2;
  const height = bedH * s + pad * 2;
  ui.glass.innerHTML = `
    <svg viewBox="0 0 ${width} ${height}" role="img" aria-label="Scanner glass">
      <rect class="g-bed" x="${pad}" y="${pad}" width="${bedW * s}" height="${bedH * s}" rx="2"/>
      <rect class="g-zone ${active ? "active" : "filled"}" x="${pad}" y="${pad}" width="${zoneW * s}" height="${zoneH * s}"/>
      ${card}
      <text class="g-label${active ? " active" : ""}" x="${pad + (zoneW * s) / 2}" y="${pad + (zoneH - 0.6) * s}">${label}</text>
      <text class="g-label g-muted" x="${pad + (bedW * s) / 2}" y="${pad + below * s}">Not scanned</text>
      <path class="g-mark" d="M${pad} ${pad} h14 l-14 14 z"/>
    </svg>`;

  ui.glassText.textContent =
    active === "top"
      ? "Place the front face down in the shaded half of the glass, next to the corner mark (◤)."
      : active === "bottom"
        ? "Turn the card over and place the back face down in the same spot, next to the corner mark (◤)."
        : "Both sides are scanned. Save the page, or rescan a side.";
}

function capitalize(text) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

function renderScannerNote() {
  const note = ui.scannerNote;
  note.classList.remove("warn");
  if (state.loadingScanners) {
    note.textContent = "Looking for scanners…";
    return;
  }
  if (state.scanners.length === 0) {
    note.textContent = "No scanner found. Make sure the printer is on and connected, then click refresh.";
    return;
  }
  const caps = state.caps;
  if (!caps) {
    note.textContent = "Checking the scanner…";
    return;
  }
  const paper = PAPER[settings.paper];
  const parts = [`Glass ${caps.bedWidthIn.toFixed(2)} × ${caps.bedHeightIn.toFixed(2)} in.`];
  const narrow = caps.bedWidthIn < paper.w - 0.02;
  const short = caps.bedHeightIn < paper.h - 0.02;
  if (narrow || short) {
    note.classList.add("warn");
    parts.push(
      `This driver can't scan the full ${paper.label} ${narrow ? "width" : "length"}, so that edge of the page stays white.`,
    );
    const selected = state.scanners.find((s) => s.id === ui.scanner.value);
    const escl = state.scanners.find((s) => /escl/i.test(s.name));
    if (escl && escl !== selected) parts.push(`Choose “${escl.name}” for the full glass.`);
  }
  note.textContent = parts.join(" ");
}

function renderDpiOptions(list) {
  const wanted = settings.dpi;
  ui.dpi.innerHTML = "";
  for (const dpi of list) {
    const option = document.createElement("option");
    option.value = String(dpi);
    option.textContent = DPI_NOTES[dpi] ? `${dpi} DPI (${DPI_NOTES[dpi]})` : `${dpi} DPI`;
    ui.dpi.append(option);
  }
  // Keep the saved choice if this scanner has it, otherwise the nearest resolution.
  const nearest = list.reduce((best, d) => (Math.abs(d - wanted) < Math.abs(best - wanted) ? d : best), list[0]);
  ui.dpi.value = String(nearest);
}

function renderColorOptions() {
  const modes = state.caps?.colorModes;
  for (const option of ui.color.options) {
    option.disabled = Array.isArray(modes) && modes.length > 0 && !modes.includes(option.value);
  }
  if (ui.color.selectedOptions[0]?.disabled) {
    ui.color.value = [...ui.color.options].find((o) => !o.disabled)?.value ?? "color";
  }
}

// ---------------------------------------------------------------------------
// Progress and messages
// ---------------------------------------------------------------------------

function showProgress(text, percent) {
  ui.progress.hidden = false;
  ui.progressText.textContent = text;
  const bar = ui.progressBar.parentElement;
  const known = typeof percent === "number" && percent > 0;
  bar.classList.toggle("indeterminate", !known);
  ui.progressBar.style.width = known ? `${percent}%` : "";
  for (const el of document.querySelectorAll(".half.scanning .overlay-text")) el.textContent = text;
}

function hideProgress() {
  ui.progress.hidden = true;
  ui.cancel.disabled = false;
}

function showError(error) {
  ui.errorText.textContent = String(error?.message ?? error);
  ui.error.hidden = false;
  ui.error.scrollIntoView({ block: "nearest", behavior: "smooth" });
}

function hideError() {
  ui.error.hidden = true;
}

function isCancelled(error) {
  return /cancel/i.test(String(error?.message ?? error));
}

function confirmDialog(title, text, okLabel) {
  return new Promise((resolve) => {
    $("confirm-title").textContent = title;
    $("confirm-text").textContent = text;
    $("confirm-ok").textContent = okLabel;
    ui.confirm.returnValue = "";
    ui.confirm.addEventListener("close", () => resolve(ui.confirm.returnValue === "ok"), { once: true });
    ui.confirm.showModal();
    $("confirm-ok").focus();
  });
}

// ---------------------------------------------------------------------------
// Scanner
// ---------------------------------------------------------------------------

async function loadScanners() {
  state.loadingScanners = true;
  state.caps = null;
  ui.scanner.innerHTML = "<option value=''>Looking for scanners…</option>";
  renderScannerNote();
  render();

  let scanners = [];
  try {
    scanners = await invoke("list_scanners");
  } catch (error) {
    showError(error);
  }
  state.scanners = scanners;
  state.loadingScanners = false;

  ui.scanner.innerHTML = "";
  if (scanners.length === 0) {
    ui.scanner.innerHTML = "<option value=''>No scanner found</option>";
    renderDpiOptions(FALLBACK_DPI);
    renderScannerNote();
    render();
    return;
  }
  for (const scanner of scanners) {
    const option = document.createElement("option");
    option.value = scanner.id;
    option.textContent = scanner.name;
    ui.scanner.append(option);
  }
  // The backend lists the most capable driver first.
  const remembered = scanners.find((s) => s.id === settings.scannerId);
  ui.scanner.value = (remembered ?? scanners[0]).id;
  render();
  await loadCapabilities();
}

async function loadCapabilities() {
  const id = ui.scanner.value;
  if (!id) return;
  state.caps = null;
  renderScannerNote();
  render();

  let caps = null;
  try {
    caps = await invoke("scanner_capabilities", { deviceId: id });
  } catch (error) {
    if (ui.scanner.value === id) showError(error);
  }
  if (ui.scanner.value !== id) return; // another scanner was picked meanwhile
  state.caps = caps;
  renderDpiOptions(caps?.resolutions?.length ? caps.resolutions : FALLBACK_DPI);
  renderColorOptions();
  renderScannerNote();
  render();
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

async function scan(half) {
  if (state.busy) return;
  const deviceId = ui.scanner.value;
  if (!deviceId) {
    showError("No scanner selected.");
    return;
  }
  hideError();
  state.busy = true;
  state.scanning = half;
  state.saved = null;
  render();
  showProgress("Connecting to the scanner…", null);

  let scanned = false;
  try {
    const result = await invoke("scan_half", {
      deviceId,
      half,
      paper: settings.paper,
      dpi: Number(ui.dpi.value),
      color: ui.color.value,
    });
    state.halves[half] = result;
    state.unsaved = true;
    scanned = true;
  } catch (error) {
    if (!isCancelled(error)) showError(error);
  } finally {
    state.busy = false;
    state.scanning = null;
    hideProgress();
    render();
  }

  if (!scanned) return;
  if (nextStep() === "save" && settings.autosave) {
    await save(false);
  }
  focusNext();
}

function focusNext() {
  const next = nextStep();
  const target = next === "top" ? ui.scanTop : next === "bottom" ? ui.scanBottom : ui.save;
  if (!target.disabled) target.focus();
}

async function cancelScan() {
  if (!state.scanning) return;
  ui.cancel.disabled = true;
  showProgress("Cancelling… (waiting for the scanner to finish its pass)", null);
  try {
    await invoke("cancel_scan");
  } catch (error) {
    showError(error);
  }
}

async function save(askForName) {
  if (state.busy || !hasScans()) return;
  hideError();
  if (!settings.folder) settings.folder = await invoke("default_folder");
  state.busy = true;
  render();
  try {
    const args = { folder: settings.folder, paper: settings.paper, format: settings.format };
    const result = await invoke(askForName ? "save_document_as" : "save_document", args);
    if (result) {
      state.saved = result.path;
      state.unsaved = false;
    }
  } catch (error) {
    showError(error);
  } finally {
    state.busy = false;
    render();
  }
  if (state.saved && !ui.openFile.disabled) {
    ui.saved.scrollIntoView({ block: "nearest", behavior: "smooth" });
    ui.openFile.focus();
  }
}

async function removeHalf(half) {
  if (state.busy) return;
  await invoke("clear_half", { half });
  state.halves[half] = null;
  state.unsaved = hasScans();
  render();
}

async function swapHalves() {
  if (state.busy || !hasScans()) return;
  await invoke("swap_halves");
  const { top, bottom } = state.halves;
  state.halves = { top: bottom && { ...bottom, half: "top" }, bottom: top && { ...top, half: "bottom" } };
  state.unsaved = true;
  render();
}

async function clearAll() {
  await invoke("clear_all");
  state.halves = { top: null, bottom: null };
  state.unsaved = false;
  state.saved = null;
  hideError();
  render();
}

async function newDocument() {
  if (state.busy || !hasScans()) return;
  if (state.unsaved) {
    const ok = await confirmDialog(
      "Start a new document?",
      "The current scans haven't been saved. They will be discarded.",
      "Discard scans",
    );
    if (!ok) return;
  }
  await clearAll();
  ui.scanTop.focus();
}

function runNextStep() {
  if (state.busy) return;
  const next = nextStep();
  if (next === "save") {
    if (state.unsaved) save(false);
  } else if (!ui.scanTop.disabled) {
    scan(next);
  }
}

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

function wire() {
  ui.scanner.addEventListener("change", () => {
    settings.scannerId = ui.scanner.value;
    persist();
    hideError();
    loadCapabilities();
  });
  ui.refresh.addEventListener("click", () => {
    hideError();
    loadScanners();
  });

  ui.paper.addEventListener("change", async () => {
    const value = ui.paper.value;
    if (hasScans()) {
      const ok = await confirmDialog(
        `Switch to ${PAPER[value].label}?`,
        `The scanned halves are laid out for ${PAPER[settings.paper].label}. Changing the paper size clears them, so you'll need to scan both sides again.`,
        "Clear and switch",
      );
      if (!ok) {
        ui.paper.value = settings.paper;
        return;
      }
      await clearAll();
    }
    settings.paper = value;
    persist();
    renderScannerNote();
    render();
  });

  ui.dpi.addEventListener("change", () => {
    settings.dpi = Number(ui.dpi.value);
    persist();
  });
  ui.color.addEventListener("change", () => {
    settings.color = ui.color.value;
    persist();
  });
  ui.format.addEventListener("change", () => {
    settings.format = ui.format.value;
    persist();
  });
  ui.autosave.addEventListener("change", () => {
    settings.autosave = ui.autosave.checked;
    persist();
  });

  ui.changeFolder.addEventListener("click", async () => {
    try {
      const folder = await invoke("choose_folder", { current: settings.folder || "" });
      if (folder) {
        settings.folder = folder;
        persist();
        render();
      }
    } catch (error) {
      showError(error);
    }
  });

  ui.scanTop.addEventListener("click", () => scan("top"));
  ui.scanBottom.addEventListener("click", () => scan("bottom"));
  ui.save.addEventListener("click", () => save(false));
  ui.saveAs.addEventListener("click", () => save(true));
  ui.cancel.addEventListener("click", cancelScan);
  ui.swap.addEventListener("click", () => swapHalves().catch(showError));
  ui.clear.addEventListener("click", () => newDocument().catch(showError));
  ui.errorClose.addEventListener("click", hideError);

  ui.openFile.addEventListener("click", () => {
    if (state.saved) invoke("open_file", { path: state.saved }).catch(showError);
  });
  ui.showFolder.addEventListener("click", () => {
    if (state.saved) invoke("show_in_folder", { path: state.saved }).catch(showError);
  });

  for (const half of ["top", "bottom"]) {
    const el = $(`half-${half}`);
    el.querySelector(".rescan").addEventListener("click", () => scan(half));
    el.querySelector(".remove").addEventListener("click", () => removeHalf(half).catch(showError));
  }

  document.addEventListener("keydown", (event) => {
    if (ui.confirm.open) return;
    if (event.key === "Escape" && state.scanning) {
      event.preventDefault();
      cancelScan();
    } else if (event.key === "Enter" && !event.repeat) {
      // Let focused controls handle Enter themselves.
      if (event.target.closest?.("button, select, input, a, textarea")) return;
      event.preventDefault();
      runNextStep();
    }
  });

  listen("scan-progress", ({ payload }) => {
    if (!state.scanning || ui.cancel.disabled) return;
    const side = SIDE[payload.half] ?? "page";
    if (payload.stage === "connecting") showProgress("Connecting to the scanner…", null);
    else if (payload.stage === "scanning") {
      const pct = payload.percent > 0 ? ` ${payload.percent}%` : "";
      showProgress(`Scanning the ${side}…${pct}`, payload.percent);
    } else if (payload.stage === "processing") showProgress("Processing…", 100);
  });

  window.addEventListener("beforeunload", persist);
}

async function init() {
  ui.paper.value = settings.paper;
  ui.color.value = settings.color;
  ui.format.value = settings.format;
  ui.autosave.checked = settings.autosave;
  renderDpiOptions(FALLBACK_DPI);
  wire();
  render();

  if (!settings.folder) {
    try {
      settings.folder = await invoke("default_folder");
      persist();
    } catch (error) {
      showError(error);
    }
  }
  render();
  await loadScanners();
}

init();

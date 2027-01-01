<div align="center">

<img src="resources/AppIcon.png" alt="Macstats Icon" width="96" height="96" />

# Macstats

**Ultra-lightweight native macOS menu bar hardware monitor, written in 100% pure Rust.**

Monitor your Apple Silicon MacBook's **CPU**, **GPU**, **RAM**, **Disk**, and **Battery** with zero `sudo`, zero Electron bloat, and a clean Control Center-inspired interface.

<p>
  <a href="https://github.com/Rwr15/Macstats/releases/tag/v0.1.0-beta.1"><img src="https://img.shields.io/badge/release-v0.1.0--beta.1-38BDF8?style=flat-square" alt="Pre-release" /></a>
  <img src="https://img.shields.io/badge/rust-100%25%20pure-F97316?style=flat-square&logo=rust&logoColor=white" alt="100% Pure Rust" />
  <img src="https://img.shields.io/badge/macOS-14%2B%20Apple%20Silicon-111827?style=flat-square&logo=apple&logoColor=white" alt="macOS 14+ Apple Silicon" />
  <img src="https://img.shields.io/badge/memory-13%20MB%20footprint-34D399?style=flat-square" alt="13 MB footprint" />
  <img src="https://img.shields.io/badge/binary-1.1%20MB-6366F1?style=flat-square" alt="1.1 MB binary" />
  <img src="https://img.shields.io/badge/idle%20CPU-0.0%25-10B981?style=flat-square" alt="0.0% idle CPU" />
</p>

</div>

---

## Why Macstats?

- **100% Pure Rust + Native AppKit** — Single `NSStatusItem` container with CoreGraphics 2× Retina rendering and transient `NSPopover` vibrancy (`objc2`). No Electron, no `WKWebView`, no background helper daemons.
- **No `sudo` Required** — Reads user-space macOS telemetry directly via Mach, `sysctl`, `IOKit`, `IOReport`, `IOHID`, `libproc`, and calibrated `system_profiler` power health.
- **Modern & Minimal UI** — Clean menu bar segments without borders or digit-jitter, translucent rounded cards, large tabular hero metrics, smooth area charts, and a lazy System Settings-style Preferences window (`NSSwitch`).
- **Built for Apple Silicon** — Verified on Apple M3 (`arm64`, macOS 27.3.1) with graceful `N/A` fallbacks for unavailable optional sensors.
- **Two-Way Customization** — Edit visually inside Settings or directly in `~/.config/macstats/config.toml` with live auto-reload and safe invalid-TOML retention.

## Modules

| Module | Menu Bar | Popover Details |
| :--- | :--- | :--- |
| **CPU** | Total `%` (+ optional temp / W) | User / Sys / Idle breakdown, **P-Cores vs E-Cores**, DVFS frequency, die temperature, 60-sample chart, Top 5 user processes |
| **GPU** | Utilization `%` (+ optional temp / W) | AGX utilization, frequency (MHz), live power (W), 60-sample chart |
| **RAM** | `%` or `GB` used | App / Wired / Compressed / Cached / Swap, macOS Memory Pressure, Top 5 user processes with **1-click `✕` kill action** (`SIGTERM` / `SIGKILL` confirmation) |
| **Disk** | `%`, `Free GB`, or `R/W` speed | Root APFS volume capacity (available space aligned with macOS), real-time Read/Write MB/s, dual-line chart with legend |
| **Battery** | `%` + charging indicator | **Calibrated Battery Health `%`** (matches macOS System Settings), cycle count, time remaining, voltage/amperage/wattage |

> **Privacy & Safety:** Top 5 Processes lists only processes owned by your UID via pure `libproc` (no `/bin/ps` subprocess). The RAM killer strictly blocks system PIDs (`<= 1`), Macstats itself, and processes owned by other users.

## Performance

Measured on **Apple M3 (`Mac15,12`, macOS 27.3.1)** with all 5 modules active, 2s idle refresh, and popover closed:

| Metric | Result |
| :--- | :--- |
| Release binary size (`arm64`, stripped) | **`1.1 MB`** |
| Physical memory (`footprint`) | **`13 MB`** (`14 MB` peak) |
| Idle CPU | **`0.0%`** |
| Automated unit tests | **`53 passed, 0 failed`** |

## Install & Run

### Option A — Download Pre-Release

1. Download **`Macstats-v0.1.0-beta.1-arm64.zip`** from [**Releases**](https://github.com/Rwr15/Macstats/releases/tag/v0.1.0-beta.1).
2. Unzip and move **`Macstats.app`** into `/Applications`.
3. Because this pre-release is ad-hoc signed (not Apple-notarized), clear the Gatekeeper quarantine flag once before launching:
   ```bash
   xattr -cr /Applications/Macstats.app
   open /Applications/Macstats.app
   ```

### Option B — Build from Source

Requires **Rust** (`cargo`) and **Apple Command Line Tools** (`xcode-select --install`) — no full Xcode IDE needed.

```bash
git clone https://github.com/Rwr15/Macstats.git
cd Macstats
./scripts/bundle-app.sh
open target/release/Macstats.app
```

Macstats runs as a menu bar agent (`LSUIElement = true`) with no Dock icon. Left-click any module segment to open its tab, or right-click for **Settings**, **Buka config.toml**, **Muat Ulang Config**, and **Quit Macstats**.

## Customization (`config.toml`)

Settings sync automatically with **`~/.config/macstats/config.toml`** (created on first launch, written atomically, and live-reloaded on manual edits). Broken TOML never crashes the app — Macstats keeps the last valid config and displays an inline warning banner with the exact parse error.

```toml
module_order = ["cpu", "gpu", "ram", "disk", "battery"]

[general]
refresh_interval_secs = 2
popover_refresh_secs = 1
launch_at_login = false
color_mode = "monochrome" # or "threshold"

[modules.cpu]
enabled = true
widget_style = "label"    # "label" | "minibar" | "sparkline" | "combined"
warning_threshold = 70.0
critical_threshold = 90.0
show_temp_in_popover = true
show_power_in_popover = true
show_extra_in_menu_bar = false
```

## Architecture

```text
src/
├── model/        # Core structs, fixed-capacity RingBuffer<T, 60>, threshold logic
├── config/       # TOML schema, validation, atomic save, live file watcher
├── collectors/   # Mach, sysctl, IOKit, IOReport, IOHID, libproc, system_profiler
├── runtime/      # Next-due background scheduler (dispatch2) & LaunchAgent plist
└── ui/           # Unified NSStatusItem, Retina renderer, NSPopover, lazy Settings
```

## Apple Silicon Notes

- On Apple M3 without `sudo`, macOS reports `0` for `IOReport` `CPU Energy` channels, so CPU wattage gracefully displays `N/A` while GPU wattage, DVFS frequencies, and CPU die temperature work out of the box.
- Private Apple APIs (`IOReport`, `IOHID`) are loaded defensively — if a future macOS update changes a key, affected metrics fall back to `N/A` without crashing.
- Battery Health reads Apple's calibrated `sppower_battery_health_maximum_capacity` via `system_profiler SPPowerDataType -json` (cached 10 min on the background thread) to match System Settings.

## Running Tests

```bash
MACOSX_DEPLOYMENT_TARGET=14.0 cargo test
```

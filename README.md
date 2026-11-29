# PMex

**PMex** is a Windows x64 compatibility layer and DirectX 12 translation runtime written in Rust for running Xbox Series X|S titles on PC. It combines SSRTGI lighting, Foxhound visual enhancements, NVIDIA DLSS / AMD FSR 3 Frame Generation, native PC Mouse & WASD controls, Turkish localization, a Windows GUI Launcher, and extensive CPU/GPU submission-pipeline optimizations.

> **Asset Policy:** This repository contains **source code only**. No game files, copyrighted assets, compiled binaries, or proprietary NVIDIA/AMD SDK DLLs are included. Users must supply their own legally obtained title files and fetch Streamline / FidelityFX libraries directly from NVIDIA / AMD using the included scripts.

---

## Key Features

- **Visuals & Lighting**
  - **PMex SSRTGI** (`VICTORY_RTGI=1`): 6-direction GTAO + ray-marched indirect global illumination with configurable ambient balance (`VICTORY_AMBIENT`).
  - **Foxhound Visual Pipeline**: Enhanced color/texture fidelity (`VICTORY_THIN_BAKE=2`) with memory protection.
  - **Console Profiles**: Series X (`1440p Native`, `1080p → 1440p`, `4K`) and Series S (`1080p` low-VRAM profile).
- **Upscaling & Frame Generation**
  - **NVIDIA DLSS Super Resolution**: `Quality`, `Balanced`, `Performance`, and `DLAA`.
  - **NVIDIA DLSS Frame Generation** (RTX 40: `2x`; RTX 50: up to `6x`) and **AMD FSR 3 Frame Generation** (up to `2x` on RTX 20/30 and non-NVIDIA GPUs).
  - Live in-game **F1** settings overlay synced with `%LOCALAPPDATA%\PMex\victory-settings.txt`.
- **Controls & Localization**
  - **Native PC Mouse Look + WASD** (`VICTORY_MOUSE_LOOK=1`, configurable sensitivity).
  - **Turkish Localization** (`VICTORY_TURKISH=1`, `crates/victory-hle/src/modules/turkish.rs`).
  - **Multi-Profile Saves**: Switchable independent save profiles from the launcher.
- **PMex Launcher GUI & CLI**
  - Windows Forms launcher (`launcher/PMexLauncher.cs`) for configuring console profile, resolution, DLSS, Frame Generation, RTGI, VRAM limit, Turkish localization, save profiles, and desktop shortcuts.
  - PowerShell CLI launcher (`run-pmex.ps1`) for scripted runs and shader pre-warming.
- **CPU / GPU Performance Optimizations**
  - Release profile built with Thin LTO (`Cargo.toml`) and `-C target-cpu=native` (`.cargo/config.toml`).
  - Single-pass `GetWriteWatch` (`watch::ask_once`) and lock-free `JournalRead` reuse across `Batch::refresh_front` and `Shadow::update_try_in`.
  - Batched descriptor/constant buffer slot allocation (`HostHeap::constant_at_batch`) and `O(log N)` prefix-max `WriterIndex` in `card_steps`.
  - Off-thread command allocator/list pre-resetting, dynamic parallel refresh chunking, offloaded `sweep`/`bury` threads, and bounded texture pass budgeting (`VICTORY_TEXSPK_PASS_MS=5`).
  - Persistent shader & PSO pre-warming (`VICTORY_PIPELINE_BOOK=1`, `PMex.exe warm`).

---

## Frame Generation Compatibility

| GPU | Frame Generation | Notes |
| --- | --- | --- |
| **GeForce RTX 40 / RTX 50** | **DLSS Frame Generation** | `2x` on RTX 40; up to `6x` on RTX 50 |
| **GeForce RTX 20 / RTX 30** | **AMD FSR 3 Frame Generation** | Up to `2x`; DLSS Super Resolution still supported |
| **Other GPUs (no DLSS)** | **AMD FSR 3 Frame Generation** | Up to `2x` (Series S profile recommended) |

---

## Performance & Benchmarks

Measured on **AMD Ryzen 9 7900X + NVIDIA GeForce RTX 4070 SUPER (12 GB)** (Windows 11 x64) with **PMex SSRTGI (`VICTORY_RTGI=1`)**, **Foxhound (`VICTORY_THIN_BAKE=2`)**, and **Turkish Localization** enabled:

### Live Gameplay Telemetry

| Profile & Settings | Typical Gameplay (`p50`) | Light / Medium Scenes | Heavy Scenes (`8k–11.5k` draws) | Notes |
| --- | --- | --- | --- | --- |
| **Series S (`1080p`, DLSS Quality, DLSS FG 2x)** | **~54 FPS** (`26.9` base) | **58–63 FPS** (`29–31.7` base) | **32–40 FPS** (`16–20` base) | 5-min continuous run: `0` memory leaks, `0` VRAM out-of-room warnings, `53°C` GPU (`~90 W`) |
| **Series X (`1440p Native`, DLSS Balanced, FG Off)** | **24–28.6 FPS** native | **28–30 FPS** native | **19–23 FPS** native | `submitting thread` `p50 = 32.7 ms` (min `24.8 ms`); **~45–55+ FPS** with DLSS FG 2x |

### Key Optimization Gains (CPU / GPU Submission Pipeline)

| Subsystem | Before | After | Optimization |
| --- | --- | --- | --- |
| Texture pass spikes (`texspk`) | ~`21.5 ms` | **`1.0–4.5 ms`** | Bounded pass budget (`VICTORY_TEXSPK_PASS_MS=5`) & non-blocking pass guard |
| Card-step planning (`plan`) | `4.2–8.2 ms` | **`1.9–2.4 ms`** | `O(log N)` prefix-max `WriterIndex` & batched constant slots (`HostHeap::constant_at_batch`) |
| `card_steps` sync refusals | Frequent stalls | **`0.00 / frame`** | Expanded scratch capacity (`8 MiB` / `32k`) & off-thread pre-reset |
| Write-watch queries (`ww`) | `4.5 ms` | **`3.2–3.7 ms`** | Single-pass `watch::ask_once` & lock-free `JournalRead` reuse |
| Command-list preludes (`prel`) | `3.7–11.5 ms` | **`2.2–2.5 ms` (`p50`)** | Off-thread command allocator + list pre-reset |

---

## Building from Source (Windows)

### Prerequisites
- Windows 10 or Windows 11 (64-bit)
- Rust toolchain (pinned in `rust-toolchain.toml`)
- Visual Studio Build Tools (MSVC x64)

### 1. Build the Runtime
```powershell
cargo build --release -p victory
```
Copy `target\release\victory.exe` to `bin\PMex.exe` (and `bin\victory.exe` if using helper scripts).

### 2. Optional: Build the GUI Launcher
Using the built-in Windows .NET C# compiler (`csc.exe`):
```powershell
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" `
  /target:winexe /optimize+ /out:bin\PMexLauncher.exe `
  /r:System.Windows.Forms.dll /r:System.Drawing.dll `
  launcher\PMexLauncher.cs
```

### 3. Fetch Upscaling / Frame Generation SDKs
NVIDIA and AMD libraries are not bundled in this repository. Download them directly from their official releases using the included scripts:
- **NVIDIA DLSS / Streamline:** run `Get-NVIDIA-DLSS.cmd`
- **AMD FidelityFX FSR 3:** run `Get-AMD-FSR.cmd`

---

## Running PMex

Place your legally obtained title files in `..\game\` relative to the `PMex` directory (or configure paths in `victory.toml` based on `victory.example.toml`).

- **GUI Launcher:** Run `bin\PMexLauncher.exe` to pick console profile, resolution, DLSS, Frame Generation, RTGI, and save profile, then click **OYUNU BAŞLAT**.
- **PowerShell CLI:**
  ```powershell
  .\run-pmex.ps1 -Dlss Quality -Res 1440 -Rtgi High
  # Series S profile (low VRAM):
  .\run-pmex.ps1 -SeriesS -Dlss Quality
  # Without Frame Generation:
  .\run-pmex.ps1 -NoFrameGen
  ```
- **In-Game Settings:** Press **`F1`** during gameplay to open the PMex settings overlay.
- **Logs & Cache:** Runtime logs, shader caches, and settings are isolated under `%LOCALAPPDATA%\PMex\`.

---

## Credits & License

PMex is built on open-source work from the **VIctory**, **VIctory-NVIDIA**, **foxhound**, and **victory-memory-stack** projects, with runtime integration for NVIDIA Streamline (DLSS / DLSS-G) and AMD FidelityFX (FSR 3).

Licensed under the **GNU General Public License v3.0** — see [LICENSE](LICENSE) for details.

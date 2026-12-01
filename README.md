# PMex

**PMex** is a Windows x64 compatibility layer and DirectX 12 translation runtime written in Rust for running Xbox Series X|S titles on PC. It combines SSRTGI lighting, Foxhound visual enhancements, NVIDIA DLSS / AMD FSR 3 Frame Generation, native PC Mouse & WASD controls, optional Turkish localization, a portable bilingual (TR/EN) GUI Launcher, and extensive CPU/GPU/memory optimizations.

> **Asset Policy:** This repository contains **source code only**. No game files, copyrighted assets, compiled binaries, or proprietary NVIDIA/AMD SDK DLLs are included. Users must supply their own legally obtained title files and fetch Streamline / FidelityFX libraries directly from NVIDIA / AMD using the launcher or included scripts.

---

## Quick Start (Prebuilt GitHub Release)

1. Download **`PMex-Windows-x64-*.zip`** from the [Releases](../../releases) page and extract it to any folder (e.g. `D:\PMex\`).
2. Run **`PMexLauncher.exe`**.
3. Switch between **TR / EN** at the top-right if desired, then click **`Browse...`** to select your `game_scarlett_master.exe` (also auto-detected if placed in `.\game\` or `..\game\`).
4. Click **`Get DLSS`** (NVIDIA RTX) and/or **`Get FSR 3`** (RTX 20/30 or non-NVIDIA GPUs) right inside the launcher to fetch official upscaling/frame-generation DLLs (~70 MB / ~30 MB).
5. *(Optional)* Click **`Preload Shaders`** (`Shader/PSO Hazırla`) before your first run to pre-translate shaders and warm cached pipelines (supports stopping and resuming).
6. Pick your resolution & console profile on the **General** tab and click **`LAUNCH GAME`**.

### Recommended Profiles by GPU VRAM

| GPU VRAM | Recommended Profile | Notes |
| --- | --- | --- |
| **8 GB VRAM** | **Series S (1080p)** | Lowest VRAM usage, smooth 50–60+ FPS with 2x Frame Gen |
| **10–12 GB VRAM** | **Series X (1080p → 1440p)** + DLSS Balanced/Quality | Crisp Series X visuals & shadows while leaving ~1–1.5 GB VRAM headroom |
| **12+ / 16 GB+ VRAM** | **Series X (Native 1440p or 4K)** | Full native Series X detail; enable Fullscreen for stable DLSS Frame Gen |

---

## Key Features

- **Portable Bilingual GUI Launcher (`launcher/PMexLauncher.cs`)**
  - Clean 2-tab (**General** & **Advanced / Memory**) DPI-aware Windows Forms UI in **Turkish & English**.
  - Built-in **`Browse...`** game executable picker + smart auto-detection (`launcher-ui.ini`, `victory.toml`, `.\game\`, `..\game\`).
  - Live setup status bar (`PMex.exe`, `DLSS`, `FSR 3`, `TR Pack`) with 1-click SDK installers (`PMex.exe get-dlss` / `get-fsr`).
  - **Automatic CPU thread scaling** from your logical core count (`auto` / `low` / `medium` / `high`) so mid-range and 6–8 core CPUs are not oversubscribed.
- **Visuals, Lighting & Frame Generation**
  - **PMex SSRTGI** (`VICTORY_RTGI=1`): 6-direction (or 12-dir Ultra) GTAO + ray-marched indirect global illumination with configurable ambient balance (`VICTORY_AMBIENT`). Toggleable live in-game via **`F1`**.
  - **Foxhound Visual Pipeline**: Enhanced color/texture fidelity (`VICTORY_THIN_BAKE=2`) and on-demand mip streaming (`VICTORY_LEVELS_ON_DEMAND=1`).
  - **NVIDIA DLSS Super Resolution & Frame Generation** (RTX 40: `2x`; RTX 50: up to `6x`) + **AMD FSR 3 Frame Generation** (`2x`).
- **Controls, Localization & Saves**
  - **Native PC Mouse Look + WASD** (`VICTORY_MOUSE_LOOK=1`).
  - **Live Turkish Localization** (`VICTORY_TURKISH=1`, `crates/victory-hle/src/modules/turkish.rs`) when `overrides.pack` is present under `%LOCALAPPDATA%\victory\turkish-pack\` or alongside the launcher.
  - **Multi-Profile Saves** with automatic pre-launch backups (`%USERPROFILE%\pmex-save-backups`).
- **CPU, GPU & Host RAM Optimizations**
  - Portable **`x86-64-v3`** (AVX2) release target in `.cargo/config.toml` so prebuilt binaries run across Intel Haswell+ and AMD Ryzen CPUs without illegal-instruction crashes.
  - Fused `send::take` copy/scatter pipeline with reused `WRITE_BACK` staging and 8 MiB bucketed growth (cut Series X `send::take` CPU cost from `34.25 ms` to `2.8–3.9 ms/frame`).
  - Physical-RAM-aware `residency` cascade (`avail_phys`-triggered `Yellow`/`Orange` tiers, bounded `pc_room` shared L0 cap, and untrimmed snapshot/scratch pool reclamation).
  - Single-pass `GetWriteWatch` (`watch::ask_once`), lock-free `JournalRead` reuse, off-thread command pre-resetting, and dynamic render-target VRAM reservation.

---

## Performance & Benchmarks

Measured on **AMD Ryzen 9 7900X + NVIDIA GeForce RTX 4070 SUPER (12 GB)** (Windows 11 x64) with **PMex SSRTGI (`VICTORY_RTGI=1`)**, **Foxhound (`VICTORY_THIN_BAKE=2`)**, and **Turkish Localization** enabled:

| Profile & Settings | Typical Gameplay (`p50`) | Notes |
| --- | --- | --- |
| **Series S (`1080p`, DLSS Quality, DLSS FG 2x)** | **~54 FPS** (`58–63 FPS` light scenes) | Lowest VRAM pressure, ideal for 8 GB GPUs |
| **Series X (`1080p → 1440p`, DLSS Balanced, DLSS FG 2x)** | **~44–49 FPS** (`21–24.6` base; `57–68 FPS` light) | `send::take` reduced from `34.25 ms` to `2.8–3.9 ms/frame`; `Orange` VRAM (`~89%`) |

---

## Building from Source (Windows)

### Prerequisites
- Windows 10 or Windows 11 (64-bit)
- Rust toolchain (pinned in `rust-toolchain.toml`)
- Visual Studio Build Tools (MSVC x64)

### 1. Build Portable Release & Archive (Recommended)
```powershell
.\scripts\package-release.ps1 -Version v1.0.0
```
This builds `victory.exe` with `-C target-cpu=x86-64-v3`, compiles `launcher\PMexLauncher.cs` with Windows `.NET csc.exe`, packages a clean `dist\PMex-Windows-x64-v1.0.0.zip`, and updates `bin\`.

### 2. Manual Build (Advanced)
```powershell
cargo build --release --locked -p victory
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" `
  /target:winexe /optimize+ /out:bin\PMexLauncher.exe `
  /r:System.Windows.Forms.dll /r:System.Drawing.dll `
  launcher\PMexLauncher.cs
```
*(Optional for local-only builds on your own machine: `$env:RUSTFLAGS = "-C target-cpu=native"`.)*

### 3. CLI Usage (`run-pmex.ps1`)
```powershell
.\run-pmex.ps1 -Dlss Quality -Res 1080to1440 -Rtgi High
# Or specify game path explicitly:
.\run-pmex.ps1 -GameDir "D:\Games\MyTitle" -SeriesS -Dlss Quality
```

---

## Troubleshooting

- **`game_scarlett_master.exe` not found:** Click **`Browse...`** in `PMexLauncher.exe` and point directly to `game_scarlett_master.exe` (saved in `%LOCALAPPDATA%\PMex\launcher-ui.ini`).
- **DLSS / Frame Generation unavailable:** Click **`Get DLSS`** / **`Get FSR 3`** in the launcher (or run `Get-NVIDIA-DLSS.cmd` / `Get-AMD-FSR.cmd`), and make sure **Display Mode** is set to **Fullscreen**.
- **Low VRAM / crashes on 8 GB GPUs:** Switch **Resolution & Console Profile** to **Series S (1080p)** on the General tab and leave **Texture Streaming** on **On-Demand**.
- **Logs & Settings Location:** Runtime logs, shader caches, and `%LOCALAPPDATA%\PMex\victory-settings.txt` live under `%LOCALAPPDATA%\PMex\`.

---

## Credits & License

PMex is built on open-source work from the **VIctory**, **VIctory-NVIDIA**, **foxhound**, and **victory-memory-stack** projects, with runtime integration for NVIDIA Streamline (DLSS / DLSS-G) and AMD FidelityFX (FSR 3).

Licensed under the **GNU General Public License v3.0** — see [LICENSE](LICENSE) for details.

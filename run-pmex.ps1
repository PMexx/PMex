param(
    [ValidateSet('Quality', 'Balanced', 'Performance', 'DLAA', 'Off')]
    [string]$Dlss = 'Quality',
    [switch]$NoFrameGen,
    [switch]$SeriesS,
    [ValidateSet('1440', '1080to1440', '4k')]
    [string]$Res = '1440',
    [int]$Fps = 60,
    [ValidateSet('Off', 'High', 'Ultra')]
    [string]$Rtgi = 'High',
    [string]$GameDir = '',
    [switch]$Windowed,
    [switch]$IsolatedSave,
    [switch]$Preload,
    [switch]$NoBackup,
    [switch]$ResetSettings,
    [switch]$Check
)

$ErrorActionPreference = 'Continue'

$pmexRepo = $PSScriptRoot
$root = Split-Path -Parent $pmexRepo
$configToml = Join-Path $pmexRepo 'victory.toml'
$pmexHome = Join-Path $env:LOCALAPPDATA 'PMex'

function Resolve-PMexGameDir {
    if ($GameDir -and (Test-Path -LiteralPath (Join-Path $GameDir 'game_scarlett_master.exe'))) {
        return $GameDir
    }
    if (Test-Path -LiteralPath $configToml) {
        foreach ($raw in (Get-Content -LiteralPath $configToml -ErrorAction SilentlyContinue)) {
            $line = $raw.Trim()
            if ($line.StartsWith('#')) { continue }
            if ($line -match "^game_dir\s*=\s*['""]([^'""]+)['""]") {
                $cand = $Matches[1].Trim()
                if (Test-Path -LiteralPath (Join-Path $cand 'game_scarlett_master.exe')) {
                    return $cand
                }
            }
        }
    }
    foreach ($dir in @((Join-Path $pmexRepo 'game'), $(if ($root) { Join-Path $root 'game' }))) {
        if ($dir -and (Test-Path -LiteralPath (Join-Path $dir 'game_scarlett_master.exe'))) {
            return $dir
        }
    }
    if ($GameDir) { return $GameDir }
    if ($root) { return (Join-Path $root 'game') }
    return (Join-Path $pmexRepo 'game')
}

function Clamp-Int([int]$v, [int]$min, [int]$max) {
    if ($v -lt $min) { return $min }
    if ($v -gt $max) { return $max }
    return $v
}

$cpus = [Math]::Max(4, [Environment]::ProcessorCount)
$thinThreads  = Clamp-Int ([int][Math]::Floor($cpus / 2)) 2 12
$wideThreads  = Clamp-Int ([int][Math]::Floor(($cpus * 5) / 12)) 2 10
$underThreads = Clamp-Int ([int][Math]::Floor($cpus / 3)) 2 8
$landThreads  = Clamp-Int ([int][Math]::Floor($cpus / 4)) 2 6

$gameDir = Resolve-PMexGameDir
$gameExe = Join-Path $gameDir 'game_scarlett_master.exe'

$pmexExe = @(
    (Join-Path $pmexRepo 'bin\PMex.exe'),
    (Join-Path $pmexRepo 'PMex.exe'),
    (Join-Path $pmexRepo 'bin\victory.exe')
) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1

if (-not $pmexExe) { $pmexExe = Join-Path $pmexRepo 'bin\PMex.exe' }

$streamlineDir = @(
    (Join-Path $pmexRepo 'nvidia-sdk\Streamline\bin\x64'),
    (Join-Path $pmexHome 'nvidia-sdk\Streamline\bin\x64'),
    (Join-Path $env:LOCALAPPDATA 'victory\nvidia-sdk\Streamline\bin\x64')
) | Where-Object { Test-Path -LiteralPath (Join-Path $_ 'sl.interposer.dll') } | Select-Object -First 1

$cacheDir = Join-Path $pmexHome 'cache'
$dataDir = if ($IsolatedSave) { Join-Path $pmexHome 'data' } else { Join-Path $env:LOCALAPPDATA 'victory\data' }
$settingsFile = Join-Path $pmexHome 'victory-settings.txt'

if (-not (Test-Path -LiteralPath $gameExe)) {
    throw "Oyun dosyasi bulunamadi: $gameExe (-GameDir ile belirtebilirsiniz)"
}
if (-not (Test-Path -LiteralPath $pmexExe)) {
    throw "PMex derlemesi bulunamadi: $pmexExe"
}

New-Item -ItemType Directory -Force -Path $pmexHome, $cacheDir, $dataDir | Out-Null

$env:VICTORY_HOME = $pmexHome
$env:VICTORY_GAME_DIR = $gameDir
$env:VICTORY_CACHE_DIR = $cacheDir
$env:VICTORY_DATA_DIR = $dataDir
if (Test-Path -LiteralPath $configToml) {
    $env:VICTORY_CONFIG = $configToml
}
if ($streamlineDir) {
    $env:VICTORY_STREAMLINE_DIR = $streamlineDir
}

# Seed default F1 PMEX SETTINGS once (isolated under %LOCALAPPDATA%\PMex\victory-settings.txt)
if ($ResetSettings -or -not (Test-Path -LiteralPath $settingsFile)) {
    $defaultLines = @(
        '# Saved by the PMex F1 menu; applied over the play settings at every start.',
        "VICTORY_MENU_CONSOLE=$(if ($SeriesS) { 'series-s' } else { 'series-x' })",
        "VICTORY_MENU_RES=$Res",
        "VICTORY_MENU_DLSS=$($Dlss.ToLowerInvariant())",
        "VICTORY_MENU_FRAMEGEN=$(if ($NoFrameGen) { '0' } else { '2' })",
        'VICTORY_MENU_FG_TYPE=dlss',
        "VICTORY_MENU_FPS=$Fps",
        "VICTORY_FULLSCREEN=$(if ($Windowed) { '' } else { '1' })",
        'VICTORY_MOUSE_LOOK=1',
        'VICTORY_MOUSE_SENS=1.0',
        'VICTORY_PLACED_ORDER=1',
        'VICTORY_THIN_BAKE=2',
        'VICTORY_TEXTURES_IN_PC=1',
        'VICTORY_FIRST_HOLD=1',
        'VICTORY_FAULT_UNLOCKED=1',
        "VICTORY_THIN_THREADS=$thinThreads",
        "VICTORY_WIDE_THREADS=$wideThreads",
        "VICTORY_UNDER_THREADS=$underThreads",
        "VICTORY_LAND_THREADS=$landThreads"
    )
    [System.IO.File]::WriteAllLines($settingsFile, $defaultLines, [System.Text.UTF8Encoding]::new($false))
}

# Disable driver-level NVIDIA Smooth Motion so Streamline DLSS Frame Generation owns the swapchain cleanly
$smScript = if ($root) { Join-Path $root 'smooth-motion.ps1' } else { '' }
if (-not $Check -and $smScript -and (Test-Path -LiteralPath $smScript)) {
    try {
        $null = & $smScript -Action Off 2>$null
    } catch {}
}

$rtgiVal = switch ($Rtgi) { 'Off' { '0' } 'Ultra' { '2' } default { '1' } }

$cliArgs = @(
    'play',
    $gameExe,
    '--res', $Res,
    '--dlss', $Dlss.ToLowerInvariant(),
    '--fg-type', 'dlss',
    '--fps', [string]$Fps,
    '--set', "VICTORY_RTGI=$rtgiVal",
    '--set', 'VICTORY_MOUSE_LOOK=1',
    '--set', 'VICTORY_MOUSE_SENS=1.0',
    '--set', 'VICTORY_PLACED_ORDER=1',
    '--set', 'VICTORY_THIN_BAKE=2',
    '--set', 'VICTORY_TEXTURES_IN_PC=1',
    '--set', 'VICTORY_FIRST_HOLD=1',
    '--set', 'VICTORY_FAULT_UNLOCKED=1',
    '--set', "VICTORY_THIN_THREADS=$thinThreads",
    '--set', "VICTORY_WIDE_THREADS=$wideThreads",
    '--set', "VICTORY_UNDER_THREADS=$underThreads",
    '--set', "VICTORY_LAND_THREADS=$landThreads"
)
if (-not $NoFrameGen) { $cliArgs += @('--framegen', '2') }
if ($SeriesS) { $cliArgs += '--series-s' }
if ($Preload) { $cliArgs += '--preload' }
if (-not $Windowed) { $cliArgs += @('--set', 'VICTORY_FULLSCREEN=1') }

if ($Check) {
    [ordered]@{
        Project       = 'PMex'
        Repo          = $pmexRepo
        ConfigToml    = $(if (Test-Path -LiteralPath $configToml) { $configToml } else { $null })
        PMexExe       = $pmexExe
        GameExe       = $gameExe
        PMexHome      = $pmexHome
        CacheDir      = $cacheDir
        DataDir       = $dataDir
        SettingsFile  = $settingsFile
        CpuThreads    = @{ thin = $thinThreads; wide = $wideThreads; under = $underThreads; land = $landThreads }
        StreamlineDir = $streamlineDir
        StreamlineOk  = [bool]$streamlineDir
        CliArgs       = $cliArgs
    } | ConvertTo-Json -Depth 3
    exit 0
}

if (Get-Process PMex, victory -ErrorAction SilentlyContinue) {
    throw "Oyun zaten acik (PMex.exe / victory.exe). Lutfen once mevcut pencereyi kapatin."
}

if (-not $NoBackup) {
    $saveSrc = Join-Path $dataDir '7952987A'
    if (Test-Path -LiteralPath $saveSrc) {
        $backupRoot = Join-Path $env:USERPROFILE 'pmex-save-backups'
        $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
        $dest = Join-Path $backupRoot "7952987A-$stamp"
        New-Item -ItemType Directory -Force -Path $dest | Out-Null
        Copy-Item -Path (Join-Path $saveSrc '*') -Destination $dest -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "=== PMex Baslatiliyor ===" -ForegroundColor Cyan
& $pmexExe @cliArgs
exit $LASTEXITCODE

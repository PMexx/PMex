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
$gameDir = Join-Path $root 'game'
$gameExe = Join-Path $gameDir 'game_scarlett_master.exe'
$pmexExe = Join-Path $pmexRepo 'bin\PMex.exe'
$streamlineDir = Join-Path $pmexRepo 'nvidia-sdk\Streamline\bin\x64'

$pmexHome = Join-Path $env:LOCALAPPDATA 'PMex'
$cacheDir = Join-Path $pmexHome 'cache'
$dataDir = if ($IsolatedSave) { Join-Path $pmexHome 'data' } else { Join-Path $env:LOCALAPPDATA 'victory\data' }
$settingsFile = Join-Path $pmexHome 'victory-settings.txt'

if (-not (Test-Path -LiteralPath $gameExe)) {
    throw "Oyun dosyasi bulunamadi: $gameExe"
}
if (-not (Test-Path -LiteralPath $pmexExe)) {
    throw "PMex derlemesi bulunamadi: $pmexExe"
}

New-Item -ItemType Directory -Force -Path $pmexHome, $cacheDir, $dataDir | Out-Null

$env:VICTORY_HOME = $pmexHome
$env:VICTORY_CONFIG = $configToml
$env:VICTORY_GAME_DIR = $gameDir
$env:VICTORY_CACHE_DIR = $cacheDir
$env:VICTORY_DATA_DIR = $dataDir
$env:VICTORY_STREAMLINE_DIR = $streamlineDir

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
        'VICTORY_THIN_THREADS=12',
        'VICTORY_UNDER_THREADS=8',
        'VICTORY_LAND_THREADS=8'
    )
    [System.IO.File]::WriteAllLines($settingsFile, $defaultLines, [System.Text.UTF8Encoding]::new($false))
}

# Disable driver-level NVIDIA Smooth Motion so Streamline DLSS Frame Generation owns the swapchain cleanly
$smScript = Join-Path $root 'smooth-motion.ps1'
if (-not $Check -and (Test-Path -LiteralPath $smScript)) {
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
    '--set', 'VICTORY_THIN_THREADS=12',
    '--set', 'VICTORY_UNDER_THREADS=8',
    '--set', 'VICTORY_LAND_THREADS=8'
)
if (-not $NoFrameGen) { $cliArgs += @('--framegen', '2') }
if ($SeriesS) { $cliArgs += '--series-s' }
if ($Preload) { $cliArgs += '--preload' }
if (-not $Windowed) { $cliArgs += @('--set', 'VICTORY_FULLSCREEN=1') }

if ($Check) {
    [ordered]@{
        Project       = 'PMex'
        Repo          = $pmexRepo
        ConfigToml    = $configToml
        PMexExe       = $pmexExe
        GameExe       = $gameExe
        PMexHome      = $pmexHome
        CacheDir      = $cacheDir
        DataDir       = $dataDir
        SettingsFile  = $settingsFile
        StreamlineDir = $streamlineDir
        StreamlineOk  = (Test-Path -LiteralPath (Join-Path $streamlineDir 'sl.interposer.dll'))
        TurkishPackOk = (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA 'victory\turkish-pack\overrides.pack'))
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

Write-Host "=== PMex Baslatiliyor (Foxhound Visuals + DLSS FrameGen + Tam Turkce) ===" -ForegroundColor Cyan
& $pmexExe @cliArgs
exit $LASTEXITCODE

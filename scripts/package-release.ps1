# Packages a clean, portable (x86-64-v3) Windows x64 release archive of PMex
# for GitHub Releases without bundling proprietary SDKs, game data, or local configs.
param(
    [string]$Version = 'dev',
    [switch]$SkipBuild,
    [switch]$NoDeployBin
)

$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
$releaseExe = Join-Path $targetDir 'release\victory.exe'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'

$stageDir = Join-Path $repo 'dist\PMex-Windows-x64'
$zipName = "PMex-Windows-x64-$Version.zip"
$zipPath = Join-Path $repo "dist\$zipName"

if (-not $SkipBuild) {
    Write-Host '[1/4] Building portable release binary (target-cpu=x86-64-v3)...' -ForegroundColor Cyan
    $prevRustFlags = $env:RUSTFLAGS
    $env:RUSTFLAGS = '-C target-cpu=x86-64-v3'
    try {
        Push-Location $repo
        cargo build --release --locked -p victory
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Pop-Location
        if ($null -eq $prevRustFlags) {
            Remove-Item Env:\RUSTFLAGS -ErrorAction SilentlyContinue
        } else {
            $env:RUSTFLAGS = $prevRustFlags
        }
    }
}

if (-not (Test-Path -LiteralPath $releaseExe)) {
    throw "Release binary not found at: $releaseExe"
}
if (-not (Test-Path -LiteralPath $csc)) {
    throw "C# compiler not found at: $csc"
}

Write-Host '[2/4] Staging portable release folder...' -ForegroundColor Cyan
if (Test-Path -LiteralPath $stageDir) {
    Remove-Item -LiteralPath $stageDir -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $stageDir, (Join-Path $stageDir 'scripts') | Out-Null

$stagedLauncher = Join-Path $stageDir 'PMexLauncher.exe'
& $csc /nologo /target:winexe /optimize+ "/out:$stagedLauncher" /r:System.Windows.Forms.dll /r:System.Drawing.dll (Join-Path $repo 'launcher\PMexLauncher.cs')
if ($LASTEXITCODE -ne 0) {
    throw "csc.exe failed with exit code $LASTEXITCODE"
}

Copy-Item -LiteralPath $releaseExe -Destination (Join-Path $stageDir 'PMex.exe') -Force
Copy-Item -LiteralPath (Join-Path $repo 'Get-NVIDIA-DLSS.cmd') -Destination $stageDir -Force
Copy-Item -LiteralPath (Join-Path $repo 'Get-AMD-FSR.cmd') -Destination $stageDir -Force
Copy-Item -LiteralPath (Join-Path $repo 'scripts\get-nvidia-sdks.ps1') -Destination (Join-Path $stageDir 'scripts') -Force
Copy-Item -LiteralPath (Join-Path $repo 'scripts\get-amd-fsr.ps1') -Destination (Join-Path $stageDir 'scripts') -Force
Copy-Item -LiteralPath (Join-Path $repo 'README.md') -Destination $stageDir -Force
Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination $stageDir -Force

Write-Host "[3/4] Creating archive $zipPath..." -ForegroundColor Cyan
if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -LiteralPath $zipPath -Force
}
Compress-Archive -Path (Join-Path $stageDir '*') -DestinationPath $zipPath -Force

if (-not $NoDeployBin) {
    $running = Get-Process PMex, victory, PMexLauncher -ErrorAction SilentlyContinue
    if ($running) {
        Write-Warning 'Skipping bin\ deploy because PMex / victory / PMexLauncher is currently running.'
    } else {
        Write-Host '[4/4] Updating local bin\ executables...' -ForegroundColor Cyan
        $binDir = Join-Path $repo 'bin'
        New-Item -ItemType Directory -Force -Path $binDir | Out-Null
        Copy-Item -LiteralPath $releaseExe -Destination (Join-Path $binDir 'PMex.exe') -Force
        Copy-Item -LiteralPath $releaseExe -Destination (Join-Path $binDir 'victory.exe') -Force
        Copy-Item -LiteralPath $stagedLauncher -Destination (Join-Path $binDir 'PMexLauncher.exe') -Force
    }
}

$zipItem = Get-Item -LiteralPath $zipPath
$sha = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash
Write-Host ''
Write-Host "Archive : $($zipItem.FullName)" -ForegroundColor Green
Write-Host ("Size    : {0:N2} MB" -f ($zipItem.Length / 1MB))
Write-Host "SHA-256 : $sha"
Write-Host 'Contents:'
Get-ChildItem -LiteralPath $stageDir -Recurse -File | ForEach-Object {
    $rel = $_.FullName.Substring($stageDir.Length + 1)
    Write-Host ("  - {0} ({1:N0} KB)" -f $rel, ($_.Length / 1KB))
}

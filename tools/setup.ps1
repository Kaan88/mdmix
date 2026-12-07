<#
.SYNOPSIS  Windows installer (Inno Setup 6) for mdmix: dist/mdmix-<version>-windows-x64-setup.exe.
           Builds release g6.exe and g6-gui.exe unless -Bin and -Version are given (tools/release.ps1 passes them).
.EXAMPLE   powershell -File tools/setup.ps1
.EXAMPLE   powershell -File tools/setup.ps1 -Iscc "D:\Inno Setup 6\ISCC.exe"
#>
param([string]$Out = "dist", [string]$Bin = "", [string]$Version = "", [string]$Iscc = "")
$ErrorActionPreference = "Stop"
$Target = "x86_64-pc-windows-msvc"
$Root = Split-Path -Parent $PSScriptRoot
if (-not [System.IO.Path]::IsPathRooted($Out)) { $Out = Join-Path $Root $Out }

function Find-Iscc {
    if ($Iscc) { if (Test-Path -LiteralPath $Iscc) { return $Iscc } else { throw "ISCC not found at $Iscc" } }
    $cands = @()
    foreach ($pf in ${env:ProgramFiles(x86)}, $env:ProgramFiles, (Join-Path $env:LOCALAPPDATA "Programs")) {
        if ($pf) { $cands += Join-Path $pf "Inno Setup 6\ISCC.exe" }
    }
    # Inno Setup 6's uninstall key names its folder.
    foreach ($k in "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1",
                   "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1",
                   "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1") {
        $loc = (Get-ItemProperty -LiteralPath $k -ErrorAction SilentlyContinue).InstallLocation
        if ($loc) { $cands += Join-Path $loc "ISCC.exe" }
    }
    $onPath = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($onPath) { $cands += $onPath.Source }
    foreach ($c in $cands) { if (Test-Path -LiteralPath $c) { return $c } }
    throw "ISCC.exe (Inno Setup 6) not found; install it from https://jrsoftware.org/isdl.php or pass -Iscc <path>"
}
$IsccExe = Find-Iscc

if (-not $Bin -or -not $Version) {
    Push-Location -LiteralPath (Join-Path $Root "rust")
    try {
        & cargo build --release --locked --target $Target -p g6-cli -p g6-gui
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit code $LASTEXITCODE)" }
        $meta = (& cargo metadata --locked --format-version 1 --no-deps) -join "`n" | ConvertFrom-Json
    } finally { Pop-Location }
    # Same version source as release.ps1: the g6-gui crate.
    $Version = ($meta.packages | Where-Object name -eq "g6-gui" | Select-Object -First 1).version
    $Bin = Join-Path $meta.target_directory "$Target/release"
}
New-Item -ItemType Directory -Force -Path $Out | Out-Null
& $IsccExe /Qp "/DAppVersion=$Version" "/DBinDir=$Bin" "/DOutDir=$Out" (Join-Path $Root "installer\mdmix.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC failed (exit code $LASTEXITCODE)" }
$Setup = Join-Path $Out "mdmix-$Version-windows-x64-setup.exe"
Write-Host "wrote $Setup"
Write-Host ("sha256 {0}" -f (Get-FileHash -LiteralPath $Setup -Algorithm SHA256).Hash.ToLower())

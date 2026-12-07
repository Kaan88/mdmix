<#
.SYNOPSIS  Windows installer (Inno Setup 6) for mdmix: dist/mdmix-<version>-windows-x64-setup.exe.
           Builds release g6.exe and g6-gui.exe and writes THIRD-PARTY-LICENSES.txt unless -Bin, -Version and -Licenses
           are given (tools/release.ps1 passes all three).
.EXAMPLE   powershell -File tools/setup.ps1
.EXAMPLE   powershell -File tools/setup.ps1 -Iscc "D:\Inno Setup 6\ISCC.exe"
#>
param([string]$Out = "dist", [string]$Bin = "", [string]$Version = "", [string]$Licenses = "", [string]$Iscc = "")
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "common.ps1")
if ([bool]$Bin -ne [bool]$Version -or [bool]$Bin -ne [bool]$Licenses) { throw "Give -Bin, -Version and -Licenses together, or none of them" }
$Target = "x86_64-pc-windows-msvc"
$Root = Split-Path -Parent $PSScriptRoot
if (-not [System.IO.Path]::IsPathRooted($Out)) { $Out = Join-Path $Root $Out }
$Out = $Out.TrimEnd('')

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

New-Item -ItemType Directory -Force -Path $Out | Out-Null
if (-not $Bin) {
    Push-Location -LiteralPath (Join-Path $Root "rust")
    try {
        Invoke-Native "cargo build" { cargo build --release --locked --target $Target -p g6-cli -p g6-gui }
        $json = (Invoke-Native "cargo metadata" { cargo metadata --locked --format-version 1 --filter-platform $Target } -Quiet) -join "`n"
    } finally { Pop-Location }
    $meta = $json | ConvertFrom-Json
    # Same version source and licence file as release.ps1: the g6-gui crate, Get-ThirdPartyLicenses.
    $Version = ($meta.packages | Where-Object name -eq "g6-gui" | Select-Object -First 1).version
    $Bin = Join-Path $meta.target_directory "$Target/release"
    $Licenses = Join-Path $Out "THIRD-PARTY-LICENSES.txt"
    Set-Content -LiteralPath $Licenses -Value (Get-ThirdPartyLicenses $meta $Target) -Encoding UTF8
}
if (-not (Test-Path -LiteralPath $Licenses)) { throw "$Licenses not found" }
foreach ($f in "g6.exe", "g6-gui.exe") {
    # The C runtime must be linked in (rust/.cargo/config.toml): an import of vcruntime140.dll means it was not.
    $bytes = [System.IO.File]::ReadAllBytes((Join-Path $Bin $f))
    if ([System.Text.Encoding]::ASCII.GetString($bytes) -match '(?i)vcruntime140') { throw "$f imports vcruntime140.dll: the static CRT setting did not apply" }
}
& $IsccExe /Qp "/DAppVersion=$Version" "/DBinDir=$Bin" "/DOutDir=$Out" "/DLicensesFile=$Licenses" (Join-Path $Root "installer\mdmix.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC failed (exit code $LASTEXITCODE)" }
$Setup = Join-Path $Out "mdmix-$Version-windows-x64-setup.exe"
Write-Host "wrote $Setup"
Write-Host ("sha256 {0}" -f (Get-FileHash -LiteralPath $Setup -Algorithm SHA256).Hash.ToLower())

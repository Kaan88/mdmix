<#
.SYNOPSIS  Reproducible Windows (MSVC) release build of g6.exe and g6-gui.exe, packed into a zip with NOTES.txt.
.EXAMPLE   powershell -File tools/release.ps1            # writes dist/mdmix-<version>-windows-x64.zip
#>
param([string]$Out = "dist")
$ErrorActionPreference = "Stop"
$Target = "x86_64-pc-windows-msvc"
$Root = Split-Path -Parent $PSScriptRoot
$Rust = Join-Path $Root "rust"
if (-not (rustup target list --installed | Select-String -SimpleMatch $Target)) {
    throw "Rust target $Target is not installed: rustup target add $Target (needs Visual Studio Build Tools, 'Desktop development with C++')"
}
Push-Location $Rust
try {
    # --locked: Cargo.lock decides every version. Release profile (lto, 1 codegen unit, strip) is in rust/Cargo.toml.
    cargo build --release --locked --target $Target -p g6-cli -p g6-gui
    if ($LASTEXITCODE) { throw "cargo build failed" }
    $ver = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).packages |
        Where-Object name -eq "g6-gui" | Select-Object -First 1 -ExpandProperty version
} finally { Pop-Location }
$Bin = Join-Path $Rust "target/$Target/release"
$Name = "mdmix-$ver-windows-x64"
$Stage = Join-Path $Root "$Out/$Name"
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force $Stage | Out-Null
foreach ($f in "g6.exe", "g6-gui.exe") { Copy-Item (Join-Path $Bin $f) $Stage }
Copy-Item (Join-Path $Root "LICENSE") $Stage
$sha = Get-ChildItem $Stage -Filter *.exe | ForEach-Object { "{0}  {1}" -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name }
@"
mdmix $ver for Windows x64 (MSVC build, $(rustc --version))

g6.exe      command line (g6 --help). Add --dry-run to see the bytes without sending them.
g6-gui.exe  control panel. Opens no console, so --help and errors print nowhere; --shots DIR still writes PNGs.

Both talk to a Sound BlasterX G6 over USB HID. Nothing is installed; delete the folder to remove them.
g6-gui keeps its settings in %LOCALAPPDATA%\g6-gui. The exe has no icon or version resource yet.
Not signed: Windows SmartScreen may warn on first run.
The GUI has not been tried against a real G6 in this build; see doc/gui-plan.md.

SHA-256
$($sha -join "`n")
"@ | Set-Content (Join-Path $Stage "NOTES.txt") -Encoding utf8
$Zip = Join-Path $Root "$Out/$Name.zip"
if (Test-Path $Zip) { Remove-Item $Zip }
Compress-Archive -Path $Stage -DestinationPath $Zip
Get-ChildItem $Stage | ForEach-Object { "{0,-14}{1,10:N0} bytes" -f $_.Name, $_.Length }
Write-Host "wrote $Zip"

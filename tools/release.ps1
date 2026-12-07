<#
.SYNOPSIS  Windows (MSVC) release build of g6.exe and g6-gui.exe, packed into a zip with NOTES.txt and
           THIRD-PARTY-LICENSES.txt. Needs a clean git tree (the zip says which commit it was built from).
.EXAMPLE   powershell -File tools/release.ps1                 # writes dist/mdmix-<version>-windows-x64.zip
.EXAMPLE   powershell -File tools/release.ps1 -Out D:\out     # an absolute -Out works too
.EXAMPLE   powershell -File tools/release.ps1 -NoSetup     # zip only; otherwise tools/setup.ps1 also builds the installer
#>
param([string]$Out = "dist", [switch]$NoSetup)
$ErrorActionPreference = "Stop"
$Target = "x86_64-pc-windows-msvc"
$Root = Split-Path -Parent $PSScriptRoot
$Rust = Join-Path $Root "rust"
if (-not [System.IO.Path]::IsPathRooted($Out)) { $Out = Join-Path $Root $Out }

# Run a native command and return its stdout lines. Its stderr (cargo's progress) must not trip
# $ErrorActionPreference = "Stop" under Windows PowerShell 5.1, so only the exit code decides.
function Invoke-Native {
    param([string]$What, [scriptblock]$Command, [switch]$Quiet)
    $old = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $lines = & $Command 2>&1 | ForEach-Object {
            if ($_ -is [System.Management.Automation.ErrorRecord]) { if (-not $Quiet) { Write-Host $_.ToString() } }
            else { $_ }
        }
        $code = $LASTEXITCODE
    } finally { $ErrorActionPreference = $old }
    if ($code -ne 0) { throw "$What failed (exit code $code)" }
    $lines
}

if (-not (Invoke-Native "rustup" { rustup target list --installed } | Select-String -SimpleMatch $Target)) {
    throw "Rust target $Target is not installed: rustup target add $Target (needs Visual Studio Build Tools, 'Desktop development with C++')"
}
$dirty = Invoke-Native "git status" { git -C $Root status --porcelain }
if ($dirty) { throw "The git tree is not clean; commit or stash first, so the zip names the commit it was built from:`n$($dirty -join "`n")" }
$rev = (Invoke-Native "git rev-parse" { git -C $Root rev-parse HEAD } | Select-Object -First 1).Trim()

Push-Location -LiteralPath $Rust
try {
    # --locked: Cargo.lock decides every version. Release profile (lto, 1 codegen unit, strip) is in rust/Cargo.toml;
    # rust/.cargo/config.toml links the C runtime statically.
    Invoke-Native "cargo build" { cargo build --release --locked --target $Target -p g6-cli -p g6-gui }
    $json = (Invoke-Native "cargo metadata" { cargo metadata --locked --format-version 1 --filter-platform $Target } -Quiet) -join "`n"
} finally { Pop-Location }
$meta = $json | ConvertFrom-Json
$ver = ($meta.packages | Where-Object name -eq "g6-gui" | Select-Object -First 1).version
$Bin = Join-Path $meta.target_directory "$Target/release"

# THIRD-PARTY-LICENSES.txt from cargo metadata: every package g6-cli and g6-gui reach on the Windows target through
# normal and build dependencies (not dev-dependencies, not g6-testui), with each package's licence text. No local path
# is written into the file.
$pkg = @{}
foreach ($p in $meta.packages) { $pkg[$p.id] = $p }
$node = @{}
foreach ($n in $meta.resolve.nodes) { $node[$n.id] = $n }
$ours = @{}
foreach ($id in $meta.workspace_members) { $ours[$id] = $true }
$seen = @{}
$todo = New-Object System.Collections.Stack
foreach ($id in $meta.workspace_members) { if ($pkg[$id].name -in "g6-cli", "g6-gui") { $todo.Push($id) } }
while ($todo.Count) {
    $id = $todo.Pop()
    if ($seen.ContainsKey($id)) { continue }
    $seen[$id] = $true
    foreach ($d in $node[$id].deps) {
        if ($d.dep_kinds | Where-Object { -not $_.kind -or $_.kind -eq "build" }) { $todo.Push($d.pkg) }
    }
}
function Find-LicenceText($p) {
    $dir = Split-Path -Parent $p.manifest_path
    $dirs = @($dir)
    # A crate of a git repository keeps its licence at the repository root, a level or two up.
    if ($p.source -like "git+*") { $dirs += (Split-Path -Parent $dir); $dirs += (Split-Path -Parent (Split-Path -Parent $dir)) }
    foreach ($d in $dirs) {
        $files = @()
        if ($p.license_file) { $files += Get-Item -LiteralPath (Join-Path $dir $p.license_file) -ErrorAction SilentlyContinue }
        $files += Get-ChildItem -LiteralPath $d -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)' }
        if ($files) { return ($files | Select-Object -Unique | ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw }) -join "`n" }
    }
    return $null
}
$list = New-Object System.Text.StringBuilder
$byText = @{}
$noText = @()
foreach ($p in ($seen.Keys | ForEach-Object { $pkg[$_] } | Where-Object { -not $ours.ContainsKey($_.id) } | Sort-Object name, version)) {
    $lic = $p.license
    if ($p.source -like "git+https://github.com/Kaan88/markdown-shared-rs*") { $lic = "MIT (per the toolkit repository's LICENSE)" }
    if (-not $lic) { $lic = "(none declared)" }
    $repo = if ($p.repository) { $p.repository } elseif ($p.source -like "git+*") { ($p.source -replace '^git\+', '' -replace '[?#].*$', '') } else { "(no repository given)" }
    [void]$list.AppendLine("$($p.name) $($p.version)`n  license:    $lic`n  repository: $repo`n")
    $text = Find-LicenceText $p
    if ($text) {
        $key = $text.Trim()
        if (-not $byText.ContainsKey($key)) { $byText[$key] = New-Object System.Collections.ArrayList }
        [void]$byText[$key].Add("$($p.name) $($p.version)")
    } else { $noText += "$($p.name) $($p.version) ($lic)" }
}
$licenses = "Third-party crates linked into the Windows build (from cargo metadata, $Target), then the licence texts" +
    " shipped with them. Identical texts are given once.`n`n" + $list.ToString()
if ($noText) {
    $licenses += "`nNo licence file was found for these (their SPDX identifier is above; see https://spdx.org/licenses/):`n  " + ($noText -join "`n  ") + "`n"
}
foreach ($k in ($byText.Keys | Sort-Object { $byText[$_][0] })) {
    $licenses += "`n" + ("=" * 78) + "`nLicence text used by: " + ($byText[$k] -join ", ") + "`n" + ("=" * 78) + "`n$k`n"
}

$Name = "mdmix-$ver-windows-x64"
$Stage = Join-Path $Out $Name
if (Test-Path -LiteralPath $Stage) { Remove-Item -LiteralPath $Stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
foreach ($f in "g6.exe", "g6-gui.exe") {
    # The C runtime must be linked in (rust/.cargo/config.toml): an import of vcruntime140.dll means it was not.
    $bytes = [System.IO.File]::ReadAllBytes((Join-Path $Bin $f))
    if ([System.Text.Encoding]::ASCII.GetString($bytes) -match '(?i)vcruntime140') { throw "$f imports vcruntime140.dll: the static CRT setting did not apply" }
    Copy-Item -LiteralPath (Join-Path $Bin $f) -Destination $Stage
}
Copy-Item -LiteralPath (Join-Path $Root "LICENSE") -Destination $Stage
Set-Content -LiteralPath (Join-Path $Stage "THIRD-PARTY-LICENSES.txt") -Value $licenses -Encoding UTF8
$sha = Get-ChildItem -LiteralPath $Stage -Filter *.exe | ForEach-Object {
    "{0}  {1}" -f (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name }
$rustc = (Invoke-Native "rustc" { rustc --version } | Select-Object -First 1)
@"
mdmix $ver for Windows x64 (MSVC build, $rustc)
Version $ver is the g6-gui crate's; the zip is named by it.
Source: https://github.com/Kaan88/mdmix, commit $rev

g6.exe      command line (g6 --help). Add --dry-run to see the bytes without sending them.
g6-gui.exe  control panel. It opens no console window, so its text output (--help, errors, the --shots summary) is
            not shown in a terminal; run it with Start-Process -Wait, redirect it, or use a debug build to see it.
            --shots DIR still writes its PNGs. A crash or startup error is appended to
            %LOCALAPPDATA%\g6-gui\g6-gui.log.

Both talk to a Sound BlasterX G6 over USB HID. The zip installs nothing; delete the folder to remove them
(mdmix-$ver-windows-x64-setup.exe is the installer). The C runtime
is linked in, so no Visual C++ Redistributable is needed.
g6-gui keeps its settings in %LOCALAPPDATA%\g6-gui. The exe has no icon or version resource yet.
Not signed: Windows SmartScreen may warn on first run.
The GUI has not been tried against a real G6 in this build; see doc/gui-plan.md.
Third-party crates and their licences: THIRD-PARTY-LICENSES.txt.

SHA-256
$($sha -join "`n")
"@ | Set-Content -LiteralPath (Join-Path $Stage "NOTES.txt") -Encoding UTF8
$Zip = Join-Path $Out "$Name.zip"
if (Test-Path -LiteralPath $Zip) { Remove-Item -LiteralPath $Zip }
Compress-Archive -LiteralPath $Stage -DestinationPath $Zip
Get-ChildItem -LiteralPath $Stage | ForEach-Object { "{0,-26}{1,10:N0} bytes" -f $_.Name, $_.Length }
Write-Host "wrote $Zip"
Write-Host ("sha256 {0}" -f (Get-FileHash -LiteralPath $Zip -Algorithm SHA256).Hash.ToLower())
if (-not $NoSetup) { & (Join-Path $PSScriptRoot "setup.ps1") -Out $Out -Bin $Bin -Version $ver }

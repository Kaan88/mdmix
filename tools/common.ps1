# Shared by tools/release.ps1 and tools/setup.ps1 (dot-sourced).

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

# THIRD-PARTY-LICENSES.txt text from cargo metadata (run with --filter-platform $Target, with dependencies): every
# package g6-cli and g6-gui reach on that target through normal and build dependencies (not dev-dependencies, not
# g6-testui), with each package's licence text. No local path is written into the file.
function Get-ThirdPartyLicenses {
    param($meta, [string]$Target)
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
        $accesskit = @("accesskit", "accesskit_consumer", "accesskit_windows")
        if ($p.name -in $accesskit -or $p.name -eq "accesskit_winit") {
            $dir = Join-Path $PSScriptRoot "../doc/licenses/accesskit"
            $files = @("LICENSE-APACHE")
            if ($p.name -in $accesskit) { $files += "LICENSE-MIT", "LICENSE.chromium" }
            return ($files | ForEach-Object { Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $dir $_) -ErrorAction Stop }) -join "`n"
        }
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
    # Crates that build bundled code (a native C library, a vendored crate) whose notices live below the crate root:
    # crate name -> folders (relative to the crate root) whose licence files are added to the crate's text. A crate
    # with licence files in a folder listed neither here nor in $notLinked stops the build. A listed folder covers
    # its subfolders. Keep both in step with NATIVE and NOT_LINKED in tools/third_party_licenses.py.
    $native = @{
        "hidapi" = @("etc/hidapi")                 # the HIDAPI C library it compiles
        "tracing-core" = @("src/spin")             # a vendored copy of the spin crate
        "wayland-protocols" = @("protocols")       # the protocol XML its code is generated from
        "wayland-protocols-plasma" = @("plasma-wayland-protocols")  # the KDE protocol XML its code is generated from
    }
    # Folders with licence files that are not part of the crate itself: content not built into the binaries
    # (petgraph's logo images), or another crate from the same git checkout that is listed with its own licence
    # (winit's dpi, with winit taken from a git fork).
    $notLinked = @{ "petgraph" = @("assets/images"); "winit" = @("dpi") }
    $skipDirs = ".git", "target", "tests", "benches", "examples"
    # Below the crate root a licence document counts (LICENSE-bsd.txt, COPYING.LIB), not a source file (copying.rs),
    # and every file in a REUSE-style LICENSES folder counts.
    $nestedLicence = '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)([-_][^.]*)?(\.[A-Za-z0-9]+)?$'
    $sourceExt = ".rs", ".c", ".h", ".cc", ".cpp", ".hpp", ".m", ".py", ".js", ".ts", ".go", ".java", ".swift"
    function Get-NestedLicenceFiles($d) {
        $all = (Split-Path -Leaf $d) -ceq "LICENSES"
        @(Get-ChildItem -LiteralPath $d -File -ErrorAction SilentlyContinue |
            Where-Object { $all -or ($_.Name -match $nestedLicence -and $_.Extension -notin $sourceExt) } | Sort-Object Name)
    }
    function Get-NativeLicenceText($p) {
        $dir = Split-Path -Parent $p.manifest_path
        $texts = @()
        foreach ($rel in @($native[$p.name])) {
            if (-not $rel) { continue }
            $root = [IO.Path]::GetFullPath((Join-Path $dir $rel))
            $files = @(Get-NestedLicenceFiles $root)
            foreach ($s in Get-ChildItem -LiteralPath $root -Directory -Recurse -ErrorAction SilentlyContinue | Sort-Object FullName) {
                if (-not ($s.FullName.Substring($root.Length) -split '[\\/]' | Where-Object { $_ -in $skipDirs })) { $files += Get-NestedLicenceFiles $s.FullName }
            }
            if (-not $files) { throw "$($p.name) $($p.version): no licence file in $rel (its bundled code)" }
            foreach ($f in $files) {
                $name = $rel + "/" + ($f.FullName.Substring($root.Length).TrimStart('\', '/') -replace '\\', '/')
                $texts += "--- $name (bundled code) ---`n" + (Get-Content -LiteralPath $f.FullName -Raw)
            }
        }
        if ($texts) { $texts -join "`n" } else { $null }
    }
    function Test-NativeCovered($p) {
        $dir = [IO.Path]::GetFullPath((Split-Path -Parent $p.manifest_path))
        $listed = @(@($native[$p.name]) + @($notLinked[$p.name]) | Where-Object { $_ } |
            ForEach-Object { [IO.Path]::GetFullPath((Join-Path $dir $_)).TrimEnd('\', '/') })
        $todo = New-Object System.Collections.Stack
        foreach ($s in Get-ChildItem -LiteralPath $dir -Directory -ErrorAction SilentlyContinue) { if ($s.Name -notin $skipDirs) { $todo.Push($s.FullName) } }
        while ($todo.Count) {
            $d = $todo.Pop()
            if ($listed | Where-Object { $d -eq $_ -or $d.StartsWith($_ + [IO.Path]::DirectorySeparatorChar) }) { continue }
            if (Get-NestedLicenceFiles $d) {
                $rel = $d.Substring($dir.Length).TrimStart('\', '/') -replace '\\', '/'
                throw "$($p.name) $($p.version): licence files in $rel are not covered; add the folder to `$native (or `$notLinked) in tools/common.ps1 and tools/third_party_licenses.py"
            }
            foreach ($s in Get-ChildItem -LiteralPath $d -Directory -ErrorAction SilentlyContinue) { if ($s.Name -notin $skipDirs) { $todo.Push($s.FullName) } }
        }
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
        Test-NativeCovered $p
        $text = (@(Find-LicenceText $p) + @(Get-NativeLicenceText $p) | Where-Object { $_ }) -join "`n"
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
    $licenses
}

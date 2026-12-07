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
    $licenses
}

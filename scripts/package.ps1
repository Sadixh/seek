<#
.SYNOPSIS
  Builds, tests and packages Seek: installer, portable ZIP and SHA-256 sums.

.DESCRIPTION
  Output goes to .\dist. Requires the Rust toolchain on PATH and, for the
  installer, Inno Setup 6.3+ (iscc.exe on PATH or in a default location).
  Nothing is uploaded or published; distributing the files is a separate,
  deliberate step.

.PARAMETER SkipTests
  Skip `cargo test` (not recommended).

.PARAMETER Sign
  Sign the installer with the "seeksign" sign tool configured in Inno Setup.
  Without a valid certificate, leave this off: artifacts are then unsigned
  and must not be described as signed.
#>
param([switch]$SkipTests, [switch]$Sign)
# Native tools (cargo, iscc) report progress on stderr; failures are
# detected through exit codes, and cmdlets use -ErrorAction Stop.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
Write-Host "Seek $version"

if (-not $SkipTests) {
    cargo test --workspace --release --locked
    if ($LASTEXITCODE -ne 0) { throw "tests failed" }
}
cargo build --release -p seek --locked
if ($LASTEXITCODE -ne 0) { throw "build failed" }

$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force $dist -ErrorAction Stop | Out-Null

# Portable ZIP: the app plus a marker that keeps data next to the exe.
$stage = Join-Path $dist "portable"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item "target\release\seek.exe", "README.md", "LICENSE-MIT", "LICENSE-APACHE", "THIRD-PARTY-NOTICES.txt" $stage -ErrorAction Stop
Set-Content -Path (Join-Path $stage "seek.portable") -Value "Seek keeps its settings and index in the data folder next to seek.exe while this file exists." -Encoding ascii
$zip = Join-Path $dist "Seek-$version-portable-x64.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -ErrorAction Stop
Remove-Item -Recurse -Force $stage

# Installer.
$iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    foreach ($p in "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") {
        if (Test-Path $p) { $iscc = $p; break }
    }
}
if ($iscc) {
    $isccArgs = @("/Q", "/DAppVersion=$version")
    if ($Sign) { $isccArgs += "/DSign" }
    & $iscc @isccArgs "installer\seek.iss"
    if ($LASTEXITCODE -ne 0) { throw "installer build failed" }
} else {
    Write-Warning "Inno Setup (iscc.exe) not found: installer skipped."
}

# Checksums.
$sums = Get-ChildItem $dist -File | Where-Object { $_.Name -ne "SHA256SUMS.txt" } | Sort-Object Name | ForEach-Object {
    "{0}  {1}" -f (Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLower(), $_.Name
}
# LF-only, no BOM: `sha256sum -c` on Linux, macOS and Git Bash rejects CRLF.
[IO.File]::WriteAllText((Join-Path $dist "SHA256SUMS.txt"), (($sums -join "`n") + "`n"), [Text.Encoding]::ASCII)
Get-ChildItem $dist -File | Select-Object Name, Length | Format-Table -AutoSize

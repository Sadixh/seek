# Regenerates Seek's icon and installer artwork from the official logo.
#
#   powershell -ExecutionPolicy Bypass -File scripts\brand.ps1
#
# The source of truth is assets\brand\seek-logo-source.webp (the logo as
# supplied, on a white background). Windows' own imaging codecs (WIC, via
# WPF) decode it to raw pixels; tools\icongen then separates the logo from
# the background and renders every icon size, the transparent master PNG and
# the installer wizard images into assets\.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$src = Join-Path $root "assets\brand\seek-logo-source.webp"
$raw = Join-Path ([IO.Path]::GetTempPath()) "seek-logo-$PID.bgra"

Add-Type -AssemblyName PresentationCore
$fs = [IO.File]::OpenRead($src)
try {
    $dec = [System.Windows.Media.Imaging.BitmapDecoder]::Create($fs, 'PreservePixelFormat', 'OnLoad')
    $bmp = New-Object System.Windows.Media.Imaging.FormatConvertedBitmap($dec.Frames[0], [System.Windows.Media.PixelFormats]::Bgra32, $null, 0)
    $w = $bmp.PixelWidth
    $h = $bmp.PixelHeight
    $buf = New-Object byte[] ($w * $h * 4)
    $bmp.CopyPixels($buf, $w * 4, 0)
} finally {
    $fs.Close()
}
[IO.File]::WriteAllBytes($raw, $buf)
Write-Host "decoded $src (${w}x${h})"

$ErrorActionPreference = "Continue"
Push-Location $root
try {
    cargo run --release -p icongen -- assets $raw $w $h
    if ($LASTEXITCODE -ne 0) { throw "icongen failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
    Remove-Item $raw -ErrorAction SilentlyContinue
}

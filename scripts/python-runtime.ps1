# Fetch the pinned standalone CPython that mercury-python-host embeds and the Windows package
# ships (python-build-standalone, install_only_stripped), verify it, and print python.exe's
# path. Build with PYO3_PYTHON set to it:  $env:PYO3_PYTHON = ./scripts/python-runtime.ps1
$ErrorActionPreference = "Stop"
$release = "20261026"
$version = "3.14.10"
$triple = "x86_64-pc-windows-msvc"
$sha = "c1876a9795d3a94ee49a1499a69cd91e26ca3e2829593f93fa6e4db90d05402b"
$root = Join-Path (Join-Path $PSScriptRoot "..") "target/python-runtime/$version-$triple"
$python = Join-Path $root "python/python.exe"
if (!(Test-Path $python)) {
    $archive = "cpython-$version+$release-$triple-install_only_stripped.tar.gz"
    $null = New-Item -ItemType Directory -Path $root -Force
    $file = Join-Path $root $archive
    Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/astral-sh/python-build-standalone/releases/download/$release/$archive" -OutFile $file
    if ((Get-FileHash -Algorithm SHA256 $file).Hash.ToLower() -ne $sha) { throw "Checksum mismatch for $archive" }
    tar -xzf $file -C $root
    if ($LASTEXITCODE -ne 0) { throw "Could not unpack $archive" }
}
(Resolve-Path $python).Path

<#
.SYNOPSIS
  Build the OpenDive setup .exe for Windows x64: the app and the bundled brain.

.DESCRIPTION
  1. cargo build --locked --release of the app (static C runtime).
  2. A standalone CPython (python-build-standalone "install_only" archive for
     x86_64-pc-windows-msvc), pinned by URL and SHA-256, unpacked to brain\.
  3. The brain's dependencies from requirements.lock (local-stt extra, every
     wheel hash-pinned, --require-hashes), then this checkout with --no-deps.
     A release marker is written into the installed opendive package.
  4. Licence files (licences.py).
  5. NSIS 3 (pinned by URL and SHA-256) builds out\OpenDive-<version>-x64-setup.exe.

  It builds a file. It does not install, sign, upload or publish anything.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File clients/windows/packaging/build-installer.ps1
#>
param(
  [string] $PythonUrl = "https://github.com/astral-sh/python-build-standalone/releases/download/20260408/cpython-3.12.13%2B20260408-x86_64-pc-windows-msvc-install_only_stripped.tar.gz",
  [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $PythonSha256 = "802162fb50165fc138db0c737abda695e1cb819bfb52e4d230d14f8a5af880b2",
  [ValidatePattern('^\d+\.\d+\.\d+$')] [string] $Version = "0.2.0",
  [string] $NsisVersion = "3.11",
  [string] $NsisUrl = "https://downloads.sourceforge.net/project/nsis/NSIS%203/3.11/nsis-3.11.zip",
  [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $NsisSha256 = "c7d27f780ddb6cffb4730138cd1591e841f4b7edb155856901cdf5f214394fa1"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Here = $PSScriptRoot
$Root = (Resolve-Path -LiteralPath (Join-Path $Here "..\..\..")).Path
$Out = Join-Path $Here "out"
$Stage = Join-Path ([IO.Path]::GetTempPath()) "od-setup"

if (Test-Path -LiteralPath $Stage) { Remove-Item -LiteralPath $Stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "clients\target" }

Write-Host "1/5 app (release)"
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME ".cargo" }
$PreviousRustFlags = $env:RUSTFLAGS
try {
  $env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$Root=opendive --remap-path-prefix=$CargoHome=cargo"
  cargo build --locked --release --manifest-path (Join-Path $Root "clients\Cargo.toml") -p opendive-app --bin OpenDive --features tauri/custom-protocol
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
} finally {
  $env:RUSTFLAGS = $PreviousRustFlags
}
Copy-Item -LiteralPath (Join-Path $Target "release\OpenDive.exe") -Destination $Stage

Write-Host "2/5 standalone Python, checked"
$Archive = Join-Path $Out "python.tar.gz"
Invoke-WebRequest -Uri $PythonUrl -OutFile $Archive -UseBasicParsing
$Actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $Archive).Hash
if ($Actual -ne $PythonSha256.ToUpperInvariant()) { throw "Python archive SHA-256 is $Actual, expected $PythonSha256" }
& (Join-Path $env:SystemRoot "System32\tar.exe") -xzf $Archive -C $Stage
if ($LASTEXITCODE -ne 0) { throw "cannot extract the Python archive" }
Rename-Item -LiteralPath (Join-Path $Stage "python") -NewName "brain"
$Python = Join-Path $Stage "brain\python.exe"
if (-not (Test-Path -LiteralPath $Python)) { throw "the archive has no python\python.exe (use an install_only build)" }

Write-Host "3/5 brain and its pinned dependencies (hashes checked, wheels only)"
$PyDir = Join-Path $Stage "brain"
$Lock = Join-Path $Here "requirements.lock"
& $Python -I -m pip install --disable-pip-version-check --no-cache-dir --no-compile --no-warn-script-location --require-hashes --only-binary=:all: -r $Lock
if ($LASTEXITCODE -ne 0) { throw "pip install of the locked dependencies failed" }
& $Python -I -m pip install --disable-pip-version-check --no-cache-dir --no-compile --no-warn-script-location --no-deps --only-binary=:all: "$Root"
if ($LASTEXITCODE -ne 0) { throw "pip install of the brain failed" }
$Pkg = Join-Path $PyDir "Lib\site-packages\opendive"
if (-not (Test-Path -LiteralPath (Join-Path $Pkg "__init__.py"))) { throw "the brain has no opendive package" }
Set-Content -LiteralPath (Join-Path $Pkg "release.marker") -Value "OpenDive $Version release build: test update feeds are ignored" -Encoding ascii
Get-ChildItem -LiteralPath (Join-Path $PyDir "Lib\site-packages") -Recurse -Filter "direct_url.json" | Remove-Item -Force
$Scripts = Join-Path $PyDir "Scripts"
if (Test-Path -LiteralPath $Scripts) { Remove-Item -LiteralPath $Scripts -Recurse -Force }
Get-ChildItem -LiteralPath $PyDir -Recurse -Directory -Filter "__pycache__" | Remove-Item -Recurse -Force
& $Python -I -B -m compileall -f -q -j 0 --invalidation-mode unchecked-hash -s $PyDir -p "brain" (Join-Path $PyDir "Lib")
if ($LASTEXITCODE -ne 0) { throw "compileall failed" }
& $Python -I -B -c "import opendive, sys; print('brain', opendive.__name__, sys.version)"
if ($LASTEXITCODE -ne 0) { throw "the bundled brain does not import" }

Write-Host "4/5 licences"
& $Python -I -B (Join-Path $Here "licences.py") $Root $Stage
if ($LASTEXITCODE -ne 0) { throw "licence files failed" }

$Needles = @($Root, $Stage) | ForEach-Object { $_; $_.Replace('\', '/') } | Select-Object -Unique
$CargoNeedles = @($CargoHome) | ForEach-Object { $_; $_.Replace('\', '/') } | Select-Object -Unique
$SitePackages = Join-Path $PyDir "Lib\site-packages"
$Own = @(Get-Item -LiteralPath (Join-Path $Stage "OpenDive.exe")) +
  @(Get-ChildItem -LiteralPath $SitePackages -Directory | Where-Object { $_.Name -eq "opendive" -or $_.Name -like "opendive-*.dist-info" } |
    Get-ChildItem -Recurse -File)
if ($Own.Count -lt 3) { throw "the files to check for the cargo home were not found" }
$Hits = @(Get-ChildItem -LiteralPath $Stage -Recurse -File | Select-String -SimpleMatch -Pattern $Needles -List) +
  @($Own | Select-String -SimpleMatch -Pattern $CargoNeedles -List)
if ($Hits) {
  $Hits | ForEach-Object { Write-Host "build path in: $($_.Path)" }
  throw "build-machine paths left in the package (see above)"
}

Write-Host "5/5 setup (NSIS $NsisVersion)"
$Tools = Join-Path $Out ("tools\nsis-" + [Uri]::EscapeDataString($NsisVersion))
$Makensis = Join-Path $Tools "nsis-$NsisVersion\makensis.exe"
if (-not (Test-Path -LiteralPath $Makensis)) {
  New-Item -ItemType Directory -Force -Path $Tools | Out-Null
  $Zip = Join-Path $Tools "nsis.zip"
  # SourceForge answers a browser-like agent with a web page, not the file.
  Invoke-WebRequest -Uri $NsisUrl -OutFile $Zip -UseBasicParsing -UserAgent "Wget/1.21"
  $ZipHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Zip).Hash
  if ($ZipHash -ne $NsisSha256.ToUpperInvariant()) { Remove-Item -LiteralPath $Zip -Force; throw "NSIS archive SHA-256 is $ZipHash, expected $NsisSha256" }
  Expand-Archive -LiteralPath $Zip -DestinationPath $Tools -Force
  if (-not (Test-Path -LiteralPath $Makensis)) { throw "the NSIS archive has no makensis.exe" }
}
$Setup = Join-Path $Out "OpenDive-$Version-x64-setup.exe"
$SizeKb = [int]((Get-ChildItem -LiteralPath $Stage -Recurse -File | Measure-Object Length -Sum).Sum / 1KB)
& $Makensis /V2 "/DVERSION=$Version" "/DSTAGE=$Stage" "/DICON=$(Join-Path $Root 'clients\app\icons\icon.ico')" "/DOUT=$Setup" "/DSIZE_KB=$SizeKb" (Join-Path $Here "OpenDive.nsi")
if ($LASTEXITCODE -ne 0) { throw "makensis failed" }

$Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Setup).Hash
Write-Host "built $Setup"
Write-Host "sha256 $Hash"
Write-Host "Not signed and not published. Test it in a VM, not on a working desktop."

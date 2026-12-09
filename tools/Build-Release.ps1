param([string]$OutputDirectory)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$app = Join-Path $root 'src/OpenWebcam.Desktop'
$manifest = Join-Path $app 'Cargo.toml'
$native = Join-Path $root 'src/OpenWebcam.VirtualCamera'
$nativeBuild = Join-Path $root 'artifacts/native-x64'
$target = 'x86_64-pc-windows-msvc'

$metadataJson = cargo metadata --locked --manifest-path $manifest --filter-platform $target --format-version 1
if ($LASTEXITCODE -ne 0) { throw 'The Rust dependency metadata could not be loaded.' }
$metadata = $metadataJson | ConvertFrom-Json
$workspace = $metadata.packages | Where-Object id -eq $metadata.resolve.root
$version = $workspace.version
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $root 'artifacts/releases' }
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$packageName = "OpenWebcam-$version-win-x64"
$package = Join-Path $output $packageName
$archive = "$package.zip"
if ((Test-Path -LiteralPath $package) -or (Test-Path -LiteralPath $archive)) {
    throw "A package already exists at $package. Choose a new -OutputDirectory."
}

cmake -S $native -B $nativeBuild -A x64
if ($LASTEXITCODE -ne 0) { throw 'The Windows virtual camera configuration failed.' }
cmake --build $nativeBuild --config Release --parallel
if ($LASTEXITCODE -ne 0) { throw 'The Windows virtual camera build failed.' }

cargo rustc --locked --manifest-path $manifest --bin openwebcam --release --target $target -- -C target-feature=+crt-static
if ($LASTEXITCODE -ne 0) { throw 'The Rust editor build failed.' }

New-Item -ItemType Directory -Path $package | Out-Null
$editor = Join-Path $metadata.target_directory "$target/release/openwebcam.exe"
if (-not (Test-Path -LiteralPath $editor -PathType Leaf)) { throw "Editor binary missing at $editor." }
Copy-Item -LiteralPath $editor -Destination (Join-Path $package 'OpenWebcam.exe')
$packageFiles = @(
    (Join-Path $nativeBuild 'Release/OpenWebcamVirtualCamera.dll'),
    (Join-Path $native 'Register-VirtualCamera.ps1'),
    (Join-Path $root 'LICENSE'),
    (Join-Path $root 'README.md'),
    (Join-Path $root 'THIRD-PARTY-NOTICES.md'),
    (Join-Path $PSScriptRoot 'Install-VirtualCamera.cmd'),
    (Join-Path $PSScriptRoot 'Uninstall-VirtualCamera.cmd')
)
Copy-Item -LiteralPath $packageFiles -Destination $package

$licenses = Join-Path $package 'licenses'
New-Item -ItemType Directory -Path $licenses | Out-Null
Copy-Item -LiteralPath (Join-Path $native 'third_party/directshow/LICENSE') -Destination (Join-Path $licenses 'Microsoft.DirectShow.BaseClasses.txt')
$dependencies = $metadata.packages | Where-Object { $_.id -ne $workspace.id -and $_.id -in $metadata.resolve.nodes.id } | Sort-Object name, version
$dependencies | ForEach-Object { "$($_.name) $($_.version) | $($_.license) | $($_.repository)" } |
    Set-Content -LiteralPath (Join-Path $licenses 'Rust-dependencies.txt') -Encoding UTF8

foreach ($dependency in $dependencies) {
    $crate = Split-Path -Parent $dependency.manifest_path
    $licenseFiles = @(Get-ChildItem -LiteralPath $crate -File | Where-Object Name -match '^(licen[cs]e|copying|notice|copyright)([.-]|$)')
    if ($dependency.license_file) {
        $licenseFiles += Get-Item -LiteralPath (Join-Path $crate $dependency.license_file)
    }
    if ($dependency.name -eq 'epaint_default_fonts') {
        $licenseFiles += Get-ChildItem -LiteralPath (Join-Path $crate 'fonts') -File -Filter '*.txt'
    }
    if ($licenseFiles) {
        $destination = Join-Path $licenses "$($dependency.name)-$($dependency.version)"
        New-Item -ItemType Directory -Path $destination | Out-Null
        $licenseFiles | Sort-Object FullName -Unique | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $destination }
    }
}

# Some registry packages deliberately use Unix-epoch file timestamps. ZIP starts in 1980.
$zipEpoch = [datetime]'1980-01-02'
Get-ChildItem -LiteralPath $package -Recurse -File | Where-Object LastWriteTime -lt $zipEpoch |
    ForEach-Object { $_.LastWriteTime = $zipEpoch }
Compress-Archive -LiteralPath $package -DestinationPath $archive -CompressionLevel Optimal
Get-FileHash -Algorithm SHA256 -LiteralPath $archive

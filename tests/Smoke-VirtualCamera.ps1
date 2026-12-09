param([string]$ProbePath)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$ffmpeg = (Get-Command ffmpeg -ErrorAction Stop).Source
if (-not $ProbePath) {
    $manifest = Join-Path $root 'src/OpenWebcam.Desktop/Cargo.toml'
    $buildEvents = @(cargo build --locked --release --manifest-path $manifest --bin output-probe --message-format=json-render-diagnostics | ConvertFrom-Json)
    if ($LASTEXITCODE -ne 0) { throw 'The virtual camera test producer did not build.' }
    $ProbePath = $buildEvents | Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'output-probe' -and $_.executable } |
        Select-Object -Last 1 -ExpandProperty executable
    if (-not $ProbePath) { throw 'Cargo did not report an output-probe executable.' }
}
$probe = (Resolve-Path -LiteralPath $ProbePath).Path

function Read-FrameHash([string]$Crop) {
    $filter = if ($Crop) { @('-vf', "format=bgra,crop=$Crop") } else { @() }
    $output = & $ffmpeg -nostdin -hide_banner -loglevel error -f dshow -rtbufsize 32M -video_size 640x480 -framerate 30 -i 'video=OpenWebcam' @filter -frames:v 1 -pix_fmt bgra -f md5 -
    if ($LASTEXITCODE -ne 0 -or $output -notmatch '^MD5=[0-9a-f]{32}$') {
        throw 'FFmpeg could not read a frame from the installed OpenWebcam device.'
    }
    return $output
}

function Read-AdjustedFrameHash([string]$Effect, [string]$Crop) {
    $process = Start-Process -FilePath $probe -ArgumentList $Effect, '2' -WindowStyle Hidden -PassThru
    try {
        Start-Sleep -Milliseconds 350
        if ($process.HasExited) { throw "The output probe for '$Effect' stopped before publishing." }
        $hash = Read-FrameHash $Crop
        if (-not $process.WaitForExit(3500) -or $process.ExitCode -ne 0) {
            throw "The output probe for '$Effect' did not stop cleanly."
        }
        return $hash
    } finally {
        $process.Dispose()
    }
}

$idle = Read-FrameHash
$baseline = Read-AdjustedFrameHash 'none'
if ($idle -eq $baseline) { throw 'The virtual camera never delivered the test pattern.' }

foreach ($effect in 'zoom', 'pan', 'tilt', 'brightness', 'contrast', 'sharpness', 'saturation', 'mirror') {
    $adjusted = Read-AdjustedFrameHash $effect
    if ($adjusted -eq $baseline -or $adjusted -eq $idle) { throw "'$effect' did not produce a distinct output frame." }
    Write-Output "PASS $effect changed captured DirectShow pixels"
}

# At 1x, the probe's 75-percentage-point adjustments move exactly 96 columns
# and 72 rows. Compare just the overlapping pixels through DirectShow.
$panned = Read-AdjustedFrameHash 'pan' '544:480:0:0'
$referencePan = Read-AdjustedFrameHash 'none' '544:480:96:0'
if ($panned -ne $referencePan) { throw 'Pan changed the size of the captured image.' }
$tilted = Read-AdjustedFrameHash 'tilt' '640:408:0:72'
$referenceTilt = Read-AdjustedFrameHash 'none' '640:408:0:0'
if ($tilted -ne $referenceTilt) { throw 'Tilt changed the size of the captured image.' }
Write-Output 'PASS pan and tilt translated matching DirectShow pixels at 1x'

if ((Read-FrameHash) -ne $idle) { throw 'The output frame did not clear after the producer stopped.' }
Write-Output 'PASS stopping output restored the idle frame'

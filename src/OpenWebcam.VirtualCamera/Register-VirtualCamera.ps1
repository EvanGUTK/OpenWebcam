[CmdletBinding(SupportsShouldProcess)]
param (
    [string] $DllPath,
    [switch] $Unregister
)

$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitProcess) {
    throw 'Run this script in 64-bit PowerShell.'
}

$cameraName = 'OpenWebcam'
$cameraClassId = '{0209D96B-6D6B-416D-8433-05C14A7D85BC}'
$videoCaptureCategory = '{860BB310-5D01-11D0-BD3B-00A0C911CE86}'
$classPath = "Software\Classes\CLSID\$cameraClassId"
$devicePath = "Software\Classes\CLSID\$videoCaptureCategory\Instance\$cameraClassId"
$currentUser = [Microsoft.Win32.Registry]::CurrentUser

if ($Unregister) {
    if ($PSCmdlet.ShouldProcess("$cameraName for the current Windows user", 'Unregister virtual camera')) {
        $currentUser.DeleteSubKeyTree($devicePath, $false)
        $currentUser.DeleteSubKeyTree($classPath, $false)
        Write-Output "$cameraName was unregistered. Restart capture apps to refresh their device lists."
    }
    return
}

if (-not $DllPath) {
    $DllPath = Join-Path $PSScriptRoot 'OpenWebcamVirtualCamera.dll'
}
$dll = Get-Item -LiteralPath $DllPath
if ($dll.PSIsContainer -or $dll.Name -ne 'OpenWebcamVirtualCamera.dll') {
    throw 'Choose the OpenWebcamVirtualCamera.dll built for Windows x64.'
}

if ($PSCmdlet.ShouldProcess("$cameraName for the current Windows user", 'Register virtual camera')) {
    $class = $currentUser.CreateSubKey($classPath)
    try {
        $class.SetValue('', $cameraName)
        $server = $class.CreateSubKey('InprocServer32')
        try {
            $server.SetValue('', $dll.FullName)
            $server.SetValue('ThreadingModel', 'Both')
        } finally {
            $server.Dispose()
        }
    } finally {
        $class.Dispose()
    }

    $device = $currentUser.CreateSubKey($devicePath)
    try {
        $device.SetValue('CLSID', $cameraClassId)
        $device.SetValue('FriendlyName', $cameraName)
    } finally {
        $device.Dispose()
    }

    Write-Output "$cameraName was registered. Restart capture apps to refresh their device lists."
}

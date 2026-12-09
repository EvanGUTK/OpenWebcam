# Windows virtual camera

The x64 DirectShow filter registers as **OpenWebcam** for the current Windows user. Close and reopen capture apps after registering it. Use the 64-bit version of the capture app and run it as the same Windows user. Its installer writes only OpenWebcam's COM and Video Capture Sources entries.

```powershell
cmake -S src/OpenWebcam.VirtualCamera -B build/virtual-camera -A x64
cmake --build build/virtual-camera --config Release --parallel
ctest --test-dir build/virtual-camera -C Release --output-on-failure
& .\src\OpenWebcam.VirtualCamera\Register-VirtualCamera.ps1 -DllPath .\build\virtual-camera\Release\OpenWebcamVirtualCamera.dll
```

Use `Register-VirtualCamera.ps1 -Unregister` to remove the device. Update registration if you move the DLL.

The device publishes RGB32 and RGB24 at 640×480, 1280×720, and 1920×1080. Each size supports 24, 30, and 60 FPS. Capture apps choose the negotiated mode, which defaults to 1280×720 at 30 FPS. The filter fits the editor's output inside that mode, preserving aspect ratio. Pick the same size and frame rate in the capture app to avoid extra scaling or repeated frames.

## Frame transport

The editor creates a Windows memory mapping named `Local\OpenWebcam.Frame.v1` of 8,294,464 bytes and coordinates access with `Local\OpenWebcam.FrameLock.v1`. The editor owns both objects while publishing. The first 64 bytes form the little-endian header.

| Offset | Type | Value |
|--------|------|-------|
| 0 | uint32 | Magic value `0x314D4357` when a complete frame is ready |
| 4 | int32 | Width in pixels, 1–1920 |
| 8 | int32 | Height in pixels, 1–1080 |
| 12 | int32 | Row stride in bytes, exactly four times the width |
| 16 | int64 | Windows uptime in milliseconds (`GetTickCount64`) |
| 24 | uint64 | Frame sequence, incremented from the previous mapped value for each published frame. Zero denotes an older writer that identifies frames by timestamp. |
| 32–63 | bytes | Reserved |

Starting at offset 64, the payload is tightly packed, top-down BGRA32. A producer holds the mutex, clears the magic, writes the frame and its header, and publishes the magic before unlocking. Clear the magic under the mutex on stop. The filter outputs black while the editor is idle or the last frame is more than 1,200 milliseconds old.

## Third-party code

`third_party/directshow` contains Microsoft Corporation's DirectShow Base Classes from [Windows Classic Samples](https://github.com/microsoft/Windows-classic-samples/tree/434f6002bdf9cf9829406c3ff2b33387982d6168/Samples/Win7Samples/multimedia/directshow/baseclasses) at commit `434f6002bdf9cf9829406c3ff2b33387982d6168`. Those files are provided under the [Microsoft MIT license](third_party/directshow/LICENSE). Two member declarations in `transip.h` and `videoctl.h` omit redundant qualifiers for modern MSVC compatibility.

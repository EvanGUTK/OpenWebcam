# OpenWebcam

OpenWebcam is an MIT-licensed Windows camera editor. Adjust your live image in the desktop app and select **OpenWebcam** as a camera in Streamlabs or another DirectShow capture app.

## Run on Windows 11 x64

1. Extract the Windows ZIP to a folder you plan to keep. Run **Install-VirtualCamera.cmd** once as your Windows user.
2. Open **OpenWebcam.exe**. Choose your camera and a capture mode, then select **Start preview**. **Test pattern** lets you try it without a camera attached.
3. Choose the output size and FPS, then select **Start virtual camera**.
4. In Streamlabs Desktop x64, add a **Video Capture Device** and select **OpenWebcam**. If Streamlabs was already open when you installed the camera, restart it to refresh the device list. Match the size and FPS in Streamlabs for an exact mode match.

Audio stays on its own capture device. Add your microphone or capture-card audio separately in Streamlabs. Use **Uninstall-VirtualCamera.cmd** to unregister the device before moving or removing the extracted folder.

### Controls and camera compatibility

- **Image** adjusts the video you see and the video Streamlabs receives. Zoom, pan, tilt, brightness, contrast, sharpness, saturation, and mirror work with any supported input. Pan and tilt keep your chosen zoom. A black margin appears wherever the image moves past the edge of the frame.
- **Device** shows hardware controls the active camera exposes. Depending on the camera, these can include exposure, focus, gain, and white balance with manual and automatic modes. Changes may persist in the camera or its driver.
- **Appearance** offers Camera, Monochrome, Silhouette, and Still image. Choose a local PNG or JPEG to use as a still. Processing runs locally.
- **Capture and output** use independent modes. Input choices come from the camera driver. Output supports 640×480, 1280×720, and 1920×1080 at 24, 30, and 60 FPS. A slower source can produce repeated frames at a higher output rate.

Connect USB webcams directly. For the DJI Osmo Action 4, use a data-capable USB-C cable and select **Webcam** on the camera. For a DSLR or mirrorless camera, use its Windows webcam utility or an HDMI capture card that exposes a DirectShow video device. A few webcams use the generic name **USB Video Device**.

## Build from source

Install the Rust `x86_64-pc-windows-msvc` toolchain, CMake, and Visual Studio Build Tools with Desktop development with C++ and the Windows SDK. In 64-bit Windows PowerShell, run:

```powershell
cmake -S src/OpenWebcam.VirtualCamera -B build/virtual-camera -A x64
cmake --build build/virtual-camera --config Release --parallel
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\src\OpenWebcam.VirtualCamera\Register-VirtualCamera.ps1 -DllPath .\build\virtual-camera\Release\OpenWebcamVirtualCamera.dll
cargo run --locked --release --manifest-path src/OpenWebcam.Desktop/Cargo.toml --bin openwebcam
```

Verify the Rust editor, native filter, and adjustment pixels captured from the installed virtual device:

```powershell
cargo test --locked --manifest-path src/OpenWebcam.Desktop/Cargo.toml
cargo clippy --locked --manifest-path src/OpenWebcam.Desktop/Cargo.toml --all-targets -- -D warnings
ctest --test-dir build/virtual-camera -C Release --output-on-failure
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\tests\Smoke-VirtualCamera.ps1
```

The last check uses FFmpeg and the registered virtual camera. Stop any active OpenWebcam output first. The `-ExecutionPolicy` flag applies to the PowerShell process running the trusted project script. To build the Windows ZIP and print its SHA-256 checksum, run `powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\tools\Build-Release.ps1`. See [virtual camera internals](src/OpenWebcam.VirtualCamera/README.md) and [third-party notices](THIRD-PARTY-NOTICES.md) for component details.

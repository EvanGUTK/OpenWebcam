# Third-party notices

OpenWebcam's source is available under [MIT](LICENSE). Third-party components retain their own licenses.

- **Microsoft DirectShow Base Classes** are vendored from Windows Classic Samples at commit `434f6002bdf9cf9829406c3ff2b33387982d6168`. The [source license](src/OpenWebcam.VirtualCamera/third_party/directshow/LICENSE) is included with the filter.
- **Rust libraries** include `eframe`, `egui`, `image`, and Microsoft's `windows` and `windows-core` bindings. Exact versions are listed in [Cargo.lock](src/OpenWebcam.Desktop/Cargo.lock). The Windows ZIP includes the resolved dependency list and license texts, including the bundled UI fonts' licenses, under `licenses/`.

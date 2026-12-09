mod worker;

use crate::capture::{Control, ControlProperty, Device, Mode};
use crate::editor::Editor;
use crate::frame::OutputFormat;
use crate::processing::{Adjustments, Appearance};
use eframe::egui::{self, TextureHandle, TextureOptions};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use worker::{Command, Event, OutputSettings, Worker};

#[derive(Default)]
pub struct UiModel {
    pub devices: Vec<Device>,
    pub modes: Vec<Mode>,
    pub source: Option<usize>,
    pub mode: Option<usize>,
    pub controls: Vec<Control>,
    pub adjustments: Adjustments,
    pub appearance: Appearance,
    pub still_name: Option<String>,
    pub image_loading: bool,
    pub output: OutputFormat,
    pub capture_active: bool,
    pub output_active: bool,
    pub virtual_installed: bool,
    pub busy: bool,
    pub status: String,
    pub error: Option<String>,
    pub measured_fps: Option<f64>,
}

pub enum Action {
    RefreshDevices,
    SelectSource(Option<usize>),
    SelectMode(usize),
    TogglePreview,
    ToggleOutput,
    ChooseStillImage,
    SetControl {
        property: ControlProperty,
        value: i32,
        automatic: bool,
    },
    RefreshRegistration,
}

pub fn launch() -> eframe::Result<()> {
    launch_editor(None)
}

pub fn launch_editor_probe(screenshot: PathBuf) -> eframe::Result<()> {
    launch_editor(Some(screenshot))
}

fn launch_editor(screenshot: Option<PathBuf>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 750.0])
            .with_min_inner_size([740.0, 560.0]),
        centered: true,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "OpenWebcam",
        options,
        Box::new(move |creation| {
            Editor::configure(&creation.egui_ctx);
            let mut app = DesktopApp::new(&creation.egui_ctx)?;
            app.probe = screenshot.map(EditorProbe::new);
            app.send(Command::RefreshDevices);
            app.send(Command::RefreshRegistration);
            Ok(Box::new(app))
        }),
    )
}

struct DesktopApp {
    editor: Editor,
    worker: Worker,
    model: UiModel,
    preview: Option<TextureHandle>,
    settings: OutputSettings,
    minimized: bool,
    probe: Option<EditorProbe>,
}

impl DesktopApp {
    fn new(ctx: &egui::Context) -> std::io::Result<Self> {
        Ok(Self {
            editor: Editor,
            worker: Worker::spawn(ctx.clone())?,
            model: UiModel {
                busy: true,
                status: "Looking for cameras…".into(),
                ..UiModel::default()
            },
            preview: None,
            settings: OutputSettings::default(),
            minimized: false,
            probe: None,
        })
    }

    fn send(&mut self, command: Command) {
        if self.worker.commands.send(command).is_err() {
            self.model.busy = false;
            self.model.error =
                Some("The camera worker closed. Restart OpenWebcam to reconnect.".into());
        }
    }

    fn action(&mut self, action: Action) {
        self.model.error = None;
        match action {
            Action::RefreshRegistration => self.send(Command::RefreshRegistration),
            Action::RefreshDevices => {
                self.model.busy = true;
                self.send(Command::RefreshDevices);
                self.send(Command::RefreshRegistration);
            }
            Action::SelectSource(index) => {
                self.model.source = index;
                self.model.mode = None;
                self.model.modes.clear();
                self.model.controls.clear();
                self.model.measured_fps = None;
                self.preview = None;
                self.model.busy = true;
                let device = index
                    .and_then(|index| self.model.devices.get(index))
                    .cloned();
                self.send(Command::SelectSource(device));
            }
            Action::SelectMode(index) => {
                self.model.mode = self.model.modes.get(index).map(|_| index);
            }
            Action::TogglePreview => self.toggle_preview(),
            Action::ToggleOutput => {
                self.model.busy = true;
                self.send(Command::SetOutput(!self.model.output_active));
            }
            Action::SetControl {
                property,
                value,
                automatic,
            } => {
                self.send(Command::SetControl {
                    property,
                    value,
                    automatic,
                });
            }
            Action::ChooseStillImage => match pick_image() {
                Ok(Some(path)) => {
                    self.model.image_loading = self.worker.load_image(path).is_ok();
                    if !self.model.image_loading {
                        self.model.error = Some(
                            "The image loader closed. Restart OpenWebcam to try again.".into(),
                        );
                    }
                }
                Ok(None) => {}
                Err(error) => self.model.error = Some(error),
            },
        }
    }

    fn toggle_preview(&mut self) {
        if self.model.capture_active {
            self.model.busy = true;
            self.send(Command::StopPreview);
            return;
        }
        let source = match self.model.source {
            None => None,
            Some(device_index) => {
                let input = self.model.devices.get(device_index).cloned().zip(
                    self.model
                        .mode
                        .and_then(|index| self.model.modes.get(index).cloned()),
                );
                if input.is_none() {
                    self.model.error = Some("Choose an available capture mode.".into());
                    return;
                }
                input
            }
        };
        self.model.busy = true;
        self.model.status = "Starting preview…".into();
        self.send(Command::StartPreview(source));
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Devices(devices) => {
                if let Some(selected) = self
                    .model
                    .source
                    .and_then(|index| self.model.devices.get(index))
                {
                    self.model.source = devices.iter().position(|device| device.id == selected.id);
                    if self.model.source.is_none() {
                        self.model.mode = None;
                        self.model.modes.clear();
                        self.send(Command::StopPreview);
                    }
                }
                self.model.devices = devices;
                self.model.busy = false;
                if !self.model.capture_active {
                    self.model.status = "Choose a source and start preview.".into();
                }
            }
            Event::Modes { modes, device_id } => {
                let selection = self
                    .model
                    .source
                    .and_then(|index| self.model.devices.get(index));
                if selection.map(|device| device.id.as_str()) == device_id.as_deref() {
                    self.model.modes = modes;
                    self.model.mode = self
                        .model
                        .modes
                        .iter()
                        .position(|mode| {
                            mode.width == 1280
                                && mode.height == 720
                                && (mode.fps - 30.0).abs() < 1.0
                        })
                        .or_else(|| (!self.model.modes.is_empty()).then_some(0));
                    self.model.busy = false;
                }
            }
            Event::Preview { enabled, message } => {
                self.model.capture_active = enabled;
                self.model.status = message;
                self.model.busy = false;
                if !enabled {
                    self.preview = None;
                    self.model.controls.clear();
                    self.model.measured_fps = None;
                }
            }
            Event::Output(enabled) => {
                self.model.output_active = enabled;
                self.model.busy = false;
            }
            Event::Registration(installed) => self.model.virtual_installed = installed,
            Event::Controls(controls) => self.model.controls = controls,
            Event::StillImage(result) => {
                self.model.image_loading = false;
                match result {
                    Ok(name) => self.model.still_name = Some(name),
                    Err(error) => self.model.error = Some(error),
                }
            }
            Event::Fps(rate) => self.model.measured_fps = Some(rate),
            Event::Error(error) => {
                self.model.error = Some(error);
                self.model.busy = false;
            }
        }
    }
}

impl eframe::App for DesktopApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let minimized = ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        if self.minimized != minimized {
            self.minimized = minimized;
            self.send(Command::DrawPreview(!minimized));
        }
        while let Ok(event) = self.worker.events.try_recv() {
            self.receive(event);
        }
        if let Some(image) = self
            .worker
            .take_preview()
            .filter(|_| self.model.capture_active)
        {
            if let Some(texture) = &mut self.preview {
                texture.set(image, TextureOptions::LINEAR);
            } else {
                self.preview = Some(ctx.load_texture("preview", image, TextureOptions::LINEAR));
            }
        }
        if let Some(mut probe) = self.probe.take() {
            probe.step(self, ctx);
            self.probe = Some(probe);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        for action in self.editor.show(ui, &mut self.model, self.preview.as_ref()) {
            self.action(action);
        }
        let settings = OutputSettings {
            format: self.model.output,
            appearance: self.model.appearance,
            adjustments: self.model.adjustments,
        };
        if settings != self.settings {
            self.settings = settings;
            self.send(Command::Settings(settings));
        }
    }
}

// The separate output-probe binary can exercise the painted desktop and take a
// screenshot of its synthetic input without opening a physical camera.
struct EditorProbe {
    screenshot: PathBuf,
    started: Instant,
    preview_requested: bool,
    output_requested: bool,
    screenshot_requested: bool,
}

impl EditorProbe {
    fn new(screenshot: PathBuf) -> Self {
        Self {
            screenshot,
            started: Instant::now(),
            preview_requested: false,
            output_requested: false,
            screenshot_requested: false,
        }
    }

    fn step(&mut self, app: &mut DesktopApp, ctx: &egui::Context) {
        if !self.preview_requested && !app.model.busy {
            self.preview_requested = true;
            app.action(Action::TogglePreview);
        }
        if !self.output_requested && app.preview.is_some() && app.model.virtual_installed {
            self.output_requested = true;
            app.action(Action::ToggleOutput);
        }
        if app.model.output_active && !self.screenshot_requested {
            self.screenshot_requested = true;
            let screenshot = self.screenshot.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |image| {
                    let pixels: Vec<_> = image
                        .pixels()
                        .iter()
                        .flat_map(|pixel| pixel.to_array())
                        .collect();
                    match image::save_buffer(
                        &screenshot,
                        &pixels,
                        image.resolution()[0] as u32,
                        image.resolution()[1] as u32,
                        image::ColorType::Rgba8,
                    ) {
                        Ok(()) => println!("Desktop probe saved its active test-pattern preview."),
                        Err(error) => eprintln!("Could not save desktop probe screenshot: {error}"),
                    }
                }),
            ));
        }
        if self.started.elapsed() >= Duration::from_secs(12) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

fn pick_image() -> Result<Option<PathBuf>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows::core::{PWSTR, w};

    let mut file_name = vec![0_u16; 32_768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: w!("Image files (*.png;*.jpg;*.jpeg)\0*.png;*.jpg;*.jpeg\0\0"),
        lpstrFile: PWSTR(file_name.as_mut_ptr()),
        nMaxFile: file_name.len() as u32,
        lpstrTitle: w!("Choose a still image"),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // The dialog writes at most nMaxFile UTF-16 code units to the owned buffer.
    if unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
        let len = file_name
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(file_name.len());
        return Ok(Some(PathBuf::from(OsString::from_wide(&file_name[..len]))));
    }
    let error = unsafe { CommDlgExtendedError() };
    if error.0 == 0 {
        Ok(None)
    } else {
        Err(format!(
            "The image picker could not open (Windows error {}).",
            error.0
        ))
    }
}

pub fn run_probe(effect: &str, duration: Duration) -> Result<(), String> {
    worker::run_probe(effect, duration)
}

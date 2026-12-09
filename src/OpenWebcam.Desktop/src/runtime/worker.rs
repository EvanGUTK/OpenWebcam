use crate::capture::{self, CaptureSession, Control, ControlProperty, Device, Mode};
use crate::frame::{Frame, OutputFormat};
use crate::processing::{Adjustments, Appearance, Processor};
use crate::virtual_camera::{self, Publisher};
use eframe::egui::{self, Color32, ColorImage};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const PREVIEW_WIDTH: u32 = 800;
const PREVIEW_HEIGHT: u32 = 450;
const CAMERA_STALE: Duration = Duration::from_secs(4);
const PUBLISH_HEARTBEAT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputSettings {
    pub format: OutputFormat,
    pub appearance: Appearance,
    pub adjustments: Adjustments,
}

pub enum Command {
    RefreshDevices,
    RefreshRegistration,
    SelectSource(Option<Device>),
    StartPreview(Option<(Device, Mode)>),
    StopPreview,
    DrawPreview(bool),
    SetOutput(bool),
    Settings(OutputSettings),
    SetControl {
        property: ControlProperty,
        value: i32,
        automatic: bool,
    },
    ChooseStillImage(PathBuf),
}

pub enum Event {
    Devices(Vec<Device>),
    Modes {
        device_id: Option<String>,
        modes: Vec<Mode>,
    },
    Preview {
        enabled: bool,
        message: String,
    },
    Registration(bool),
    Output(bool),
    Controls(Vec<Control>),
    StillImage(String),
    Fps(f64),
    Error(String),
}

type LatestPreview = Arc<Mutex<Option<ColorImage>>>;

pub struct Worker {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
    preview: LatestPreview,
}

impl Worker {
    pub fn spawn(ctx: egui::Context) -> std::io::Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let (events, ui_events) = mpsc::channel();
        let preview = LatestPreview::default();
        let render_preview = Arc::clone(&preview);
        thread::Builder::new()
            .name("OpenWebcam frame pipeline".into())
            .spawn(move || {
                Pipeline::new(ctx, events, render_preview).run(receiver);
            })?;
        Ok(Self {
            commands,
            events: ui_events,
            preview,
        })
    }

    pub fn take_preview(&self) -> Option<ColorImage> {
        self.preview.lock().ok()?.take()
    }
}

struct Pipeline {
    ctx: egui::Context,
    events: Sender<Event>,
    preview: LatestPreview,
    live: bool,
    draw_preview: bool,
    settings: OutputSettings,
    capture: Option<CaptureSession>,
    still: Option<Frame>,
    publisher: Option<Publisher>,
    processor: Processor,
    rendered: Frame,
    dirty: bool,
    frame_sequence: Option<u64>,
    last_frame: Instant,
    last_publish: Instant,
    started: Instant,
    fps_start: Instant,
    frames: u32,
}

impl Pipeline {
    fn new(ctx: egui::Context, events: Sender<Event>, preview: LatestPreview) -> Self {
        let now = Instant::now();
        Self {
            ctx,
            events,
            preview,
            live: false,
            draw_preview: true,
            settings: OutputSettings::default(),
            capture: None,
            still: None,
            publisher: None,
            processor: Processor::default(),
            rendered: Frame::default(),
            dirty: true,
            frame_sequence: None,
            last_frame: now,
            last_publish: now,
            started: now,
            fps_start: now,
            frames: 0,
        }
    }

    fn run(mut self, commands: Receiver<Command>) {
        let mut next_frame = Instant::now();
        loop {
            let command = if self.live {
                commands.recv_timeout(next_frame.saturating_duration_since(Instant::now()))
            } else {
                commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match command {
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let now = Instant::now();
            if self.live && now >= next_frame {
                self.render(now);
                let interval =
                    Duration::from_secs_f64(1.0 / f64::from(self.settings.format.fps.clamp(1, 60)));
                next_frame += interval;
                if next_frame < Instant::now() {
                    next_frame = now + interval;
                }
            }
        }
        self.stop_preview();
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::RefreshDevices => match capture::devices() {
                Ok(devices) => self.emit(Event::Devices(devices)),
                Err(error) => self.emit(Event::Error(format!(
                    "Windows could not list cameras. {error}"
                ))),
            },
            Command::RefreshRegistration => {
                self.emit(Event::Registration(virtual_camera::installed()))
            }
            Command::SelectSource(device) => self.select_source(device),
            Command::StartPreview(source) => self.start_preview(source),
            Command::StopPreview => self.stop_preview(),
            Command::DrawPreview(draw) => {
                self.draw_preview = draw;
                self.dirty |= draw;
            }
            Command::SetOutput(enabled) => self.set_output(enabled),
            Command::Settings(settings) => {
                self.settings = settings;
                self.dirty = true;
            }
            Command::SetControl {
                property,
                value,
                automatic,
            } => self.set_control(property, value, automatic),
            Command::ChooseStillImage(path) => match load_still(&path) {
                Ok(still) => {
                    self.still = Some(still);
                    self.dirty = true;
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned();
                    self.emit(Event::StillImage(name));
                }
                Err(error) => self.emit(Event::Error(error)),
            },
        }
    }

    fn select_source(&mut self, device: Option<Device>) {
        self.stop_preview();
        let device_id = device.as_ref().map(|device| device.id.clone());
        let modes = match device.as_ref().map(capture::modes).transpose() {
            Ok(modes) => modes.unwrap_or_default(),
            Err(error) => {
                self.emit(Event::Error(format!(
                    "This device's capture modes could not be read. {error}"
                )));
                Vec::new()
            }
        };
        self.emit(Event::Modes { device_id, modes });
    }

    fn start_preview(&mut self, source: Option<(Device, Mode)>) {
        let message = if let Some((device, mode)) = source {
            match CaptureSession::start(&device, &mode) {
                Ok(session) => {
                    if let Ok(controls) = session.controls() {
                        self.emit(Event::Controls(controls));
                    }
                    self.capture = Some(session);
                    format!("Previewing {}", device.name)
                }
                Err(error) => {
                    self.emit(Event::Preview {
                        enabled: false,
                        message: "Choose a source and start preview.".into(),
                    });
                    self.emit(Event::Error(format!(
                        "Could not open {}. {error}",
                        device.name
                    )));
                    return;
                }
            }
        } else {
            "Previewing the test pattern".into()
        };
        let now = Instant::now();
        self.live = true;
        self.dirty = true;
        self.frame_sequence = None;
        self.last_frame = now;
        self.fps_start = now;
        self.started = now;
        self.frames = 0;
        self.emit(Event::Preview {
            enabled: true,
            message,
        });
    }

    fn stop_preview(&mut self) {
        self.live = false;
        if self.publisher.take().is_some() {
            self.emit(Event::Output(false));
        }
        if let Some(mut capture) = self.capture.take()
            && let Err(error) = capture.stop()
        {
            self.emit(Event::Error(format!(
                "The camera reported an error while stopping. {error}"
            )));
        }
        if let Ok(mut preview) = self.preview.lock() {
            preview.take();
        }
        self.rendered = Frame::default();
        self.emit(Event::Preview {
            enabled: false,
            message: "Choose a source and start preview.".into(),
        });
    }

    fn set_output(&mut self, enabled: bool) {
        if !enabled {
            self.publisher.take();
            self.emit(Event::Output(false));
        } else if !self.live {
            self.emit(Event::Error(
                "Start preview before sending to the virtual camera.".into(),
            ));
        } else if self.publisher.is_none() {
            match Publisher::open() {
                Ok(publisher) => {
                    self.publisher = Some(publisher);
                    self.dirty = true;
                    self.emit(Event::Output(true));
                }
                Err(error) => self.emit(Event::Error(error)),
            }
        }
    }

    fn set_control(&mut self, property: ControlProperty, value: i32, automatic: bool) {
        if let Some(capture) = &self.capture {
            if let Err(error) = capture.set_control(property, value, automatic) {
                self.emit(Event::Error(format!(
                    "The camera rejected that hardware adjustment. {error}"
                )));
            }
            if let Ok(controls) = capture.controls() {
                self.emit(Event::Controls(controls));
            }
        }
    }

    fn render(&mut self, now: Instant) {
        let camera_frame = self.capture.as_ref().and_then(CaptureSession::latest);
        let mut changed = self.capture.is_none();
        if let Some(latest) = &camera_frame
            && self.frame_sequence != Some(latest.sequence)
        {
            self.frame_sequence = Some(latest.sequence);
            self.last_frame = now;
            changed = true;
        }
        let using_still =
            self.settings.appearance == Appearance::StillImage && self.still.is_some();
        if self.capture.is_some()
            && !using_still
            && now.duration_since(self.last_frame) > CAMERA_STALE
        {
            self.stop_preview();
            self.emit(Event::Error(
                "The camera stopped sending frames. Check its connection and restart preview."
                    .into(),
            ));
            return;
        }

        self.update_fps(now, changed);
        let can_render = self.capture.is_none() || camera_frame.is_some() || using_still;
        let needs_render = can_render && (self.dirty || (changed && !using_still));
        if needs_render {
            let source = if using_still {
                self.still.as_ref()
            } else {
                camera_frame.as_ref().map(|latest| latest.frame.as_ref())
            };
            let appearance = if self.settings.appearance == Appearance::StillImage && !using_still {
                Appearance::Camera
            } else {
                self.settings.appearance
            };
            let format = self.settings.format;
            let millis = now.duration_since(self.started).as_millis() as u64;
            self.processor.process_into(
                source,
                &self.settings.adjustments,
                appearance,
                (format.width, format.height),
                millis,
                &mut self.rendered,
            );
            self.dirty = false;
            if self.draw_preview && self.rendered.is_valid() {
                if let Ok(mut preview) = self.preview.lock() {
                    *preview = Some(preview_image(&self.rendered));
                }
                self.ctx.request_repaint();
            }
        }

        if let Some(publisher) = &self.publisher
            && self.rendered.is_valid()
            && (needs_render || now.duration_since(self.last_publish) >= PUBLISH_HEARTBEAT)
        {
            match publisher.publish(&self.rendered) {
                Ok(()) => self.last_publish = now,
                Err(error) => {
                    self.publisher.take();
                    self.emit(Event::Output(false));
                    self.emit(Event::Error(error));
                }
            }
        }
    }

    fn update_fps(&mut self, now: Instant, changed: bool) {
        self.frames += u32::from(changed);
        let elapsed = now.duration_since(self.fps_start);
        if elapsed >= Duration::from_secs(1) {
            self.emit(Event::Fps(f64::from(self.frames) / elapsed.as_secs_f64()));
            self.frames = 0;
            self.fps_start = now;
        }
    }

    fn emit(&self, event: Event) {
        if self.events.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

fn preview_image(frame: &Frame) -> ColorImage {
    let factor = f64::from(frame.width) / f64::from(PREVIEW_WIDTH);
    let factor = factor
        .max(f64::from(frame.height) / f64::from(PREVIEW_HEIGHT))
        .max(1.0);
    let width = (f64::from(frame.width) / factor).round().max(1.0) as usize;
    let height = (f64::from(frame.height) / factor).round().max(1.0) as usize;
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        let row = y * frame.height as usize / height * frame.width as usize;
        for x in 0..width {
            let pixel = (row + x * frame.width as usize / width) * 4;
            pixels.push(Color32::from_rgb(
                frame.bgra[pixel + 2],
                frame.bgra[pixel + 1],
                frame.bgra[pixel],
            ));
        }
    }
    ColorImage::new([width, height], pixels)
}

fn load_still(path: &Path) -> Result<Frame, String> {
    let report =
        |error: &dyn std::fmt::Display| format!("Could not load that PNG or JPEG. {error}");
    let mut reader = image::ImageReader::open(path)
        .map_err(|error| report(&error))?
        .with_guessed_format()
        .map_err(|error| report(&error))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let mut image = reader.decode().map_err(|error| report(&error))?;
    if image.width() > 1920 || image.height() > 1080 {
        image = image.resize(1920, 1080, image::imageops::FilterType::Triangle);
    }
    let mut rgba = image.into_rgba8();
    let (width, height) = rgba.dimensions();
    for pixel in rgba.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let composite = |channel: u8| (u16::from(channel) * u16::from(a) / 255) as u8;
        pixel.0 = [composite(b), composite(g), composite(r), 255];
    }
    Ok(Frame {
        width,
        height,
        bgra: rgba.into_raw(),
    })
}

pub fn run_probe(effect: &str, duration: Duration) -> Result<(), String> {
    let mut settings = Adjustments::default();
    match effect {
        "none" => {}
        "zoom" => settings.zoom = 45,
        "pan" => settings.pan = 75,
        "tilt" => settings.tilt = -75,
        "brightness" => settings.brightness = 60,
        "contrast" => settings.contrast = -65,
        "sharpness" => settings.sharpness = 100,
        "saturation" => settings.saturation = -100,
        "mirror" => settings.mirror = true,
        _ => return Err(format!("Unknown adjustment '{effect}'.")),
    }
    let publisher = Publisher::open()?;
    let mut processor = Processor::default();
    let mut frame = Frame::default();
    processor.process_into(
        None,
        &settings,
        Appearance::Camera,
        (640, 480),
        1000,
        &mut frame,
    );
    publisher.publish(&frame)?;
    println!(
        "Publishing {effect} at 640 × 480. PID {}.",
        std::process::id()
    );
    let expires = Instant::now() + duration;
    while Instant::now() < expires {
        thread::sleep(Duration::from_millis(100));
        publisher.publish(&frame)?;
    }
    Ok(())
}

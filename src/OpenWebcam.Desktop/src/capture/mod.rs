mod controls;
mod graph;
mod pixels;

use std::{
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};

use windows::{
    Win32::Foundation::{E_FAIL, RPC_E_CHANGED_MODE},
    Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    core::{Error, Result},
};

use crate::frame::Frame;
pub use controls::{Control, ControlProperty};
use graph::Graph;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub index: i32,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub format: String,
    interval: i64,
}

#[derive(Clone)]
pub struct LatestFrame {
    pub sequence: u64,
    pub frame: Arc<Frame>,
}

pub fn devices() -> Result<Vec<Device>> {
    let _apartment = ComApartment::enter()?;
    graph::devices()
}

pub fn modes(device: &Device) -> Result<Vec<Mode>> {
    let _apartment = ComApartment::enter()?;
    Graph::open(device)?.modes()
}

type Latest = Arc<Mutex<Option<LatestFrame>>>;

enum Command {
    Controls(mpsc::SyncSender<Vec<Control>>),
    SetControl(ControlProperty, i32, bool, mpsc::SyncSender<Result<()>>),
    Stop,
}

pub struct CaptureSession {
    worker: Option<JoinHandle<()>>,
    commands: mpsc::Sender<Command>,
    latest: Latest,
}

impl CaptureSession {
    pub fn start(device: &Device, mode: &Mode) -> Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let latest = Latest::default();
        let writer = Arc::clone(&latest);
        let device = device.clone();
        let mode = mode.clone();
        let worker = thread::Builder::new()
            .name("OpenWebcam camera".to_owned())
            .spawn(move || {
                let graph = ComApartment::enter().and_then(|apartment| {
                    Graph::open(&device).and_then(|graph| {
                        graph.start(&mode, writer).map(|graph| (apartment, graph))
                    })
                });
                match graph {
                    Ok((_apartment, graph)) => {
                        if ready.send(Ok(())).is_ok() {
                            run_commands(&graph, receiver);
                        }
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })
            .map_err(|error| Error::new(E_FAIL, format!("Start the camera worker: {error}")))?;

        match started.recv() {
            Ok(Ok(())) => Ok(Self {
                worker: Some(worker),
                commands,
                latest,
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                let _ = worker.join();
                Err(worker_closed())
            }
        }
    }

    pub fn latest(&self) -> Option<LatestFrame> {
        self.latest.lock().ok()?.clone()
    }

    pub fn controls(&self) -> Result<Vec<Control>> {
        let (reply, result) = mpsc::sync_channel(1);
        self.commands
            .send(Command::Controls(reply))
            .map_err(|_| worker_closed())?;
        result.recv().map_err(|_| worker_closed())
    }

    pub fn set_control(
        &self,
        property: ControlProperty,
        value: i32,
        automatic: bool,
    ) -> Result<()> {
        let (reply, result) = mpsc::sync_channel(1);
        self.commands
            .send(Command::SetControl(property, value, automatic, reply))
            .map_err(|_| worker_closed())?;
        result.recv().map_err(|_| worker_closed())?
    }

    pub fn stop(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            let _ = self.commands.send(Command::Stop);
            worker.join().map_err(|_| worker_closed())?;
        }
        Ok(())
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn run_commands(graph: &Graph, receiver: mpsc::Receiver<Command>) {
    while let Ok(command) = receiver.recv() {
        match command {
            Command::Controls(reply) => {
                let _ = reply.send(controls::list(graph.camera()));
            }
            Command::SetControl(property, value, automatic, reply) => {
                let _ = reply.send(controls::set(graph.camera(), property, value, automatic));
            }
            Command::Stop => break,
        }
    }
}

fn worker_closed() -> Error {
    Error::new(E_FAIL, "The camera worker is no longer running.")
}

struct ComApartment(bool);

impl ComApartment {
    fn enter() -> Result<Self> {
        // The desktop thread may already have a single-threaded COM apartment.
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        status.ok()?;
        Ok(Self(true))
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            // Each successful initialization must be balanced on its own thread.
            unsafe { CoUninitialize() };
        }
    }
}

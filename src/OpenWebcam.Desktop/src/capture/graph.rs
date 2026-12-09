use std::{
    ffi::c_void,
    mem::{ManuallyDrop, size_of},
    ptr, slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, S_OK, SIZE},
        Media::{
            DirectShow::{
                IAMStreamConfig, IAMVideoControl, IBaseFilter, ICaptureGraphBuilder2,
                ICreateDevEnum, IFilterGraph2, IMediaControl, IPin, PINDIR_OUTPUT,
            },
            MediaFoundation::{
                AM_MEDIA_TYPE, CLSID_CaptureGraphBuilder2, CLSID_FilterGraph,
                CLSID_SystemDeviceEnum, CLSID_VideoInputDeviceCategory,
                FORMAT_VideoInfo as FORMAT_VIDEO_INFO, MEDIATYPE_Video, PIN_CATEGORY_CAPTURE,
                VIDEOINFOHEADER,
            },
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, CreateBindCtx, IBindCtx,
                IMoniker, StructuredStorage::IPropertyBag,
            },
            Variant::{VARIANT, VariantClear},
        },
    },
    core::{
        BOOL, BSTR, Error, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, Result, w,
    },
};
use windows_core::{implement, interface};

use super::{
    Device, Latest, LatestFrame, Mode,
    pixels::{Layout, PixelFormat},
};
use crate::frame::Frame;

const SAMPLE_GRABBER: GUID = GUID::from_u128(0xc1f400a0_3f08_11d3_9f0b_006008039e37);
const NULL_RENDERER: GUID = GUID::from_u128(0xc1f400a4_3f08_11d3_9f0b_006008039e37);
const OPENWEBCAM_FILTER_ID: &str = "{0209D96B-6D6B-416D-8433-05C14A7D85BC}";
const TICKS_PER_SECOND: f64 = 10_000_000.0;
const MAX_FRAME_SIDE: i32 = 4096;
const MAX_CAPABILITIES: i32 = 4096;
const BUFFER_CALLBACK: i32 = 1;

// Windows ships both filters in qedit.dll. The legacy Sample Grabber interfaces
// are absent from current SDK metadata, so declare their established COM ABI here.
#[interface("6B652FFF-11FE-4FCE-92AD-0266B5D7C78F")]
unsafe trait ISampleGrabber: IUnknown {
    fn set_one_shot(&self, one_shot: BOOL) -> HRESULT;
    fn set_media_type(&self, media_type: *const AM_MEDIA_TYPE) -> HRESULT;
    fn get_connected_media_type(&self, media_type: *mut AM_MEDIA_TYPE) -> HRESULT;
    fn set_buffer_samples(&self, buffer: BOOL) -> HRESULT;
    fn get_current_buffer(&self, bytes: *mut i32, buffer: *mut i32) -> HRESULT;
    fn get_current_sample(&self, sample: *mut *mut c_void) -> HRESULT;
    fn set_callback(&self, callback: *mut c_void, method: i32) -> HRESULT;
}

#[interface("0579154A-2B53-4994-B0D0-E773148EFF85")]
unsafe trait ISampleGrabberCB: IUnknown {
    fn sample(&self, time: f64, sample: *mut c_void) -> HRESULT;
    fn buffer(&self, time: f64, frame: *const u8, bytes: i32) -> HRESULT;
}

#[implement(ISampleGrabberCB)]
struct Receiver {
    format: Layout,
    latest: Latest,
    sequence: AtomicU64,
    scratch: Mutex<Vec<u8>>,
}

impl ISampleGrabberCB_Impl for Receiver_Impl {
    unsafe fn sample(&self, _time: f64, _sample: *mut c_void) -> HRESULT {
        S_OK
    }

    unsafe fn buffer(&self, _time: f64, frame: *const u8, bytes: i32) -> HRESULT {
        let maximum = self.format.width as usize * self.format.height as usize * 4 + 256 * 1024;
        if frame.is_null() || bytes <= 0 || bytes as usize > maximum {
            return S_OK;
        }
        let Ok(mut scratch) = self.scratch.try_lock() else {
            return S_OK;
        };
        // The DirectShow buffer remains valid for this callback only.
        let sample = unsafe { slice::from_raw_parts(frame, bytes as usize) };
        if self.format.decode(sample, &mut scratch).is_some()
            && let Ok(mut latest) = self.latest.lock()
        {
            let frame = Arc::new(Frame {
                width: self.format.width,
                height: self.format.height,
                bgra: std::mem::take(&mut *scratch),
            });
            let sequence = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(previous) = latest.replace(LatestFrame { sequence, frame })
                && let Ok(frame) = Arc::try_unwrap(previous.frame)
            {
                *scratch = frame.bgra;
            }
        }
        S_OK
    }
}

struct ActiveGraph {
    control: IMediaControl,
    grabber: ISampleGrabber,
    _receiver: ISampleGrabberCB,
}

impl Drop for ActiveGraph {
    fn drop(&mut self) {
        // Stop drains callbacks before the graph and callback references are released.
        unsafe {
            let _ = self.control.Stop();
            let _ = self.grabber.set_callback(ptr::null_mut(), BUFFER_CALLBACK);
        }
    }
}

pub(super) struct Graph {
    // Drop the active control before the graph's last reference.
    active: Option<ActiveGraph>,
    graph: IFilterGraph2,
    builder: ICaptureGraphBuilder2,
    camera: IBaseFilter,
    pin: IPin,
}

impl Graph {
    pub(super) fn open(device: &Device) -> Result<Self> {
        let (moniker, _) = enumerate()?
            .into_iter()
            .find(|(_, entry)| entry.id.eq_ignore_ascii_case(&device.id))
            .ok_or_else(|| {
                Error::new(E_INVALIDARG, "The selected camera is no longer connected.")
            })?;
        let display_name = BSTR::from(device.name.as_str());
        let name = PCWSTR(display_name.as_ptr());
        // The caller holds the COM apartment for all graph operations.
        unsafe {
            let graph: IFilterGraph2 = context(
                CoCreateInstance(&CLSID_FilterGraph, None, CLSCTX_INPROC_SERVER),
                "Create the capture graph",
            )?;
            let builder: ICaptureGraphBuilder2 = context(
                CoCreateInstance(&CLSID_CaptureGraphBuilder2, None, CLSCTX_INPROC_SERVER),
                "Create the camera builder",
            )?;
            let graph_builder = graph.cast::<windows::Win32::Media::DirectShow::IGraphBuilder>()?;
            context(
                builder.SetFiltergraph(&graph_builder),
                "Attach the camera builder",
            )?;
            let camera = context(
                graph.AddSourceFilterForMoniker(&moniker, None::<&IBindCtx>, name),
                "Open the selected camera",
            )?;
            let pin = context(
                builder.FindPin(
                    &camera,
                    PINDIR_OUTPUT,
                    Some(&PIN_CATEGORY_CAPTURE),
                    Some(&MEDIATYPE_Video),
                    false,
                    0,
                ),
                "Find the camera's video pin",
            )?;
            Ok(Self {
                active: None,
                graph,
                builder,
                camera,
                pin,
            })
        }
    }

    pub(super) fn camera(&self) -> &IBaseFilter {
        &self.camera
    }

    pub(super) fn modes(&self) -> Result<Vec<Mode>> {
        let mut modes = Vec::new();
        self.visit_modes(|mode, _| {
            modes.push(mode);
            Ok(false)
        })?;
        modes.sort_by(|left, right| {
            (right.width * right.height)
                .cmp(&(left.width * left.height))
                .then_with(|| right.fps.total_cmp(&left.fps))
                .then_with(|| left.format.cmp(&right.format))
        });
        modes.dedup_by(|a, b| same_mode(a, b));
        Ok(modes)
    }

    pub(super) fn start(mut self, requested: &Mode, latest: Latest) -> Result<Self> {
        let subtype = self.select_mode(requested)?;
        // Holding these COM objects keeps filters connected for the capture session.
        unsafe {
            let grabber_filter: IBaseFilter = context(
                CoCreateInstance(&SAMPLE_GRABBER, None, CLSCTX_INPROC_SERVER),
                "Create the frame receiver",
            )?;
            let renderer: IBaseFilter = context(
                CoCreateInstance(&NULL_RENDERER, None, CLSCTX_INPROC_SERVER),
                "Create the capture terminal",
            )?;
            context(
                self.graph
                    .AddFilter(&grabber_filter, w!("OpenWebcam frames")),
                "Add the frame receiver",
            )?;
            context(
                self.graph
                    .AddFilter(&renderer, w!("OpenWebcam capture terminal")),
                "Add the capture terminal",
            )?;
            let grabber = grabber_filter.cast::<ISampleGrabber>()?;
            let wanted = AM_MEDIA_TYPE {
                majortype: MEDIATYPE_Video,
                subtype,
                formattype: FORMAT_VIDEO_INFO,
                ..AM_MEDIA_TYPE::default()
            };
            context(
                grabber.set_media_type(&wanted).ok(),
                "Set the receiver pixel format",
            )?;
            context(
                self.builder.RenderStream(
                    Some(&PIN_CATEGORY_CAPTURE),
                    &MEDIATYPE_Video,
                    &self.camera,
                    &grabber_filter,
                    &renderer,
                ),
                "Connect the selected camera mode",
            )?;

            let mut connected = MediaType(AM_MEDIA_TYPE::default());
            context(
                grabber.get_connected_media_type(&mut connected.0).ok(),
                "Read the connected video format",
            )?;
            let actual = Format::read(&connected.0).ok_or_else(|| {
                Error::new(E_FAIL, "The camera negotiated an unsupported frame format.")
            })?;
            let receiver: ISampleGrabberCB = Receiver {
                format: actual.layout,
                latest,
                sequence: AtomicU64::new(0),
                scratch: Mutex::new(Vec::new()),
            }
            .into();
            let control = self.graph.cast::<IMediaControl>()?;
            context(
                grabber
                    .set_callback(receiver.as_raw(), BUFFER_CALLBACK)
                    .ok(),
                "Attach the frame receiver",
            )?;
            self.active = Some(ActiveGraph {
                control: control.clone(),
                grabber,
                _receiver: receiver,
            });
            context(control.Run(), "Start camera capture")?;
        }
        Ok(self)
    }

    fn select_mode(&self, requested: &Mode) -> Result<GUID> {
        let mut selected = None;
        let config = self.pin.cast::<IAMStreamConfig>()?;
        self.visit_modes(|mode, media| {
            if !same_mode(requested, &mode) {
                return Ok(false);
            }
            if mode.interval > 0 {
                media.set_interval(mode.interval);
            }
            // The media type and its format buffer outlive the SetFormat call.
            context(
                unsafe { config.SetFormat(&media.0) },
                "Set the selected camera mode",
            )?;
            selected = Some(media.0.subtype);
            Ok(true)
        })?;
        selected.ok_or_else(|| {
            Error::new(
                E_INVALIDARG,
                "The selected camera mode is no longer available.",
            )
        })
    }

    fn visit_modes(
        &self,
        mut visit: impl FnMut(Mode, &mut MediaType) -> Result<bool>,
    ) -> Result<()> {
        let config = self.pin.cast::<IAMStreamConfig>()?;
        let (mut count, mut capability_bytes) = (0, 0);
        context(
            unsafe { config.GetNumberOfCapabilities(&mut count, &mut capability_bytes) },
            "Read camera modes",
        )?;
        if !(0..=MAX_CAPABILITIES).contains(&count) || !(1..=4096).contains(&capability_bytes) {
            return Err(Error::new(
                E_FAIL,
                "The camera reported an invalid mode table.",
            ));
        }
        let mut capabilities = vec![0_u8; capability_bytes as usize];
        let video_control = self.camera.cast::<IAMVideoControl>().ok();
        for index in 0..count {
            let mut raw = ptr::null_mut();
            // The driver returns a CoTaskMem-allocated media type and writes the announced capability size.
            let status =
                unsafe { config.GetStreamCaps(index, &mut raw, capabilities.as_mut_ptr()) };
            let Some(mut media) = (unsafe { MediaType::take(raw) }) else {
                continue;
            };
            if status.is_err() {
                continue;
            }
            let Some(format) = (unsafe { Format::read(&media.0) }) else {
                continue;
            };
            for interval in self.intervals(video_control.as_ref(), index, &format) {
                if visit(format.mode(index, interval), &mut media)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn intervals(&self, video: Option<&IAMVideoControl>, index: i32, format: &Format) -> Vec<i64> {
        let mut intervals = Vec::new();
        if format.interval > 0 {
            intervals.push(format.interval);
        }
        if let Some(control) = video {
            let size = SIZE {
                cx: format.layout.width as i32,
                cy: format.layout.height as i32,
            };
            let (mut count, mut raw) = (0_i32, ptr::null_mut());
            // The list allocated by the driver is copied before release.
            unsafe {
                if control
                    .GetFrameRateList(&self.pin, index, size, &mut count, &mut raw)
                    .is_ok()
                    && (1..=1000).contains(&count)
                    && !raw.is_null()
                {
                    intervals.extend_from_slice(slice::from_raw_parts(raw, count as usize));
                    co_free(raw);
                    return normalized_intervals(intervals);
                }
                co_free(raw);
            }
        }
        // Frame interval ranges describe bounds, not a list of selectable rates.
        normalized_intervals(intervals)
    }
}

fn normalized_intervals(mut intervals: Vec<i64>) -> Vec<i64> {
    intervals.retain(|interval| *interval > 0);
    intervals.sort_unstable();
    intervals.dedup();
    if intervals.is_empty() {
        intervals.push(0);
    }
    intervals
}

fn same_mode(a: &Mode, b: &Mode) -> bool {
    a.width == b.width && a.height == b.height && a.format == b.format && a.interval == b.interval
}

struct Format {
    layout: Layout,
    interval: i64,
}

impl Format {
    unsafe fn read(raw: &AM_MEDIA_TYPE) -> Option<Self> {
        // The Sample Grabber accepts VideoInfo and rejects VideoInfo2 and negative heights.
        if raw.majortype != MEDIATYPE_Video
            || raw.formattype != FORMAT_VIDEO_INFO
            || raw.pbFormat.is_null()
            || (raw.cbFormat as usize) < size_of::<VIDEOINFOHEADER>()
        {
            return None;
        }
        let layout = PixelFormat::from_guid(raw.subtype)?;
        // Callers keep the matching format buffer alive while inspecting its header.
        let header = unsafe { raw.pbFormat.cast::<VIDEOINFOHEADER>().read_unaligned() };
        let bitmap = header.bmiHeader;
        if !(1..=MAX_FRAME_SIDE).contains(&bitmap.biWidth)
            || !(1..=MAX_FRAME_SIDE).contains(&bitmap.biHeight)
        {
            return None;
        }
        Some(Self {
            layout: Layout {
                width: bitmap.biWidth as u32,
                height: bitmap.biHeight as u32,
                bottom_up: true,
                image_bytes: bitmap.biSizeImage as usize,
                layout,
            },
            interval: header.AvgTimePerFrame,
        })
    }

    fn mode(&self, index: i32, interval: i64) -> Mode {
        let fps = if interval > 0 {
            TICKS_PER_SECOND / interval as f64
        } else {
            0.0
        };
        Mode {
            index,
            width: self.layout.width,
            height: self.layout.height,
            fps,
            format: self.layout.layout.name().to_owned(),
            interval,
        }
    }
}

struct MediaType(AM_MEDIA_TYPE);

impl MediaType {
    unsafe fn take(raw: *mut AM_MEDIA_TYPE) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        // Transfer ownership of the nested format buffer and COM pointer.
        let contents = unsafe { raw.read() };
        unsafe { co_free(raw) };
        Some(Self(contents))
    }

    fn set_interval(&mut self, interval: i64) {
        let offset = std::mem::offset_of!(VIDEOINFOHEADER, AvgTimePerFrame);
        if !self.0.pbFormat.is_null() && self.0.cbFormat as usize >= offset + size_of::<i64>() {
            unsafe {
                self.0
                    .pbFormat
                    .add(offset)
                    .cast::<i64>()
                    .write_unaligned(interval)
            };
        }
    }
}

impl Drop for MediaType {
    fn drop(&mut self) {
        unsafe {
            co_free(self.0.pbFormat);
            ManuallyDrop::drop(&mut self.0.pUnk);
        }
    }
}

pub(super) fn devices() -> Result<Vec<Device>> {
    let mut devices: Vec<_> = enumerate()?.into_iter().map(|(_, entry)| entry).collect();
    devices.sort_by_cached_key(|device| device.name.to_lowercase());
    Ok(devices)
}

fn enumerate() -> Result<Vec<(IMoniker, Device)>> {
    // The system enumerator owns the returned moniker references.
    unsafe {
        let system: ICreateDevEnum = context(
            CoCreateInstance(&CLSID_SystemDeviceEnum, None, CLSCTX_INPROC_SERVER),
            "Create the video device enumerator",
        )?;
        let mut values = None;
        context(
            system.CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &mut values, 0),
            "List capture devices",
        )?;
        let Some(values) = values else {
            return Ok(Vec::new());
        };
        let bind = CreateBindCtx(0)?;
        let mut devices = Vec::new();
        loop {
            let mut slot = [None];
            values.Next(&mut slot, None).ok()?;
            let [Some(moniker)] = slot else { break };
            if let Some(device) = device_properties(&moniker, &bind) {
                devices.push((moniker, device));
            }
        }
        Ok(devices)
    }
}

fn device_properties(moniker: &IMoniker, bind: &IBindCtx) -> Option<Device> {
    unsafe {
        let raw = moniker.GetDisplayName(bind, None::<&IMoniker>).ok()?;
        let id = raw.to_string().ok();
        co_free(raw.0);
        let id = id.filter(|name| !name.is_empty())?;
        if is_own_filter(&id) {
            return None;
        }
        let bag: IPropertyBag = moniker.BindToStorage(bind, None::<&IMoniker>).ok()?;
        let mut value = VARIANT::default();
        let name = bag
            .Read(w!("FriendlyName"), &mut value, None)
            .and_then(|()| BSTR::try_from(&value))
            .ok();
        let _ = VariantClear(&mut value);
        Some(Device {
            id,
            name: name?.to_string(),
        })
    }
}

unsafe fn co_free<T>(value: *mut T) {
    unsafe { CoTaskMemFree(Some(value.cast())) };
}

fn context<T>(result: Result<T>, operation: &str) -> Result<T> {
    result.map_err(|error| Error::new(error.code(), format!("{operation}: {}", error.message())))
}

fn is_own_filter(moniker: &str) -> bool {
    const SOFTWARE_MONIKER: &str = "@device:sw:";
    // Software device monikers identify the registered COM class after the category.
    moniker.rsplit_once('\\').is_some_and(|(category, class)| {
        category
            .get(..SOFTWARE_MONIKER.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(SOFTWARE_MONIKER))
            && class.eq_ignore_ascii_case(OPENWEBCAM_FILTER_ID)
    })
}

#[cfg(test)]
mod tests {
    use windows::Win32::Media::MediaFoundation::{
        FORMAT_VideoInfo2, MEDIASUBTYPE_YUY2, VIDEOINFOHEADER2,
    };

    use super::*;

    #[test]
    fn excludes_registered_filter_by_identity() {
        assert!(is_own_filter(
            "@device:sw:{860BB310-5D01-11D0-BD3B-00A0C911CE86}\\{0209d96b-6d6b-416d-8433-05c14a7d85bc}"
        ));
        assert!(!is_own_filter(
            "@device:sw:{860BB310-5D01-11D0-BD3B-00A0C911CE86}\\{05E6F0DC-FB79-51D0-B740-43539365DC5C}"
        ));
        assert!(!is_own_filter("OpenWebcam"));
    }

    #[test]
    fn rejects_modes_sample_grabber_cannot_accept() {
        let mut header = VIDEOINFOHEADER2::default();
        header.bmiHeader.biWidth = 1920;
        header.bmiHeader.biHeight = 1080;
        let video2 = AM_MEDIA_TYPE {
            majortype: MEDIATYPE_Video,
            subtype: MEDIASUBTYPE_YUY2,
            formattype: FORMAT_VideoInfo2,
            cbFormat: size_of::<VIDEOINFOHEADER2>() as u32,
            pbFormat: ptr::from_mut(&mut header).cast(),
            ..AM_MEDIA_TYPE::default()
        };
        assert!(unsafe { Format::read(&video2) }.is_none());

        let mut header = VIDEOINFOHEADER::default();
        header.bmiHeader.biWidth = 1920;
        header.bmiHeader.biHeight = -1080;
        let top_down = AM_MEDIA_TYPE {
            formattype: FORMAT_VIDEO_INFO,
            cbFormat: size_of::<VIDEOINFOHEADER>() as u32,
            pbFormat: ptr::from_mut(&mut header).cast(),
            ..video2
        };
        assert!(unsafe { Format::read(&top_down) }.is_none());
    }

    #[test]
    fn frame_intervals_keep_only_reported_positive_values() {
        assert_eq!(
            normalized_intervals(vec![0, 333_333, 166_666, 333_333]),
            [166_666, 333_333]
        );
        assert_eq!(normalized_intervals(Vec::new()), [0]);
    }
}

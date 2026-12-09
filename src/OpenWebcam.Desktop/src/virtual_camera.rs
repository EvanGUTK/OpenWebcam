use crate::frame::Frame;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{PCWSTR, w};

const HEADER_BYTES: usize = 64;
const MAX_WIDTH: u32 = 1920;
const MAX_HEIGHT: u32 = 1080;
const MAPPING_BYTES: usize = HEADER_BYTES + MAX_WIDTH as usize * MAX_HEIGHT as usize * 4;
const FRAME_MAGIC: u32 = 0x314D4357;
const WRITER_NAME: PCWSTR = w!("Local\\OpenWebcam.Writer.v1");
const FRAME_NAME: PCWSTR = w!("Local\\OpenWebcam.Frame.v1");
const LOCK_NAME: PCWSTR = w!("Local\\OpenWebcam.FrameLock.v1");
const CAMERA_CLASS: PCWSTR = w!("CLSID\\{0209D96B-6D6B-416D-8433-05C14A7D85BC}\\InprocServer32");
const CAMERA_CATEGORY: PCWSTR = w!(
    "CLSID\\{860BB310-5D01-11D0-BD3B-00A0C911CE86}\\Instance\\{0209D96B-6D6B-416D-8433-05C14A7D85BC}"
);

pub fn installed() -> bool {
    // Both entries are needed for a DirectShow client to find and load the filter.
    registry_string(CAMERA_CATEGORY, w!("FriendlyName")).is_some()
        && registry_string(CAMERA_CLASS, PCWSTR::null())
            .is_some_and(|path| PathBuf::from(path).is_file())
}

fn registry_string(key: PCWSTR, name: PCWSTR) -> Option<std::ffi::OsString> {
    let mut bytes = 0;
    // First obtain the buffer size, then reread the value into owned storage.
    let status = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS || !(2..=64 * 1024).contains(&bytes) || bytes % 2 != 0 {
        return None;
    }
    let mut value = vec![0_u16; bytes as usize / 2];
    let status = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = value
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(value.len());
    Some(std::ffi::OsString::from_wide(&value[..end]))
}

pub struct Publisher {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    lock: OwnedHandle,
    _mapping: OwnedHandle,
    _writer: OwnedHandle,
}

#[derive(PartialEq, Eq)]
pub enum PublishOutcome {
    Published,
    Busy,
}

impl Publisher {
    pub fn open() -> Result<Self, String> {
        if !installed() {
            return Err("Run Install-VirtualCamera.cmd, then check the device again.".into());
        }

        let writer_raw = unsafe { CreateMutexW(None, false, WRITER_NAME) }.map_err(message)?;
        let writer_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let writer = unsafe { OwnedHandle::from_raw_handle(writer_raw.0) };
        if writer_exists {
            return Err("Another OpenWebcam window is already sending video.".into());
        }

        let lock = unsafe {
            CreateMutexW(None, false, LOCK_NAME)
                .map(|handle| OwnedHandle::from_raw_handle(handle.0))
        }
        .map_err(message)?;
        let mapping = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                MAPPING_BYTES as u32,
                FRAME_NAME,
            )
            .map(|handle| OwnedHandle::from_raw_handle(handle.0))
        }
        .map_err(message)?;
        let view = unsafe {
            MapViewOfFile(
                HANDLE(mapping.as_raw_handle()),
                FILE_MAP_WRITE,
                0,
                0,
                MAPPING_BYTES,
            )
        };
        if view.Value.is_null() {
            return Err(message(windows::core::Error::from_thread()));
        }
        Ok(Self {
            view,
            lock,
            _mapping: mapping,
            _writer: writer,
        })
    }

    pub fn publish(&self, frame: &Frame) -> Result<PublishOutcome, String> {
        if !frame.is_valid() || frame.width > MAX_WIDTH || frame.height > MAX_HEIGHT {
            return Err(
                "The rendered frame is outside the virtual camera's supported dimensions.".into(),
            );
        }
        let Some(_lock) = self.acquire(12)? else {
            return Ok(PublishOutcome::Busy);
        };

        // FrameReader.cpp reads these offsets while holding the same named mutex.
        let bytes = self.view.Value.cast::<u8>();
        unsafe {
            bytes.cast::<u32>().write(0);
            bytes.add(4).cast::<u32>().write(frame.width);
            bytes.add(8).cast::<u32>().write(frame.height);
            bytes.add(12).cast::<u32>().write(frame.width * 4);
            bytes.add(16).cast::<u64>().write(GetTickCount64());
            let sequence = bytes.add(24).cast::<u64>();
            sequence.write(sequence.read().wrapping_add(1).max(1));
            ptr::copy_nonoverlapping(
                frame.bgra.as_ptr(),
                bytes.add(HEADER_BYTES),
                frame.bgra.len(),
            );
            bytes.cast::<u32>().write(FRAME_MAGIC);
        }
        Ok(PublishOutcome::Published)
    }

    pub fn clear(&self) {
        if let Ok(Some(_lock)) = self.acquire(120) {
            unsafe { self.view.Value.cast::<u32>().write(0) };
        }
    }

    fn acquire(&self, milliseconds: u32) -> Result<Option<MutexGuard<'_>>, String> {
        let handle = HANDLE(self.lock.as_raw_handle());
        match unsafe { WaitForSingleObject(handle, milliseconds) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(MutexGuard(&self.lock))),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(message(windows::core::Error::from_thread())),
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.clear();
        let _ = unsafe { UnmapViewOfFile(self.view) };
    }
}

struct MutexGuard<'a>(&'a OwnedHandle);

impl Drop for MutexGuard<'_> {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(HANDLE(self.0.as_raw_handle())) };
    }
}

fn message(error: windows::core::Error) -> String {
    format!("Windows virtual camera: {error}")
}

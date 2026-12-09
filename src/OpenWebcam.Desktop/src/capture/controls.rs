use windows::{
    Win32::{
        Foundation::E_INVALIDARG,
        Media::DirectShow::{
            CameraControl_Exposure, CameraControl_Flags_Auto, CameraControl_Flags_Manual,
            CameraControl_Focus, CameraControl_Iris, CameraControl_Pan, CameraControl_Roll,
            CameraControl_Tilt, CameraControl_Zoom, IAMCameraControl, IAMVideoProcAmp, IBaseFilter,
            VideoProcAmp_BacklightCompensation, VideoProcAmp_Brightness, VideoProcAmp_ColorEnable,
            VideoProcAmp_Contrast, VideoProcAmp_Gain, VideoProcAmp_Gamma, VideoProcAmp_Hue,
            VideoProcAmp_Saturation, VideoProcAmp_Sharpness, VideoProcAmp_WhiteBalance,
        },
    },
    core::{Error, Interface, Result},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ControlProperty {
    Camera(i32),
    Video(i32),
}

#[derive(Clone, Debug)]
pub struct Control {
    pub property: ControlProperty,
    pub name: &'static str,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
    pub value: i32,
    pub automatic: bool,
    pub supports_auto: bool,
    pub supports_manual: bool,
}

const CAMERA_PROPERTIES: &[(i32, &str)] = &[
    (CameraControl_Pan.0, "Pan"),
    (CameraControl_Tilt.0, "Tilt"),
    (CameraControl_Roll.0, "Roll"),
    (CameraControl_Zoom.0, "Zoom"),
    (CameraControl_Exposure.0, "Exposure"),
    (CameraControl_Iris.0, "Iris"),
    (CameraControl_Focus.0, "Focus"),
];

const VIDEO_PROPERTIES: &[(i32, &str)] = &[
    (VideoProcAmp_Brightness.0, "Brightness"),
    (VideoProcAmp_Contrast.0, "Contrast"),
    (VideoProcAmp_Hue.0, "Hue"),
    (VideoProcAmp_Saturation.0, "Saturation"),
    (VideoProcAmp_Sharpness.0, "Sharpness"),
    (VideoProcAmp_Gamma.0, "Gamma"),
    (VideoProcAmp_ColorEnable.0, "Color enable"),
    (VideoProcAmp_WhiteBalance.0, "White balance"),
    (
        VideoProcAmp_BacklightCompensation.0,
        "Backlight compensation",
    ),
    (VideoProcAmp_Gain.0, "Gain"),
];

const AUTO: i32 = CameraControl_Flags_Auto.0;
const MANUAL: i32 = CameraControl_Flags_Manual.0;

enum Access {
    Camera(IAMCameraControl),
    Video(IAMVideoProcAmp),
}

impl Access {
    fn supported_properties(&self) -> &'static [(i32, &'static str)] {
        match self {
            Self::Camera(_) => CAMERA_PROPERTIES,
            Self::Video(_) => VIDEO_PROPERTIES,
        }
    }

    fn read(&self, property: i32, name: &'static str) -> Result<Control> {
        let (mut min, mut max, mut step, mut default, mut caps) = (0, 0, 0, 0, 0);
        let (mut value, mut flags) = (0, 0);
        let id = match self {
            Self::Camera(camera) => {
                // All DirectShow pointers here refer to initialized out-parameters.
                unsafe {
                    camera.GetRange(
                        property,
                        &mut min,
                        &mut max,
                        &mut step,
                        &mut default,
                        &mut caps,
                    )?;
                    camera.Get(property, &mut value, &mut flags)?;
                }
                ControlProperty::Camera(property)
            }
            Self::Video(video) => {
                unsafe {
                    video.GetRange(
                        property,
                        &mut min,
                        &mut max,
                        &mut step,
                        &mut default,
                        &mut caps,
                    )?;
                    video.Get(property, &mut value, &mut flags)?;
                }
                ControlProperty::Video(property)
            }
        };
        if min > max || caps & (AUTO | MANUAL) == 0 {
            return Err(invalid_control());
        }

        Ok(Control {
            property: id,
            name,
            min,
            max,
            step: step.max(1),
            default,
            value,
            automatic: flags & AUTO != 0,
            supports_auto: caps & AUTO != 0,
            supports_manual: caps & MANUAL != 0,
        })
    }

    fn set(&self, property: i32, value: i32, automatic: bool) -> Result<()> {
        let name = self
            .supported_properties()
            .iter()
            .find_map(|&(id, name)| (id == property).then_some(name))
            .ok_or_else(invalid_control)?;
        let current = self.read(property, name)?;
        let (requested, flags) = if automatic && current.supports_auto {
            (current.value, AUTO)
        } else if !automatic
            && current.supports_manual
            && (current.min..=current.max).contains(&value)
            && (i64::from(value) - i64::from(current.min)) % i64::from(current.step) == 0
        {
            (value, MANUAL)
        } else {
            return Err(Error::new(
                E_INVALIDARG,
                format!("Choose a supported mode and value for {name}."),
            ));
        };

        unsafe {
            match self {
                Self::Camera(camera) => camera.Set(property, requested, flags),
                Self::Video(video) => video.Set(property, requested, flags),
            }
        }
    }
}

pub(super) fn list(camera: &IBaseFilter) -> Vec<Control> {
    let lens = camera.cast::<IAMCameraControl>().map(Access::Camera).ok();
    let processing = camera.cast::<IAMVideoProcAmp>().map(Access::Video).ok();
    [lens, processing]
        .into_iter()
        .flatten()
        .flat_map(|access| {
            access
                .supported_properties()
                .iter()
                .filter_map(move |&(id, name)| access.read(id, name).ok())
        })
        .collect()
}

pub(super) fn set(
    camera: &IBaseFilter,
    property: ControlProperty,
    value: i32,
    automatic: bool,
) -> Result<()> {
    let (access, id) = match property {
        ControlProperty::Camera(id) => (Access::Camera(camera.cast()?), id),
        ControlProperty::Video(id) => (Access::Video(camera.cast()?), id),
    };
    access.set(id, value, automatic)
}

fn invalid_control() -> Error {
    Error::new(E_INVALIDARG, "This camera does not support the control.")
}

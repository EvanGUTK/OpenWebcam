use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, codecs::jpeg::JpegDecoder};
use windows::{
    Win32::Media::MediaFoundation::{
        MEDIASUBTYPE_MJPG, MEDIASUBTYPE_NV12, MEDIASUBTYPE_RGB24, MEDIASUBTYPE_RGB32,
        MEDIASUBTYPE_UYVY, MEDIASUBTYPE_YUY2,
    },
    core::GUID,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PixelFormat {
    Mjpeg,
    Nv12,
    Bgr24,
    Bgr32,
    Yuy2,
    Uyvy,
}

impl PixelFormat {
    pub(super) fn from_guid(subtype: GUID) -> Option<Self> {
        match subtype {
            MEDIASUBTYPE_MJPG => Some(Self::Mjpeg),
            MEDIASUBTYPE_NV12 => Some(Self::Nv12),
            MEDIASUBTYPE_RGB24 => Some(Self::Bgr24),
            MEDIASUBTYPE_RGB32 => Some(Self::Bgr32),
            MEDIASUBTYPE_YUY2 => Some(Self::Yuy2),
            MEDIASUBTYPE_UYVY => Some(Self::Uyvy),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Mjpeg => "MJPEG",
            Self::Nv12 => "NV12",
            Self::Bgr24 => "RGB24",
            Self::Bgr32 => "RGB32",
            Self::Yuy2 => "YUY2",
            Self::Uyvy => "UYVY",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub width: u32,
    pub height: u32,
    pub bottom_up: bool,
    pub image_bytes: usize,
    pub layout: PixelFormat,
}

impl Layout {
    pub(super) fn decode(self, sample: &[u8], output: &mut Vec<u8>) -> Option<()> {
        // For uncompressed frames, the declared image size includes any row padding.
        // For MJPEG the driver's image size is an upper bound on variable-length samples.
        if self.layout != PixelFormat::Mjpeg && sample.len() < self.image_bytes {
            return None;
        }
        let width = self.width as usize;
        let height = self.height as usize;
        output.resize(width * height * 4, 0);
        match self.layout {
            PixelFormat::Mjpeg => self.decode_jpeg(sample, output),
            PixelFormat::Bgr24 => self.decode_rgb(sample, output, 3),
            PixelFormat::Bgr32 => self.decode_rgb(sample, output, 4),
            PixelFormat::Nv12 => self.decode_nv12(sample, output),
            PixelFormat::Yuy2 => self.decode_packed(sample, output, false),
            PixelFormat::Uyvy => self.decode_packed(sample, output, true),
        }
    }

    fn stride(self, minimum: usize, rows: usize) -> usize {
        if self.image_bytes.is_multiple_of(rows) {
            (self.image_bytes / rows).max(minimum)
        } else {
            minimum
        }
    }

    fn decode_rgb(self, sample: &[u8], output: &mut [u8], channels: usize) -> Option<()> {
        let width = self.width as usize;
        let height = self.height as usize;
        let row_bytes = width * channels;
        let stride = self.stride(row_bytes.next_multiple_of(4), height);
        let sample = sample.get(..stride * height)?;
        for (row, destination) in output.chunks_exact_mut(width * 4).enumerate() {
            let source_row = if self.bottom_up {
                height - 1 - row
            } else {
                row
            };
            let source = &sample[source_row * stride..][..row_bytes];
            for (bgr, pixel) in source
                .chunks_exact(channels)
                .zip(destination.as_chunks_mut::<4>().0)
            {
                pixel.copy_from_slice(&[bgr[0], bgr[1], bgr[2], 255]);
            }
        }
        Some(())
    }

    fn decode_nv12(self, sample: &[u8], output: &mut [u8]) -> Option<()> {
        let width = self.width as usize;
        let height = self.height as usize;
        if (width | height) & 1 != 0 {
            return None;
        }
        let rows = height + height / 2;
        let stride = self.stride(width, rows);
        let (luma, chroma) = sample.get(..stride * rows)?.split_at(height * stride);
        let matrix = YuvMatrix::for_height(self.height);
        for (row, destination) in output.chunks_exact_mut(width * 4).enumerate() {
            let y = &luma[row * stride..][..width];
            let uv = &chroma[row / 2 * stride..][..width];
            for ((lumas, chromas), pixels) in y
                .as_chunks::<2>()
                .0
                .iter()
                .zip(uv.as_chunks::<2>().0)
                .zip(destination.as_chunks_mut::<8>().0)
            {
                matrix.write_pair(pixels, lumas[0], lumas[1], chromas[0], chromas[1]);
            }
        }
        Some(())
    }

    fn decode_packed(self, sample: &[u8], output: &mut [u8], uyvy: bool) -> Option<()> {
        let width = self.width as usize;
        let height = self.height as usize;
        if width & 1 != 0 {
            return None;
        }
        let stride = self.stride(width * 2, height);
        let sample = sample.get(..stride * height)?;
        let matrix = YuvMatrix::for_height(self.height);
        let (y, uv) = if uyvy { (1, 0) } else { (0, 1) };
        for (source, destination) in sample
            .chunks_exact(stride)
            .zip(output.chunks_exact_mut(width * 4))
        {
            for (pair, pixels) in source
                .as_chunks::<4>()
                .0
                .iter()
                .zip(destination.as_chunks_mut::<8>().0)
            {
                matrix.write_pair(pixels, pair[y], pair[y + 2], pair[uv], pair[uv + 2]);
            }
        }
        Some(())
    }

    fn decode_jpeg(self, sample: &[u8], output: &mut [u8]) -> Option<()> {
        let decoder = JpegDecoder::new(Cursor::new(sample)).ok()?;
        if decoder.dimensions() != (self.width, self.height) {
            return None;
        }
        let rgb = DynamicImage::from_decoder(decoder).ok()?.into_rgb8();
        for (source, pixel) in rgb
            .as_raw()
            .as_chunks::<3>()
            .0
            .iter()
            .zip(output.as_chunks_mut::<4>().0)
        {
            pixel.copy_from_slice(&[source[2], source[1], source[0], 255]);
        }
        Some(())
    }
}

struct YuvMatrix {
    blue: i32,
    green_cb: i32,
    green_cr: i32,
    red: i32,
}

impl YuvMatrix {
    fn for_height(height: u32) -> Self {
        // Consumer SD and HD capture devices generally use BT.601 and BT.709 limited range.
        if height >= 720 {
            Self {
                blue: 541,
                green_cb: -55,
                green_cr: -136,
                red: 459,
            }
        } else {
            Self {
                blue: 516,
                green_cb: -100,
                green_cr: -208,
                red: 409,
            }
        }
    }

    fn write_pair(&self, pixels: &mut [u8; 8], first_y: u8, second_y: u8, cb: u8, cr: u8) {
        let cb = i32::from(cb) - 128;
        let cr = i32::from(cr) - 128;
        let blue = self.blue * cb;
        let green = self.green_cb * cb + self.green_cr * cr;
        let red = self.red * cr;
        for (pixel, y) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip([first_y, second_y])
        {
            let luma = (i32::from(y) - 16) * 298;
            let channel = |chroma: i32| ((luma + chroma + 128) >> 8).clamp(0, 255) as u8;
            pixel.copy_from_slice(&[channel(blue), channel(green), channel(red), 255]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(layout: PixelFormat) -> Layout {
        Layout {
            width: 2,
            height: 2,
            bottom_up: false,
            image_bytes: 0,
            layout,
        }
    }

    #[test]
    fn rgb24_bottom_up_reads_padding_and_sets_alpha() {
        let camera = Layout {
            bottom_up: true,
            ..layout(PixelFormat::Bgr24)
        };
        let rows = [255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0];
        let mut output = Vec::new();
        camera.decode(&rows, &mut output).unwrap();
        assert_eq!(&output[..4], &[0, 0, 255, 255]);
        assert_eq!(&output[8..12], &[255, 0, 0, 255]);
        assert!(camera.decode(&rows[..14], &mut output).is_none());
    }

    #[test]
    fn rejects_short_uncompressed_samples_even_if_unpadded_rows_would_fit() {
        let camera = Layout {
            bottom_up: true,
            image_bytes: 24,
            ..layout(PixelFormat::Bgr24)
        };
        let mut output = Vec::new();
        assert!(camera.decode(&[0; 16], &mut output).is_none());
        assert!(camera.decode(&[0; 24], &mut output).is_some());
    }

    #[test]
    fn accepts_variable_length_jpeg_under_the_declared_maximum() {
        use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};

        let camera = Layout {
            image_bytes: 4096,
            ..layout(PixelFormat::Mjpeg)
        };
        let mut encoded = Vec::new();
        JpegEncoder::new(&mut encoded)
            .encode(&[96; 12], 2, 2, ExtendedColorType::Rgb8)
            .unwrap();
        assert!(encoded.len() < camera.image_bytes);
        let mut output = Vec::new();
        assert!(camera.decode(&encoded, &mut output).is_some());
        assert_eq!(output.len(), 16);
    }

    #[test]
    fn yuv_layouts_produce_the_same_neutral_bgra_pixel() {
        let mut output = Vec::new();
        for (format, sample) in [
            (PixelFormat::Nv12, &[16, 235, 16, 235, 128, 128][..]),
            (PixelFormat::Yuy2, &[16, 128, 235, 128, 16, 128, 235, 128]),
            (PixelFormat::Uyvy, &[128, 16, 128, 235, 128, 16, 128, 235]),
        ] {
            layout(format).decode(sample, &mut output).unwrap();
            assert_eq!(&output[..8], &[0, 0, 0, 255, 255, 255, 255, 255]);
        }
    }
}

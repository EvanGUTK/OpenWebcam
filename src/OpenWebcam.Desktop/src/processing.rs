use crate::frame::Frame;

const PIXEL_BYTES: usize = 4;
const MAX_ZOOM_FACTOR: f64 = 4.0;
const PAN_TILT_TRAVEL: f64 = 0.20;
const CHANNEL_MAX: i32 = 255;
const COLOR_SCALE: i32 = 256;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Appearance {
    #[default]
    Camera,
    Monochrome,
    Silhouette,
    StillImage,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Adjustments {
    pub zoom: i32,
    pub pan: i32,
    pub tilt: i32,
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub sharpness: i32,
    pub mirror: bool,
}

/// A reusable, CPU-side pipeline that writes tightly packed top-down BGRA frames.
#[derive(Default)]
pub struct Processor {
    pattern: Frame,
    unsharpened: Vec<u8>,
    columns: Vec<AxisSample>,
}

impl Processor {
    /// `None` produces an animated test pattern. For `StillImage`, pass the
    /// selected image in `source` so it uses the same adjustments as live video.
    pub fn process_into(
        &mut self,
        source: Option<&Frame>,
        adjustments: &Adjustments,
        appearance: Appearance,
        size: (u32, u32),
        time_ms: u64,
        output: &mut Frame,
    ) {
        let (width, height) = size;
        let Some(length) = frame_length(width, height) else {
            output.width = 0;
            output.height = 0;
            output.bgra.clear();
            return;
        };

        let source = match source.filter(|frame| frame.is_valid()) {
            Some(frame) => frame,
            None => {
                make_pattern(&mut self.pattern, width, height, length, time_ms);
                &self.pattern
            }
        };

        output.width = width;
        output.height = height;
        output.bgra.resize(length, 0);

        let sharpness = adjustments.sharpness.clamp(0, 100);
        let destination = if sharpness > 0 {
            self.unsharpened.resize(length, 0);
            &mut self.unsharpened[..]
        } else {
            &mut output.bgra[..]
        };
        let matte = reframe(source, size, adjustments, &mut self.columns, destination);
        adjust_color(destination, adjustments, appearance);

        if sharpness > 0 {
            sharpen(&self.unsharpened, &mut output.bgra, width, sharpness);
        }
        if let Some(matte) = matte {
            matte.paint(&mut output.bgra, width as usize * PIXEL_BYTES);
        }
    }
}

fn frame_length(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(PIXEL_BYTES)
}

#[derive(Clone, Copy)]
struct Crop {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

fn crop_for(source: &Frame, size: (u32, u32), adjustments: &Adjustments) -> Crop {
    let source_width = f64::from(source.width);
    let source_height = f64::from(source.height);
    let aspect = f64::from(size.0) / f64::from(size.1);
    let full_width = source_width.min(source_height * aspect);
    let full_height = full_width / aspect;
    let zoom = 1.0 + (MAX_ZOOM_FACTOR - 1.0) * fraction(adjustments.zoom.clamp(0, 100));
    let width = full_width / zoom;
    let height = full_height / zoom;

    // Keep the same scale while allowing movement at 1×. Uncovered areas are
    // filled after processing, so the background stays black at any brightness.
    let x_travel = ((source_width - width) * 0.5).max(full_width * PAN_TILT_TRAVEL);
    let y_travel = ((source_height - height) * 0.5).max(full_height * PAN_TILT_TRAVEL);
    let offset_x = x_travel * fraction(adjustments.pan.clamp(-100, 100));
    let offset_y = y_travel * fraction(adjustments.tilt.clamp(-100, 100));

    Crop {
        left: (source_width - width) * 0.5 + offset_x,
        top: (source_height - height) * 0.5 + offset_y,
        width,
        height,
    }
}

fn fraction(percent: i32) -> f64 {
    f64::from(percent) / 100.0
}

struct Matte {
    columns: std::ops::Range<usize>,
    rows: std::ops::Range<usize>,
}

impl Matte {
    fn for_crop(source: &Frame, size: (u32, u32), crop: Crop, mirror: bool) -> Option<Self> {
        let (width, height) = size;
        let mut columns = visible_pixels(crop.left, crop.width, source.width, width);
        if mirror {
            columns = (width as usize - columns.end)..(width as usize - columns.start);
        }
        let rows = visible_pixels(crop.top, crop.height, source.height, height);
        if columns == (0..width as usize) && rows == (0..height as usize) {
            None
        } else {
            Some(Self { columns, rows })
        }
    }

    fn paint(&self, frame: &mut [u8], stride: usize) {
        for (index, row) in frame.chunks_exact_mut(stride).enumerate() {
            if self.rows.contains(&index) {
                paint_black(&mut row[..self.columns.start * PIXEL_BYTES]);
                paint_black(&mut row[self.columns.end * PIXEL_BYTES..]);
            } else {
                paint_black(row);
            }
        }
    }
}

fn visible_pixels(origin: f64, extent: f64, source: u32, output: u32) -> std::ops::Range<usize> {
    let scale = extent / f64::from(output);
    let output_edge = |edge: f64| {
        ((edge - origin) / scale - 0.5)
            .ceil()
            .clamp(0.0, f64::from(output)) as usize
    };
    output_edge(0.0)..output_edge(f64::from(source))
}

fn paint_black(bytes: &mut [u8]) {
    let (pixels, _) = bytes.as_chunks_mut::<PIXEL_BYTES>();
    pixels.fill([0, 0, 0, 255]);
}

#[derive(Clone, Copy)]
struct AxisSample {
    near: usize,
    far: usize,
    weight: u32,
}

impl AxisSample {
    fn new(position: f64, length: usize, stride: usize) -> Self {
        let last = length - 1;
        let position = position.clamp(0.0, last as f64);
        let near = position as usize;
        Self {
            near: near * stride,
            far: (near + 1).min(last) * stride,
            weight: ((position - near as f64) * f64::from(COLOR_SCALE)).round() as u32,
        }
    }
}

fn reframe(
    source: &Frame,
    size: (u32, u32),
    adjustments: &Adjustments,
    columns: &mut Vec<AxisSample>,
    destination: &mut [u8],
) -> Option<Matte> {
    let (width, height) = size;
    let input_row = source.width as usize * PIXEL_BYTES;
    let output_row = width as usize * PIXEL_BYTES;
    let same_geometry = source.width == width
        && source.height == height
        && adjustments.zoom <= 0
        && adjustments.pan == 0
        && adjustments.tilt == 0;
    if same_geometry {
        if adjustments.mirror {
            for (input, output) in source
                .bgra
                .chunks_exact(input_row)
                .zip(destination.chunks_exact_mut(output_row))
            {
                let (from, _) = input.as_chunks::<PIXEL_BYTES>();
                let (to, _) = output.as_chunks_mut::<PIXEL_BYTES>();
                for (from, to) in from.iter().rev().zip(to) {
                    *to = *from;
                }
            }
        } else {
            destination.copy_from_slice(&source.bgra);
        }
        return None;
    }

    let crop = crop_for(source, size, adjustments);
    let scale_x = crop.width / f64::from(width);
    let scale_y = crop.height / f64::from(height);
    columns.clear();
    columns.extend((0..width).map(|column| {
        let x = if adjustments.mirror {
            width - 1 - column
        } else {
            column
        };
        let position = crop.left + (f64::from(x) + 0.5) * scale_x - 0.5;
        AxisSample::new(position, source.width as usize, PIXEL_BYTES)
    }));

    for (y, output) in destination.chunks_exact_mut(output_row).enumerate() {
        let position = crop.top + (y as f64 + 0.5) * scale_y - 0.5;
        let rows = AxisSample::new(position, source.height as usize, input_row);
        let upper = &source.bgra[rows.near..rows.near + input_row];
        let lower = &source.bgra[rows.far..rows.far + input_row];
        resample_row(upper, lower, rows.weight, columns, output);
    }
    Matte::for_crop(source, size, crop, adjustments.mirror)
}

fn resample_row(
    upper: &[u8],
    lower: &[u8],
    y_weight: u32,
    columns: &[AxisSample],
    output: &mut [u8],
) {
    let (output, _) = output.as_chunks_mut::<PIXEL_BYTES>();
    for (column, pixel) in columns.iter().zip(output) {
        let (upper_left, upper_right) = (
            read_pixel(upper, column.near),
            read_pixel(upper, column.far),
        );
        let (lower_left, lower_right) = (
            read_pixel(lower, column.near),
            read_pixel(lower, column.far),
        );
        let x_weight = column.weight;
        let weights = [
            (COLOR_SCALE as u32 - x_weight) * (COLOR_SCALE as u32 - y_weight),
            x_weight * (COLOR_SCALE as u32 - y_weight),
            (COLOR_SCALE as u32 - x_weight) * y_weight,
            x_weight * y_weight,
        ];
        for channel in 0..PIXEL_BYTES {
            let value = u32::from(upper_left[channel]) * weights[0]
                + u32::from(upper_right[channel]) * weights[1]
                + u32::from(lower_left[channel]) * weights[2]
                + u32::from(lower_right[channel]) * weights[3];
            pixel[channel] = ((value + 32_768) >> 16) as u8;
        }
    }
}

fn read_pixel(row: &[u8], index: usize) -> &[u8; PIXEL_BYTES] {
    row[index..][..PIXEL_BYTES].try_into().unwrap()
}

fn adjust_color(bytes: &mut [u8], adjustments: &Adjustments, appearance: Appearance) {
    let brightness = adjustments.brightness.clamp(-100, 100);
    let contrast = adjustments.contrast.clamp(-100, 100);
    let saturation = adjustments.saturation.clamp(-100, 100);
    let basic_appearance = matches!(appearance, Appearance::Camera | Appearance::StillImage);
    if brightness == 0 && contrast == 0 && saturation == 0 && basic_appearance {
        return;
    }

    let contrast = if contrast > 0 { contrast * 2 } else { contrast };
    let contrast_scale = 1.0 + fraction(contrast);
    let bias = fraction(brightness) * 128.0;
    let tone: [u8; 256] = std::array::from_fn(|value| {
        let centered = (value as f64 - 127.5) * contrast_scale;
        channel_byte((centered + 127.5 + bias).round() as i32)
    });
    let saturation_scale = COLOR_SCALE + saturation * COLOR_SCALE / 100;
    let (pixels, _) = bytes.as_chunks_mut::<PIXEL_BYTES>();

    if saturation == 0 && basic_appearance {
        for pixel in pixels {
            for channel in &mut pixel[..3] {
                *channel = tone[usize::from(*channel)];
            }
        }
        return;
    }

    for pixel in pixels {
        let blue = i32::from(tone[usize::from(pixel[0])]);
        let green = i32::from(tone[usize::from(pixel[1])]);
        let red = i32::from(tone[usize::from(pixel[2])]);
        let luma = (19 * blue + 183 * green + 54 * red + COLOR_SCALE / 2) / COLOR_SCALE;
        let color = match appearance {
            Appearance::Monochrome => [luma as u8; 3],
            Appearance::Silhouette if luma < 128 => [37, 27, 19],
            Appearance::Silhouette => [226, 231, 235],
            Appearance::Camera | Appearance::StillImage => [blue, green, red].map(|channel| {
                channel_byte(luma + (channel - luma) * saturation_scale / COLOR_SCALE)
            }),
        };
        pixel[..3].copy_from_slice(&color);
    }
}

fn channel_byte(value: i32) -> u8 {
    value.clamp(0, CHANNEL_MAX) as u8
}

fn sharpen(source: &[u8], destination: &mut [u8], width: u32, strength: i32) {
    destination.copy_from_slice(source);
    let row_bytes = width as usize * PIXEL_BYTES;
    let height = source.len() / row_bytes;
    if width < 3 || height < 3 {
        return;
    }

    let scale = strength * COLOR_SCALE / 100;
    for row in 1..height - 1 {
        let start = row * row_bytes + PIXEL_BYTES;
        let end = (row + 1) * row_bytes - PIXEL_BYTES;
        let upper = &source[start - row_bytes..end - row_bytes];
        let lower = &source[start + row_bytes..end + row_bytes];
        let left = &source[start - PIXEL_BYTES..end - PIXEL_BYTES];
        let right = &source[start + PIXEL_BYTES..end + PIXEL_BYTES];
        let center = &source[start..end];
        for (channel, target) in destination[start..end].iter_mut().enumerate() {
            let value = i32::from(center[channel]);
            let adjacent = i32::from(upper[channel])
                + i32::from(lower[channel])
                + i32::from(left[channel])
                + i32::from(right[channel]);
            let detail = (4 * value - adjacent) * scale / (4 * COLOR_SCALE);
            let sharpened = channel_byte(value + detail);
            *target = if channel % PIXEL_BYTES == 3 {
                center[channel]
            } else {
                sharpened
            };
        }
    }
}

fn make_pattern(frame: &mut Frame, width: u32, height: u32, length: usize, time_ms: u64) {
    const BARS: [[u8; 4]; 7] = [
        [191, 191, 191, 255],
        [34, 191, 191, 255],
        [191, 191, 34, 255],
        [34, 191, 34, 255],
        [191, 34, 191, 255],
        [34, 34, 191, 255],
        [191, 34, 34, 255],
    ];
    const MARKER_PERIOD_MS: u64 = 2400;
    frame.width = width;
    frame.height = height;
    frame.bgra.resize(length, 0);
    let width = width as usize;
    let height = height as usize;
    let row_bytes = width * PIXEL_BYTES;
    let (bars, ramp) = frame.bgra.split_at_mut((height * 3 / 4).max(1) * row_bytes);
    fill_pattern_rows(bars, row_bytes, |row| {
        let (pixels, _) = row.as_chunks_mut::<PIXEL_BYTES>();
        for (x, pixel) in pixels.iter_mut().enumerate() {
            *pixel = BARS[x * BARS.len() / width];
        }
    });
    fill_pattern_rows(ramp, row_bytes, |row| {
        let (pixels, _) = row.as_chunks_mut::<PIXEL_BYTES>();
        for (x, pixel) in pixels.iter_mut().enumerate() {
            let value = (x * 255 / width.saturating_sub(1).max(1)) as u8;
            *pixel = [value, value, value, 255];
        }
    });

    let marker_width = (width / 12).max(1);
    let marker_height = (height / 10).max(1);
    let marker_x =
        ((time_ms % MARKER_PERIOD_MS) * (width - marker_width) as u64 / MARKER_PERIOD_MS) as usize;
    let marker_y = (height - marker_height) / 2;
    let marker_area = &mut frame.bgra[marker_y * row_bytes..(marker_y + marker_height) * row_bytes];
    for row in marker_area.chunks_exact_mut(row_bytes) {
        let marker = &mut row[marker_x * PIXEL_BYTES..(marker_x + marker_width) * PIXEL_BYTES];
        let (pixels, _) = marker.as_chunks_mut::<PIXEL_BYTES>();
        for (x, pixel) in pixels.iter_mut().enumerate() {
            let value = if x < marker_width / 2 { 20 } else { 235 };
            *pixel = [value, value, value, 255];
        }
    }
}

fn fill_pattern_rows(bytes: &mut [u8], row_bytes: usize, fill: impl FnOnce(&mut [u8])) {
    if bytes.is_empty() {
        return;
    }
    let (first, rest) = bytes.split_at_mut(row_bytes);
    fill(first);
    for row in rest.chunks_exact_mut(row_bytes) {
        row.copy_from_slice(first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(width: u32, height: u32) -> Frame {
        let mut image = Frame::default();
        make_pattern(
            &mut image,
            width,
            height,
            frame_length(width, height).unwrap(),
            0,
        );
        image
    }

    fn edited(input: &Frame, adjustments: Adjustments, appearance: Appearance) -> Frame {
        let mut output = Frame::default();
        Processor::default().process_into(
            Some(input),
            &adjustments,
            appearance,
            (input.width, input.height),
            0,
            &mut output,
        );
        output
    }

    #[test]
    fn identity_preserves_every_pixel() {
        let mut input = fixture(32, 24);
        input.bgra[3] = 128;
        let output = edited(&input, Adjustments::default(), Appearance::Camera);
        assert_eq!(output.bgra, input.bgra);
        assert_eq!((output.width, output.height), (32, 24));
    }

    #[test]
    fn all_seven_sliders_change_the_picture_individually() {
        let input = fixture(64, 48);
        let (zoom, pan, tilt, brightness, contrast, saturation, sharpness) =
            (50, 75, -75, 35, -50, -100, 100);
        let cases = [
            (
                "Zoom",
                Adjustments {
                    zoom,
                    ..Adjustments::default()
                },
            ),
            (
                "Pan at 1×",
                Adjustments {
                    pan,
                    ..Adjustments::default()
                },
            ),
            (
                "Tilt at 1×",
                Adjustments {
                    tilt,
                    ..Adjustments::default()
                },
            ),
            (
                "Brightness",
                Adjustments {
                    brightness,
                    ..Adjustments::default()
                },
            ),
            (
                "Contrast",
                Adjustments {
                    contrast,
                    ..Adjustments::default()
                },
            ),
            (
                "Saturation",
                Adjustments {
                    saturation,
                    ..Adjustments::default()
                },
            ),
            (
                "Sharpness",
                Adjustments {
                    sharpness,
                    ..Adjustments::default()
                },
            ),
        ];
        for (name, adjustment) in cases {
            let output = edited(&input, adjustment, Appearance::Camera);
            assert_ne!(output.bgra, input.bgra, "{name} did not change any pixels");
            let (pixels, _) = output.bgra.as_chunks::<PIXEL_BYTES>();
            assert!(pixels.iter().all(|pixel| pixel[3] == 255));
        }
    }

    #[test]
    fn pan_and_tilt_move_the_view_without_changing_its_scale() {
        let input = fixture(192, 108);
        for zoom in [0, 25, 100] {
            let neutral = Adjustments {
                zoom,
                ..Adjustments::default()
            };
            let centered = crop_for(&input, (192, 108), &neutral);
            for (pan, tilt) in [(75, -75), (-75, 75)] {
                let shifted = crop_for(
                    &input,
                    (192, 108),
                    &Adjustments {
                        pan,
                        tilt,
                        ..neutral
                    },
                );
                assert!((shifted.left - centered.left) * f64::from(pan) > 0.0);
                assert!((shifted.top - centered.top) * f64::from(tilt) > 0.0);
                assert_eq!(
                    (shifted.width, shifted.height),
                    (centered.width, centered.height)
                );
                assert!((shifted.width / shifted.height - 16.0 / 9.0).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn pan_and_tilt_at_one_times_translate_original_pixels() {
        let input = fixture(20, 20);
        let output = edited(
            &input,
            Adjustments {
                pan: 100,
                tilt: -100,
                ..Adjustments::default()
            },
            Appearance::Camera,
        );
        let (pixels, _) = output.bgra.as_chunks::<PIXEL_BYTES>();
        let (source, _) = input.bgra.as_chunks::<PIXEL_BYTES>();
        for (y, row) in pixels.as_chunks::<20>().0.iter().enumerate() {
            for (x, pixel) in row.iter().enumerate() {
                let expected = if y < 4 || x >= 16 {
                    [0, 0, 0, 255]
                } else {
                    source[(y - 4) * 20 + x + 4]
                };
                assert_eq!(*pixel, expected, "pixel at ({x}, {y})");
            }
        }
    }

    #[test]
    fn mirror_moves_the_matte_and_color_controls_keep_it_black() {
        let input = fixture(20, 20);
        let output = edited(
            &input,
            Adjustments {
                pan: 100,
                mirror: true,
                brightness: 100,
                sharpness: 100,
                ..Adjustments::default()
            },
            Appearance::Silhouette,
        );
        let (pixels, _) = output.bgra.as_chunks::<PIXEL_BYTES>();
        for row in pixels.as_chunks::<20>().0 {
            assert!(row[..4].iter().all(|pixel| *pixel == [0, 0, 0, 255]));
            assert!(row[4..].iter().all(|pixel| *pixel != [0, 0, 0, 255]));
        }
    }

    #[test]
    fn mirror_reverses_columns_without_flipping_rows() {
        let input = fixture(11, 8);
        let output = edited(
            &input,
            Adjustments {
                mirror: true,
                ..Adjustments::default()
            },
            Appearance::Camera,
        );
        let row_bytes = input.width as usize * 4;
        for (before, after) in input
            .bgra
            .chunks_exact(row_bytes)
            .zip(output.bgra.chunks_exact(row_bytes))
        {
            let (before, _) = before.as_chunks::<PIXEL_BYTES>();
            let (after, _) = after.as_chunks::<PIXEL_BYTES>();
            assert!(before.iter().rev().eq(after));
        }
    }

    #[test]
    fn appearance_picker_supplies_distinct_results_and_still_image_uses_input() {
        let input = fixture(19, 13);
        let monochrome = edited(&input, Adjustments::default(), Appearance::Monochrome);
        let silhouette = edited(&input, Adjustments::default(), Appearance::Silhouette);
        let still_image = edited(&input, Adjustments::default(), Appearance::StillImage);
        assert_ne!(monochrome.bgra, silhouette.bgra);
        assert_eq!(still_image.bgra, input.bgra);
        let (gray_pixels, _) = monochrome.bgra.as_chunks::<PIXEL_BYTES>();
        let (silhouette_pixels, _) = silhouette.bgra.as_chunks::<PIXEL_BYTES>();
        assert!(
            gray_pixels
                .iter()
                .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2])
        );
        assert!(
            silhouette_pixels
                .iter()
                .all(|pixel| matches!(&pixel[..3], [37, 27, 19] | [226, 231, 235]))
        );
    }

    #[test]
    fn resampling_preserves_orientation_and_uses_intermediate_colors() {
        let input = Frame {
            width: 2,
            height: 2,
            bgra: vec![
                0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255,
            ],
        };
        let mut output = Frame::default();
        Processor::default().process_into(
            Some(&input),
            &Adjustments::default(),
            Appearance::Camera,
            (3, 3),
            0,
            &mut output,
        );
        let (pixels, _) = output.bgra.as_chunks::<PIXEL_BYTES>();
        assert_eq!(pixels[0], [0, 0, 255, 255]);
        assert_eq!(pixels[4], [128, 128, 128, 255]);
        assert_eq!(pixels[8], [255, 255, 255, 255]);
    }

    #[test]
    fn pattern_animates_deterministically_without_reallocating_output() {
        let mut processor = Processor::default();
        let mut output = Frame::default();
        let size = (48, 24);
        let settings = Adjustments::default();
        processor.process_into(None, &settings, Appearance::Camera, size, 200, &mut output);
        let allocation = output.bgra.as_ptr();
        let initial = output.bgra.clone();
        processor.process_into(None, &settings, Appearance::Camera, size, 900, &mut output);
        assert_eq!(output.bgra.as_ptr(), allocation);
        assert_ne!(output.bgra, initial);
        processor.process_into(None, &settings, Appearance::Camera, size, 200, &mut output);
        assert_eq!(output.bgra, initial);
    }

    #[test]
    fn invalid_frame_falls_back_to_pattern_and_empty_size_clears_output() {
        let bad_frame = Frame {
            width: 4,
            height: 3,
            bgra: vec![1, 2, 3, 4],
        };
        let settings = Adjustments::default();
        let mut processor = Processor::default();
        let mut output = Frame::default();
        processor.process_into(
            Some(&bad_frame),
            &settings,
            Appearance::Camera,
            (4, 3),
            0,
            &mut output,
        );
        assert!(output.is_valid());
        assert_ne!(output.bgra, bad_frame.bgra);
        processor.process_into(None, &settings, Appearance::Camera, (0, 3), 0, &mut output);
        assert_eq!((output.width, output.height), (0, 0));
        assert!(output.bgra.is_empty());
    }
}

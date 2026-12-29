//! Last resort for drivers without a D3D11 video processor. The regular
//! software-encoder fallback still scales and converts on the GPU.

use crate::timing::Size;

/// Precompute a nearest-neighbor projection once per source resize.
pub(crate) struct Conversion {
    xs: Vec<usize>,
    ys: Vec<usize>,
    left: usize,
    top: usize,
    output: Size,
}

impl Conversion {
    pub fn new(input: Size, output: Size) -> Self {
        let active = input.fit(output);
        let (left, top) = active.offset_in(output);
        let positions = |from, to| {
            (0..to)
                .map(|n| ((2 * n + 1) * from / (2 * to)) as usize)
                .collect()
        };
        Self {
            xs: positions(input.width, active.width),
            ys: positions(input.height, active.height),
            left: left as usize,
            top: top as usize,
            output,
        }
    }

    /// Convert BGRA to limited-range BT.709, averaging chroma over 2x2 blocks.
    /// The caller pre-fills the destination with black.
    pub fn write<'a>(&self, nv12: &mut [u8], row: impl Fn(usize) -> &'a [u8]) {
        let stride = self.output.width as usize;
        let width = self.xs.len();
        let (y, uv) = nv12.split_at_mut(stride * self.output.height as usize);
        for (dy, source) in self.ys.as_chunks::<2>().0.iter().enumerate() {
            let rows = source.map(|y| row(y).as_chunks::<4>().0);
            let y0 = (self.top + dy * 2) * stride + self.left;
            let uv0 = (self.top / 2 + dy) * stride + self.left;
            let (upper, lower) = y[y0..].split_at_mut(stride);
            // One horizontal pair in each active row per 2x2 chroma block.
            let [upper, lower, chroma] =
                [upper, lower, &mut uv[uv0..]].map(|line| line[..width].as_chunks_mut::<2>().0);
            for (dx, xs) in self.xs.as_chunks::<2>().0.iter().enumerate() {
                let (mut r, mut g, mut b) = (0, 0, 0);
                let mut luma = |pixel: [u8; 4]| {
                    let [blue, green, red, _] = pixel.map(i32::from);
                    r += red;
                    g += green;
                    b += blue;
                    (16 + ((47 * red + 157 * green + 16 * blue + 128) >> 8)) as u8
                };
                upper[dx] = xs.map(|x| luma(rows[0][x]));
                lower[dx] = xs.map(|x| luma(rows[1][x]));
                chroma[dx][0] = (128 + ((-26 * r - 86 * g + 112 * b + 512) >> 10)) as u8;
                chroma[dx][1] = (128 + ((112 * r - 102 * g - 10 * b + 512) >> 10)) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_range_bt709() {
        let size = Size {
            width: 2,
            height: 2,
        };
        let convert = Conversion::new(size, size);
        for (color, y, u, v) in [
            ([0, 0, 0, 255], 16, 128, 128),
            ([255, 255, 255, 255], 235, 128, 128),
            ([0, 0, 255, 255], 63, 102, 240),
            ([255, 0, 0, 255], 32, 240, 118),
        ] {
            let src = color.repeat(2);
            let mut dst = [0u8; 6];
            convert.write(&mut dst, |_| &src);
            assert_eq!(dst, [y, y, y, y, u, v]);
        }
    }

    #[test]
    fn preserves_letterbox_and_never_reads_row_padding() {
        let convert = Conversion::new(
            Size {
                width: 5,
                height: 5,
            },
            Size {
                width: 8,
                height: 4,
            },
        );
        let mut dst = [16u8; 48];
        dst[32..].fill(128);
        convert.write(&mut dst, |y| {
            assert!(y < 5);
            &[255; 20]
        });
        for row in dst[..32].as_chunks::<8>().0 {
            assert_eq!(row, &[16, 16, 235, 235, 235, 235, 16, 16]);
        }
        assert_eq!(dst[32..], [128; 16]);
    }

    #[test]
    fn matches_scalar_conversion_for_odd_sizes_and_borders() {
        let output = Size {
            width: 14,
            height: 10,
        };
        for (width, height) in [
            (1, 1),
            (1, 9),
            (7, 1),
            (3, 5),
            (14, 10),
            (17, 11),
            (23, 31),
            (53, 13),
        ] {
            let input = Size { width, height };
            let active = input.fit(output);
            let (left, top) = active.offset_in(output);
            let pitch = width as usize * 4 + 7;
            let src: Vec<u8> = (0..pitch * height as usize)
                .map(|n| ((n * 113 + n / 5) % 256) as u8)
                .collect();
            let row = |y: usize| &src[y * pitch..(y + 1) * pitch - 7];
            let luma = (output.width * output.height) as usize;
            let mut actual = vec![16; luma * 3 / 2];
            actual[luma..].fill(128);
            let mut expected = actual.clone();
            Conversion::new(input, output).write(&mut actual, row);

            // Reference uses individual byte offsets and scalar pixel coordinates.
            let pixel = |x: u32, y: u32| {
                let sx = ((x * width + width / 2) / active.width) as usize;
                let sy = ((y * height + height / 2) / active.height) as usize;
                let i = sy * pitch + sx * 4;
                [src[i + 2], src[i + 1], src[i]].map(i32::from)
            };
            for y in (0..active.height).step_by(2) {
                for x in (0..active.width).step_by(2) {
                    let (mut r, mut g, mut b) = (0, 0, 0);
                    for dy in y..y + 2 {
                        for dx in x..x + 2 {
                            let [red, green, blue] = pixel(dx, dy);
                            r += red;
                            g += green;
                            b += blue;
                            let i = ((top + dy) * output.width + left + dx) as usize;
                            expected[i] =
                                (16 + ((47 * red + 157 * green + 16 * blue + 128) >> 8)) as u8;
                        }
                    }
                    let i = luma + ((top + y) / 2 * output.width + left + x) as usize;
                    expected[i] = (128 + ((-26 * r - 86 * g + 112 * b + 512) >> 10)) as u8;
                    expected[i + 1] = (128 + ((112 * r - 102 * g - 10 * b + 512) >> 10)) as u8;
                }
            }
            assert_eq!(actual, expected, "{width}x{height}");
        }
    }
}

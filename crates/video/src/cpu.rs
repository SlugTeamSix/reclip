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
        let positions = |from, to, bytes| {
            (0..to)
                .map(|n| (((2 * n + 1) * from / (2 * to)) * bytes) as usize)
                .collect()
        };
        Self {
            xs: positions(input.width, active.width, 4u32),
            ys: positions(input.height, active.height, 1u32),
            left: left as usize,
            top: top as usize,
            output,
        }
    }

    /// Convert BGRA to limited-range BT.709, averaging chroma over 2x2 blocks.
    /// The caller pre-fills the destination with black.
    pub fn write<'a>(&self, nv12: &mut [u8], row: impl Fn(usize) -> &'a [u8]) {
        let stride = self.output.width as usize;
        let (y, uv) = nv12.split_at_mut(stride * self.output.height as usize);
        for (dy, source) in self.ys.as_chunks::<2>().0.iter().enumerate() {
            let rows = [row(source[0]), row(source[1])];
            let y0 = (self.top + dy * 2) * stride + self.left;
            let uv0 = (self.top / 2 + dy) * stride + self.left;
            for (dx, xs) in self.xs.as_chunks::<2>().0.iter().enumerate() {
                let (mut r, mut g, mut b) = (0, 0, 0);
                for (line, pixels) in rows.iter().enumerate() {
                    for (col, &x) in xs.iter().enumerate() {
                        let br = i32::from(pixels[x]);
                        let gr = i32::from(pixels[x + 1]);
                        let rr = i32::from(pixels[x + 2]);
                        r += rr;
                        g += gr;
                        b += br;
                        y[y0 + line * stride + dx * 2 + col] =
                            (16 + ((47 * rr + 157 * gr + 16 * br + 128) >> 8)) as u8;
                    }
                }
                uv[uv0 + dx * 2] = (128 + ((-26 * r - 86 * g + 112 * b + 512) >> 10)) as u8;
                uv[uv0 + dx * 2 + 1] = (128 + ((112 * r - 102 * g - 10 * b + 512) >> 10)) as u8;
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
}

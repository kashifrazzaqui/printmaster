//! Clean-room RGB→CMYK color separation, GCR/UCR ink limiting, and multi-level halftoning
//! (serpentine Floyd-Steinberg error diffusion + 8x8 Bayer ordered dithering).

use crate::{BjChannelSpec, BjMediaType, BjRasterError};
use printmaster_pwg_raster::{PwgColorSpace, RasterImage};
use serde::{Deserialize, Serialize};

/// Halftoning algorithm applied per CMYK/K channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HalftoneAlgorithm {
    /// Serpentine Floyd-Steinberg error diffusion (smooth photo gradients, minimal artifacts).
    FloydSteinberg,
    /// Deterministic 8x8 Bayer ordered threshold matrix (ultra-fast, crisp line art/text).
    OrderedBayer8x8,
}

/// Clean-room color separation and ink-limit parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorTuning {
    /// Tone gamma applied to CMYK channels (> 1.0 lightens midtones to counter dot gain).
    pub gamma: f32,
    /// Gray Component Replacement strength (`0.0..=1.0`, higher uses more pigment K).
    pub gcr: f32,
    /// Under-Color Removal ratio (`0.0..=1.0`, reduces C/M/Y beneath black).
    pub ucr: f32,
    /// Maximum total C+M+Y+K coverage (`1.0..=4.0`; plain paper ~2.4, glossy ~3.2).
    pub total_ink_limit: f32,
}

impl ColorTuning {
    /// Sensible clean-room defaults tuned for Canon MAXIFY pigment inks per media family.
    pub const fn for_media(media: BjMediaType) -> Self {
        match media {
            BjMediaType::Plain | BjMediaType::Envelope | BjMediaType::Hagaki
            | BjMediaType::HagakiA | BjMediaType::InkJetHagakiA | BjMediaType::HagakiKA => Self {
                gamma: 1.35,
                gcr: 0.90,
                ucr: 0.85,
                total_ink_limit: 2.35,
            },
            BjMediaType::MattePhoto | BjMediaType::HighResPaper | BjMediaType::InkJetHagaki
            | BjMediaType::Label => Self {
                gamma: 1.25,
                gcr: 0.80,
                ucr: 0.75,
                total_ink_limit: 2.80,
            },
            BjMediaType::PhotoPlusGlossyII
            | BjMediaType::PhotoProLuster
            | BjMediaType::PhotoPlusSemiGloss
            | BjMediaType::GlossyPhoto
            | BjMediaType::HagakiK => Self {
                gamma: 1.15,
                gcr: 0.65,
                ucr: 0.65,
                total_ink_limit: 3.15,
            },
        }
    }
}

/// Bit-packed MSB-first plane buffers ready for 16-line `ESC ( F` banding.
///
/// Plane order is `[C, M, Y, K]` when `channel_spec` is CMYK, or `[K]` when `Mono1Bit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantizedPlanes {
    pub width: u32,
    pub height: u32,
    pub channel_spec: BjChannelSpec,
    pub row_bytes: usize,
    /// `1` plane (`[K]`) for `Mono1Bit`, or `4` planes (`[C, M, Y, K]`) for `Cmyk2Bit` / `Cmyk4Bit`.
    pub planes: Vec<Vec<u8>>,
}

impl QuantizedPlanes {
    /// Borrow scanline `y` of plane `plane_idx`.
    pub fn row(&self, plane_idx: usize, y: usize) -> &[u8] {
        let start = y * self.row_bytes;
        &self.planes[plane_idx][start..start + self.row_bytes]
    }
}

/// Standard 8x8 Bayer ordered dithering matrix (`0..64`).
const BAYER_8X8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Separate an `sRGB` or `sGray` image into bit-packed MSB-first CMYK or K planes.
pub fn separate_and_halftone(
    img: &RasterImage,
    spec: BjChannelSpec,
    mono: bool,
    algo: HalftoneAlgorithm,
    tuning: &ColorTuning,
) -> Result<QuantizedPlanes, BjRasterError> {
    if img.width == 0 || img.height == 0 {
        return Err(BjRasterError::InvalidDimensions {
            width: img.width,
            height: img.height,
        });
    }
    let w = img.width as usize;
    let h = img.height as usize;
    let row_bytes = spec.packed_row_bytes(img.width);
    let num_planes = spec.num_planes();
    let max_lvl = (spec.levels() - 1) as i32; // 1 (1-bit), 2 (2-bit), 3 (4-bit)
    let bits = spec.bits_per_pixel();

    let plane_size = row_bytes
        .checked_mul(h)
        .ok_or(BjRasterError::InvalidDimensions {
            width: img.width,
            height: img.height,
        })?;
    let mut planes = vec![vec![0u8; plane_size]; num_planes];

    // Precompute gamma LUT (0..=255 -> 0..=65535 fixed-point ink intensity) for speed.
    let mut gamma_lut = [0u16; 256];
    let gamma = tuning.gamma.clamp(0.4, 3.0);
    for (i, slot) in gamma_lut.iter_mut().enumerate() {
        let norm = (i as f32) / 255.0;
        let corrected = norm.powf(gamma);
        *slot = (corrected * 65535.0).round().clamp(0.0, 65535.0) as u16;
    }

    let gcr = tuning.gcr.clamp(0.0, 1.0);
    let ucr = tuning.ucr.clamp(0.0, 1.0);
    let ink_limit = tuning.total_ink_limit.clamp(1.0, 4.0);

    // Error diffusion buffers (only allocated for Floyd-Steinberg): 2 rows × w per plane, i32 in Q16.
    let mut err_cur = if algo == HalftoneAlgorithm::FloydSteinberg {
        vec![vec![0i32; w]; num_planes]
    } else {
        Vec::new()
    };
    let mut err_nxt = if algo == HalftoneAlgorithm::FloydSteinberg {
        vec![vec![0i32; w]; num_planes]
    } else {
        Vec::new()
    };

    // Temporary per-row continuous intensities in 0..=65535 per active plane.
    let mut row_vals = vec![vec![0u16; w]; num_planes];

    let src_bpp = img.color_space.bytes_per_pixel();
    let src_stride = w * src_bpp;

    for y in 0..h {
        let src_row = &img.pixels[y * src_stride..(y + 1) * src_stride];

        // 1. Color separation for scanline `y` (fast skip when pixel is pure white!).
        if num_planes == 1 {
            // Mono1Bit (K-only).
            let k_row = &mut row_vals[0];
            match img.color_space {
                PwgColorSpace::Sgray => {
                    for x in 0..w {
                        let inv = 255 - src_row[x];
                        k_row[x] = gamma_lut[inv as usize];
                    }
                }
                PwgColorSpace::Srgb => {
                    for x in 0..w {
                        let r = src_row[x * 3];
                        let g = src_row[x * 3 + 1];
                        let b = src_row[x * 3 + 2];
                        if r == 255 && g == 255 && b == 255 {
                            k_row[x] = 0;
                        } else {
                            let luma =
                                ((54u32 * r as u32 + 183u32 * g as u32 + 19u32 * b as u32 + 128)
                                    >> 8) as u8;
                            k_row[x] = gamma_lut[(255 - luma) as usize];
                        }
                    }
                }
            }
        } else {
            // 4-plane CMYK (index 0=C, 1=M, 2=Y, 3=K).
            for x in 0..w {
                let (r, g, b) = match img.color_space {
                    PwgColorSpace::Srgb => (src_row[x * 3], src_row[x * 3 + 1], src_row[x * 3 + 2]),
                    PwgColorSpace::Sgray => {
                        let v = src_row[x];
                        (v, v, v)
                    }
                };
                if r == 255 && g == 255 && b == 255 {
                    row_vals[0][x] = 0;
                    row_vals[1][x] = 0;
                    row_vals[2][x] = 0;
                    row_vals[3][x] = 0;
                    continue;
                }
                if mono || (r == g && g == b) {
                    // Pure neutral gray -> pure pigment K (crisp black text & neutral grays,
                    // also enables cnbao467 K-only ESC ( L optimization!).
                    let luma = if r == g && g == b {
                        r
                    } else {
                        ((54u32 * r as u32 + 183u32 * g as u32 + 19u32 * b as u32 + 128) >> 8) as u8
                    };
                    row_vals[0][x] = 0;
                    row_vals[1][x] = 0;
                    row_vals[2][x] = 0;
                    row_vals[3][x] = gamma_lut[(255 - luma) as usize];
                    continue;
                }

                // Subtractive CMY + GCR/UCR + total ink limit.
                let c0 = (gamma_lut[(255 - r) as usize] as f32) / 65535.0;
                let m0 = (gamma_lut[(255 - g) as usize] as f32) / 65535.0;
                let y0 = (gamma_lut[(255 - b) as usize] as f32) / 65535.0;
                let k_min = c0.min(m0).min(y0);
                let mut k = k_min * gcr;
                let sub = k_min * ucr;
                let mut c = (c0 - sub).max(0.0);
                let mut m = (m0 - sub).max(0.0);
                let mut yy = (y0 - sub).max(0.0);

                let sum = c + m + yy + k;
                if sum > ink_limit {
                    let scale = ink_limit / sum;
                    c *= scale;
                    m *= scale;
                    yy *= scale;
                    k *= scale;
                }

                row_vals[0][x] = (c * 65535.0).round().clamp(0.0, 65535.0) as u16;
                row_vals[1][x] = (m * 65535.0).round().clamp(0.0, 65535.0) as u16;
                row_vals[2][x] = (yy * 65535.0).round().clamp(0.0, 65535.0) as u16;
                row_vals[3][x] = (k * 65535.0).round().clamp(0.0, 65535.0) as u16;
            }
        }

        // 2. Halftone & pack each active plane into MSB-first bitfields.
        for p in 0..num_planes {
            let dst_row = &mut planes[p][y * row_bytes..(y + 1) * row_bytes];
            let src_p = &row_vals[p];

            match algo {
                HalftoneAlgorithm::OrderedBayer8x8 => {
                    let bayer_row = &BAYER_8X8[y & 7];
                    for x in 0..w {
                        let val = src_p[x] as i32;
                        if val == 0 {
                            continue;
                        }
                        // Scaled to [0, max_lvl * 65535], add Bayer threshold in (0..65535).
                        let scaled = val * max_lvl;
                        let thresh = ((bayer_row[x & 7] as i32) * 1024) + 512;
                        let q = ((scaled + thresh) / 65536).clamp(0, max_lvl) as u8;
                        if q != 0 {
                            pack_pixel(dst_row, x, q, bits);
                        }
                    }
                }
                HalftoneAlgorithm::FloydSteinberg => {
                    err_nxt[p].fill(0);
                    let serpentine_rtl = (y & 1) == 1;
                    let step = 65535 / max_lvl;

                    if !serpentine_rtl {
                        for x in 0..w {
                            let val = (src_p[x] as i32) + err_cur[p][x];
                            let q = quantize_fs(val, max_lvl, step);
                            if q != 0 {
                                pack_pixel(dst_row, x, q as u8, bits);
                            }
                            let err = val - q * step;
                            if err != 0 {
                                if x + 1 < w {
                                    err_cur[p][x + 1] += (err * 7) >> 4;
                                }
                                if x > 0 {
                                    err_nxt[p][x - 1] += (err * 3) >> 4;
                                }
                                err_nxt[p][x] += (err * 5) >> 4;
                                if x + 1 < w {
                                    err_nxt[p][x + 1] += err >> 4;
                                }
                            }
                        }
                    } else {
                        for x in (0..w).rev() {
                            let val = (src_p[x] as i32) + err_cur[p][x];
                            let q = quantize_fs(val, max_lvl, step);
                            if q != 0 {
                                pack_pixel(dst_row, x, q as u8, bits);
                            }
                            let err = val - q * step;
                            if err != 0 {
                                if x > 0 {
                                    err_cur[p][x - 1] += (err * 7) >> 4;
                                }
                                if x + 1 < w {
                                    err_nxt[p][x + 1] += (err * 3) >> 4;
                                }
                                err_nxt[p][x] += (err * 5) >> 4;
                                if x > 0 {
                                    err_nxt[p][x - 1] += err >> 4;
                                }
                            }
                        }
                    }
                    std::mem::swap(&mut err_cur[p], &mut err_nxt[p]);
                }
            }
        }
    }

    Ok(QuantizedPlanes {
        width: img.width,
        height: img.height,
        channel_spec: spec,
        row_bytes,
        planes,
    })
}

#[inline]
fn quantize_fs(val: i32, max_lvl: i32, step: i32) -> i32 {
    if val <= 0 {
        return 0;
    }
    ((val + (step >> 1)) / step).clamp(0, max_lvl)
}

#[inline]
fn pack_pixel(dst_row: &mut [u8], x: usize, q: u8, bits: u8) {
    match bits {
        1 => {
            dst_row[x >> 3] |= (q & 1) << (7 - (x & 7));
        }
        2 => {
            dst_row[x >> 2] |= (q & 3) << ((3 - (x & 3)) * 2);
        }
        4 => {
            dst_row[x >> 1] |= (q & 0x0F) << ((1 - (x & 1)) * 4);
        }
        _ => unreachable!("valid BJRaster3 bit depths are 1, 2, or 4"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_emit_zero_ink_on_white_and_pure_k_on_black_text() {
        let mut img = RasterImage::solid_white(16, 4, PwgColorSpace::Srgb).unwrap();
        // Paint pixel (0, 0) solid black and pixel (1, 0) pure cyan.
        img.pixels[0..3].copy_from_slice(&[0, 0, 0]);
        img.pixels[3..6].copy_from_slice(&[0, 255, 255]);

        let tuning = ColorTuning::for_media(BjMediaType::Plain);
        for algo in [
            HalftoneAlgorithm::FloydSteinberg,
            HalftoneAlgorithm::OrderedBayer8x8,
        ] {
            let planes =
                separate_and_halftone(&img, BjChannelSpec::Cmyk2Bit, false, algo, &tuning).unwrap();
            assert_eq!(planes.planes.len(), 4);
            assert_eq!(planes.row_bytes, 4); // 16 px * 2 bits = 32 bits = 4 bytes

            // Pixel 0 (black): K=2 (bits 7..6 = 0b10), C=M=Y=0.
            assert_eq!(planes.row(3, 0)[0] >> 6, 2);
            assert_eq!(planes.row(0, 0)[0] >> 6, 0);
            assert_eq!(planes.row(1, 0)[0] >> 6, 0);
            assert_eq!(planes.row(2, 0)[0] >> 6, 0);

            // Pixel 1 (pure cyan): C=2 (bits 5..4 = 0b10), M=Y=K=0.
            assert_eq!((planes.row(0, 0)[0] >> 4) & 3, 2);
            assert_eq!((planes.row(1, 0)[0] >> 4) & 3, 0);
            assert_eq!((planes.row(2, 0)[0] >> 4) & 3, 0);
            assert_eq!((planes.row(3, 0)[0] >> 4) & 3, 0);

            // Row 3 (all white): zero ink across every plane.
            for p in 0..4 {
                assert!(planes.row(p, 3).iter().all(|&b| b == 0));
            }
        }
    }

    #[test]
    fn should_pack_1bit_and_4bit_msb_first_correctly() {
        let mut img = RasterImage::solid_white(8, 1, PwgColorSpace::Sgray).unwrap();
        // Alternating black/white pixels: 10101010 = 0xAA in 1-bit!
        for x in (0..8).step_by(2) {
            img.pixels[x] = 0;
        }
        let tuning = ColorTuning::for_media(BjMediaType::Plain);
        let p1 = separate_and_halftone(
            &img,
            BjChannelSpec::Mono1Bit,
            true,
            HalftoneAlgorithm::OrderedBayer8x8,
            &tuning,
        )
        .unwrap();
        assert_eq!(p1.planes.len(), 1);
        assert_eq!(p1.row(0, 0), &[0xAA]);

        let p4 = separate_and_halftone(
            &img,
            BjChannelSpec::Cmyk4Bit,
            true,
            HalftoneAlgorithm::OrderedBayer8x8,
            &tuning,
        )
        .unwrap();
        // In 4-bit (levels 0..3): pixel 0 = 3 (hi nibble), pixel 1 = 0 (lo nibble) -> 0x30 repeated!
        assert_eq!(p4.row(3, 0), &[0x30, 0x30, 0x30, 0x30]);
        assert_eq!(p4.row(0, 0), &[0, 0, 0, 0]);
    }
}

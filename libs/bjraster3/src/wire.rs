//! Complete Canon MAXIFY MB5150 `BJRaster3` wire stream encoder and lossless decoder.
//!
//! Emits the exact verified `ESC [ K` + `ESC ( b/d/t/c/p/l/u/v/w/s/q/$/I/J/L/e/F` +
//! trailing `ESC ( e 02 00 00 01` + `0x0C` + `ESC ( b 00` + `ESC @` sequence documented in
//! `docs/protocols/bjraster3.md`.

use crate::{
    BAND_HEIGHT, BjChannelSpec, BjMediaType, BjPageGeometry, BjPageMode, BjQuality, BjRasterError,
    ColorTuning, HalftoneAlgorithm, MB5150_BJ_DPI, QuantizedPlanes, decode_bj_packbits_line,
    encode_bj_packbits_line, separate_and_halftone,
};
use printmaster_pwg_raster::{DuplexRotationPolicy, PaperSize, RasterImage, fit_to_canvas, rotate_180};
use serde::{Deserialize, Serialize};

/// Duplex binding options for a `BJRaster3` print job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BjDuplexMode {
    Off,
    LongEdge,
    ShortEdge,
}

impl BjDuplexMode {
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// Top-level options controlling a `BJRaster3` print job.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BjJobOptions {
    pub paper_size: PaperSize,
    pub media: BjMediaType,
    pub quality: BjQuality,
    pub mono: bool,
    pub duplex: BjDuplexMode,
    pub halftone: HalftoneAlgorithm,
    pub tuning: ColorTuning,
}

impl BjJobOptions {
    /// Construct options using the verified default pigment tuning for `media`.
    pub const fn new(
        paper_size: PaperSize,
        media: BjMediaType,
        quality: BjQuality,
        mono: bool,
        duplex: BjDuplexMode,
        halftone: HalftoneAlgorithm,
    ) -> Self {
        Self {
            paper_size,
            media,
            quality,
            mono,
            duplex,
            halftone,
            tuning: ColorTuning::for_media(media),
        }
    }
}

/// Summary statistics for one encoded `BJRaster3` page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncodedBjPageStats {
    pub page_number: u32,
    pub width: u32,
    pub height: u32,
    pub channel_spec: BjChannelSpec,
    pub total_bands: usize,
    pub skipped_blank_bands: usize,
    pub k_only_bands: usize,
    pub full_cmyk_bands: usize,
    pub wire_bytes: usize,
}

/// Complete encoded `BJRaster3` stream plus per-page encoding statistics.
#[derive(Debug, Clone)]
pub struct EncodedBjJob {
    pub mode: BjPageMode,
    pub bytes: Vec<u8>,
    pub page_stats: Vec<EncodedBjPageStats>,
}

/// Encode one or more raster images into a complete Canon MB5150 `BJRaster3` binary stream.
///
/// The output begins at `ESC [ K 02 00 00 0f` and ends at `ESC ( b 01 00 00` + `ESC @`, ready
/// to be wrapped in IVEC `StartJob` + `VendorCmd(ModeShift, ijmode=1)` ... `EndJob`.
pub fn encode_job(pages: &[RasterImage], opts: &BjJobOptions) -> Result<EncodedBjJob, BjRasterError> {
    if pages.is_empty() {
        return Err(BjRasterError::InvalidPageCount(
            "job must contain at least one page".to_string(),
        ));
    }

    let mode = BjPageMode::resolve(
        opts.paper_size,
        opts.media,
        opts.quality,
        opts.mono,
        opts.duplex.is_enabled(),
    )?;

    let rotation_policy = match opts.duplex {
        BjDuplexMode::LongEdge => DuplexRotationPolicy::CanonIvecOddPages180,
        BjDuplexMode::Off | BjDuplexMode::ShortEdge => DuplexRotationPolicy::None,
    };

    let mut out = Vec::with_capacity(pages.len() * 64 * 1024);
    let mut page_stats = Vec::with_capacity(pages.len());

    // Job start: ESC [ K 02 00 00 0f + ESC ( b 01 00 01 (enable PackBits).
    out.extend_from_slice(&[0x1b, 0x5b, 0x4b, 0x02, 0x00, 0x00, 0x0f]);
    emit_esc(&mut out, b'b', &[0x01]);

    for (idx, src) in pages.iter().enumerate() {
        let page_num = (idx + 1) as u32;
        let is_last = idx + 1 == pages.len();
        let fitted = fit_to_canvas(src, mode.geometry.area_width_px, mode.geometry.area_height_px)?;
        let oriented = if rotation_policy.should_rotate_page(page_num) {
            rotate_180(&fitted)
        } else {
            fitted
        };

        let planes = separate_and_halftone(
            &oriented,
            mode.channel_spec,
            opts.mono,
            opts.halftone,
            &opts.tuning,
        )?;

        let page_start = out.len();
        let stats = encode_quantized_page(&planes, &mode, page_num, is_last, &mut out)?;
        let wire_bytes = out.len() - page_start;
        page_stats.push(EncodedBjPageStats {
            wire_bytes,
            ..stats
        });
    }

    // Job end: ESC ( b 01 00 00 (disable PackBits) + ESC @ (printer reset).
    emit_esc(&mut out, b'b', &[0x00]);
    out.extend_from_slice(&[0x1b, 0x40]);

    Ok(EncodedBjJob {
        mode,
        bytes: out,
        page_stats,
    })
}

/// Encode pre-quantized planes for a single page (useful directly for bit-exact tests).
pub fn encode_quantized_page(
    planes: &QuantizedPlanes,
    mode: &BjPageMode,
    page_number: u32,
    is_last_page: bool,
    out: &mut Vec<u8>,
) -> Result<EncodedBjPageStats, BjRasterError> {
    let start_len = out.len();

    // 1. Page setup commands (exact verified Raster2CanonIJS + BJCommand2 sequence).
    let dpi = MB5150_BJ_DPI.to_be_bytes();
    emit_esc(out, b'd', &[dpi[0], dpi[1], dpi[0], dpi[1]]);
    emit_esc(out, b't', &mode.channel_spec.esc_t_payload());
    emit_esc(out, b'c', &mode.esc_c_payload);
    emit_esc(out, b'p', &mode.geometry.encode_esc_p_payload());
    emit_esc(out, b'l', &mode.esc_l_payload);
    emit_esc(out, b'u', &[u8::from(mode.duplex)]);
    // Verified from Raster2CanonIJS (0x100003998) + cnb_4700.tbl (12, 1001) key 0x54 == 1:
    // MB5150 requires ESC ( v 01 00 00 between ESC ( u and ESC ( w.
    emit_esc(out, b'v', &[0x00]);
    emit_esc(out, b'w', &[mode.esc_w_byte]);
    emit_esc(out, b's', &[u8::from(is_last_page)]);
    // 1-based page counter wrapping 255 -> 1 (matches sub_100003738).
    let page_id = (((page_number - 1) % 255) + 1) as u8;
    emit_esc(out, b'q', &[page_id]);
    if mode.duplex {
        emit_esc(out, b'$', &[0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02]);
    } else {
        emit_esc(out, b'$', &[0x01, 0x00, 0x00, 0x00, 0x00]);
    }

    // 2. Multi-raster mode & 16-line band height (cnbao467 sub_4c84).
    emit_esc(out, b'I', &[0x01]);
    emit_esc(out, b'J', &[BAND_HEIGHT as u8]);

    // 3. Emit 16-line bands with vertical skip (ESC ( e) and dynamic K-only switching (ESC ( L).
    let height = planes.height as usize;
    let total_bands = height.div_ceil(BAND_HEIGHT);
    let mut skipped_blank_bands = 0usize;
    let mut pending_skip = 0usize;
    let mut k_only_bands = 0usize;
    let mut full_cmyk_bands = 0usize;
    let mut current_plane_order: Option<&'static [u8]> = None;
    let mut block_buf = Vec::with_capacity(planes.row_bytes * BAND_HEIGHT + 512);

    for band in 0..total_bands {
        let y0 = band * BAND_HEIGHT;
        let y1 = (y0 + BAND_HEIGHT).min(height);

        let active_order: Option<&'static [u8]> = match planes.channel_spec {
            BjChannelSpec::Mono1Bit => {
                if band_plane_has_ink(planes, 0, y0, y1) {
                    Some(b"K")
                } else {
                    None
                }
            }
            BjChannelSpec::Cmyk2Bit | BjChannelSpec::Cmyk4Bit => {
                let has_cmy = band_plane_has_ink(planes, 0, y0, y1)
                    || band_plane_has_ink(planes, 1, y0, y1)
                    || band_plane_has_ink(planes, 2, y0, y1);
                let has_k = band_plane_has_ink(planes, 3, y0, y1);
                if has_cmy {
                    Some(b"CMYK")
                } else if has_k {
                    Some(b"K")
                } else {
                    None
                }
            }
        };

        let Some(order) = active_order else {
            pending_skip += 1;
            skipped_blank_bands += 1;
            continue;
        };

        if pending_skip > 0 {
            emit_vertical_skip(out, pending_skip);
            pending_skip = 0;
        }

        if current_plane_order != Some(order) {
            emit_esc(out, b'L', order);
            current_plane_order = Some(order);
        }

        if order == b"CMYK" {
            full_cmyk_bands += 1;
            for p in 0..4 {
                emit_band_plane_block(planes, p, y0, y1, &mut block_buf, out)?;
            }
        } else {
            k_only_bands += 1;
            let k_idx = if planes.channel_spec == BjChannelSpec::Mono1Bit {
                0
            } else {
                3
            };
            emit_band_plane_block(planes, k_idx, y0, y1, &mut block_buf, out)?;
        }
    }

    // Verified from Raster2CanonIJS (0x100004a94): unconditionally emit ESC ( e 02 00 00 01
    // immediately before Form Feed (0x0C) so the MB5150 flushes the final raster band and ejects.
    emit_esc(out, b'e', &[0x00, 0x01]);
    // Form feed (end of page).
    out.push(0x0c);

    Ok(EncodedBjPageStats {
        page_number,
        width: planes.width,
        height: planes.height,
        channel_spec: planes.channel_spec,
        total_bands,
        skipped_blank_bands,
        k_only_bands,
        full_cmyk_bands,
        wire_bytes: out.len() - start_len,
    })
}

fn band_plane_has_ink(planes: &QuantizedPlanes, plane_idx: usize, y0: usize, y1: usize) -> bool {
    let start = y0 * planes.row_bytes;
    let end = y1 * planes.row_bytes;
    planes.planes[plane_idx][start..end].iter().any(|&b| b != 0)
}

fn emit_vertical_skip(out: &mut Vec<u8>, mut bands: usize) {
    while bands > 0 {
        let step = bands.min(0x7fff) as u16;
        emit_esc(out, b'e', &step.to_be_bytes());
        bands -= step as usize;
    }
}

fn emit_band_plane_block(
    planes: &QuantizedPlanes,
    plane_idx: usize,
    y0: usize,
    y1: usize,
    block_buf: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> Result<(), BjRasterError> {
    block_buf.clear();
    for y in y0..y1 {
        encode_bj_packbits_line(planes.row(plane_idx, y), block_buf);
    }
    // Pad partial final band to exactly BAND_HEIGHT (16) scanlines with blank lines `0x00 0x80`.
    for _ in (y1 - y0)..BAND_HEIGHT {
        block_buf.push(0x00);
        block_buf.push(0x80);
    }
    let len_u16 =
        u16::try_from(block_buf.len()).map_err(|_| BjRasterError::BlockTooLarge(block_buf.len()))?;
    out.push(0x1b);
    out.push(b'(');
    out.push(b'F');
    out.extend_from_slice(&len_u16.to_le_bytes());
    out.extend_from_slice(block_buf);
    Ok(())
}

fn emit_esc(out: &mut Vec<u8>, cmd: u8, payload: &[u8]) {
    let len = payload.len() as u16;
    out.push(0x1b);
    out.push(b'(');
    out.push(cmd);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(payload);
}

/// Decoded `BJRaster3` page reconstructed losslessly from a wire stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedBjPage {
    pub dpi: (u16, u16),
    pub channel_spec: BjChannelSpec,
    pub esc_c_payload: [u8; 3],
    pub esc_l_payload: [u8; 3],
    pub duplex: bool,
    pub esc_w_byte: Option<u8>,
    pub is_last_page: Option<bool>,
    pub page_id: u8,
    pub band_height: usize,
    pub geometry: BjPageGeometry,
    pub planes: QuantizedPlanes,
}

/// Parse and verify a complete Canon MB5150 `BJRaster3` wire stream back into decoded pages
/// and exact bit-packed CMYK/K raster planes.
pub fn decode_job(stream: &[u8]) -> Result<Vec<DecodedBjPage>, BjRasterError> {
    let mut pos = 0usize;
    let n = stream.len();

    // Expect job init: ESC [ K 02 00 00 {0f|d1}
    if n < 7 || stream[..5] != [0x1b, 0x5b, 0x4b, 0x02, 0x00] {
        return Err(BjRasterError::InvalidWireCommand {
            offset: 0,
            detail: "missing ESC [ K BJRaster3 job header".to_string(),
        });
    }
    pos += 7;

    let mut pages = Vec::new();
    let mut dpi: Option<(u16, u16)> = None;
    let mut channel_spec: Option<BjChannelSpec> = None;
    let mut esc_c: Option<[u8; 3]> = None;
    let mut esc_l: Option<[u8; 3]> = None;
    let mut duplex = false;
    let mut esc_w: Option<u8> = None;
    let mut is_last: Option<bool> = None;
    let mut page_id = 0u8;
    let mut band_height = BAND_HEIGHT;
    let mut geometry: Option<BjPageGeometry> = None;
    let mut plane_order: Vec<u8> = Vec::new();
    let mut cur_planes: Option<QuantizedPlanes> = None;
    let mut cur_band = 0usize;
    let mut plane_cursor = 0usize;

    while pos < n {
        if stream[pos] == 0x0c {
            // Form feed -> finalize page.
            let geom = geometry.ok_or(BjRasterError::InvalidWireCommand {
                offset: pos,
                detail: "Form Feed before ESC ( p geometry".to_string(),
            })?;
            let spec = channel_spec.ok_or(BjRasterError::InvalidWireCommand {
                offset: pos,
                detail: "Form Feed before ESC ( t channel spec".to_string(),
            })?;
            let planes = match cur_planes.take() {
                Some(p) => p,
                None => allocate_blank_planes(&geom, spec),
            };
            pages.push(DecodedBjPage {
                dpi: dpi.unwrap_or((MB5150_BJ_DPI, MB5150_BJ_DPI)),
                channel_spec: spec,
                esc_c_payload: esc_c.unwrap_or([0; 3]),
                esc_l_payload: esc_l.unwrap_or([0; 3]),
                duplex,
                esc_w_byte: esc_w,
                is_last_page: is_last,
                page_id,
                band_height,
                geometry: geom,
                planes,
            });
            cur_band = 0;
            plane_cursor = 0;
            plane_order.clear();
            pos += 1;
            continue;
        }

        if pos + 2 <= n && stream[pos] == 0x1b && stream[pos + 1] == b'@' {
            pos += 2;
            continue;
        }

        if pos + 5 > n || stream[pos] != 0x1b || stream[pos + 1] != b'(' {
            return Err(BjRasterError::InvalidWireCommand {
                offset: pos,
                detail: format!("unexpected byte 0x{:02x}", stream[pos]),
            });
        }
        let cmd = stream[pos + 2];
        let plen = u16::from_le_bytes([stream[pos + 3], stream[pos + 4]]) as usize;
        if pos + 5 + plen > n {
            return Err(BjRasterError::UnexpectedEof(
                "truncated ESC ( command payload",
            ));
        }
        let payload = &stream[pos + 5..pos + 5 + plen];
        let cmd_off = pos;
        pos += 5 + plen;

        match cmd {
            b'b' | b'I' | b'$' => {}
            b'd' => {
                if plen != 4 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( d must be 4 bytes".to_string(),
                    });
                }
                dpi = Some((
                    u16::from_be_bytes([payload[0], payload[1]]),
                    u16::from_be_bytes([payload[2], payload[3]]),
                ));
            }
            b't' => {
                channel_spec = Some(BjChannelSpec::from_esc_t_payload(payload)?);
            }
            b'c' => {
                if plen != 3 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( c must be 3 bytes".to_string(),
                    });
                }
                esc_c = Some([payload[0], payload[1], payload[2]]);
            }
            b'p' => {
                geometry = Some(BjPageGeometry::decode_esc_p_payload(payload)?);
            }
            b'l' => {
                if plen != 3 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( l must be 3 bytes".to_string(),
                    });
                }
                esc_l = Some([payload[0], payload[1], payload[2]]);
            }
            b'u' => {
                duplex = payload.first().copied().unwrap_or(0) != 0;
            }
            b'v' => {
                if plen != 1 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( v must be 1 byte".to_string(),
                    });
                }
            }
            b'w' => {
                esc_w = payload.first().copied();
            }
            b's' => {
                is_last = payload.first().map(|&b| b != 0);
            }
            b'q' => {
                page_id = payload.first().copied().unwrap_or(0);
            }
            b'J' => {
                band_height = payload.first().copied().unwrap_or(BAND_HEIGHT as u8) as usize;
                if band_height == 0 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( J band height must be non-zero".to_string(),
                    });
                }
            }
            b'L' => {
                if plane_cursor != 0 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( L switched planes mid-band".to_string(),
                    });
                }
                plane_order = payload.to_vec();
            }
            b'e' => {
                if plen != 2 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( e must be 2 bytes".to_string(),
                    });
                }
                if plane_cursor != 0 {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( e skip appeared mid-band".to_string(),
                    });
                }
                let skip = u16::from_be_bytes([payload[0], payload[1]]) as usize;
                cur_band += skip;
            }
            b'F' => {
                let geom = geometry.ok_or(BjRasterError::InvalidWireCommand {
                    offset: cmd_off,
                    detail: "ESC ( F before ESC ( p".to_string(),
                })?;
                let spec = channel_spec.ok_or(BjRasterError::InvalidWireCommand {
                    offset: cmd_off,
                    detail: "ESC ( F before ESC ( t".to_string(),
                })?;
                if plane_order.is_empty() {
                    return Err(BjRasterError::InvalidWireCommand {
                        offset: cmd_off,
                        detail: "ESC ( F before ESC ( L plane order".to_string(),
                    });
                }
                let planes = cur_planes.get_or_insert_with(|| allocate_blank_planes(&geom, spec));
                let color_byte = plane_order[plane_cursor];
                let plane_idx = match (spec, color_byte) {
                    (BjChannelSpec::Mono1Bit, b'K') => 0,
                    (BjChannelSpec::Cmyk2Bit | BjChannelSpec::Cmyk4Bit, b'C') => 0,
                    (BjChannelSpec::Cmyk2Bit | BjChannelSpec::Cmyk4Bit, b'M') => 1,
                    (BjChannelSpec::Cmyk2Bit | BjChannelSpec::Cmyk4Bit, b'Y') => 2,
                    (BjChannelSpec::Cmyk2Bit | BjChannelSpec::Cmyk4Bit, b'K') => 3,
                    _ => {
                        return Err(BjRasterError::InvalidWireCommand {
                            offset: cmd_off,
                            detail: format!("unexpected plane byte 0x{color_byte:02x}"),
                        });
                    }
                };

                let mut fpos = 0usize;
                for dy in 0..band_height {
                    let (row, consumed) = decode_bj_packbits_line(&payload[fpos..], planes.row_bytes)?;
                    fpos += consumed;
                    let y = cur_band * band_height + dy;
                    if y < planes.height as usize {
                        let dst_start = y * planes.row_bytes;
                        planes.planes[plane_idx][dst_start..dst_start + planes.row_bytes]
                            .copy_from_slice(&row);
                    }
                }
                if fpos != payload.len() {
                    return Err(BjRasterError::InvalidPackBits(format!(
                        "ESC ( F had {} trailing bytes after {band_height} lines",
                        payload.len() - fpos
                    )));
                }

                plane_cursor += 1;
                if plane_cursor == plane_order.len() {
                    plane_cursor = 0;
                    cur_band += 1;
                }
            }
            other => {
                return Err(BjRasterError::InvalidWireCommand {
                    offset: cmd_off,
                    detail: format!("unrecognized ESC ( command 0x{other:02x}"),
                });
            }
        }
    }

    if pages.is_empty() {
        return Err(BjRasterError::UnexpectedEof("stream contained 0 pages"));
    }

    Ok(pages)
}

fn allocate_blank_planes(geom: &BjPageGeometry, spec: BjChannelSpec) -> QuantizedPlanes {
    let row_bytes = spec.packed_row_bytes(geom.area_width_px);
    let plane_len = row_bytes * (geom.area_height_px as usize);
    QuantizedPlanes {
        width: geom.area_width_px,
        height: geom.area_height_px,
        channel_spec: spec,
        row_bytes,
        planes: vec![vec![0u8; plane_len]; spec.num_planes()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use printmaster_pwg_raster::{PwgColorSpace, render_test_page};

    #[test]
    fn should_round_trip_dynamic_k_only_and_cmyk_bands_with_vertical_skips() {
        let mode = BjPageMode::resolve(
            PaperSize::A6,
            BjMediaType::Plain,
            BjQuality::Standard,
            false,
            false,
        )
        .unwrap();
        let w = mode.geometry.area_width_px;
        let h = mode.geometry.area_height_px;
        let mut img = RasterImage::solid_white(w, h, PwgColorSpace::Srgb).unwrap();

        let stride = img.stride();
        // Band 0..1 (y=0..32): blank (must emit ESC ( e skip of 2 bands!).
        // Band 2 (y=32..48): pure black stripe (must switch to ESC ( L "K" — K-only!).
        for y in 32..40 {
            let row = &mut img.pixels[y * stride..(y + 1) * stride];
            for x in 100..500 {
                row[x * 3..x * 3 + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        // Band 3 (y=48..64): blank (skip 1 band).
        // Band 4 (y=64..80): pure cyan + magenta stripe (must switch to ESC ( L "CMYK"!).
        for y in 64..72 {
            let row = &mut img.pixels[y * stride..(y + 1) * stride];
            for x in 100..300 {
                row[x * 3..x * 3 + 3].copy_from_slice(&[0, 255, 255]);
            }
            for x in 300..500 {
                row[x * 3..x * 3 + 3].copy_from_slice(&[255, 0, 255]);
            }
        }

        let opts = BjJobOptions::new(
            PaperSize::A6,
            BjMediaType::Plain,
            BjQuality::Standard,
            false,
            BjDuplexMode::Off,
            HalftoneAlgorithm::OrderedBayer8x8,
        );
        let expected_planes = separate_and_halftone(
            &img,
            mode.channel_spec,
            false,
            opts.halftone,
            &opts.tuning,
        )
        .unwrap();

        let job = encode_job(&[img], &opts).unwrap();
        assert_eq!(job.page_stats.len(), 1);
        assert_eq!(job.page_stats[0].k_only_bands, 1);
        assert_eq!(job.page_stats[0].full_cmyk_bands, 1);
        assert!(job.page_stats[0].skipped_blank_bands > 100);

        // Decode entire wire stream and verify bit-exact plane reconstruction!
        let decoded = decode_job(&job.bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].dpi, (600, 600));
        assert_eq!(decoded[0].channel_spec, BjChannelSpec::Cmyk2Bit);
        assert_eq!(decoded[0].esc_c_payload, [0x30, 0x00, 0x02]);
        assert_eq!(decoded[0].esc_l_payload, [0x38, 0x00, 0x00]);
        assert_eq!(decoded[0].esc_w_byte, Some(0x00));
        assert_eq!(decoded[0].is_last_page, Some(true));
        assert_eq!(decoded[0].page_id, 1);
        assert_eq!(decoded[0].geometry, mode.geometry);
        assert_eq!(decoded[0].planes, expected_planes);
    }

    #[test]
    fn should_encode_and_decode_full_a4_600dpi_mono_and_color_test_pages() {
        let a4_geom = BjPageGeometry::for_mb5150(PaperSize::A4, false).unwrap();
        let page = render_test_page(
            a4_geom.area_width_px,
            a4_geom.area_height_px,
            PwgColorSpace::Srgb,
            1,
            1,
        );

        // 1-bit fast pigment black monochrome A4 600 dpi.
        let mono_opts = BjJobOptions::new(
            PaperSize::A4,
            BjMediaType::Plain,
            BjQuality::Standard,
            true,
            BjDuplexMode::Off,
            HalftoneAlgorithm::FloydSteinberg,
        );
        let mono_job = encode_job(std::slice::from_ref(&page), &mono_opts).unwrap();
        assert_eq!(mono_job.mode.channel_spec, BjChannelSpec::Mono1Bit);
        let dec_mono = decode_job(&mono_job.bytes).unwrap();
        assert_eq!(dec_mono.len(), 1);
        assert_eq!(dec_mono[0].planes.planes.len(), 1);
        assert_eq!(dec_mono[0].planes.width, 4800);
        assert_eq!(dec_mono[0].planes.height, 6827);

        // 4-bit Fine glossy A4 600 dpi (Bayer).
        let fine_opts = BjJobOptions::new(
            PaperSize::A4,
            BjMediaType::PhotoPlusGlossyII,
            BjQuality::Fine,
            false,
            BjDuplexMode::Off,
            HalftoneAlgorithm::OrderedBayer8x8,
        );
        let fine_job = encode_job(&[page], &fine_opts).unwrap();
        assert_eq!(fine_job.mode.channel_spec, BjChannelSpec::Cmyk4Bit);
        assert_eq!(fine_job.mode.esc_c_payload, [0x30, 0x1d, 0x03]);
        let dec_fine = decode_job(&fine_job.bytes).unwrap();
        assert_eq!(dec_fine.len(), 1);
        assert_eq!(dec_fine[0].planes.planes.len(), 4);
    }

    #[test]
    fn should_emit_live_verified_esc_v_and_trailing_esc_e_before_form_feed() {
        let mode = BjPageMode::resolve(
            PaperSize::A4,
            BjMediaType::Plain,
            BjQuality::Standard,
            true,
            false,
        )
        .unwrap();
        let img = RasterImage::solid_white(
            mode.geometry.area_width_px,
            mode.geometry.area_height_px,
            PwgColorSpace::Srgb,
        )
        .unwrap();
        let opts = BjJobOptions::new(
            PaperSize::A4,
            BjMediaType::Plain,
            BjQuality::Standard,
            true,
            BjDuplexMode::Off,
            HalftoneAlgorithm::OrderedBayer8x8,
        );
        let job = encode_job(&[img], &opts).unwrap();

        // ESC ( u 01 00 00 followed directly by ESC ( v 01 00 00 and ESC ( w 01 00 00.
        let expected_uv_w = [
            0x1b, b'(', b'u', 0x01, 0x00, 0x00, // ESC ( u
            0x1b, b'(', b'v', 0x01, 0x00, 0x00, // ESC ( v
            0x1b, b'(', b'w', 0x01, 0x00, 0x00, // ESC ( w
        ];
        assert!(
            job.bytes
                .windows(expected_uv_w.len())
                .any(|w| w == expected_uv_w),
            "stream must emit ESC ( v 01 00 00 between ESC ( u and ESC ( w"
        );

        // Trailing ESC ( e 02 00 00 01 immediately before 0x0C + ESC ( b 00 + ESC @.
        let expected_tail = [
            0x1b, b'(', b'e', 0x02, 0x00, 0x00, 0x01, // trailing ESC ( e 00 01
            0x0c, // Form Feed
            0x1b, b'(', b'b', 0x01, 0x00, 0x00, // disable PackBits
            0x1b, b'@', // reset
        ];
        assert!(
            job.bytes.ends_with(&expected_tail),
            "stream must end with trailing ESC ( e 00 01 + 0x0C + ESC ( b 00 + ESC @"
        );
    }
}

//! Modified PackBits scanline compression and PWG Raster v2 document framing.
//!
//! Matches PWG 5102.4 §4.3 and Canon `tocnpwg/src/main.c` (`cups_raster_write` /
//! `pwgRasterWritePixels`):
//! - Groups `1..=256` identical consecutive scanlines with a 1-byte `(row_repeat - 1)` prefix.
//! - Encodes repeating pixel runs (`2..=128` pixels) and single pixels (`1`) as `(count - 1)`
//!   (`0x00..=0x7F`) followed by 1 pixel (`bpp` bytes).
//! - Encodes literal non-repeating pixel runs (`2..=128` pixels) as `(257 - count)`
//!   (`0x81..=0xFF`) followed by `count * bpp` bytes.
//! - Decoder accepts the full PWG 5102.4 range including `0x80` (`129` literal pixels).

use crate::{PWG_HEADER_LEN, PWG_SYNC_MAGIC, PwgError, PwgPageHeader};

/// A decoded PWG Raster page (header + raw uncompressed pixels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PwgPage {
    pub header: PwgPageHeader,
    pub pixels: Vec<u8>,
}

/// Zero-copy view of one page inside a PWG Raster v2 stream (`RaS2` + N pages).
///
/// Holds the decoded 1,796-byte page header alongside a borrowed slice of its validated
/// PackBits-compressed payload bytes, avoiding a ~94 MiB pixel decompression buffer when
/// the page can be passed through or split directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPwgPage<'a> {
    pub header: PwgPageHeader,
    pub packbits_data: &'a [u8],
}

/// Minimum unique row-group count before fanning out PackBits scanline encoding across threads.
const PARALLEL_PACKBITS_MIN_GROUPS: usize = 64;

/// Compress a raw chunky pixel plane (`width * height * bpp` bytes) using PWG modified PackBits.
///
/// Produces bit-for-bit deterministic output matching PWG 5102.4 §4.3; for large multi-row pages,
/// unique scanlines are compressed in parallel across available CPU cores.
pub fn encode_packbits_plane(
    pixels: &[u8],
    width: u32,
    height: u32,
    bpp: usize,
    out: &mut Vec<u8>,
) -> Result<(), PwgError> {
    if width == 0 || height == 0 || bpp == 0 {
        return Err(PwgError::InvalidDimensions { width, height });
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let stride = width_usize
        .checked_mul(bpp)
        .ok_or(PwgError::InvalidDimensions { width, height })?;
    let expected = stride
        .checked_mul(height_usize)
        .ok_or(PwgError::InvalidDimensions { width, height })?;
    if pixels.len() != expected {
        return Err(PwgError::BufferLengthMismatch {
            expected,
            actual: pixels.len(),
        });
    }

    // Pass 1: group up to 256 identical consecutive scanlines using fast slice equality (`memcmp`).
    let mut groups: Vec<(u8, usize)> = Vec::with_capacity(height_usize.min(1024));
    let mut y = 0usize;
    while y < height_usize {
        let row = &pixels[y * stride..(y + 1) * stride];
        let mut repeat = 1usize;
        while repeat < 256 && (y + repeat) < height_usize {
            let next_row = &pixels[(y + repeat) * stride..(y + repeat + 1) * stride];
            if next_row == row {
                repeat += 1;
            } else {
                break;
            }
        }
        groups.push(((repeat - 1) as u8, y));
        y += repeat;
    }

    // Pass 2: encode unique scanline groups (in parallel for large pages, bit-for-bit identical).
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(8);

    if threads > 1 && groups.len() >= PARALLEL_PACKBITS_MIN_GROUPS && width_usize >= 256 {
        let chunk_len = groups.len().div_ceil(threads);
        let parts: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(threads);
            for chunk in groups.chunks(chunk_len) {
                handles.push(scope.spawn(move || {
                    let mut local = Vec::with_capacity(chunk.len() * 32);
                    for &(rep_minus_1, row_y) in chunk {
                        local.push(rep_minus_1);
                        let row = &pixels[row_y * stride..(row_y + 1) * stride];
                        encode_scanline(row, width_usize, bpp, &mut local);
                    }
                    local
                }));
            }
            handles
                .into_iter()
                .map(|h| h.join().expect("PackBits worker thread panicked"))
                .collect()
        });
        let total_added: usize = parts.iter().map(Vec::len).sum();
        out.reserve(total_added);
        for part in parts {
            out.extend_from_slice(&part);
        }
    } else {
        for &(rep_minus_1, row_y) in &groups {
            out.push(rep_minus_1);
            let row = &pixels[row_y * stride..(row_y + 1) * stride];
            encode_scanline(row, width_usize, bpp, out);
        }
    }

    Ok(())
}

fn encode_scanline(row: &[u8], width: usize, bpp: usize, out: &mut Vec<u8>) {
    match bpp {
        1 => encode_scanline_1bpp(row, width, out),
        3 => encode_scanline_3bpp(row, width, out),
        _ => encode_scanline_generic(row, width, bpp, out),
    }
}

fn encode_scanline_1bpp(row: &[u8], width: usize, out: &mut Vec<u8>) {
    let mut x = 0usize;
    while x < width {
        let cur = row[x];
        if x + 1 == width {
            out.push(0);
            out.push(cur);
            break;
        }
        if cur == row[x + 1] {
            let mut count = 2usize;
            let limit = 128.min(width - x);
            while count < limit && row[x + count] == cur {
                count += 1;
            }
            out.push((count - 1) as u8);
            out.push(cur);
            x += count;
        } else {
            let start_x = x;
            let mut count = 1usize;
            let mut pos = x + 1;
            while count < 128 && pos < width {
                if pos + 1 < width && row[pos] == row[pos + 1] {
                    break;
                }
                count += 1;
                pos += 1;
            }
            if count == 1 {
                out.push(0);
                out.push(row[start_x]);
            } else {
                out.push((257 - count) as u8);
                out.extend_from_slice(&row[start_x..start_x + count]);
            }
            x += count;
        }
    }
}

#[inline]
fn rgb_at(row: &[u8], x: usize) -> [u8; 3] {
    let i = x * 3;
    [row[i], row[i + 1], row[i + 2]]
}

fn encode_scanline_3bpp(row: &[u8], width: usize, out: &mut Vec<u8>) {
    let mut x = 0usize;
    while x < width {
        let cur = rgb_at(row, x);
        if x + 1 == width {
            out.push(0);
            out.extend_from_slice(&cur);
            break;
        }
        if cur == rgb_at(row, x + 1) {
            let mut count = 2usize;
            let limit = 128.min(width - x);
            while count < limit && rgb_at(row, x + count) == cur {
                count += 1;
            }
            out.push((count - 1) as u8);
            out.extend_from_slice(&cur);
            x += count;
        } else {
            let start_x = x;
            let mut count = 1usize;
            let mut pos = x + 1;
            while count < 128 && pos < width {
                if pos + 1 < width && rgb_at(row, pos) == rgb_at(row, pos + 1) {
                    break;
                }
                count += 1;
                pos += 1;
            }
            if count == 1 {
                out.push(0);
                out.extend_from_slice(&rgb_at(row, start_x));
            } else {
                out.push((257 - count) as u8);
                out.extend_from_slice(&row[start_x * 3..(start_x + count) * 3]);
            }
            x += count;
        }
    }
}

fn encode_scanline_generic(row: &[u8], width: usize, bpp: usize, out: &mut Vec<u8>) {
    let mut x = 0usize;
    while x < width {
        let cur = &row[x * bpp..(x + 1) * bpp];
        if x + 1 == width {
            out.push(0);
            out.extend_from_slice(cur);
            break;
        }

        let next = &row[(x + 1) * bpp..(x + 2) * bpp];
        if cur == next {
            let mut count = 2usize;
            while count < 128 && (x + count) < width {
                let cand = &row[(x + count) * bpp..(x + count + 1) * bpp];
                if cand == cur {
                    count += 1;
                } else {
                    break;
                }
            }
            out.push((count - 1) as u8);
            out.extend_from_slice(cur);
            x += count;
        } else {
            let start_x = x;
            let mut count = 1usize;
            let mut pos = x + 1;
            while count < 128 && pos < width {
                if pos + 1 < width {
                    let a = &row[pos * bpp..(pos + 1) * bpp];
                    let b = &row[(pos + 1) * bpp..(pos + 2) * bpp];
                    if a == b {
                        break;
                    }
                }
                count += 1;
                pos += 1;
            }

            if count == 1 {
                out.push(0);
                out.extend_from_slice(&row[start_x * bpp..(start_x + 1) * bpp]);
            } else {
                out.push((257 - count) as u8);
                out.extend_from_slice(&row[start_x * bpp..(start_x + count) * bpp]);
            }
            x += count;
        }
    }
}

/// Validate a PWG modified PackBits plane and return its exact byte length without decompressing pixels.
pub fn scan_packbits_plane_len(
    data: &[u8],
    width: u32,
    height: u32,
    bpp: usize,
) -> Result<usize, PwgError> {
    if width == 0 || height == 0 || bpp == 0 {
        return Err(PwgError::InvalidDimensions { width, height });
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut pos = 0usize;
    let mut y = 0usize;

    while y < height_usize {
        if pos >= data.len() {
            return Err(PwgError::UnexpectedEof("missing scanline repeat byte"));
        }
        let repeat = (data[pos] as usize) + 1;
        pos += 1;

        if y + repeat > height_usize {
            return Err(PwgError::InvalidPackBits(format!(
                "row repeat {repeat} at row {y} exceeds page height {height_usize}"
            )));
        }

        let mut col = 0usize;
        while col < width_usize {
            if pos >= data.len() {
                return Err(PwgError::UnexpectedEof("missing PackBits control byte"));
            }
            let ctrl = data[pos];
            pos += 1;

            if ctrl < 128 {
                let count = (ctrl as usize) + 1;
                if col + count > width_usize {
                    return Err(PwgError::InvalidPackBits(format!(
                        "repeat run of {count} at col {col} exceeds width {width_usize}"
                    )));
                }
                if pos + bpp > data.len() {
                    return Err(PwgError::UnexpectedEof("truncated PackBits repeat pixel"));
                }
                pos += bpp;
                col += count;
            } else {
                let count = 257 - (ctrl as usize);
                if col + count > width_usize {
                    return Err(PwgError::InvalidPackBits(format!(
                        "literal run of {count} at col {col} exceeds width {width_usize}"
                    )));
                }
                let byte_len = count * bpp;
                if pos + byte_len > data.len() {
                    return Err(PwgError::UnexpectedEof("truncated PackBits literal run"));
                }
                pos += byte_len;
                col += count;
            }
        }
        y += repeat;
    }

    Ok(pos)
}

/// Return `true` if a validated PWG modified PackBits plane consists exclusively of pure white
/// (`0xFF`) bytes across all `width * height` pixels, without allocating an uncompressed buffer.
pub fn is_packbits_plane_all_white(data: &[u8], width: u32, height: u32, bpp: usize) -> bool {
    if width == 0 || height == 0 || bpp == 0 {
        return false;
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut pos = 0usize;
    let mut y = 0usize;

    while y < height_usize {
        if pos >= data.len() {
            return false;
        }
        let repeat = (data[pos] as usize) + 1;
        pos += 1;
        if y + repeat > height_usize {
            return false;
        }
        let mut col = 0usize;
        while col < width_usize {
            if pos >= data.len() {
                return false;
            }
            let ctrl = data[pos];
            pos += 1;
            if ctrl < 128 {
                let count = (ctrl as usize) + 1;
                if col + count > width_usize || pos + bpp > data.len() {
                    return false;
                }
                if !data[pos..pos + bpp].iter().all(|&b| b == 0xFF) {
                    return false;
                }
                pos += bpp;
                col += count;
            } else {
                let count = 257 - (ctrl as usize);
                let byte_len = count * bpp;
                if col + count > width_usize || pos + byte_len > data.len() {
                    return false;
                }
                if !data[pos..pos + byte_len].iter().all(|&b| b == 0xFF) {
                    return false;
                }
                pos += byte_len;
                col += count;
            }
        }
        y += repeat;
    }
    pos == data.len()
}

/// Split a PWG Raster v2 document (`RaS2` + 1..N pages) into validated zero-copy page slices
/// without allocating or decompressing the uncompressed pixel planes.
pub fn split_pwg_pages(stream: &[u8]) -> Result<Vec<RawPwgPage<'_>>, PwgError> {
    if stream.len() < 4 || stream[..4] != PWG_SYNC_MAGIC {
        return Err(PwgError::InvalidMagic);
    }

    let mut pos = 4usize;
    let mut pages = Vec::new();
    while pos < stream.len() {
        let header = PwgPageHeader::decode(&stream[pos..])?;
        pos += PWG_HEADER_LEN;
        let consumed = scan_packbits_plane_len(
            &stream[pos..],
            header.width,
            header.height,
            header.color_space.bytes_per_pixel(),
        )?;
        let packbits_data = &stream[pos..pos + consumed];
        pos += consumed;
        pages.push(RawPwgPage {
            header,
            packbits_data,
        });
    }

    if pages.is_empty() {
        return Err(PwgError::UnexpectedEof("stream contains magic without pages"));
    }

    Ok(pages)
}

/// Reframe an already-validated PackBits payload into a standalone single-page PWG Raster v2
/// stream (`RaS2` + patched 1,796-byte header + raw PackBits bytes) without touching pixel data.
pub fn reframe_raw_pwg_page(
    target_header: &PwgPageHeader,
    packbits_data: &[u8],
) -> Result<Vec<u8>, PwgError> {
    let consumed = scan_packbits_plane_len(
        packbits_data,
        target_header.width,
        target_header.height,
        target_header.color_space.bytes_per_pixel(),
    )?;
    if consumed != packbits_data.len() {
        return Err(PwgError::InvalidPackBits(format!(
            "PackBits payload length mismatch: expected {consumed} bytes, got {}",
            packbits_data.len()
        )));
    }
    let raw_header = target_header.encode()?;
    let mut out = Vec::with_capacity(4 + PWG_HEADER_LEN + packbits_data.len());
    out.extend_from_slice(&PWG_SYNC_MAGIC);
    out.extend_from_slice(&raw_header);
    out.extend_from_slice(packbits_data);
    Ok(out)
}

/// Decode a PWG modified PackBits plane and return `(pixels, bytes_consumed)`.
pub fn decode_packbits_plane(
    data: &[u8],
    width: u32,
    height: u32,
    bpp: usize,
) -> Result<(Vec<u8>, usize), PwgError> {
    if width == 0 || height == 0 || bpp == 0 {
        return Err(PwgError::InvalidDimensions { width, height });
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let stride = width_usize
        .checked_mul(bpp)
        .ok_or(PwgError::InvalidDimensions { width, height })?;
    let total_bytes = stride
        .checked_mul(height_usize)
        .ok_or(PwgError::InvalidDimensions { width, height })?;

    let mut out = Vec::with_capacity(total_bytes);
    let mut line_buf = Vec::with_capacity(stride);
    let mut pos = 0usize;
    let mut y = 0usize;

    while y < height_usize {
        if pos >= data.len() {
            return Err(PwgError::UnexpectedEof("missing scanline repeat byte"));
        }
        let repeat = (data[pos] as usize) + 1;
        pos += 1;

        if y + repeat > height_usize {
            return Err(PwgError::InvalidPackBits(format!(
                "row repeat {repeat} at row {y} exceeds page height {height_usize}"
            )));
        }

        line_buf.clear();
        let mut col = 0usize;
        while col < width_usize {
            if pos >= data.len() {
                return Err(PwgError::UnexpectedEof("missing PackBits control byte"));
            }
            let ctrl = data[pos];
            pos += 1;

            if ctrl < 128 {
                let count = (ctrl as usize) + 1;
                if col + count > width_usize {
                    return Err(PwgError::InvalidPackBits(format!(
                        "repeat run of {count} at col {col} exceeds width {width_usize}"
                    )));
                }
                if pos + bpp > data.len() {
                    return Err(PwgError::UnexpectedEof("truncated PackBits repeat pixel"));
                }
                let px = &data[pos..pos + bpp];
                pos += bpp;
                for _ in 0..count {
                    line_buf.extend_from_slice(px);
                }
                col += count;
            } else {
                let count = 257 - (ctrl as usize);
                if col + count > width_usize {
                    return Err(PwgError::InvalidPackBits(format!(
                        "literal run of {count} at col {col} exceeds width {width_usize}"
                    )));
                }
                let byte_len = count * bpp;
                if pos + byte_len > data.len() {
                    return Err(PwgError::UnexpectedEof("truncated PackBits literal run"));
                }
                line_buf.extend_from_slice(&data[pos..pos + byte_len]);
                pos += byte_len;
                col += count;
            }
        }

        for _ in 0..repeat {
            out.extend_from_slice(&line_buf);
        }
        y += repeat;
    }

    Ok((out, pos))
}

/// Encode a single page into a complete standalone PWG Raster v2 stream (`RaS2` + header + PackBits).
///
/// This is the exact payload expected by Canon IVEC `SendData(format="PWGRaster")`.
pub fn encode_single_page(header: &PwgPageHeader, pixels: &[u8]) -> Result<Vec<u8>, PwgError> {
    encode_document(&[(header, pixels)])
}

/// Encode one or more pages into a single PWG Raster v2 document (`RaS2` + N × [header + PackBits]).
pub fn encode_document(pages: &[(&PwgPageHeader, &[u8])]) -> Result<Vec<u8>, PwgError> {
    if pages.is_empty() {
        return Err(PwgError::InvalidHeader(
            "PWG Raster document must contain at least one page".to_string(),
        ));
    }

    let mut out = Vec::with_capacity(4 + pages.len() * (PWG_HEADER_LEN + 4096));
    out.extend_from_slice(&PWG_SYNC_MAGIC);

    for &(header, pixels) in pages {
        let raw_header = header.encode()?;
        out.extend_from_slice(&raw_header);
        encode_packbits_plane(
            pixels,
            header.width,
            header.height,
            header.color_space.bytes_per_pixel(),
            &mut out,
        )?;
    }

    Ok(out)
}

/// Decode a PWG Raster v2 document (`RaS2` + 1..N pages) losslessly.
pub fn decode_document(stream: &[u8]) -> Result<Vec<PwgPage>, PwgError> {
    if stream.len() < 4 || stream[..4] != PWG_SYNC_MAGIC {
        return Err(PwgError::InvalidMagic);
    }

    let mut pos = 4usize;
    let mut pages = Vec::new();
    while pos < stream.len() {
        let header = PwgPageHeader::decode(&stream[pos..])?;
        pos += PWG_HEADER_LEN;
        let (pixels, consumed) = decode_packbits_plane(
            &stream[pos..],
            header.width,
            header.height,
            header.color_space.bytes_per_pixel(),
        )?;
        pos += consumed;
        pages.push(PwgPage { header, pixels });
    }

    if pages.is_empty() {
        return Err(PwgError::UnexpectedEof("stream contains magic without pages"));
    }

    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MediaType, PaperSize, PwgColorSpace, PwgPrintQuality};

    fn round_trip_plane(width: u32, height: u32, bpp: usize, pixels: &[u8]) -> Vec<u8> {
        let mut encoded = Vec::new();
        encode_packbits_plane(pixels, width, height, bpp, &mut encoded).unwrap();
        let (decoded, consumed) = decode_packbits_plane(&encoded, width, height, bpp).unwrap();
        assert_eq!(consumed, encoded.len());
        assert_eq!(decoded, pixels);
        encoded
    }

    #[test]
    fn should_round_trip_edge_case_packbits_patterns_for_srgb_and_sgray() {
        // 1px wide, 1 row.
        round_trip_plane(1, 1, 3, &[10, 20, 30]);
        round_trip_plane(1, 1, 1, &[42]);

        // 2px wide identical & distinct.
        round_trip_plane(2, 1, 3, &[1, 2, 3, 1, 2, 3]);
        round_trip_plane(2, 1, 3, &[1, 2, 3, 4, 5, 6]);

        // Single literal pixel followed by repeat pair `[A, B, B]` (tests count==1 -> 0x00).
        let enc_abb = round_trip_plane(3, 1, 1, &[10, 20, 20]);
        assert_eq!(enc_abb, vec![0x00, 0x00, 10, 0x01, 20]);

        // Worst-case > 128 alternating distinct pixels (130 and 129 pixels).
        let mut alt_rgb = Vec::with_capacity(130 * 3);
        for i in 0..130u8 {
            alt_rgb.extend_from_slice(&[i, i.wrapping_mul(3), 255 - i]);
        }
        round_trip_plane(130, 1, 3, &alt_rgb);
        round_trip_plane(129, 1, 3, &alt_rgb[..129 * 3]);

        // Long repeating run > 128 pixels (300 identical RGB pixels).
        let mut rep_rgb = Vec::with_capacity(300 * 3);
        for _ in 0..300 {
            rep_rgb.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        }
        let enc_rep = round_trip_plane(300, 1, 3, &rep_rgb);
        // 1 row-repeat byte + 3 repeat chunks (128 + 128 + 44) * (1 + 3 bytes) = 13 bytes.
        assert_eq!(enc_rep.len(), 13);

        // > 256 identical rows (must split at 256 + 17 = 273 rows).
        let solid = vec![0xFFu8; 40 * 273 * 3];
        let enc_solid = round_trip_plane(40, 273, 3, &solid);
        assert_eq!(enc_solid.len(), 2 * (1 + 4)); // 2 row groups, each 5 bytes!
    }

    #[test]
    fn should_decode_pwg_0x80_129_literal_pixel_token() {
        // PWG 5102.4 allows control byte 0x80 meaning 257 - 128 = 129 literal pixels.
        let mut wire = vec![0x00, 0x80];
        let expected: Vec<u8> = (0..129u8).collect();
        wire.extend_from_slice(&expected);
        let (decoded, consumed) = decode_packbits_plane(&wire, 129, 1, 1).unwrap();
        assert_eq!(consumed, wire.len());
        assert_eq!(decoded, expected);
    }

    #[test]
    fn should_reject_malformed_packbits_overflow_and_bad_magic() {
        // Row repeat overflows height=2 (byte 0x02 means 3 rows).
        let bad_rows = [0x02, 0x00, 0xFF];
        assert!(matches!(
            decode_packbits_plane(&bad_rows, 1, 2, 1),
            Err(PwgError::InvalidPackBits(_))
        ));

        // Pixel run overflows width=2 (byte 0x02 means 3 pixels).
        let bad_cols = [0x00, 0x02, 0xFF];
        assert!(matches!(
            decode_packbits_plane(&bad_cols, 2, 1, 1),
            Err(PwgError::InvalidPackBits(_))
        ));

        // Wrong sync magic.
        assert!(matches!(
            decode_document(b"RaS3xxxx"),
            Err(PwgError::InvalidMagic)
        ));
    }

    #[test]
    fn should_round_trip_multipage_pwg_document() {
        let mut h1 = PwgPageHeader::for_mb5150(
            PaperSize::A4,
            MediaType::Plain,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            false,
            false,
        )
        .unwrap();
        h1.width = 16;
        h1.height = 12;
        h1.image_box = [0, 0, 16, 12];
        h1.total_page_count = 2;

        let mut h2 = h1.clone();
        h2.color_space = PwgColorSpace::Sgray;

        let p1: Vec<u8> = (0..(16 * 12 * 3)).map(|i| (i % 251) as u8).collect();
        let p2: Vec<u8> = (0..(16 * 12)).map(|i| (i % 199) as u8).collect();

        let doc = encode_document(&[(&h1, &p1), (&h2, &p2)]).unwrap();
        assert_eq!(&doc[..4], b"RaS2");
        let parsed = decode_document(&doc).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].header, h1);
        assert_eq!(parsed[0].pixels, p1);
        assert_eq!(parsed[1].header, h2);
        assert_eq!(parsed[1].pixels, p2);
    }

    #[test]
    fn should_match_sequential_packbits_byte_for_byte_when_parallel_path_runs() {
        // Large enough to trigger the parallel thread-scope PackBits path (>= 64 unique row groups & width >= 256).
        let w = 320u32;
        let h = 140u32;
        for (bpp, cs) in [(3usize, PwgColorSpace::Srgb), (1usize, PwgColorSpace::Sgray)] {
            let mut pixels = vec![0xFFu8; (w as usize) * (h as usize) * bpp];
            for y in 0..h as usize {
                // Mix repeated rows, literal runs, and repeat runs across scanlines.
                if y % 3 == 0 {
                    for x in 0..w as usize {
                        let off = (y * (w as usize) + x) * bpp;
                        for c in 0..bpp {
                            pixels[off + c] = if x < 40 {
                                0x10
                            } else if x % 5 == 0 {
                                ((x + y + c) % 251) as u8
                            } else {
                                ((y * 7 + c * 13) % 255) as u8
                            };
                        }
                    }
                } else if y % 3 == 1 && y > 0 {
                    // Duplicate previous row to test cross-chunk identical row collapse.
                    let prev_start = (y - 1) * (w as usize) * bpp;
                    let cur_start = y * (w as usize) * bpp;
                    let row_copy = pixels[prev_start..prev_start + (w as usize) * bpp].to_vec();
                    pixels[cur_start..cur_start + (w as usize) * bpp].copy_from_slice(&row_copy);
                }
            }

            let mut parallel_out = Vec::new();
            encode_packbits_plane(&pixels, w, h, bpp, &mut parallel_out).unwrap();

            // Reference sequential generic encoder.
            let mut seq_out = Vec::new();
            let stride = (w as usize) * bpp;
            let mut y = 0usize;
            while y < h as usize {
                let row = &pixels[y * stride..(y + 1) * stride];
                let mut repeat = 1usize;
                while repeat < 256 && y + repeat < h as usize {
                    if &pixels[(y + repeat) * stride..(y + repeat + 1) * stride] == row {
                        repeat += 1;
                    } else {
                        break;
                    }
                }
                seq_out.push((repeat - 1) as u8);
                encode_scanline_generic(row, w as usize, bpp, &mut seq_out);
                y += repeat;
            }

            assert_eq!(
                parallel_out, seq_out,
                "parallel PackBits diverged from reference for {cs:?}"
            );
            let (decoded, consumed) = decode_packbits_plane(&parallel_out, w, h, bpp).unwrap();
            assert_eq!(consumed, parallel_out.len());
            assert_eq!(decoded, pixels);
        }
    }

    #[test]
    fn should_split_and_reframe_multipage_pwg_zero_copy_identically_to_full_reencode() {
        let mut h1 = PwgPageHeader::for_mb5150(
            PaperSize::A4,
            MediaType::Plain,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            false,
            false,
        )
        .unwrap();
        h1.width = 24;
        h1.height = 10;
        h1.image_box = [0, 0, 24, 10];
        h1.total_page_count = 2;

        let mut h2 = h1.clone();
        h2.color_space = PwgColorSpace::Sgray;

        let p1: Vec<u8> = (0..(24 * 10 * 3)).map(|i| (i % 173) as u8).collect();
        let p2: Vec<u8> = (0..(24 * 10)).map(|i| (i % 97) as u8).collect();
        let doc = encode_document(&[(&h1, &p1), (&h2, &p2)]).unwrap();

        let raw_pages = split_pwg_pages(&doc).unwrap();
        assert_eq!(raw_pages.len(), 2);
        assert_eq!(raw_pages[0].header, h1);
        assert_eq!(raw_pages[1].header, h2);

        // Patching header metadata (e.g. TotalPageCount=1 + print_quality=High) without touching pixels
        // produces the exact same standalone stream as full encode_single_page!
        let mut patched_h1 = h1.clone();
        patched_h1.total_page_count = 1;
        patched_h1.print_quality = PwgPrintQuality::High;

        let reframed = reframe_raw_pwg_page(&patched_h1, raw_pages[0].packbits_data).unwrap();
        let full_reencoded = encode_single_page(&patched_h1, &p1).unwrap();
        assert_eq!(reframed, full_reencoded);

        // Reject mismatched target geometry safely instead of emitting corrupt PackBits.
        let mut bad_h = patched_h1.clone();
        bad_h.width = 25;
        assert!(reframe_raw_pwg_page(&bad_h, raw_pages[0].packbits_data).is_err());
    }

    #[test]
    fn should_detect_all_white_packbits_plane_without_decompressing() {
        let w = 64u32;
        let h = 32u32;
        let bpp = 3usize;
        let white = vec![0xFFu8; (w * h) as usize * bpp];
        let mut enc_white = Vec::new();
        encode_packbits_plane(&white, w, h, bpp, &mut enc_white).unwrap();
        assert!(is_packbits_plane_all_white(&enc_white, w, h, bpp));

        let mut marked = white;
        marked[(15 * w as usize + 31) * bpp + 1] = 0xFE;
        let mut enc_marked = Vec::new();
        encode_packbits_plane(&marked, w, h, bpp, &mut enc_marked).unwrap();
        assert!(!is_packbits_plane_all_white(&enc_marked, w, h, bpp));

        // Truncated PackBits must return false.
        assert!(!is_packbits_plane_all_white(
            &enc_white[..enc_white.len() - 1],
            w,
            h,
            bpp
        ));
    }
}

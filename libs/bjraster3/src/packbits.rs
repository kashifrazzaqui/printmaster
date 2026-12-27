//! Canon `cnbao467` (`ESC ( F`) scanline PackBits encoder and lossless decoder.
//!
//! Verified directly from `cnbao467` `sub_45dc`, `sub_4630`, and `sub_5938`:
//! - Blank scanline: `[0x00, 0x80]`.
//! - Non-blank scanline: `0x00` + PackBits runs for leading zeros `[0..first_nz]` +
//!   PackBits encoding of `[first_nz..=last_nz]` + `0x80` (trailing zeros omitted).
//! - PackBits tokens:
//!   - `0x00..=0x7F`: `n = byte + 1` (`1..=128`) literal bytes follow.
//!   - `0x81..=0xFF`: `n = 257 - byte` (`2..=128`) repeats of the next single byte.
//!   - `0x80`: end-of-line marker (remaining bytes to `row_bytes` are `0x00`).

use crate::BjRasterError;

/// Number of scanlines per `ESC ( F` multi-raster block (`ESC ( J 01 00 10`).
pub const BAND_HEIGHT: usize = 16;

/// Encode a single packed plane scanline using Canon `cnbao467` PackBits framing (`0x00 ... 0x80`).
pub fn encode_bj_packbits_line(row: &[u8], out: &mut Vec<u8>) {
    // Prefix byte `0x00` emitted by `cnbao467` `sub_5938`.
    out.push(0x00);

    let Some(first_nz) = row.iter().position(|&b| b != 0) else {
        out.push(0x80);
        return;
    };
    let last_nz = row.iter().rposition(|&b| b != 0).unwrap_or(first_nz);

    if first_nz > 0 {
        encode_zero_run(first_nz, out);
    }
    encode_packbits_slice(&row[first_nz..=last_nz], out);
    out.push(0x80);
}

fn encode_zero_run(mut count: usize, out: &mut Vec<u8>) {
    while count > 0 {
        if count == 1 {
            // Single zero literal (`0x00`, `0x00`).
            out.push(0x00);
            out.push(0x00);
            break;
        }
        let chunk = count.min(128);
        out.push((257 - chunk) as u8);
        out.push(0x00);
        count -= chunk;
    }
}

fn encode_packbits_slice(data: &[u8], out: &mut Vec<u8>) {
    let n = data.len();
    let mut i = 0usize;
    while i < n {
        // Check for a repeating run of >= 2 identical bytes.
        let mut run = 1usize;
        while run < 128 && i + run < n && data[i + run] == data[i] {
            run += 1;
        }
        if run >= 2 {
            out.push((257 - run) as u8);
            out.push(data[i]);
            i += run;
            continue;
        }

        // Accumulate a literal run of up to 128 bytes; break before a repeat of >= 3
        // (or >= 2 at end of buffer) to keep encoding compact, matching standard PackBits.
        let start = i;
        let mut lit = 1usize;
        while lit < 128 && start + lit < n {
            let pos = start + lit;
            if pos + 2 < n && data[pos] == data[pos + 1] && data[pos] == data[pos + 2] {
                break;
            }
            if pos + 1 < n && pos + 2 == n && data[pos] == data[pos + 1] {
                break;
            }
            lit += 1;
        }
        out.push((lit - 1) as u8);
        out.extend_from_slice(&data[start..start + lit]);
        i = start + lit;
    }
}

/// Decode a single Canon `cnbao467` PackBits scanline (`0x00 ... 0x80`) into a `row_bytes`-long buffer.
///
/// Returns `(decoded_row, bytes_consumed)`.
pub fn decode_bj_packbits_line(
    data: &[u8],
    row_bytes: usize,
) -> Result<(Vec<u8>, usize), BjRasterError> {
    if data.is_empty() {
        return Err(BjRasterError::UnexpectedEof("missing PackBits line prefix"));
    }
    if data[0] != 0x00 {
        return Err(BjRasterError::InvalidPackBits(format!(
            "expected 0x00 scanline prefix, got 0x{:02x}",
            data[0]
        )));
    }

    let mut out = vec![0u8; row_bytes];
    let mut pos = 1usize;
    let mut col = 0usize;

    loop {
        if pos >= data.len() {
            return Err(BjRasterError::UnexpectedEof(
                "missing 0x80 PackBits end-of-line marker",
            ));
        }
        let ctrl = data[pos];
        pos += 1;

        if ctrl == 0x80 {
            return Ok((out, pos));
        } else if ctrl < 0x80 {
            let count = (ctrl as usize) + 1;
            if col + count > row_bytes {
                return Err(BjRasterError::InvalidPackBits(format!(
                    "literal run of {count} at col {col} exceeds row width {row_bytes}"
                )));
            }
            if pos + count > data.len() {
                return Err(BjRasterError::UnexpectedEof(
                    "truncated PackBits literal bytes",
                ));
            }
            out[col..col + count].copy_from_slice(&data[pos..pos + count]);
            pos += count;
            col += count;
        } else {
            let count = 257 - (ctrl as usize);
            if col + count > row_bytes {
                return Err(BjRasterError::InvalidPackBits(format!(
                    "repeat run of {count} at col {col} exceeds row width {row_bytes}"
                )));
            }
            if pos >= data.len() {
                return Err(BjRasterError::UnexpectedEof(
                    "truncated PackBits repeat byte",
                ));
            }
            let val = data[pos];
            pos += 1;
            out[col..col + count].fill(val);
            col += count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_round_trip_blank_sparse_dense_and_long_packbits_lines() {
        // Blank line -> exact [0x00, 0x80].
        let blank = vec![0u8; 600];
        let mut enc = Vec::new();
        encode_bj_packbits_line(&blank, &mut enc);
        assert_eq!(enc, vec![0x00, 0x80]);
        let (dec, consumed) = decode_bj_packbits_line(&enc, 600).unwrap();
        assert_eq!(consumed, 2);
        assert_eq!(dec, blank);

        // Leading 300 zeros + alternating pattern + repeat run + trailing zeros.
        let mut mixed = vec![0u8; 700];
        for i in 0..140 {
            mixed[300 + i] = ((i * 7 + 1) % 251) as u8;
        }
        mixed[440..590].fill(0xAA);
        mixed[590] = 0x55;
        enc.clear();
        encode_bj_packbits_line(&mixed, &mut enc);
        let (dec, consumed) = decode_bj_packbits_line(&enc, 700).unwrap();
        assert_eq!(consumed, enc.len());
        assert_eq!(dec, mixed);

        // Single leading zero followed by non-zero byte (tests count==1 zero run).
        let single_zero = vec![0x00, 0xFF, 0x00, 0x00];
        enc.clear();
        encode_bj_packbits_line(&single_zero, &mut enc);
        let (dec, consumed) = decode_bj_packbits_line(&enc, 4).unwrap();
        assert_eq!(consumed, enc.len());
        assert_eq!(dec, single_zero);
    }

    #[test]
    fn should_reject_packbits_overflow_and_unterminated_line() {
        // Missing 0x80 terminator.
        assert!(matches!(
            decode_bj_packbits_line(&[0x00, 0x00, 0x42], 4),
            Err(BjRasterError::UnexpectedEof(_))
        ));
        // Repeat exceeds row_bytes=4 (0xFB -> 257 - 251 = 6 bytes).
        assert!(matches!(
            decode_bj_packbits_line(&[0x00, 0xFB, 0xAA, 0x80], 4),
            Err(BjRasterError::InvalidPackBits(_))
        ));
    }
}

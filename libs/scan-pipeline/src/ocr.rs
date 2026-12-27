//! Offline native macOS Apple Vision OCR (`VNRecognizeTextRequest`) with cached Swift helper
//! binary, bounded per-page timeouts, and graceful degradation when unavailable.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Bounded per-page OCR timeout so a stuck subprocess can never wedge a scan job.
const OCR_PAGE_TIMEOUT: Duration = Duration::from_secs(30);
/// Bounded compile timeout when building the cached native macOS Vision helper once.
const SWIFTC_BUILD_TIMEOUT: Duration = Duration::from_secs(45);

/// Single recognized text line/observation returned in normalized bottom-left PDF coordinates (`0..1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub confidence: f32,
}

/// Result status of OCR for a scan job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrStatus {
    Ok,
    Skipped,
    Unavailable(String),
}

/// Embedded macOS Swift source invoking Apple's built-in Vision framework (`VNRecognizeTextRequest`).
/// Reads one image path from argv[1] and prints a JSON array of normalized bottom-left boxes.
#[cfg(target_os = "macos")]
const VISION_OCR_SWIFT_SRC: &str = r#"import Foundation
import Vision

struct OcrBox: Encodable {
    let text: String
    let x: Double
    let y: Double
    let w: Double
    let h: Double
    let confidence: Float
}

guard CommandLine.arguments.count > 1 else {
    fputs("missing image path\n", stderr)
    exit(2)
}

let url = URL(fileURLWithPath: CommandLine.arguments[1])
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.usesLanguageCorrection = true

let handler = VNImageRequestHandler(url: url, options: [:])
do {
    try handler.perform([request])
    let results = request.results ?? []
    var boxes: [OcrBox] = []
    boxes.reserveCapacity(results.count)
    for obs in results {
        guard let top = obs.topCandidates(1).first else { continue }
        let t = top.string.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.isEmpty { continue }
        let bb = obs.boundingBox
        boxes.append(OcrBox(
            text: t,
            x: Double(bb.origin.x),
            y: Double(bb.origin.y),
            w: Double(bb.size.width),
            h: Double(bb.size.height),
            confidence: top.confidence
        ))
    }
    // Sort top-to-bottom (higher y first in bottom-left coordinates), then left-to-right.
    boxes.sort {
        if abs($0.y - $1.y) > 0.012 {
            return $0.y > $1.y
        }
        return $0.x < $1.x
    }
    let data = try JSONEncoder().encode(boxes)
    if let json = String(data: data, encoding: .utf8) {
        print(json)
    }
} catch {
    fputs("Vision OCR error: \(error.localizedDescription)\n", stderr)
    exit(1)
}
"#;

#[cfg(target_os = "macos")]
static HELPER_BUILD_LOCK: Mutex<()> = Mutex::new(());

/// Run offline macOS Vision OCR on an encoded image (JPEG or PNG bytes).
///
/// Degrades gracefully (`Ok((vec![], OcrStatus::Unavailable(..)))`) if Vision/Swift is absent
/// or times out, so scanning never fails because of OCR.
pub fn run_macos_vision_ocr(image_bytes: &[u8], ext: &str) -> (Vec<OcrWord>, OcrStatus) {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (image_bytes, ext);
        (
            Vec::new(),
            OcrStatus::Unavailable("Apple Vision OCR requires macOS".to_string()),
        )
    }

    #[cfg(target_os = "macos")]
    {
        run_macos_vision_ocr_inner(image_bytes, ext)
    }
}

#[cfg(target_os = "macos")]
fn run_macos_vision_ocr_inner(image_bytes: &[u8], ext: &str) -> (Vec<OcrWord>, OcrStatus) {
    let tmp_dir = std::env::temp_dir();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let img_path = tmp_dir.join(format!("pm_ocr_{pid}_{nonce}.{ext}"));
    if let Err(e) = fs::write(&img_path, image_bytes) {
        return (
            Vec::new(),
            OcrStatus::Unavailable(format!("failed to stage OCR image: {e}")),
        );
    }

    let result = match ensure_compiled_vision_helper() {
        Ok(helper_bin) => run_helper_with_timeout(&helper_bin, &img_path),
        Err(build_err) => {
            // Fallback to direct `swift` interpreter if compiling cached helper failed.
            run_swift_script_fallback(&img_path, &build_err)
        }
    };

    let _ = fs::remove_file(&img_path);
    result
}

#[cfg(target_os = "macos")]
fn ensure_compiled_vision_helper() -> Result<PathBuf, String> {
    let _guard = HELPER_BUILD_LOCK
        .lock()
        .map_err(|_| "OCR helper lock poisoned".to_string())?;

    let cache_dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Library/Caches/PrintMaster");
    let bin_path = cache_dir.join("vision-ocr-v1");
    if bin_path.is_file() {
        return Ok(bin_path);
    }

    fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("failed to create OCR cache dir: {e}"))?;
    let src_path = cache_dir.join("vision-ocr-v1.swift");
    let tmp_bin = cache_dir.join(format!("vision-ocr-v1.tmp.{}", std::process::id()));
    fs::write(&src_path, VISION_OCR_SWIFT_SRC)
        .map_err(|e| format!("failed to write OCR Swift source: {e}"))?;

    let mut cmd = Command::new("swiftc");
    cmd.arg("-O")
        .arg(&src_path)
        .arg("-o")
        .arg(&tmp_bin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let out = run_command_bounded(cmd, SWIFTC_BUILD_TIMEOUT)?;
    let _ = fs::remove_file(&src_path);
    if !out.status.success() {
        let _ = fs::remove_file(&tmp_bin);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("swiftc failed: {stderr}"));
    }
    fs::rename(&tmp_bin, &bin_path)
        .map_err(|e| format!("failed to install compiled OCR helper: {e}"))?;
    Ok(bin_path)
}

#[cfg(target_os = "macos")]
fn run_helper_with_timeout(bin: &Path, img_path: &Path) -> (Vec<OcrWord>, OcrStatus) {
    let mut cmd = Command::new(bin);
    cmd.arg(img_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match run_command_bounded(cmd, OCR_PAGE_TIMEOUT) {
        Ok(out) if out.status.success() => parse_ocr_stdout(&out.stdout),
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            (
                Vec::new(),
                OcrStatus::Unavailable(format!("Vision OCR exited with error: {err}")),
            )
        }
        Err(e) => (Vec::new(), OcrStatus::Unavailable(e)),
    }
}

#[cfg(target_os = "macos")]
fn run_swift_script_fallback(img_path: &Path, build_err: &str) -> (Vec<OcrWord>, OcrStatus) {
    let script_path = std::env::temp_dir().join(format!("pm_ocr_fallback_{}.swift", std::process::id()));
    if fs::write(&script_path, VISION_OCR_SWIFT_SRC).is_err() {
        return (
            Vec::new(),
            OcrStatus::Unavailable(format!("Vision OCR helper unavailable ({build_err})")),
        );
    }
    let mut cmd = Command::new("swift");
    cmd.arg(&script_path)
        .arg(img_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let res = match run_command_bounded(cmd, OCR_PAGE_TIMEOUT) {
        Ok(out) if out.status.success() => parse_ocr_stdout(&out.stdout),
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            (
                Vec::new(),
                OcrStatus::Unavailable(format!("swift OCR failed ({build_err}; {err})")),
            )
        }
        Err(e) => (
            Vec::new(),
            OcrStatus::Unavailable(format!("swift OCR failed ({build_err}; {e})")),
        ),
    };
    let _ = fs::remove_file(&script_path);
    res
}

#[cfg(target_os = "macos")]
fn parse_ocr_stdout(stdout: &[u8]) -> (Vec<OcrWord>, OcrStatus) {
    match serde_json::from_slice::<Vec<OcrWord>>(stdout) {
        Ok(words) => (words, OcrStatus::Ok),
        Err(e) => (
            Vec::new(),
            OcrStatus::Unavailable(format!("failed to parse Vision OCR JSON: {e}")),
        ),
    }
}

#[cfg(target_os = "macos")]
fn run_command_bounded(
    mut cmd: Command,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn process: {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map_err(|e| format!("failed to collect process output: {e}"));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("process timed out after {}s", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("error waiting for process: {e}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_compile_and_run_vision_ocr_on_blank_image_without_crashing() {
        let img = image::RgbImage::from_pixel(200, 80, image::Rgb([255, 255, 255]));
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        let (words, status) = run_macos_vision_ocr(&buf, "png");
        #[cfg(target_os = "macos")]
        {
            assert_eq!(status, OcrStatus::Ok, "Vision OCR should run cleanly on macOS");
            assert!(words.is_empty());
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert!(matches!(status, OcrStatus::Unavailable(_)));
            assert!(words.is_empty());
        }
    }
}

# `printmaster-scan-pipeline` Specification

## Purpose
Clean-room post-processing library for scanned pages from `printmaster-escl` (flatbed and single-pass duplex ADF): blank-page detection, coarse-to-fine auto-deskew, optional contrast/white-point cleanup, native offline macOS Vision OCR (`VNRecognizeTextRequest`), and lossless zero-recompression multi-page searchable PDF assembly.

## Public API
- `ScanPipelineOptions`: `drop_blank`, `blank_threshold`, `deskew`, `enhance_contrast`, `ocr`, `merge_pdf`, `dpi`, `jpeg_quality`.
- `RawScanPage { page_number, content_type, bytes }`: input scanned page.
- `PageMetrics { dark_ratio, edge_ratio, bg_luma, is_blank, skew_deg, deskewed }`: per-page diagnostics.
- `OcrWord { text, x, y, w, h, confidence }` & `OcrStatus { Ok, Skipped, Unavailable(String) }`.
- `ProcessedPage`: kept page with final JPEG bytes, dimensions, metrics, and extracted OCR text/words.
- `ScanPipelineResult`: kept pages, dropped blank page numbers, combined searchable PDF bytes (when `merge_pdf` is enabled), full extracted text, and OCR status.
- `process_scanned_pages(pages, opts) -> Result<ScanPipelineResult, ScanPipelineError>`.
- Lower-level helpers: `analyze_blank`, `detect_skew_degrees`, `deskew_image`, `enhance_document_contrast`, `run_macos_vision_ocr`, `build_searchable_pdf`.

## Dependencies
- `image` (already in workspace): JPEG/PNG decoding and re-encoding only when geometry/contrast changes.
- `serde`, `serde_json`, `thiserror` (already in workspace).
- Zero new third-party crates: PDF 1.4 assembly is pure Rust (direct `/DCTDecode` JPEG passthrough + invisible `3 Tr` text layer) and macOS OCR calls Apple's built-in Vision framework with bounded timeouts and graceful degradation.

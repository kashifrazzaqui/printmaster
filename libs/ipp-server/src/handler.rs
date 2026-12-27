//! RFC 8011 IPP 2.0 / IPP Everywhere request handler and job state machine.

use crate::codec::{IppAttribute, IppAttributeGroup, IppRequest, IppResponse, IppValue, op, status, tag};
use crate::model::{
    IppJobRecord, IppJobState, IppPrinterState, JobDispatchRequest, JobDispatchResult, JobTicket,
    PrintDispatcher, PrinterConfig, PrinterRuntimeState,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

/// Supported IPP `document-format` MIME types.
pub const SUPPORTED_DOCUMENT_FORMATS: &[&str] = &[
    "image/pwg-raster",
    "image/jpeg",
    "image/png",
    "application/octet-stream",
];

/// Supported PWG media names on the Canon MAXIFY MB5150.
pub const SUPPORTED_MEDIA: &[&str] = &[
    "iso_a4_210x297mm",
    "na_letter_8.5x11in",
    "na_legal_8.5x14in",
    "iso_a5_148x210mm",
    "iso_a6_105x148mm",
    "jis_b5_182x257mm",
    "na_executive_7.25x10.5in",
    "na_index-4x6_4x6in",
    "na_5x7_5x7in",
    "na_govt-letter_8x10in",
    "oe_photo-l_3.5x5in",
    "na_index-5x8_5x8in",
    "jpn_hagaki_100x148mm",
    "na_number-10_4.125x9.5in",
    "iso_dl_110x220mm",
];

/// Supported IPP `media-type` tokens (exposing all Canon MB5150 media types).
pub const SUPPORTED_MEDIA_TYPES: &[&str] = &[
    "stationery",
    "photographic",
    "photographic-glossy",
    "custom-media-type-canon-3",
    "custom-media-type-canon-17",
    "photographic-semi-gloss",
    "photographic-matte",
    "custom-media-type-canon-9",
    "envelope",
    "custom-media-type-canon-11",
    "custom-media-type-canon-12",
    "labels",
];

/// Supported `sides` keywords.
pub const SUPPORTED_SIDES: &[&str] = &["one-sided", "two-sided-long-edge", "two-sided-short-edge"];

/// Supported `print-color-mode` / `output-mode` keywords (matches live MB5150 + macOS CUPS).
pub const SUPPORTED_COLOR_MODES: &[&str] = &[
    "color",
    "monochrome",
    "auto",
    "auto-monochrome",
    "process-monochrome",
];

/// Job Creation attributes advertised via `job-creation-attributes-supported` (required by macOS PrintCore
/// to unlock Double-Sided, Media, Color Mode, and Quality controls in the Print dialog).
pub const JOB_CREATION_ATTRIBUTES_SUPPORTED: &[&str] = &[
    "copies",
    "finishings",
    "sides",
    "orientation-requested",
    "media",
    "print-quality",
    "printer-resolution",
    "output-bin",
    "media-col",
    "print-color-mode",
    "output-mode",
    "print-scaling",
    "ipp-attribute-fidelity",
    "job-name",
];

/// Supported `print-quality` enums (`3`=draft, `4`=normal, `5`=high).
pub const SUPPORTED_QUALITIES: &[i32] = &[3, 4, 5];

/// Maximum retained job history entries (ring eviction of oldest terminal jobs).
const MAX_JOB_HISTORY: usize = 200;

struct JobStore {
    next_id: i32,
    jobs: BTreeMap<i32, IppJobRecord>,
    /// Accumulated document bytes for `Create-Job` + `Send-Document` before `last-document=true`.
    pending_docs: BTreeMap<i32, Vec<u8>>,
}

/// Thread-safe IPP 2.0 / IPP Everywhere server engine.
pub struct IppPrinterEngine {
    config: PrinterConfig,
    runtime: RwLock<PrinterRuntimeState>,
    store: Mutex<JobStore>,
    dispatcher: Arc<dyn PrintDispatcher>,
    started_at: Instant,
}

impl IppPrinterEngine {
    /// Create a new IPP 2.0 printer engine backed by `dispatcher`.
    pub fn new(config: PrinterConfig, dispatcher: Arc<dyn PrintDispatcher>) -> Self {
        Self {
            config,
            runtime: RwLock::new(PrinterRuntimeState::default()),
            store: Mutex::new(JobStore {
                next_id: 1,
                jobs: BTreeMap::new(),
                pending_docs: BTreeMap::new(),
            }),
            dispatcher,
            started_at: Instant::now(),
        }
    }

    /// Borrow static printer configuration.
    pub fn config(&self) -> &PrinterConfig {
        &self.config
    }

    /// Replace live printer state (ink markers, ready media, idle/stopped state).
    pub fn update_runtime_state(&self, state: PrinterRuntimeState) {
        if let Ok(mut guard) = self.runtime.write() {
            *guard = state;
        }
    }

    /// Snapshot current runtime printer state.
    pub fn runtime_state(&self) -> PrinterRuntimeState {
        self.runtime
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Snapshot all tracked IPP jobs (newest first).
    pub fn list_jobs(&self) -> Vec<IppJobRecord> {
        self.store
            .lock()
            .map(|s| s.jobs.values().rev().cloned().collect())
            .unwrap_or_default()
    }

    /// Remove all terminal jobs (`Completed`, `Canceled`, `Aborted`) from history and return how many were removed.
    pub fn clear_completed_jobs(&self) -> usize {
        let Ok(mut store) = self.store.lock() else {
            return 0;
        };
        let before = store.jobs.len();
        store.jobs.retain(|_, j| !j.state.is_terminal());
        before - store.jobs.len()
    }

    /// Cancel a job by ID (used both by IPP `Cancel-Job` and the companion Web UI API).
    pub fn cancel_job_by_id(&self, job_id: i32) -> Result<IppJobRecord, (u16, String)> {
        let now = self.uptime_seconds();
        let cloned = {
            let mut store = self.store.lock().map_err(|_| {
                (
                    status::SERVER_INTERNAL_ERROR,
                    "job store lock poisoned".to_string(),
                )
            })?;
            let Some(job) = store.jobs.get_mut(&job_id) else {
                return Err((status::CLIENT_NOT_FOUND, format!("job {job_id} not found")));
            };
            if job.state.is_terminal() {
                return Err((
                    status::CLIENT_NOT_POSSIBLE,
                    format!("job {job_id} is already in terminal state {:?}", job.state),
                ));
            }
            job.state = IppJobState::Canceled;
            job.state_reason = IppJobState::Canceled.default_reason().to_string();
            job.completed_at_uptime = Some(now);
            let cloned = job.clone();
            store.pending_docs.remove(&job_id);
            cloned
        };
        self.dispatcher.on_job_canceled(job_id);
        Ok(cloned)
    }

    /// Transition a [`IppJobState::PendingHeld`] job to [`IppJobState::Processing`], run `dispatch_fn`
    /// without holding the job store lock, and record its final outcome (`Completed` or `Aborted`).
    pub fn release_held_job<F>(
        &self,
        job_id: i32,
        dispatch_fn: F,
    ) -> Result<IppJobRecord, (u16, String)>
    where
        F: FnOnce(JobTicket) -> Result<JobDispatchResult, String>,
    {
        let ticket = {
            let mut store = self.store.lock().map_err(|_| {
                (
                    status::SERVER_INTERNAL_ERROR,
                    "job store lock poisoned".to_string(),
                )
            })?;
            let Some(job) = store.jobs.get_mut(&job_id) else {
                return Err((status::CLIENT_NOT_FOUND, format!("job {job_id} not found")));
            };
            if job.state != IppJobState::PendingHeld {
                return Err((
                    status::CLIENT_NOT_POSSIBLE,
                    format!("job {job_id} is not held (current state {:?})", job.state),
                ));
            }
            job.state = IppJobState::Processing;
            job.state_reason = IppJobState::Processing.default_reason().to_string();
            job.ticket.clone()
        };

        let result = dispatch_fn(ticket);
        Ok(self.finalize_dispatched_job(job_id, result))
    }

    /// Seconds since engine start (RFC 8011 `printer-up-time`, always >= 1).
    pub fn uptime_seconds(&self) -> i32 {
        (self.started_at.elapsed().as_secs() as i32).max(1)
    }

    /// Handle a raw RFC 8010 binary IPP request and return the encoded RFC 8010 binary response.
    pub fn handle_raw(&self, raw_request: &[u8]) -> Vec<u8> {
        let req = match IppRequest::decode(raw_request) {
            Ok(r) => r,
            Err(e) => {
                let resp = IppResponse::new(
                    2,
                    0,
                    status::CLIENT_BAD_REQUEST,
                    1,
                    Some(&format!("invalid IPP request: {e}")),
                );
                return resp.encode().unwrap_or_default();
            }
        };
        let resp = self.handle_request(&req);
        resp.encode().unwrap_or_else(|e| {
            IppResponse::new(
                2,
                0,
                status::SERVER_INTERNAL_ERROR,
                req.request_id,
                Some(&format!("encode error: {e}")),
            )
            .encode()
            .unwrap_or_default()
        })
    }

    /// Handle a decoded [`IppRequest`] and return an [`IppResponse`].
    pub fn handle_request(&self, req: &IppRequest) -> IppResponse {
        // Accept IPP 1.0, 1.1, and 2.0 (echo request version in response per RFC 8011).
        if !matches!(
            (req.version_major, req.version_minor),
            (1, 0) | (1, 1) | (2, 0) | (2, 1) | (2, 2)
        ) {
            return IppResponse::new(
                2,
                0,
                status::SERVER_VERSION_NOT_SUPPORTED,
                req.request_id,
                Some("supported IPP versions are 1.1 and 2.0"),
            );
        }

        let (maj, min) = if req.version_major == 1 {
            (1, req.version_minor)
        } else {
            (2, 0)
        };

        if req.request_id == 0 {
            return IppResponse::new(
                maj,
                min,
                status::CLIENT_BAD_REQUEST,
                0,
                Some("request-id must be >= 1"),
            );
        }

        match req.operation_id {
            op::GET_PRINTER_ATTRIBUTES => self.handle_get_printer_attributes(req, maj, min),
            op::VALIDATE_JOB => self.handle_validate_job(req, maj, min),
            op::CREATE_JOB => self.handle_create_job(req, maj, min),
            op::SEND_DOCUMENT => self.handle_send_document(req, maj, min),
            op::PRINT_JOB => self.handle_print_job(req, maj, min),
            op::GET_JOB_ATTRIBUTES => self.handle_get_job_attributes(req, maj, min),
            op::GET_JOBS => self.handle_get_jobs(req, maj, min),
            op::CANCEL_JOB => self.handle_cancel_job(req, maj, min),
            op::CLOSE_JOB => self.handle_close_job(req, maj, min),
            op::IDENTIFY_PRINTER => IppResponse::new(maj, min, status::OK, req.request_id, None),
            other => IppResponse::new(
                maj,
                min,
                status::SERVER_OPERATION_NOT_SUPPORTED,
                req.request_id,
                Some(&format!("unsupported operation-id 0x{other:04x}")),
            ),
        }
    }

    fn handle_get_printer_attributes(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        let requested: Vec<&str> = req
            .operation_attributes()
            .and_then(|g| g.get("requested-attributes"))
            .map(|a| a.values.iter().filter_map(IppValue::as_str).collect())
            .unwrap_or_else(|| vec!["all"]);

        let include_all = requested.is_empty()
            || requested
                .iter()
                .any(|&k| k == "all" || k == "printer-description" || k == "job-template");
        let include_media_col_db = requested.contains(&"media-col-database");

        let runtime = self.runtime_state();
        let queued_jobs = self
            .store
            .lock()
            .map(|s| s.jobs.values().filter(|j| !j.state.is_terminal()).count() as i32)
            .unwrap_or(0);

        let all_attrs = self.build_printer_attributes(&runtime, queued_jobs, include_media_col_db);
        let mut printer_group = IppAttributeGroup::new(tag::PRINTER_ATTRIBUTES);
        for attr in all_attrs {
            if attr.name == "media-col-database" {
                if include_media_col_db {
                    printer_group.push(attr);
                }
            } else if include_all || requested.iter().any(|&r| r == attr.name) {
                printer_group.push(attr);
            }
        }

        let mut resp = IppResponse::new(maj, min, status::OK, req.request_id, None);
        resp.groups.push(printer_group);
        resp
    }

    fn build_printer_attributes(
        &self,
        rt: &PrinterRuntimeState,
        queued_jobs: i32,
        include_media_col_db: bool,
    ) -> Vec<IppAttribute> {
        let mut attrs = Vec::with_capacity(80);

        attrs.push(IppAttribute::new(
            "printer-uri-supported",
            IppValue::Uri(self.config.printer_uri.clone()),
        ));
        attrs.push(IppAttribute::new(
            "uri-security-supported",
            IppValue::Keyword("none".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "uri-authentication-supported",
            IppValue::Keyword("none".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "printer-name",
            IppValue::Name(self.config.name.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-dns-sd-name",
            IppValue::Name(self.config.name.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-info",
            IppValue::Text(self.config.info.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-location",
            IppValue::Text(self.config.location.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-make-and-model",
            IppValue::Text(self.config.make_and_model.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-uuid",
            IppValue::Uri(self.config.uuid.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-more-info",
            IppValue::Uri(self.config.more_info_uri.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-device-id",
            IppValue::Text(self.config.device_id_1284.clone()),
        ));
        attrs.push(IppAttribute::new(
            "printer-state",
            IppValue::Enum(rt.state as i32),
        ));
        attrs.push(IppAttribute::multi(
            "printer-state-reasons",
            rt.state_reasons
                .iter()
                .map(|r| IppValue::Keyword(r.clone()))
                .collect(),
        ));
        attrs.push(IppAttribute::new(
            "printer-is-accepting-jobs",
            IppValue::Boolean(rt.accepting_jobs),
        ));
        attrs.push(IppAttribute::new(
            "queued-job-count",
            IppValue::Integer(queued_jobs),
        ));
        attrs.push(IppAttribute::new(
            "printer-up-time",
            IppValue::Integer(self.uptime_seconds()),
        ));

        attrs.push(IppAttribute::multi(
            "ipp-versions-supported",
            vec![
                IppValue::Keyword("1.1".to_string()),
                IppValue::Keyword("2.0".to_string()),
            ],
        ));
        attrs.push(IppAttribute::multi(
            "operations-supported",
            vec![
                IppValue::Enum(op::PRINT_JOB as i32),
                IppValue::Enum(op::VALIDATE_JOB as i32),
                IppValue::Enum(op::CREATE_JOB as i32),
                IppValue::Enum(op::SEND_DOCUMENT as i32),
                IppValue::Enum(op::CANCEL_JOB as i32),
                IppValue::Enum(op::GET_JOB_ATTRIBUTES as i32),
                IppValue::Enum(op::GET_JOBS as i32),
                IppValue::Enum(op::GET_PRINTER_ATTRIBUTES as i32),
                IppValue::Enum(op::CLOSE_JOB as i32),
                IppValue::Enum(op::IDENTIFY_PRINTER as i32),
            ],
        ));
        attrs.push(IppAttribute::multi(
            "job-creation-attributes-supported",
            JOB_CREATION_ATTRIBUTES_SUPPORTED
                .iter()
                .map(|k| IppValue::Keyword((*k).to_string()))
                .collect(),
        ));
        attrs.push(IppAttribute::new(
            "multiple-document-jobs-supported",
            IppValue::Boolean(false),
        ));
        attrs.push(IppAttribute::multi(
            "which-jobs-supported",
            vec![
                IppValue::Keyword("completed".to_string()),
                IppValue::Keyword("not-completed".to_string()),
                IppValue::Keyword("all".to_string()),
            ],
        ));
        attrs.push(IppAttribute::new(
            "printer-get-attributes-supported",
            IppValue::Keyword("document-format".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "ipp-features-supported",
            IppValue::Keyword("ipp-everywhere".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "printer-kind",
            vec![
                IppValue::Keyword("document".to_string()),
                IppValue::Keyword("envelope".to_string()),
                IppValue::Keyword("label".to_string()),
                IppValue::Keyword("photo".to_string()),
            ],
        ));
        attrs.push(IppAttribute::new("pages-per-minute", IppValue::Integer(22)));
        attrs.push(IppAttribute::new(
            "pages-per-minute-color",
            IppValue::Integer(13),
        ));
        attrs.push(IppAttribute::new(
            "page-ranges-supported",
            IppValue::Boolean(false),
        ));
        attrs.push(IppAttribute::new(
            "charset-configured",
            IppValue::Charset("utf-8".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "charset-supported",
            IppValue::Charset("utf-8".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "natural-language-configured",
            IppValue::NaturalLanguage("en".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "generated-natural-language-supported",
            IppValue::NaturalLanguage("en".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "compression-supported",
            IppValue::Keyword("none".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "pdl-override-supported",
            IppValue::Keyword("attempted".to_string()),
        ));

        // Document formats & PWG Raster / IPP Everywhere capabilities.
        attrs.push(IppAttribute::new(
            "document-format-default",
            IppValue::MimeMediaType("application/octet-stream".to_string()),
        ));
        attrs.push(IppAttribute::new(
            "document-format-preferred",
            IppValue::MimeMediaType("image/pwg-raster".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "document-format-supported",
            SUPPORTED_DOCUMENT_FORMATS
                .iter()
                .map(|m| IppValue::MimeMediaType((*m).to_string()))
                .collect(),
        ));
        attrs.push(IppAttribute::multi(
            "pwg-raster-document-resolution-supported",
            vec![IppValue::dpi(300, 300), IppValue::dpi(600, 600)],
        ));
        attrs.push(IppAttribute::new(
            "pwg-raster-document-sheet-back",
            IppValue::Keyword("rotated".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "pwg-raster-document-type-supported",
            vec![
                IppValue::Keyword("srgb_8".to_string()),
                IppValue::Keyword("sgray_8".to_string()),
            ],
        ));

        // Color, resolution, quality, duplex, orientation, finishings, scaling, copies.
        attrs.push(IppAttribute::new("color-supported", IppValue::Boolean(true)));
        attrs.push(IppAttribute::new(
            "print-color-mode-default",
            IppValue::Keyword("color".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "print-color-mode-supported",
            SUPPORTED_COLOR_MODES
                .iter()
                .map(|m| IppValue::Keyword((*m).to_string()))
                .collect(),
        ));
        attrs.push(IppAttribute::new(
            "output-mode-default",
            IppValue::Keyword("color".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "output-mode-supported",
            SUPPORTED_COLOR_MODES
                .iter()
                .map(|m| IppValue::Keyword((*m).to_string()))
                .collect(),
        ));
        attrs.push(IppAttribute::new(
            "orientation-requested-default",
            IppValue::Enum(3),
        ));
        attrs.push(IppAttribute::multi(
            "orientation-requested-supported",
            vec![
                IppValue::Enum(3),
                IppValue::Enum(4),
                IppValue::Enum(5),
                IppValue::Enum(6),
            ],
        ));
        attrs.push(IppAttribute::new(
            "landscape-orientation-requested-preferred",
            IppValue::Enum(5),
        ));
        attrs.push(IppAttribute::new("finishings-default", IppValue::Enum(3)));
        attrs.push(IppAttribute::multi(
            "finishings-supported",
            vec![IppValue::Enum(3)],
        ));
        attrs.push(IppAttribute::new(
            "output-bin-default",
            IppValue::Keyword("face-up".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "output-bin-supported",
            vec![IppValue::Keyword("face-up".to_string())],
        ));
        attrs.push(IppAttribute::new(
            "print-scaling-default",
            IppValue::Keyword("auto".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "print-scaling-supported",
            vec![
                IppValue::Keyword("none".to_string()),
                IppValue::Keyword("fill".to_string()),
                IppValue::Keyword("fit".to_string()),
                IppValue::Keyword("auto-fit".to_string()),
                IppValue::Keyword("auto".to_string()),
            ],
        ));
        attrs.push(IppAttribute::new(
            "printer-resolution-default",
            IppValue::dpi(600, 600),
        ));
        attrs.push(IppAttribute::multi(
            "printer-resolution-supported",
            vec![IppValue::dpi(300, 300), IppValue::dpi(600, 600)],
        ));
        attrs.push(IppAttribute::new("print-quality-default", IppValue::Enum(4)));
        attrs.push(IppAttribute::multi(
            "print-quality-supported",
            SUPPORTED_QUALITIES
                .iter()
                .map(|&q| IppValue::Enum(q))
                .collect(),
        ));
        attrs.push(IppAttribute::new(
            "sides-default",
            IppValue::Keyword("one-sided".to_string()),
        ));
        attrs.push(IppAttribute::multi(
            "sides-supported",
            SUPPORTED_SIDES
                .iter()
                .map(|s| IppValue::Keyword((*s).to_string()))
                .collect(),
        ));
        attrs.push(IppAttribute::new("copies-default", IppValue::Integer(1)));
        attrs.push(IppAttribute::new(
            "copies-supported",
            IppValue::RangeOfInteger {
                lower: 1,
                upper: 99,
            },
        ));

        // Media & media-col (RFC 8010 collections required by macOS IPP Everywhere).
        attrs.push(IppAttribute::new(
            "media-default",
            IppValue::Keyword(rt.media_ready.clone()),
        ));
        attrs.push(IppAttribute::new(
            "media-ready",
            IppValue::Keyword(rt.media_ready.clone()),
        ));
        attrs.push(IppAttribute::multi(
            "media-supported",
            SUPPORTED_MEDIA
                .iter()
                .map(|m| IppValue::Keyword((*m).to_string()))
                .collect(),
        ));
        attrs.push(IppAttribute::multi(
            "media-type-supported",
            SUPPORTED_MEDIA_TYPES
                .iter()
                .map(|m| IppValue::Keyword((*m).to_string()))
                .collect(),
        ));
        attrs.push(IppAttribute::multi(
            "media-source-supported",
            vec![
                IppValue::Keyword("auto".to_string()),
                IppValue::Keyword("main".to_string()),
            ],
        ));
        attrs.push(IppAttribute::multi(
            "media-col-supported",
            vec![
                IppValue::Keyword("media-bottom-margin".to_string()),
                IppValue::Keyword("media-left-margin".to_string()),
                IppValue::Keyword("media-right-margin".to_string()),
                IppValue::Keyword("media-size".to_string()),
                IppValue::Keyword("media-source".to_string()),
                IppValue::Keyword("media-top-margin".to_string()),
                IppValue::Keyword("media-type".to_string()),
            ],
        ));
        attrs.push(IppAttribute::multi(
            "media-size-supported",
            SUPPORTED_MEDIA
                .iter()
                .map(|m| {
                    let (x, y) = media_dimensions_hundredths_mm(m);
                    IppValue::Collection(vec![
                        IppAttribute::new("x-dimension", IppValue::Integer(x)),
                        IppAttribute::new("y-dimension", IppValue::Integer(y)),
                    ])
                })
                .collect(),
        ));
        let (x_dim, y_dim) = media_dimensions_hundredths_mm(&rt.media_ready);
        let ready_col = build_media_col(x_dim, y_dim, &rt.media_type_ready, "main");
        attrs.push(IppAttribute::new("media-col-default", ready_col.clone()));
        attrs.push(IppAttribute::new("media-col-ready", ready_col));
        if include_media_col_db {
            attrs.push(IppAttribute::multi(
                "media-col-database",
                build_media_col_database(),
            ));
        }
        attrs.push(IppAttribute::multi(
            "printer-input-tray",
            vec![
                IppValue::OctetString(
                    b"type=other;mediafeed=-2;mediaxfeed=-2;maxcapacity=-2;level=-2;status=5;name=auto;"
                        .to_vec(),
                ),
                IppValue::OctetString(
                    b"type=sheetFeedAutoRemovableTray;mediafeed=-2;mediaxfeed=-2;maxcapacity=-2;level=-2;status=5;name=main;"
                        .to_vec(),
                ),
            ],
        ));
        attrs.push(IppAttribute::new(
            "printer-output-tray",
            IppValue::OctetString(
                b"type=unRemovableBin;maxcapacity=-2;remaining=-2;status=5;name=face-up;stackingorder=lastToFirst;pagedelivery=faceUp;"
                    .to_vec(),
            ),
        ));
        attrs.push(IppAttribute::new(
            "media-left-margin-supported",
            IppValue::Integer(340),
        ));
        attrs.push(IppAttribute::new(
            "media-right-margin-supported",
            IppValue::Integer(340),
        ));
        attrs.push(IppAttribute::new(
            "media-top-margin-supported",
            IppValue::Integer(300),
        ));
        attrs.push(IppAttribute::new(
            "media-bottom-margin-supported",
            IppValue::Integer(500),
        ));

        // Live ink supply telemetry.
        if !rt.markers.is_empty() {
            attrs.push(IppAttribute::multi(
                "marker-names",
                rt.markers
                    .iter()
                    .map(|m| IppValue::Name(m.name.clone()))
                    .collect(),
            ));
            attrs.push(IppAttribute::multi(
                "marker-colors",
                rt.markers
                    .iter()
                    .map(|m| IppValue::Name(m.color_hex.clone()))
                    .collect(),
            ));
            attrs.push(IppAttribute::multi(
                "marker-types",
                rt.markers
                    .iter()
                    .map(|m| IppValue::Keyword(m.supply_type.clone()))
                    .collect(),
            ));
            attrs.push(IppAttribute::multi(
                "marker-levels",
                rt.markers
                    .iter()
                    .map(|m| IppValue::Integer(m.level))
                    .collect(),
            ));
            attrs.push(IppAttribute::multi(
                "marker-low-levels",
                rt.markers
                    .iter()
                    .map(|m| IppValue::Integer(m.low_level))
                    .collect(),
            ));
            attrs.push(IppAttribute::multi(
                "marker-high-levels",
                rt.markers
                    .iter()
                    .map(|m| IppValue::Integer(m.high_level))
                    .collect(),
            ));
        }

        attrs
    }

    fn handle_validate_job(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        match self.parse_and_validate_ticket(req) {
            Ok((_, ignored)) if ignored.is_empty() => {
                IppResponse::new(maj, min, status::OK, req.request_id, None)
            }
            Ok((_, ignored)) => {
                let mut resp = IppResponse::new(
                    maj,
                    min,
                    status::OK_IGNORED_OR_SUBSTITUTED,
                    req.request_id,
                    None,
                );
                let mut ug = IppAttributeGroup::new(tag::UNSUPPORTED_ATTRIBUTES);
                for a in ignored {
                    ug.push(a);
                }
                resp.groups.push(ug);
                resp
            }
            Err((code, msg, unsupported)) => {
                let mut resp = IppResponse::new(maj, min, code, req.request_id, Some(&msg));
                if !unsupported.is_empty() {
                    let mut ug = IppAttributeGroup::new(tag::UNSUPPORTED_ATTRIBUTES);
                    for a in unsupported {
                        ug.push(a);
                    }
                    resp.groups.push(ug);
                }
                resp
            }
        }
    }

    fn handle_create_job(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        if !self.runtime_state().accepting_jobs {
            return IppResponse::new(
                maj,
                min,
                status::SERVER_BUSY,
                req.request_id,
                Some("printer is not currently accepting jobs"),
            );
        }
        let (ticket, ignored) = match self.parse_and_validate_ticket(req) {
            Ok(res) => res,
            Err((code, msg, unsupported)) => {
                let mut resp = IppResponse::new(maj, min, code, req.request_id, Some(&msg));
                if !unsupported.is_empty() {
                    let mut ug = IppAttributeGroup::new(tag::UNSUPPORTED_ATTRIBUTES);
                    for a in unsupported {
                        ug.push(a);
                    }
                    resp.groups.push(ug);
                }
                return resp;
            }
        };

        let record = match self.insert_job(ticket, IppJobState::PendingHeld) {
            Ok(r) => r,
            Err(e) => {
                return IppResponse::new(
                    maj,
                    min,
                    status::SERVER_INTERNAL_ERROR,
                    req.request_id,
                    Some(&e),
                );
            }
        };
        self.dispatcher.on_job_created(record.id);

        let code = if ignored.is_empty() {
            status::OK
        } else {
            status::OK_IGNORED_OR_SUBSTITUTED
        };
        let mut resp = IppResponse::new(maj, min, code, req.request_id, None);
        if !ignored.is_empty() {
            let mut ug = IppAttributeGroup::new(tag::UNSUPPORTED_ATTRIBUTES);
            for a in ignored {
                ug.push(a);
            }
            resp.groups.push(ug);
        }
        resp.groups.push(job_summary_group(&record));
        resp
    }

    fn handle_send_document(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        let Some(job_id) = extract_job_id(req) else {
            return IppResponse::new(
                maj,
                min,
                status::CLIENT_BAD_REQUEST,
                req.request_id,
                Some("Send-Document requires job-id or job-uri"),
            );
        };

        let last_document = req
            .operation_attributes()
            .and_then(|g| g.get_bool("last-document"))
            .unwrap_or(true);
        let override_fmt = req
            .operation_attributes()
            .and_then(|g| g.get_str("document-format"))
            .map(ToString::to_string);

        if let Some(ref fmt) = override_fmt {
            if !SUPPORTED_DOCUMENT_FORMATS.contains(&fmt.as_str()) {
                return IppResponse::new(
                    maj,
                    min,
                    status::CLIENT_DOCUMENT_FORMAT_NOT_SUPPORTED,
                    req.request_id,
                    Some(&format!("unsupported document-format {fmt:?}")),
                );
            }
        }

        let dispatch_req = {
            let Ok(mut store) = self.store.lock() else {
                return IppResponse::new(
                    maj,
                    min,
                    status::SERVER_INTERNAL_ERROR,
                    req.request_id,
                    Some("job store lock poisoned"),
                );
            };
            let Some(job) = store.jobs.get_mut(&job_id) else {
                return IppResponse::new(
                    maj,
                    min,
                    status::CLIENT_NOT_FOUND,
                    req.request_id,
                    Some(&format!("job {job_id} not found")),
                );
            };
            if job.state.is_terminal() {
                return IppResponse::new(
                    maj,
                    min,
                    status::CLIENT_NOT_POSSIBLE,
                    req.request_id,
                    Some(&format!(
                        "cannot Send-Document to job {job_id} in terminal state {:?}",
                        job.state
                    )),
                );
            }
            if let Some(fmt) = override_fmt {
                job.ticket.document_format = fmt;
            }
            let ticket_clone = job.ticket.clone();

            let doc_buf = store.pending_docs.entry(job_id).or_default();
            doc_buf.extend_from_slice(&req.document_data);
            let total_len = doc_buf.len();

            if !last_document {
                if let Some(job_mut) = store.jobs.get_mut(&job_id) {
                    job_mut.document_bytes = total_len;
                    let mut resp = IppResponse::new(maj, min, status::OK, req.request_id, None);
                    resp.groups.push(job_summary_group(job_mut));
                    return resp;
                }
            }

            let data = store.pending_docs.remove(&job_id).unwrap_or_default();
            let should_hold = self.dispatcher.should_hold_job(&ticket_clone);
            if let Some(job_mut) = store.jobs.get_mut(&job_id) {
                job_mut.document_bytes = data.len();
                if should_hold {
                    job_mut.state = IppJobState::PendingHeld;
                    job_mut.state_reason = "job-hold-until-specified".to_string();
                } else {
                    job_mut.state = IppJobState::Processing;
                    job_mut.state_reason = IppJobState::Processing.default_reason().to_string();
                }
            }
            (
                should_hold,
                JobDispatchRequest {
                    job_id,
                    ticket: ticket_clone,
                    document_data: data,
                },
            )
        };

        let (should_hold, dispatch_req) = dispatch_req;
        let record = if should_hold {
            self.park_held_job(dispatch_req)
        } else {
            self.run_dispatch(dispatch_req)
        };
        let mut resp = IppResponse::new(maj, min, status::OK, req.request_id, None);
        resp.groups.push(job_summary_group(&record));
        resp
    }

    fn handle_print_job(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        if !self.runtime_state().accepting_jobs {
            return IppResponse::new(
                maj,
                min,
                status::SERVER_BUSY,
                req.request_id,
                Some("printer is not currently accepting jobs"),
            );
        }
        let (ticket, ignored) = match self.parse_and_validate_ticket(req) {
            Ok(res) => res,
            Err((code, msg, unsupported)) => {
                let mut resp = IppResponse::new(maj, min, code, req.request_id, Some(&msg));
                if !unsupported.is_empty() {
                    let mut ug = IppAttributeGroup::new(tag::UNSUPPORTED_ATTRIBUTES);
                    for a in unsupported {
                        ug.push(a);
                    }
                    resp.groups.push(ug);
                }
                return resp;
            }
        };

        let should_hold = self.dispatcher.should_hold_job(&ticket);
        let initial_state = if should_hold {
            IppJobState::PendingHeld
        } else {
            IppJobState::Processing
        };
        let created = match self.insert_job(ticket.clone(), initial_state) {
            Ok(r) => r,
            Err(e) => {
                return IppResponse::new(
                    maj,
                    min,
                    status::SERVER_INTERNAL_ERROR,
                    req.request_id,
                    Some(&e),
                );
            }
        };
        if let Ok(mut store) = self.store.lock() {
            if let Some(j) = store.jobs.get_mut(&created.id) {
                j.document_bytes = req.document_data.len();
                if should_hold {
                    j.state_reason = "job-hold-until-specified".to_string();
                }
            }
        }

        let dispatch_req = JobDispatchRequest {
            job_id: created.id,
            ticket,
            document_data: req.document_data.clone(),
        };
        let record = if should_hold {
            self.park_held_job(dispatch_req)
        } else {
            self.run_dispatch(dispatch_req)
        };

        let code = if ignored.is_empty() {
            status::OK
        } else {
            status::OK_IGNORED_OR_SUBSTITUTED
        };
        let mut resp = IppResponse::new(maj, min, code, req.request_id, None);
        if !ignored.is_empty() {
            let mut ug = IppAttributeGroup::new(tag::UNSUPPORTED_ATTRIBUTES);
            for a in ignored {
                ug.push(a);
            }
            resp.groups.push(ug);
        }
        resp.groups.push(job_summary_group(&record));
        resp
    }

    fn handle_get_job_attributes(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        let Some(job_id) = extract_job_id(req) else {
            return IppResponse::new(
                maj,
                min,
                status::CLIENT_BAD_REQUEST,
                req.request_id,
                Some("Get-Job-Attributes requires job-id or job-uri"),
            );
        };
        let job = self
            .store
            .lock()
            .ok()
            .and_then(|s| s.jobs.get(&job_id).cloned());
        let Some(record) = job else {
            return IppResponse::new(
                maj,
                min,
                status::CLIENT_NOT_FOUND,
                req.request_id,
                Some(&format!("job {job_id} not found")),
            );
        };

        let mut resp = IppResponse::new(maj, min, status::OK, req.request_id, None);
        resp.groups.push(job_full_group(&record));
        resp
    }

    fn handle_get_jobs(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        let which = req
            .operation_attributes()
            .and_then(|g| g.get_str("which-jobs"))
            .unwrap_or("not-completed");
        let limit = req
            .operation_attributes()
            .and_then(|g| g.get_i32("limit"))
            .map(|l| l.max(0) as usize);

        let jobs: Vec<IppJobRecord> = self
            .store
            .lock()
            .map(|s| {
                s.jobs
                    .values()
                    .filter(|j| match which {
                        "completed" => j.state.is_terminal(),
                        "all" => true,
                        _ => !j.state.is_terminal(),
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let mut resp = IppResponse::new(maj, min, status::OK, req.request_id, None);
        for job in jobs.into_iter().take(limit.unwrap_or(usize::MAX)) {
            resp.groups.push(job_full_group(&job));
        }
        resp
    }

    fn handle_cancel_job(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        let Some(job_id) = extract_job_id(req) else {
            return IppResponse::new(
                maj,
                min,
                status::CLIENT_BAD_REQUEST,
                req.request_id,
                Some("Cancel-Job requires job-id or job-uri"),
            );
        };
        match self.cancel_job_by_id(job_id) {
            Ok(_) => IppResponse::new(maj, min, status::OK, req.request_id, None),
            Err((code, msg)) => IppResponse::new(maj, min, code, req.request_id, Some(&msg)),
        }
    }

    fn handle_close_job(&self, req: &IppRequest, maj: u8, min: u8) -> IppResponse {
        let Some(job_id) = extract_job_id(req) else {
            return IppResponse::new(
                maj,
                min,
                status::CLIENT_BAD_REQUEST,
                req.request_id,
                Some("Close-Job requires job-id or job-uri"),
            );
        };
        let dispatch_req = {
            let Ok(mut store) = self.store.lock() else {
                return IppResponse::new(
                    maj,
                    min,
                    status::SERVER_INTERNAL_ERROR,
                    req.request_id,
                    Some("job store lock poisoned"),
                );
            };
            let Some(is_terminal) = store.jobs.get(&job_id).map(|j| j.state.is_terminal()) else {
                return IppResponse::new(
                    maj,
                    min,
                    status::CLIENT_NOT_FOUND,
                    req.request_id,
                    Some(&format!("job {job_id} not found")),
                );
            };
            if is_terminal {
                return IppResponse::new(maj, min, status::OK, req.request_id, None);
            }
            let data = store.pending_docs.remove(&job_id).unwrap_or_default();
            let job = store
                .jobs
                .get_mut(&job_id)
                .expect("job existence already checked");
            if data.is_empty() {
                let now = self.uptime_seconds();
                job.state = IppJobState::Completed;
                job.state_reason = IppJobState::Completed.default_reason().to_string();
                job.completed_at_uptime = Some(now);
                return IppResponse::new(maj, min, status::OK, req.request_id, None);
            }
            let should_hold = self.dispatcher.should_hold_job(&job.ticket);
            job.document_bytes = data.len();
            if should_hold {
                job.state = IppJobState::PendingHeld;
                job.state_reason = "job-hold-until-specified".to_string();
            } else {
                job.state = IppJobState::Processing;
                job.state_reason = IppJobState::Processing.default_reason().to_string();
            }
            (
                should_hold,
                JobDispatchRequest {
                    job_id,
                    ticket: job.ticket.clone(),
                    document_data: data,
                },
            )
        };
        let (should_hold, dispatch_req) = dispatch_req;
        if should_hold {
            let _ = self.park_held_job(dispatch_req);
        } else {
            let _ = self.run_dispatch(dispatch_req);
        }
        IppResponse::new(maj, min, status::OK, req.request_id, None)
    }

    fn insert_job(
        &self,
        ticket: JobTicket,
        initial_state: IppJobState,
    ) -> Result<IppJobRecord, String> {
        let now = self.uptime_seconds();
        let mut store = self
            .store
            .lock()
            .map_err(|_| "job store lock poisoned".to_string())?;
        let id = store.next_id;
        store.next_id += 1;

        let uri = format!(
            "{}/jobs/{id}",
            self.config.printer_uri.trim_end_matches('/')
        );
        let rec = IppJobRecord {
            id,
            uri,
            state: initial_state,
            state_reason: initial_state.default_reason().to_string(),
            ticket,
            created_at_uptime: now,
            completed_at_uptime: None,
            document_bytes: 0,
            pages_printed: 0,
            wire_protocol: None,
            wire_bytes: None,
            dry_run: true,
            error_message: None,
        };
        store.jobs.insert(id, rec.clone());

        // Prune oldest terminal jobs if history exceeds MAX_JOB_HISTORY.
        if store.jobs.len() > MAX_JOB_HISTORY {
            let removable: Vec<i32> = store
                .jobs
                .iter()
                .filter(|(_, j)| j.state.is_terminal())
                .map(|(&k, _)| k)
                .take(store.jobs.len().saturating_sub(MAX_JOB_HISTORY))
                .collect();
            for k in removable {
                store.jobs.remove(&k);
            }
        }

        Ok(rec)
    }

    fn park_held_job(&self, req: JobDispatchRequest) -> IppJobRecord {
        let job_id = req.job_id;
        let hold_res = self.dispatcher.on_job_held(req);
        let now = self.uptime_seconds();
        let mut store = self.store.lock().expect("job store lock poisoned");
        let job = store
            .jobs
            .get_mut(&job_id)
            .expect("held job must exist in store");
        if job.state == IppJobState::Canceled {
            return job.clone();
        }
        if let Err(err) = hold_res {
            job.state = IppJobState::Aborted;
            job.state_reason = IppJobState::Aborted.default_reason().to_string();
            job.completed_at_uptime = Some(now);
            job.error_message = Some(err);
        }
        job.clone()
    }

    fn run_dispatch(&self, req: JobDispatchRequest) -> IppJobRecord {
        let job_id = req.job_id;
        let result = self.dispatcher.dispatch(req);
        self.finalize_dispatched_job(job_id, result)
    }

    fn finalize_dispatched_job(
        &self,
        job_id: i32,
        result: Result<JobDispatchResult, String>,
    ) -> IppJobRecord {
        let now = self.uptime_seconds();
        let mut store = self.store.lock().expect("job store lock poisoned");
        let job = store
            .jobs
            .get_mut(&job_id)
            .expect("dispatched job must exist in store");

        // Respect concurrent cancellation that occurred while dispatching.
        if job.state == IppJobState::Canceled {
            return job.clone();
        }

        match result {
            Ok(JobDispatchResult {
                pages_printed,
                wire_protocol,
                wire_bytes,
                dry_run,
            }) => {
                job.state = IppJobState::Completed;
                job.state_reason = IppJobState::Completed.default_reason().to_string();
                job.completed_at_uptime = Some(now);
                job.pages_printed = pages_printed;
                job.wire_protocol = Some(wire_protocol);
                job.wire_bytes = Some(wire_bytes);
                job.dry_run = dry_run;
                job.error_message = None;
            }
            Err(err) => {
                job.state = IppJobState::Aborted;
                job.state_reason = IppJobState::Aborted.default_reason().to_string();
                job.completed_at_uptime = Some(now);
                job.error_message = Some(err);
            }
        }
        job.clone()
    }

    #[allow(clippy::type_complexity)]
    fn parse_and_validate_ticket(
        &self,
        req: &IppRequest,
    ) -> Result<(JobTicket, Vec<IppAttribute>), (u16, String, Vec<IppAttribute>)> {
        let op_g = req.operation_attributes();
        let job_g = req.job_attributes();
        let rt = self.runtime_state();

        let mut ticket = JobTicket {
            media: rt.media_ready,
            media_type: rt.media_type_ready,
            ..JobTicket::default()
        };

        // Per RFC 8011 §4.2.1.1, default ipp-attribute-fidelity is false (substitute/ignore
        // unrecognized optional attributes unless the client explicitly demands fidelity=true).
        let fidelity = op_g
            .and_then(|g| g.get_bool("ipp-attribute-fidelity"))
            .unwrap_or(false);

        if let Some(g) = op_g {
            if let Some(name) = g.get_str("job-name") {
                ticket.job_name = name.to_string();
            }
            if let Some(user) = g.get_str("requesting-user-name") {
                ticket.user_name = user.to_string();
            }
            if let Some(fmt) = g.get_str("document-format") {
                if !SUPPORTED_DOCUMENT_FORMATS.contains(&fmt) {
                    return Err((
                        status::CLIENT_DOCUMENT_FORMAT_NOT_SUPPORTED,
                        format!("unsupported document-format {fmt:?}"),
                        vec![IppAttribute::new(
                            "document-format",
                            IppValue::MimeMediaType(fmt.to_string()),
                        )],
                    ));
                }
                ticket.document_format = fmt.to_string();
            }
        }

        let mut unsupported = Vec::new();
        let mut hardware_conflict = Vec::new();
        if let Some(g) = job_g {
            if let Some(media) = g.get_str("media") {
                if let Some(canonical) = normalize_media_name(media) {
                    ticket.media = canonical.to_string();
                } else {
                    unsupported.push(IppAttribute::new(
                        "media",
                        IppValue::Keyword(media.to_string()),
                    ));
                }
            }
            if let Some(IppValue::Collection(col)) = g.get("media-col").and_then(IppAttribute::first)
            {
                // Extract media-size { x-dimension, y-dimension } from media-col when present.
                if let Some(IppValue::Collection(sz)) = col
                    .iter()
                    .find(|a| a.name == "media-size")
                    .and_then(IppAttribute::first)
                {
                    let x = sz
                        .iter()
                        .find(|a| a.name == "x-dimension")
                        .and_then(IppAttribute::first)
                        .and_then(IppValue::as_i32);
                    let y = sz
                        .iter()
                        .find(|a| a.name == "y-dimension")
                        .and_then(IppAttribute::first)
                        .and_then(IppValue::as_i32);
                    if let (Some(x_dim), Some(y_dim)) = (x, y) {
                        if let Some(matched) = match_media_by_dimensions(x_dim, y_dim) {
                            ticket.media = matched.to_string();
                        }
                    }
                }
                if let Some(mt) = col
                    .iter()
                    .find(|a| a.name == "media-type")
                    .and_then(IppAttribute::first)
                    .and_then(IppValue::as_str)
                {
                    let trimmed = mt.trim();
                    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
                        if let Some(canonical) = normalize_media_type(trimmed) {
                            ticket.media_type = canonical.to_string();
                        } else {
                            unsupported.push(IppAttribute::new(
                                "media-type",
                                IppValue::Keyword(mt.to_string()),
                            ));
                        }
                    }
                }
            }
            if let Some(mt) = g.get_str("media-type") {
                let trimmed = mt.trim();
                if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
                    if let Some(canonical) = normalize_media_type(trimmed) {
                        ticket.media_type = canonical.to_string();
                    } else {
                        unsupported.push(IppAttribute::new(
                            "media-type",
                            IppValue::Keyword(mt.to_string()),
                        ));
                    }
                }
            }
            if let Some(cm) = g.get_str("print-color-mode").or_else(|| g.get_str("output-mode")) {
                let lower = cm.trim().to_ascii_lowercase();
                if let Some(&canonical) = SUPPORTED_COLOR_MODES.iter().find(|&&m| m == lower) {
                    ticket.color_mode = canonical.to_string();
                } else if lower == "bi-level" {
                    ticket.color_mode = "monochrome".to_string();
                } else {
                    unsupported.push(IppAttribute::new(
                        "print-color-mode",
                        IppValue::Keyword(cm.to_string()),
                    ));
                }
            }
            if let Some(sides) = g.get_str("sides") {
                let lower = sides.trim().to_ascii_lowercase();
                if let Some(&canonical) = SUPPORTED_SIDES.iter().find(|&&s| s == lower) {
                    ticket.sides = canonical.to_string();
                } else {
                    unsupported.push(IppAttribute::new(
                        "sides",
                        IppValue::Keyword(sides.to_string()),
                    ));
                }
            }
            if let Some(q) = g.get_i32("print-quality") {
                if SUPPORTED_QUALITIES.contains(&q) {
                    ticket.print_quality = q;
                } else {
                    unsupported.push(IppAttribute::new("print-quality", IppValue::Enum(q)));
                }
            }
            if let Some(IppValue::Resolution { x, y, units: 3 }) =
                g.get("printer-resolution").and_then(IppAttribute::first)
            {
                if (*x == 300 && *y == 300) || (*x == 600 && *y == 600) {
                    ticket.resolution_dpi = *x;
                } else {
                    unsupported.push(IppAttribute::new(
                        "printer-resolution",
                        IppValue::dpi(*x, *y),
                    ));
                }
            }
            if let Some(c) = g.get_i32("copies") {
                if (1..=99).contains(&c) {
                    ticket.copies = c;
                } else {
                    unsupported.push(IppAttribute::new("copies", IppValue::Integer(c)));
                }
            }
        }

        // Enforce MB5150 hardware duplex constraint (Plain paper + A4/Letter only).
        if ticket.sides != "one-sided" {
            let duplex_ok = ticket.media_type == "stationery"
                && matches!(
                    ticket.media.as_str(),
                    "iso_a4_210x297mm" | "na_letter_8.5x11in"
                );
            if !duplex_ok {
                hardware_conflict.push(IppAttribute::new(
                    "sides",
                    IppValue::Keyword(ticket.sides.clone()),
                ));
            }
        }

        if !hardware_conflict.is_empty() {
            hardware_conflict.extend(unsupported);
            return Err((
                status::CLIENT_ATTRIBUTES_NOT_SUPPORTED,
                "duplex printing is only supported on plain A4 or Letter paper on Canon MB5150"
                    .to_string(),
                hardware_conflict,
            ));
        }

        if !unsupported.is_empty() && fidelity {
            return Err((
                status::CLIENT_ATTRIBUTES_NOT_SUPPORTED,
                "one or more job attributes are unsupported and ipp-attribute-fidelity=true"
                    .to_string(),
                unsupported,
            ));
        }

        Ok((ticket, unsupported))
    }
}

fn extract_job_id(req: &IppRequest) -> Option<i32> {
    let g = req.operation_attributes()?;
    if let Some(id) = g.get_i32("job-id") {
        return Some(id);
    }
    let uri = g.get_str("job-uri")?;
    uri.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

fn job_summary_group(rec: &IppJobRecord) -> IppAttributeGroup {
    let mut g = IppAttributeGroup::new(tag::JOB_ATTRIBUTES);
    g.push(IppAttribute::new("job-uri", IppValue::Uri(rec.uri.clone())));
    g.push(IppAttribute::new("job-id", IppValue::Integer(rec.id)));
    g.push(IppAttribute::new(
        "job-state",
        IppValue::Enum(rec.state as i32),
    ));
    g.push(IppAttribute::new(
        "job-state-reasons",
        IppValue::Keyword(rec.state_reason.clone()),
    ));
    g
}

fn job_full_group(rec: &IppJobRecord) -> IppAttributeGroup {
    let mut g = job_summary_group(rec);
    g.push(IppAttribute::new(
        "job-name",
        IppValue::Name(rec.ticket.job_name.clone()),
    ));
    g.push(IppAttribute::new(
        "job-originating-user-name",
        IppValue::Name(rec.ticket.user_name.clone()),
    ));
    g.push(IppAttribute::new(
        "time-at-creation",
        IppValue::Integer(rec.created_at_uptime),
    ));
    if let Some(done) = rec.completed_at_uptime {
        g.push(IppAttribute::new(
            "time-at-completed",
            IppValue::Integer(done),
        ));
    }
    g.push(IppAttribute::new(
        "job-impressions-completed",
        IppValue::Integer(rec.pages_printed as i32),
    ));
    g.push(IppAttribute::new(
        "document-format",
        IppValue::MimeMediaType(rec.ticket.document_format.clone()),
    ));
    g
}

fn build_media_col(x_dim: i32, y_dim: i32, media_type: &str, media_source: &str) -> IppValue {
    IppValue::Collection(vec![
        IppAttribute::new(
            "media-size",
            IppValue::Collection(vec![
                IppAttribute::new("x-dimension", IppValue::Integer(x_dim)),
                IppAttribute::new("y-dimension", IppValue::Integer(y_dim)),
            ]),
        ),
        IppAttribute::new("media-bottom-margin", IppValue::Integer(500)),
        IppAttribute::new("media-left-margin", IppValue::Integer(340)),
        IppAttribute::new("media-right-margin", IppValue::Integer(340)),
        IppAttribute::new("media-source", IppValue::Keyword(media_source.to_string())),
        IppAttribute::new("media-top-margin", IppValue::Integer(300)),
        IppAttribute::new("media-type", IppValue::Keyword(media_type.to_string())),
    ])
}

fn build_media_col_database() -> Vec<IppValue> {
    const DB_TYPES: &[&str] = &[
        "stationery",
        "photographic-glossy",
        "photographic-matte",
        "envelope",
        "labels",
    ];
    let mut entries = Vec::with_capacity(SUPPORTED_MEDIA.len() * DB_TYPES.len());
    for &media in SUPPORTED_MEDIA {
        let (x, y) = media_dimensions_hundredths_mm(media);
        for &mt in DB_TYPES {
            entries.push(build_media_col(x, y, mt, "main"));
        }
    }
    entries
}

fn media_dimensions_hundredths_mm(pwg_media: &str) -> (i32, i32) {
    match pwg_media {
        "iso_a4_210x297mm" => (21000, 29700),
        "na_letter_8.5x11in" => (21590, 27940),
        "na_legal_8.5x14in" => (21590, 35560),
        "iso_a5_148x210mm" => (14800, 21000),
        "iso_a6_105x148mm" => (10500, 14800),
        "jis_b5_182x257mm" => (18200, 25700),
        "na_executive_7.25x10.5in" => (18415, 26670),
        "na_index-4x6_4x6in" => (10160, 15240),
        "na_5x7_5x7in" => (12700, 17780),
        "na_govt-letter_8x10in" => (20320, 25400),
        "oe_photo-l_3.5x5in" => (8890, 12700),
        "na_index-5x8_5x8in" => (12700, 20320),
        "jpn_hagaki_100x148mm" => (10000, 14800),
        "na_number-10_4.125x9.5in" => (10477, 24130),
        "iso_dl_110x220mm" => (11000, 22000),
        _ => (21000, 29700),
    }
}

fn match_media_by_dimensions(x_dim: i32, y_dim: i32) -> Option<&'static str> {
    let mut best: Option<(&'static str, i32)> = None;
    for &media in SUPPORTED_MEDIA {
        let (mx, my) = media_dimensions_hundredths_mm(media);
        let diff = (mx - x_dim).abs() + (my - y_dim).abs();
        if diff <= 300 && best.is_none_or(|(_, d)| diff < d) {
            best = Some((media, diff));
        }
    }
    best.map(|(m, _)| m)
}

fn normalize_media_name(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    if let Some(&m) = SUPPORTED_MEDIA.iter().find(|&&m| m == lower) {
        return Some(m);
    }
    match lower.as_str() {
        "a4" => Some("iso_a4_210x297mm"),
        "letter" => Some("na_letter_8.5x11in"),
        "legal" => Some("na_legal_8.5x14in"),
        "a5" => Some("iso_a5_148x210mm"),
        "a6" => Some("iso_a6_105x148mm"),
        "b5" => Some("jis_b5_182x257mm"),
        "executive" => Some("na_executive_7.25x10.5in"),
        "4x6" => Some("na_index-4x6_4x6in"),
        "5x7" => Some("na_5x7_5x7in"),
        "8x10" | "custom_canon_203x254mm" => Some("na_govt-letter_8x10in"),
        "3.5x5" | "custom_canon_89x127mm" => Some("oe_photo-l_3.5x5in"),
        "5x8" | "custom_canon_127x178mm" => Some("na_index-5x8_5x8in"),
        "postcard" | "hagaki" => Some("jpn_hagaki_100x148mm"),
        "env10" => Some("na_number-10_4.125x9.5in"),
        "envdl" => Some("iso_dl_110x220mm"),
        _ => None,
    }
}

fn normalize_media_type(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    if let Some(&mt) = SUPPORTED_MEDIA_TYPES.iter().find(|&&m| m == lower) {
        return Some(mt);
    }
    // Strip hyphens/underscores/spaces so macOS PPD CamelCase tokens like `Stationery`,
    // `PhotographicGlossy`, and `CustomMediaTypeCanon3` match cleanly.
    let compact: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    for &mt in SUPPORTED_MEDIA_TYPES {
        let mt_compact: String = mt.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        if mt_compact == compact {
            return Some(mt);
        }
    }
    match compact.as_str() {
        "plain" | "plainpaper" | "stationerylightweight" => Some("stationery"),
        "photo" | "photopaper" => Some("photographic"),
        "glossy" | "glossypaper" => Some("photographic-glossy"),
        "semigloss" | "photographicsemiglossy" => Some("photographic-semi-gloss"),
        "matte" | "mattephoto" => Some("photographic-matte"),
        "label" => Some("labels"),
        _ => None,
    }
}

/// Suppress unused import warnings while keeping `IppPrinterState` wired through handler.
pub const fn is_printer_ready(state: IppPrinterState) -> bool {
    matches!(state, IppPrinterState::Idle | IppPrinterState::Processing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingDispatcher {
        calls: AtomicUsize,
        fail: bool,
    }

    impl PrintDispatcher for RecordingDispatcher {
        fn dispatch(&self, req: JobDispatchRequest) -> Result<JobDispatchResult, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err("simulated hardware fault".to_string());
            }
            Ok(JobDispatchResult {
                pages_printed: 1,
                wire_protocol: "bjraster3".to_string(),
                wire_bytes: req.document_data.len().max(1),
                dry_run: true,
            })
        }
    }

    fn base_op_group() -> IppAttributeGroup {
        let mut g = IppAttributeGroup::new(tag::OPERATION_ATTRIBUTES);
        g.push(IppAttribute::new(
            "attributes-charset",
            IppValue::Charset("utf-8".to_string()),
        ));
        g.push(IppAttribute::new(
            "attributes-natural-language",
            IppValue::NaturalLanguage("en".to_string()),
        ));
        g.push(IppAttribute::new(
            "printer-uri",
            IppValue::Uri("ipp://127.0.0.1:6310/ipp/print".to_string()),
        ));
        g
    }

    #[test]
    fn should_expose_full_mb5150_attributes_and_live_markers_on_get_printer_attributes() {
        let disp = Arc::new(RecordingDispatcher {
            calls: AtomicUsize::new(0),
            fail: false,
        });
        let engine = IppPrinterEngine::new(PrinterConfig::default_mb5150("127.0.0.1", 6310), disp);
        let mut rt = PrinterRuntimeState::default();
        rt.markers[0].level = 80;
        engine.update_runtime_state(rt);

        let req = IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::GET_PRINTER_ATTRIBUTES,
            request_id: 7,
            groups: vec![base_op_group()],
            document_data: vec![],
        };
        let raw_resp = engine.handle_raw(&req.encode().unwrap());
        let resp = IppResponse::decode(&raw_resp).unwrap();
        assert_eq!(resp.status_code, status::OK);
        assert_eq!(resp.request_id, 7);

        let pg = resp.groups_by_tag(tag::PRINTER_ATTRIBUTES)[0];
        assert_eq!(
            pg.get_str("printer-make-and-model"),
            Some("Canon MAXIFY MB5150 (PrintMaster)")
        );
        let levels: Vec<i32> = pg
            .get("marker-levels")
            .unwrap()
            .values
            .iter()
            .filter_map(IppValue::as_i32)
            .collect();
        assert_eq!(levels[0], 80);
        // Verify quality 3/4/5 and 300+600 dpi are both advertised (unlike native AirPrint!).
        let quals: Vec<i32> = pg
            .get("print-quality-supported")
            .unwrap()
            .values
            .iter()
            .filter_map(IppValue::as_i32)
            .collect();
        assert_eq!(quals, vec![3, 4, 5]);
    }

    #[test]
    fn should_run_create_job_send_document_and_reject_mutations_on_terminal_jobs() {
        let disp = Arc::new(RecordingDispatcher {
            calls: AtomicUsize::new(0),
            fail: false,
        });
        let engine = IppPrinterEngine::new(
            PrinterConfig::default_mb5150("127.0.0.1", 6310),
            disp.clone(),
        );

        // 1. Create-Job
        let mut op_create = base_op_group();
        op_create.push(IppAttribute::new(
            "job-name",
            IppValue::Name("Two-Step Job".to_string()),
        ));
        let create_req = IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::CREATE_JOB,
            request_id: 1,
            groups: vec![op_create],
            document_data: vec![],
        };
        let create_resp = engine.handle_request(&create_req);
        assert_eq!(create_resp.status_code, status::OK);
        let job_id = create_resp.groups_by_tag(tag::JOB_ATTRIBUTES)[0]
            .get_i32("job-id")
            .unwrap();
        assert_eq!(job_id, 1);

        // 2. Send-Document (last-document=true)
        let mut op_send = base_op_group();
        op_send.push(IppAttribute::new("job-id", IppValue::Integer(job_id)));
        op_send.push(IppAttribute::new("last-document", IppValue::Boolean(true)));
        op_send.push(IppAttribute::new(
            "document-format",
            IppValue::MimeMediaType("image/pwg-raster".to_string()),
        ));
        let send_req = IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::SEND_DOCUMENT,
            request_id: 2,
            groups: vec![op_send.clone()],
            document_data: b"RaS2TEST".to_vec(),
        };
        let send_resp = engine.handle_request(&send_req);
        assert_eq!(send_resp.status_code, status::OK);
        assert_eq!(
            send_resp.groups_by_tag(tag::JOB_ATTRIBUTES)[0].get_i32("job-state"),
            Some(IppJobState::Completed as i32)
        );
        assert_eq!(disp.calls.load(Ordering::SeqCst), 1);

        // 3. Terminal job must reject both Send-Document and Cancel-Job with CLIENT_NOT_POSSIBLE!
        let second_send = engine.handle_request(&send_req);
        assert_eq!(second_send.status_code, status::CLIENT_NOT_POSSIBLE);

        let mut op_cancel = base_op_group();
        op_cancel.push(IppAttribute::new("job-id", IppValue::Integer(job_id)));
        let cancel_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::CANCEL_JOB,
            request_id: 3,
            groups: vec![op_cancel],
            document_data: vec![],
        });
        assert_eq!(cancel_resp.status_code, status::CLIENT_NOT_POSSIBLE);
    }

    #[test]
    fn should_reject_invalid_duplex_glossy_in_validate_job_and_allow_cancel_of_pending_job() {
        let disp = Arc::new(RecordingDispatcher {
            calls: AtomicUsize::new(0),
            fail: false,
        });
        let engine = IppPrinterEngine::new(PrinterConfig::default_mb5150("127.0.0.1", 6310), disp);

        let mut bad_job_attrs = IppAttributeGroup::new(tag::JOB_ATTRIBUTES);
        bad_job_attrs.push(IppAttribute::new(
            "media-type",
            IppValue::Keyword("photographic-glossy".to_string()),
        ));
        bad_job_attrs.push(IppAttribute::new(
            "sides",
            IppValue::Keyword("two-sided-long-edge".to_string()),
        ));
        let validate_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::VALIDATE_JOB,
            request_id: 10,
            groups: vec![base_op_group(), bad_job_attrs],
            document_data: vec![],
        });
        assert_eq!(
            validate_resp.status_code,
            status::CLIENT_ATTRIBUTES_NOT_SUPPORTED
        );

        // Create a PendingHeld job and cancel it before Send-Document.
        let create_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::CREATE_JOB,
            request_id: 11,
            groups: vec![base_op_group()],
            document_data: vec![],
        });
        let jid = create_resp.groups_by_tag(tag::JOB_ATTRIBUTES)[0]
            .get_i32("job-id")
            .unwrap();
        let canceled = engine.cancel_job_by_id(jid).unwrap();
        assert_eq!(canceled.state, IppJobState::Canceled);
    }

    #[test]
    fn should_accept_macos_cups_attributes_and_advertise_duplex_creation_capabilities() {
        let disp = Arc::new(RecordingDispatcher {
            calls: AtomicUsize::new(0),
            fail: false,
        });
        let engine = IppPrinterEngine::new(PrinterConfig::default_mb5150("127.0.0.1", 6310), disp);

        // 1. Get-Printer-Attributes with `all,media-col-database` (matches `lpadmin -m everywhere`).
        let mut op_gpa = base_op_group();
        op_gpa.push(IppAttribute::multi(
            "requested-attributes",
            vec![
                IppValue::Keyword("all".to_string()),
                IppValue::Keyword("media-col-database".to_string()),
            ],
        ));
        let gpa_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::GET_PRINTER_ATTRIBUTES,
            request_id: 20,
            groups: vec![op_gpa],
            document_data: vec![],
        });
        assert_eq!(gpa_resp.status_code, status::OK);
        let pg = gpa_resp.groups_by_tag(tag::PRINTER_ATTRIBUTES)[0];
        assert_eq!(pg.get_str("pwg-raster-document-sheet-back"), Some("rotated"));
        let jca: Vec<&str> = pg
            .get("job-creation-attributes-supported")
            .unwrap()
            .values
            .iter()
            .filter_map(IppValue::as_str)
            .collect();
        assert!(jca.contains(&"sides"));
        assert!(jca.contains(&"media-col"));
        assert!(jca.contains(&"print-color-mode"));
        assert!(!pg.get("media-col-database").unwrap().values.is_empty());

        // 2. macOS CUPS Validate-Job with `auto-monochrome`, capitalized `Stationery`,
        //    `media-col` carrying Letter dimensions, and `two-sided-long-edge`.
        let mut op_val = base_op_group();
        op_val.push(IppAttribute::new(
            "document-format",
            IppValue::MimeMediaType("image/pwg-raster".to_string()),
        ));
        let mut job_val = IppAttributeGroup::new(tag::JOB_ATTRIBUTES);
        job_val.push(IppAttribute::new(
            "print-color-mode",
            IppValue::Keyword("auto-monochrome".to_string()),
        ));
        job_val.push(IppAttribute::new(
            "sides",
            IppValue::Keyword("two-sided-long-edge".to_string()),
        ));
        job_val.push(IppAttribute::new(
            "media-col",
            build_media_col(21590, 27940, "Stationery", "main"),
        ));
        let val_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::VALIDATE_JOB,
            request_id: 21,
            groups: vec![op_val, job_val.clone()],
            document_data: vec![],
        });
        assert_eq!(val_resp.status_code, status::OK);

        // 3. Create-Job stores normalized Letter + stationery + two-sided-long-edge.
        let create_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::CREATE_JOB,
            request_id: 22,
            groups: vec![base_op_group(), job_val],
            document_data: vec![],
        });
        assert_eq!(create_resp.status_code, status::OK);
        let jobs = engine.list_jobs();
        assert_eq!(jobs[0].ticket.media, "na_letter_8.5x11in");
        assert_eq!(jobs[0].ticket.media_type, "stationery");
        assert_eq!(jobs[0].ticket.color_mode, "auto-monochrome");
        assert_eq!(jobs[0].ticket.sides, "two-sided-long-edge");

        // 4. RFC 8011 fidelity: unknown optional media-type returns 0x0001 when fidelity=false,
        //    and 0x040B when fidelity=true.
        let mut bad_mt = IppAttributeGroup::new(tag::JOB_ATTRIBUTES);
        bad_mt.push(IppAttribute::new(
            "media-type",
            IppValue::Keyword("unrecognized-custom-paper".to_string()),
        ));
        let lax_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::VALIDATE_JOB,
            request_id: 23,
            groups: vec![base_op_group(), bad_mt.clone()],
            document_data: vec![],
        });
        assert_eq!(lax_resp.status_code, status::OK_IGNORED_OR_SUBSTITUTED);

        let mut strict_op = base_op_group();
        strict_op.push(IppAttribute::new(
            "ipp-attribute-fidelity",
            IppValue::Boolean(true),
        ));
        let strict_resp = engine.handle_request(&IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::VALIDATE_JOB,
            request_id: 24,
            groups: vec![strict_op, bad_mt],
            document_data: vec![],
        });
        assert_eq!(strict_resp.status_code, status::CLIENT_ATTRIBUTES_NOT_SUPPORTED);
    }

    #[test]
    fn should_pause_release_and_cancel_jobs_when_hold_mode_is_active() {
        struct HoldDispatcher {
            held: Mutex<Vec<i32>>,
            canceled: Mutex<Vec<i32>>,
        }
        impl PrintDispatcher for HoldDispatcher {
            fn should_hold_job(&self, _ticket: &JobTicket) -> bool {
                true
            }
            fn on_job_held(&self, req: JobDispatchRequest) -> Result<(), String> {
                self.held.lock().unwrap().push(req.job_id);
                Ok(())
            }
            fn on_job_canceled(&self, job_id: i32) {
                self.canceled.lock().unwrap().push(job_id);
            }
            fn dispatch(&self, _req: JobDispatchRequest) -> Result<JobDispatchResult, String> {
                panic!("dispatch must not run automatically while held");
            }
        }

        let disp = Arc::new(HoldDispatcher {
            held: Mutex::new(vec![]),
            canceled: Mutex::new(vec![]),
        });
        let engine = IppPrinterEngine::new(
            PrinterConfig::default_mb5150("127.0.0.1", 6310),
            disp.clone(),
        );

        let print_req = IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::PRINT_JOB,
            request_id: 40,
            groups: vec![base_op_group()],
            document_data: b"RaS2HELD".to_vec(),
        };
        let resp1 = engine.handle_request(&print_req);
        assert_eq!(resp1.status_code, status::OK);
        let j1 = resp1.groups_by_tag(tag::JOB_ATTRIBUTES)[0]
            .get_i32("job-id")
            .unwrap();
        assert_eq!(
            resp1.groups_by_tag(tag::JOB_ATTRIBUTES)[0].get_i32("job-state"),
            Some(IppJobState::PendingHeld as i32)
        );
        assert_eq!(*disp.held.lock().unwrap(), vec![j1]);

        // Release j1 cleanly -> transitions PendingHeld -> Completed!
        let completed = engine
            .release_held_job(j1, |_ticket| {
                Ok(JobDispatchResult {
                    pages_printed: 2,
                    wire_protocol: "pwg".to_string(),
                    wire_bytes: 1234,
                    dry_run: true,
                })
            })
            .unwrap();
        assert_eq!(completed.state, IppJobState::Completed);
        assert_eq!(completed.pages_printed, 2);

        // Releasing an already completed job must fail with CLIENT_NOT_POSSIBLE!
        assert_eq!(
            engine.release_held_job(j1, |_| unreachable!()).unwrap_err().0,
            status::CLIENT_NOT_POSSIBLE
        );

        // Second held job canceled -> invokes on_job_canceled hook!
        let resp2 = engine.handle_request(&print_req);
        let j2 = resp2.groups_by_tag(tag::JOB_ATTRIBUTES)[0]
            .get_i32("job-id")
            .unwrap();
        let canceled = engine.cancel_job_by_id(j2).unwrap();
        assert_eq!(canceled.state, IppJobState::Canceled);
        assert_eq!(*disp.canceled.lock().unwrap(), vec![j2]);
    }
}

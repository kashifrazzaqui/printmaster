//! Axum HTTP router serving IPP 2.0 (`POST /ipp/print`), JSON control API (`/api/*`),
//! and the embedded companion Web UI (`GET /`).

use crate::backend::{
    AutomationsUpdateRequest, BackendApiError, CanonBackend, CopyRequest, FilePrintRequest,
    MaintenanceRequest, NozzleConfigRequest, NozzleStripRequest, ReleaseJobRequest,
    ScanDocumentSummary, ScanPageSummary, ScanRequest, SettingsRequest, TelemetrySnapshot,
    WireProtocol,
};
use crate::history::HistoryAnalytics;
use crate::state::{AdfAutoScanConfig, NotificationConfig, NozzleGuardianStatus};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use printmaster_bjraster3::HalftoneAlgorithm;
use printmaster_ipp_server::{
    IppAttribute, IppAttributeGroup, IppJobRecord, IppPrinterEngine, IppRequest, IppValue,
    PrinterConfig, PrinterRuntimeState, op, status as ipp_status, tag,
};
use printmaster_pwg_raster::{
    PaperSize, PwgColorSpace, PwgPageHeader, PwgPrintQuality, encode_single_page, render_test_page,
    MediaType,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Embedded single-file companion Web UI.
const INDEX_HTML: &str = include_str!("../ui/index.html");
/// Maximum IPP print upload body size (128 MiB).
const MAX_IPP_BODY_BYTES: usize = 128 * 1024 * 1024;

/// Shared daemon state injected into Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<IppPrinterEngine>,
    pub backend: Arc<CanonBackend>,
}

#[derive(Debug, Serialize)]
struct DaemonInfo {
    live_mode: bool,
    protocol: WireProtocol,
    halftone: HalftoneAlgorithm,
    printer_config: PrinterConfig,
}

#[derive(Debug, Serialize)]
struct FullStateResponse {
    daemon: DaemonInfo,
    runtime: PrinterRuntimeState,
    telemetry: TelemetrySnapshot,
    jobs: Vec<IppJobRecord>,
    held_job_ids: Vec<i32>,
    scan_pages: Vec<ScanPageSummary>,
    scan_documents: Vec<ScanDocumentSummary>,
    nozzle_guardian: NozzleGuardianStatus,
    adf_auto_scan: AdfAutoScanConfig,
    notifications: NotificationConfig,
    hold_mode: bool,
    history: HistoryAnalytics,
}

#[derive(Debug, Serialize)]
struct ApiErrorBody {
    error: String,
}

#[derive(Debug, Deserialize)]
pub struct TestPrintRequest {
    #[serde(default = "default_proto")]
    pub protocol: String,
    #[serde(default = "default_paper")]
    pub paper_size: String,
    #[serde(default = "default_media")]
    pub media_type: String,
    #[serde(default = "default_quality")]
    pub quality: String,
    #[serde(default = "default_halftone")]
    pub halftone: String,
    #[serde(default)]
    pub mono: bool,
    #[serde(default = "default_duplex")]
    pub duplex: String,
    #[serde(default)]
    pub execute: bool,
}

fn default_proto() -> String {
    "pwg".to_string()
}
fn default_paper() -> String {
    "a4".to_string()
}
fn default_media() -> String {
    "plain".to_string()
}
fn default_quality() -> String {
    "standard".to_string()
}
fn default_halftone() -> String {
    "floyd-steinberg".to_string()
}
fn default_duplex() -> String {
    "off".to_string()
}

/// Construct the complete Axum router for `printmasterd`.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(serve_index).post(handle_ipp))
        .route("/ipp/print", post(handle_ipp))
        .route("/api/state", get(api_get_state))
        .route("/api/refresh", post(api_refresh))
        .route("/api/jobs", get(api_get_jobs))
        .route("/api/jobs/clear", post(api_clear_jobs))
        .route("/api/jobs/{id}/cancel", post(api_cancel_job))
        .route("/api/jobs/{id}/preview", get(api_job_preview))
        .route("/api/jobs/{id}/pages/{page}", get(api_job_page_png))
        .route("/api/jobs/{id}/release", post(api_release_job))
        .route("/api/print/test", post(api_print_test))
        .route("/api/print/file", post(api_print_file))
        .route("/api/history", get(api_get_history))
        .route("/metrics", get(api_metrics))
        .route("/api/maintenance", post(api_maintenance))
        .route("/api/settings", post(api_settings))
        .route("/api/scan", post(api_scan))
        .route("/api/scan/clear", post(api_clear_scans))
        .route("/api/scan/pages/{id}", get(api_get_scan_page))
        .route("/api/scan/documents/{id}", get(api_get_scan_document))
        .route("/api/copy", post(api_copy))
        .route("/api/nozzle-guardian/strip", post(api_nozzle_strip))
        .route("/api/nozzle-guardian/config", post(api_nozzle_config))
        .route("/api/automations", post(api_automations))
        .route("/api/notifications/test", post(api_test_notification))
        .layer(DefaultBodyLimit::max(MAX_IPP_BODY_BYTES))
        .with_state(state)
}

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn handle_ipp(State(state): State<AppState>, body: Bytes) -> Response {
    let engine = Arc::clone(&state.engine);
    let resp_bytes = tokio::task::spawn_blocking(move || match IppRequest::decode(&body) {
        Ok(req) => {
            let op_id = req.operation_id;
            let doc_len = req.document_data.len();
            let fmt = req
                .operation_attributes()
                .and_then(|g| g.get_str("document-format"))
                .unwrap_or("-")
                .to_string();
            let job_summary = req
                .job_attributes()
                .map(|g| {
                    let media = g.get_str("media").unwrap_or("-");
                    let mt = g.get_str("media-type").unwrap_or("-");
                    let cm = g
                        .get_str("print-color-mode")
                        .or_else(|| g.get_str("output-mode"))
                        .unwrap_or("-");
                    let sides = g.get_str("sides").unwrap_or("-");
                    format!("media={media} type={mt} color={cm} sides={sides}")
                })
                .unwrap_or_default();
            let resp = engine.handle_request(&req);
            if op_id != op::GET_PRINTER_ATTRIBUTES && op_id != op::GET_JOBS {
                eprintln!(
                    "printmasterd: ipp op=0x{op_id:04x} status=0x{:04x} fmt={fmt} doc={doc_len}B {job_summary}",
                    resp.status_code
                );
            }
            resp.encode().unwrap_or_default()
        }
        Err(_) => engine.handle_raw(&body),
    })
    .await
    .unwrap_or_default();

    let mut resp = Response::new(axum::body::Body::from(resp_bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/ipp"),
    );
    resp
}

fn build_full_state(state: &AppState) -> FullStateResponse {
    let cfg = state.backend.config();
    let pers = state.backend.persistent_state();
    let ng = state.backend.nozzle_guardian_status();
    FullStateResponse {
        daemon: DaemonInfo {
            live_mode: cfg.live_mode,
            protocol: cfg.protocol,
            halftone: cfg.halftone,
            printer_config: state.engine.config().clone(),
        },
        runtime: state.engine.runtime_state(),
        telemetry: state.backend.telemetry(),
        jobs: state.engine.list_jobs(),
        held_job_ids: state.backend.list_held_job_ids(),
        scan_pages: state.backend.list_scan_pages(),
        scan_documents: state.backend.list_scan_documents(),
        nozzle_guardian: ng,
        adf_auto_scan: pers.adf_auto_scan,
        notifications: pers.notifications,
        hold_mode: pers.hold_mode,
        history: state.backend.history_analytics(),
    }
}

async fn api_get_state(State(state): State<AppState>) -> Json<FullStateResponse> {
    Json(build_full_state(&state))
}

async fn api_refresh(State(state): State<AppState>) -> Json<FullStateResponse> {
    let backend = Arc::clone(&state.backend);
    let engine = Arc::clone(&state.engine);
    let _ = tokio::task::spawn_blocking(move || backend.refresh_telemetry(&engine)).await;
    Json(build_full_state(&state))
}

async fn api_get_jobs(State(state): State<AppState>) -> Json<Vec<IppJobRecord>> {
    Json(state.engine.list_jobs())
}

async fn api_clear_jobs(State(state): State<AppState>) -> Json<serde_json::Value> {
    let removed = state.engine.clear_completed_jobs();
    Json(serde_json::json!({
        "removed": removed,
        "jobs": state.engine.list_jobs(),
    }))
}

async fn api_cancel_job(State(state): State<AppState>, Path(id): Path<i32>) -> Response {
    match state.engine.cancel_job_by_id(id) {
        Ok(rec) => (StatusCode::OK, Json(rec)).into_response(),
        Err((code, msg)) => {
            let http_status = if code == ipp_status::CLIENT_NOT_FOUND {
                StatusCode::NOT_FOUND
            } else if code == ipp_status::CLIENT_NOT_POSSIBLE {
                StatusCode::CONFLICT
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            (http_status, Json(ApiErrorBody { error: msg })).into_response()
        }
    }
}

async fn api_print_test(
    State(state): State<AppState>,
    Json(req): Json<TestPrintRequest>,
) -> Response {
    if req.execute && !state.backend.config().live_mode {
        return api_error_response(BackendApiError::forbidden(
            "daemon is running in safe dry-run mode (restart with --live to send live test prints)",
        ));
    }

    let proto_tag = match req.protocol.trim().to_ascii_lowercase().as_str() {
        "pwg" => "pwg",
        "bjraster3" => "bjraster3",
        other => {
            return api_error_response(BackendApiError::bad_request(format!(
                "invalid protocol {other:?} (expected bjraster3 or pwg)"
            )));
        }
    };
    let halftone_tag = match req.halftone.trim().to_ascii_lowercase().as_str() {
        "bayer" => "bayer",
        "floyd-steinberg" | "floyd_steinberg" => "floyd-steinberg",
        other => {
            return api_error_response(BackendApiError::bad_request(format!(
                "invalid halftone {other:?} (expected floyd-steinberg or bayer)"
            )));
        }
    };
    let paper_size = match PaperSize::from_name(&req.paper_size) {
        Ok(p) => p,
        Err(e) => return api_error_response(BackendApiError::bad_request(e.to_string())),
    };
    let media_type = match MediaType::from_name(&req.media_type) {
        Ok(m) => m,
        Err(e) => return api_error_response(BackendApiError::bad_request(e.to_string())),
    };
    let sides = match req.duplex.trim().to_ascii_lowercase().as_str() {
        "off" | "one-sided" => "one-sided",
        "long-edge" | "two-sided-long-edge" => "two-sided-long-edge",
        "short-edge" | "two-sided-short-edge" => "two-sided-short-edge",
        other => {
            return api_error_response(BackendApiError::bad_request(format!(
                "invalid duplex mode {other:?}"
            )));
        }
    };
    let quality_enum = match req.quality.trim().to_ascii_lowercase().as_str() {
        "draft" => 3,
        "standard" | "normal" | "auto" => 4,
        "fine" | "best" | "high" => 5,
        other => {
            return api_error_response(BackendApiError::bad_request(format!(
                "invalid quality {other:?} (expected draft, standard, or fine)"
            )));
        }
    };
    let color_mode = if req.mono { "monochrome" } else { "color" };

    let engine = Arc::clone(&state.engine);
    let exec_flag = if req.execute { "live" } else { "dry" };
    let title = format!(
        "Test Page ({proto_tag} / {} / {})",
        req.paper_size,
        if req.mono { "mono" } else { "color" }
    );
    let user_tag = format!("pm-test:{proto_tag}:{halftone_tag}:{exec_flag}");

    let res = tokio::task::spawn_blocking(move || -> Result<IppJobRecord, BackendApiError> {
        // Render a compact 1-page PWG Raster calibration test page and route it through
        // the real RFC 8010 Print-Job handler so it goes through the exact same IPP pipeline.
        let header = PwgPageHeader::for_mb5150(
            paper_size,
            media_type,
            PwgColorSpace::Srgb,
            PwgPrintQuality::Normal,
            sides != "one-sided",
            sides == "two-sided-short-edge",
        )
        .map_err(|e| BackendApiError::bad_request(e.to_string()))?;

        let img = render_test_page(header.width, header.height, PwgColorSpace::Srgb, 1, 1);
        let pwg_doc = encode_single_page(&header, &img.pixels)
            .map_err(|e| BackendApiError::internal(e.to_string()))?;

        let mut op_g = IppAttributeGroup::new(tag::OPERATION_ATTRIBUTES);
        op_g.push(IppAttribute::new(
            "attributes-charset",
            IppValue::Charset("utf-8".to_string()),
        ));
        op_g.push(IppAttribute::new(
            "attributes-natural-language",
            IppValue::NaturalLanguage("en".to_string()),
        ));
        op_g.push(IppAttribute::new(
            "printer-uri",
            IppValue::Uri(engine.config().printer_uri.clone()),
        ));
        op_g.push(IppAttribute::new("job-name", IppValue::Name(title)));
        op_g.push(IppAttribute::new(
            "requesting-user-name",
            IppValue::Name(user_tag),
        ));
        op_g.push(IppAttribute::new(
            "document-format",
            IppValue::MimeMediaType("image/pwg-raster".to_string()),
        ));

        let mut job_g = IppAttributeGroup::new(tag::JOB_ATTRIBUTES);
        job_g.push(IppAttribute::new(
            "media",
            IppValue::Keyword(paper_size.pwg_name().to_string()),
        ));
        job_g.push(IppAttribute::new(
            "media-type",
            IppValue::Keyword(media_type.pwg_name().to_string()),
        ));
        job_g.push(IppAttribute::new(
            "print-color-mode",
            IppValue::Keyword(color_mode.to_string()),
        ));
        job_g.push(IppAttribute::new(
            "sides",
            IppValue::Keyword(sides.to_string()),
        ));
        job_g.push(IppAttribute::new(
            "print-quality",
            IppValue::Enum(quality_enum),
        ));

        let ipp_req = IppRequest {
            version_major: 2,
            version_minor: 0,
            operation_id: op::PRINT_JOB,
            request_id: 1,
            groups: vec![op_g, job_g],
            document_data: pwg_doc,
        };
        let ipp_resp = engine.handle_request(&ipp_req);
        if ipp_resp.status_code != ipp_status::OK
            && ipp_resp.status_code != ipp_status::OK_IGNORED_OR_SUBSTITUTED
        {
            let msg = ipp_resp
                .groups_by_tag(tag::OPERATION_ATTRIBUTES)
                .first()
                .and_then(|g| g.get_str("status-message"))
                .unwrap_or("IPP Print-Job rejected")
                .to_string();
            return Err(BackendApiError::bad_request(msg));
        }

        let jid = ipp_resp
            .groups_by_tag(tag::JOB_ATTRIBUTES)
            .first()
            .and_then(|g| g.get_i32("job-id"))
            .ok_or_else(|| BackendApiError::internal("missing job-id in Print-Job response"))?;

        engine
            .list_jobs()
            .into_iter()
            .find(|j| j.id == jid)
            .ok_or_else(|| BackendApiError::internal("created job missing from queue"))
    })
    .await;

    match res {
        Ok(Ok(job)) => (StatusCode::OK, Json(job)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_maintenance(
    State(state): State<AppState>,
    Json(req): Json<MaintenanceRequest>,
) -> Response {
    let backend = Arc::clone(&state.backend);
    match tokio::task::spawn_blocking(move || backend.handle_maintenance(&req)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_settings(
    State(state): State<AppState>,
    Json(req): Json<SettingsRequest>,
) -> Response {
    let backend = Arc::clone(&state.backend);
    match tokio::task::spawn_blocking(move || backend.handle_settings(&req)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_scan(State(state): State<AppState>, Json(req): Json<ScanRequest>) -> Response {
    let backend = Arc::clone(&state.backend);
    match tokio::task::spawn_blocking(move || backend.handle_scan(&req)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_clear_scans(State(state): State<AppState>) -> Json<serde_json::Value> {
    let removed = state.backend.clear_scan_pages();
    Json(serde_json::json!({
        "removed": removed,
        "scan_pages": state.backend.list_scan_pages(),
        "scan_documents": state.backend.list_scan_documents(),
    }))
}

async fn api_get_scan_document(State(state): State<AppState>, Path(id): Path<u64>) -> Response {
    let Some(doc) = state.backend.get_scan_document(id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiErrorBody {
                error: format!("scanned document {id} not found"),
            }),
        )
            .into_response();
    };
    let mut resp = Response::new(axum::body::Body::from(doc.bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{}\"", doc.filename)) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    resp
}

async fn api_get_scan_page(State(state): State<AppState>, Path(id): Path<u64>) -> Response {
    let Some(page) = state.backend.get_scan_page(id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiErrorBody {
                error: format!("scanned page {id} not found"),
            }),
        )
            .into_response();
    };
    let ext = if page.content_type.contains("pdf") {
        "pdf"
    } else {
        "jpg"
    };
    let mut resp = Response::new(axum::body::Body::from(page.bytes));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(ct) = HeaderValue::from_str(&page.content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(cd) = HeaderValue::from_str(&format!("inline; filename=\"scan_{id}.{ext}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    resp
}

async fn api_copy(State(state): State<AppState>, Json(req): Json<CopyRequest>) -> Response {
    let backend = Arc::clone(&state.backend);
    match tokio::task::spawn_blocking(move || backend.handle_copy(&req)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_nozzle_strip(
    State(state): State<AppState>,
    Json(req): Json<NozzleStripRequest>,
) -> Response {
    let backend = Arc::clone(&state.backend);
    match tokio::task::spawn_blocking(move || backend.handle_nozzle_strip(&req)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_nozzle_config(
    State(state): State<AppState>,
    Json(req): Json<NozzleConfigRequest>,
) -> Response {
    match state.backend.update_nozzle_config(&req) {
        Ok(st) => (StatusCode::OK, Json(st)).into_response(),
        Err(e) => api_error_response(e),
    }
}

async fn api_automations(
    State(state): State<AppState>,
    Json(req): Json<AutomationsUpdateRequest>,
) -> Response {
    match state.backend.update_automations(&req) {
        Ok(st) => (StatusCode::OK, Json(st)).into_response(),
        Err(e) => api_error_response(e),
    }
}

async fn api_test_notification(State(state): State<AppState>) -> Json<serde_json::Value> {
    let sent = state.backend.send_test_notification();
    Json(serde_json::json!({ "sent": sent }))
}

async fn api_job_preview(State(state): State<AppState>, Path(id): Path<i32>) -> Response {
    match state.backend.get_held_job_preview(id) {
        Some(prev) => (StatusCode::OK, Json(prev)).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(ApiErrorBody {
                error: format!("no held preview available for job {id}"),
            }),
        )
            .into_response(),
    }
}

async fn api_job_page_png(
    State(state): State<AppState>,
    Path((id, page_seg)): Path<(i32, String)>,
) -> Response {
    let num_str = page_seg.strip_suffix(".png").unwrap_or(&page_seg);
    let Ok(page_num) = num_str.parse::<usize>() else {
        return api_error_response(BackendApiError::bad_request(format!(
            "invalid page index {page_seg:?}"
        )));
    };
    let Some(bytes) = state.backend.get_held_job_page_png(id, page_num) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiErrorBody {
                error: format!("page {page_num} thumbnail not found for job {id}"),
            }),
        )
            .into_response();
    };
    let mut resp = Response::new(axum::body::Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    resp
}

async fn api_release_job(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(req): Json<ReleaseJobRequest>,
) -> Response {
    let backend = Arc::clone(&state.backend);
    let engine = Arc::clone(&state.engine);
    match tokio::task::spawn_blocking(move || backend.release_held_job(&engine, id, &req)).await {
        Ok(Ok(rec)) => (StatusCode::OK, Json(rec)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_print_file(
    State(state): State<AppState>,
    Json(req): Json<FilePrintRequest>,
) -> Response {
    let backend = Arc::clone(&state.backend);
    match tokio::task::spawn_blocking(move || backend.handle_file_print(&req)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(e)) => api_error_response(e),
        Err(e) => api_error_response(BackendApiError::internal(e.to_string())),
    }
}

async fn api_get_history(State(state): State<AppState>) -> Json<HistoryAnalytics> {
    Json(state.backend.history_analytics())
}

async fn api_metrics(State(state): State<AppState>) -> Response {
    let body = state.backend.render_prometheus_metrics(&state.engine);
    let mut resp = Response::new(axum::body::Body::from(body));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    resp
}

fn api_error_response(err: BackendApiError) -> Response {
    let code = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (code, Json(ApiErrorBody { error: err.message })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendConfig;
    use printmaster_ipp_server::{IppJobState, IppResponse};
    use std::time::Duration;

    async fn spawn_test_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let tmp_dir = std::env::temp_dir().join(format!(
            "pm_srv_test_{}_{}",
            std::process::id(),
            crate::state::now_unix_secs()
        ));
        let backend = Arc::new(CanonBackend::with_data_dir(
            BackendConfig {
                printer_ip: None,
                auto_discover: false,
                bjnp_port: 8611,
                http_port: 80,
                timeout: Duration::from_secs(2),
                protocol: WireProtocol::Bjraster3,
                halftone: HalftoneAlgorithm::OrderedBayer8x8,
                live_mode: false,
            },
            tmp_dir,
        ));
        let cfg = PrinterConfig::default_mb5150("127.0.0.1", port);
        let engine = Arc::new(IppPrinterEngine::new(cfg, backend.clone()));
        let app = build_router(AppState { engine, backend });
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    #[tokio::test]
    async fn should_serve_ipp_2_0_and_companion_rest_api_end_to_end() {
        let (base, srv) = spawn_test_server().await;

        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();

        // 1. GET /api/state returns daemon config and empty queue.
        let base_c = base.clone();
        let agent_c = agent.clone();
        let state_json: serde_json::Value = tokio::task::spawn_blocking(move || {
            let mut r = agent_c.get(&format!("{base_c}/api/state")).call().unwrap();
            assert_eq!(r.status().as_u16(), 200);
            serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap()
        })
        .await
        .unwrap();
        assert_eq!(state_json["daemon"]["live_mode"], false);
        assert_eq!(state_json["jobs"].as_array().unwrap().len(), 0);

        // 2. POST /ipp/print with real RFC 8010 Get-Printer-Attributes.
        let base_c = base.clone();
        let agent_c = agent.clone();
        tokio::task::spawn_blocking(move || {
            let mut op_g = IppAttributeGroup::new(tag::OPERATION_ATTRIBUTES);
            op_g.push(IppAttribute::new(
                "attributes-charset",
                IppValue::Charset("utf-8".to_string()),
            ));
            op_g.push(IppAttribute::new(
                "attributes-natural-language",
                IppValue::NaturalLanguage("en".to_string()),
            ));
            op_g.push(IppAttribute::new(
                "printer-uri",
                IppValue::Uri(format!("{base_c}/ipp/print")),
            ));
            let req = IppRequest {
                version_major: 2,
                version_minor: 0,
                operation_id: op::GET_PRINTER_ATTRIBUTES,
                request_id: 101,
                groups: vec![op_g],
                document_data: vec![],
            };
            let mut r = agent_c
                .post(&format!("{base_c}/ipp/print"))
                .header("Content-Type", "application/ipp")
                .send(req.encode().unwrap().as_slice())
                .unwrap();
            assert_eq!(r.status().as_u16(), 200);
            let bytes = r.body_mut().read_to_vec().unwrap();
            let decoded = IppResponse::decode(&bytes).unwrap();
            assert_eq!(decoded.status_code, ipp_status::OK);
            assert_eq!(decoded.request_id, 101);
        })
        .await
        .unwrap();

        // 3. POST /api/print/test renders real A6 BJRaster3 Bayer test page into IPP queue!
        let base_c = base.clone();
        let agent_c = agent.clone();
        let job: IppJobRecord = tokio::task::spawn_blocking(move || {
            let body = serde_json::json!({
                "protocol": "bjraster3",
                "paper_size": "a6",
                "media_type": "plain",
                "quality": "standard",
                "halftone": "bayer",
                "mono": true,
                "duplex": "off",
                "execute": false
            });
            let mut r = agent_c
                .post(&format!("{base_c}/api/print/test"))
                .header("Content-Type", "application/json")
                .send(body.to_string().as_bytes())
                .unwrap();
            assert_eq!(r.status().as_u16(), 200);
            serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap()
        })
        .await
        .unwrap();
        assert_eq!(job.state, IppJobState::Completed);
        assert_eq!(job.wire_protocol.as_deref(), Some("bjraster3"));
        assert!(job.wire_bytes.unwrap_or(0) > 1000);
        assert!(job.dry_run);

        // 4. Attempting to cancel the already-completed job returns 409 Conflict!
        let base_c = base.clone();
        let agent_c = agent.clone();
        let cancel_status = tokio::task::spawn_blocking(move || {
            agent_c
                .post(&format!("{base_c}/api/jobs/{}/cancel", job.id))
                .send(&[][..])
                .unwrap()
                .status()
                .as_u16()
        })
        .await
        .unwrap();
        assert_eq!(cancel_status, 409);

        // 5. Maintenance preview succeeds; live execute is blocked with 403 in dry-run mode!
        let base_c = base.clone();
        let agent_c = agent.clone();
        tokio::task::spawn_blocking(move || {
            let mut r_prev = agent_c
                .post(&format!("{base_c}/api/maintenance"))
                .header("Content-Type", "application/json")
                .send(br#"{"op":"nozzle-check","group":"all","execute":false}"#.as_slice())
                .unwrap();
            assert_eq!(r_prev.status().as_u16(), 200);
            let v: serde_json::Value =
                serde_json::from_str(&r_prev.body_mut().read_to_string().unwrap()).unwrap();
            assert_eq!(v["dry_run"], true);
            assert_eq!(v["frames"].as_array().unwrap().len(), 4);

            let r_live = agent_c
                .post(&format!("{base_c}/api/maintenance"))
                .header("Content-Type", "application/json")
                .send(br#"{"op":"nozzle-check","group":"all","execute":true}"#.as_slice())
                .unwrap();
            assert_eq!(r_live.status().as_u16(), 403);
        })
        .await
        .unwrap();

        // 6. Settings preview succeeds; partial silent schedule rejected with 400!
        let base_c = base.clone();
        let agent_c = agent.clone();
        tokio::task::spawn_blocking(move || {
            let mut r_ok = agent_c
                .post(&format!("{base_c}/api/settings"))
                .header("Content-Type", "application/json")
                .send(br#"{"dry_level":3,"paper_gap":"wide","execute":false}"#.as_slice())
                .unwrap();
            assert_eq!(r_ok.status().as_u16(), 200);
            let v: serde_json::Value =
                serde_json::from_str(&r_ok.body_mut().read_to_string().unwrap()).unwrap();
            assert_eq!(v["settings"].as_array().unwrap().len(), 2);

            let r_bad = agent_c
                .post(&format!("{base_c}/api/settings"))
                .header("Content-Type", "application/json")
                .send(br#"{"silent_start":"2100","execute":false}"#.as_slice())
                .unwrap();
            assert_eq!(r_bad.status().as_u16(), 400);
        })
        .await
        .unwrap();

        // 7. Scan preview builds exact eSCL XML; zero DPI rejected with 400!
        let base_c = base.clone();
        let agent_c = agent.clone();
        tokio::task::spawn_blocking(move || {
            let mut r_ok = agent_c
                .post(&format!("{base_c}/api/scan"))
                .header("Content-Type", "application/json")
                .send(
                    br#"{"source":"adf-duplex","dpi":600,"format":"pdf","execute":false}"#
                        .as_slice(),
                )
                .unwrap();
            assert_eq!(r_ok.status().as_u16(), 200);
            let v: serde_json::Value =
                serde_json::from_str(&r_ok.body_mut().read_to_string().unwrap()).unwrap();
            assert!(v["request_xml"]
                .as_str()
                .unwrap()
                .contains("<scan:Duplex>true</scan:Duplex>"));

            let r_bad = agent_c
                .post(&format!("{base_c}/api/scan"))
                .header("Content-Type", "application/json")
                .send(br#"{"source":"platen","dpi":0,"execute":false}"#.as_slice())
                .unwrap();
            assert_eq!(r_bad.status().as_u16(), 400);

            // 8. 1-Click Photocopy preview succeeds; live execute blocked with 403 in dry-run mode.
            let mut r_copy = agent_c
                .post(&format!("{base_c}/api/copy"))
                .header("Content-Type", "application/json")
                .send(
                    br#"{"source":"adf-duplex","mono":true,"duplex_out":"long-edge","copies":2,"drop_blank":true,"execute":false}"#
                        .as_slice(),
                )
                .unwrap();
            assert_eq!(r_copy.status().as_u16(), 200);
            let cv: serde_json::Value =
                serde_json::from_str(&r_copy.body_mut().read_to_string().unwrap()).unwrap();
            assert_eq!(cv["dry_run"], true);
            assert_eq!(cv["copies"], 2);

            let r_copy_live = agent_c
                .post(&format!("{base_c}/api/copy"))
                .header("Content-Type", "application/json")
                .send(br#"{"source":"platen","execute":true}"#.as_slice())
                .unwrap();
            assert_eq!(r_copy_live.status().as_u16(), 403);

            // 9. Nozzle Guardian 3 mm micro-strip preview & config update work cleanly.
            let mut r_ng = agent_c
                .post(&format!("{base_c}/api/nozzle-guardian/strip"))
                .header("Content-Type", "application/json")
                .send(br#"{"slot":2,"paper_size":"a4","execute":false}"#.as_slice())
                .unwrap();
            assert_eq!(r_ng.status().as_u16(), 200);
            let nv: serde_json::Value =
                serde_json::from_str(&r_ng.body_mut().read_to_string().unwrap()).unwrap();
            assert_eq!(nv["slot_used"], 2);
            assert!(nv["wire_bytes"].as_u64().unwrap() < 16384);

            let mut r_auto = agent_c
                .post(&format!("{base_c}/api/automations"))
                .header("Content-Type", "application/json")
                .send(br#"{"hold_mode":true}"#.as_slice())
                .unwrap();
            assert_eq!(r_auto.status().as_u16(), 200);
            let av: serde_json::Value =
                serde_json::from_str(&r_auto.body_mut().read_to_string().unwrap()).unwrap();
            assert_eq!(av["hold_mode"], true);

            // 10. Hold-Mode end-to-end: submit a real PNG Print-Job via IPP -> pauses as PendingHeld ->
            //     fetch preview JSON + PNG thumbnail -> release as folded booklet -> Completed!
            let img = image::RgbImage::from_pixel(40, 60, image::Rgb([30, 120, 210]));
            let mut png_buf = Vec::new();
            image::DynamicImage::ImageRgb8(img)
                .write_to(
                    &mut std::io::Cursor::new(&mut png_buf),
                    image::ImageFormat::Png,
                )
                .unwrap();

            let mut op_g = IppAttributeGroup::new(tag::OPERATION_ATTRIBUTES);
            op_g.push(IppAttribute::new(
                "attributes-charset",
                IppValue::Charset("utf-8".to_string()),
            ));
            op_g.push(IppAttribute::new(
                "attributes-natural-language",
                IppValue::NaturalLanguage("en".to_string()),
            ));
            op_g.push(IppAttribute::new(
                "printer-uri",
                IppValue::Uri(format!("{base_c}/ipp/print")),
            ));
            op_g.push(IppAttribute::new(
                "job-name",
                IppValue::Name("Held Booklet Preview".to_string()),
            ));
            op_g.push(IppAttribute::new(
                "document-format",
                IppValue::MimeMediaType("image/png".to_string()),
            ));
            let hold_req = IppRequest {
                version_major: 2,
                version_minor: 0,
                operation_id: op::PRINT_JOB,
                request_id: 202,
                groups: vec![op_g],
                document_data: png_buf.clone(),
            };
            let mut r_hold = agent_c
                .post(&format!("{base_c}/ipp/print"))
                .header("Content-Type", "application/ipp")
                .send(hold_req.encode().unwrap().as_slice())
                .unwrap();
            assert_eq!(r_hold.status().as_u16(), 200);
            let hold_resp = IppResponse::decode(&r_hold.body_mut().read_to_vec().unwrap()).unwrap();
            let held_id = hold_resp.groups_by_tag(tag::JOB_ATTRIBUTES)[0]
                .get_i32("job-id")
                .unwrap();
            assert_eq!(
                hold_resp.groups_by_tag(tag::JOB_ATTRIBUTES)[0].get_i32("job-state"),
                Some(IppJobState::PendingHeld as i32)
            );

            // Preview metadata + PNG thumbnail must be served cleanly.
            let mut r_prev = agent_c
                .get(&format!("{base_c}/api/jobs/{held_id}/preview"))
                .call()
                .unwrap();
            assert_eq!(r_prev.status().as_u16(), 200);
            let pv: serde_json::Value =
                serde_json::from_str(&r_prev.body_mut().read_to_string().unwrap()).unwrap();
            assert_eq!(pv["page_count"], 1);
            assert!(pv["coverage"]["estimated_cost_usd"].as_f64().unwrap() > 0.0);

            let mut r_png = agent_c
                .get(&format!("{base_c}/api/jobs/{held_id}/pages/1.png"))
                .call()
                .unwrap();
            assert_eq!(r_png.status().as_u16(), 200);
            let thumb = r_png.body_mut().read_to_vec().unwrap();
            assert!(thumb.starts_with(b"\x89PNG\r\n\x1a\n"));

            // Release the held job as a folded booklet in dry-run mode!
            let mut r_rel = agent_c
                .post(&format!("{base_c}/api/jobs/{held_id}/release"))
                .header("Content-Type", "application/json")
                .send(br#"{"mono":true,"booklet":true,"execute":false}"#.as_slice())
                .unwrap();
            assert_eq!(r_rel.status().as_u16(), 200);
            let rel_job: IppJobRecord =
                serde_json::from_str(&r_rel.body_mut().read_to_string().unwrap()).unwrap();
            assert_eq!(rel_job.state, IppJobState::Completed);
            assert_eq!(rel_job.pages_printed, 2); // 1 sheet = front + back
            assert_eq!(rel_job.wire_protocol.as_deref(), Some("pwg-booklet"));

            // Preview buffer must be freed after release (404).
            let r_gone = agent_c
                .get(&format!("{base_c}/api/jobs/{held_id}/preview"))
                .call()
                .unwrap();
            assert_eq!(r_gone.status().as_u16(), 404);

            // 11. GET /api/history & GET /metrics return valid analytics and Prometheus exposition.
            let mut r_hist = agent_c.get(&format!("{base_c}/api/history")).call().unwrap();
            assert_eq!(r_hist.status().as_u16(), 200);
            let hv: serde_json::Value =
                serde_json::from_str(&r_hist.body_mut().read_to_string().unwrap()).unwrap();
            assert!(hv["total_jobs"].as_u64().unwrap() >= 2);

            let mut r_met = agent_c.get(&format!("{base_c}/metrics")).call().unwrap();
            assert_eq!(r_met.status().as_u16(), 200);
            let metrics_txt = r_met.body_mut().read_to_string().unwrap();
            assert!(metrics_txt.contains("printmaster_up 1"));
            assert!(metrics_txt.contains("printmaster_hold_mode 1"));
            assert!(metrics_txt.contains("printmaster_nozzle_idle_days{channel=\"BK\"}"));
        })
        .await
        .unwrap();

        srv.abort();
    }

    #[test]
    fn should_map_every_advertised_ipp_media_and_type_in_both_raster_engines() {
        use printmaster_bjraster3::BjMediaType;
        use printmaster_ipp_server::{SUPPORTED_MEDIA, SUPPORTED_MEDIA_TYPES};

        assert!(!SUPPORTED_MEDIA.is_empty());
        for &m in SUPPORTED_MEDIA {
            assert!(
                PaperSize::from_name(m).is_ok(),
                "PaperSize::from_name failed for advertised IPP media {m:?}"
            );
        }
        assert!(!SUPPORTED_MEDIA_TYPES.is_empty());
        for &mt in SUPPORTED_MEDIA_TYPES {
            assert!(
                MediaType::from_name(mt).is_ok(),
                "MediaType::from_name failed for advertised IPP media-type {mt:?}"
            );
            assert!(
                BjMediaType::from_name(mt).is_ok(),
                "BjMediaType::from_name failed for advertised IPP media-type {mt:?}"
            );
        }
    }
}

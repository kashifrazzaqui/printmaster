//! Canon IVEC XML, BSCCe status telemetry, and BJL maintenance/settings codec.
//!
//! See [`docs/protocols/ivec-and-status.md`](../../docs/protocols/ivec-and-status.md) for the
//! verified wire specification reverse-engineered from Canon MAXIFY MB5150 binaries and live probes.

pub mod bjl;
pub mod bscce;
pub mod capability;
pub mod error;
pub mod status;
pub mod xml;

pub use bjl::{
    AlignmentEntry, DeviceSetting, FeederSource, InkGroup, MaintenanceCommand, PaperGapMode,
    SilentModeSetting, WireFrame, build_bjl_envelope, build_maintenance_sequence,
    build_settings_sequence,
};
pub use bscce::{
    BscceStatus, DeviceSheetCounter, InkLevel, MB5100_SSR_KEYS, MaintenanceSettings, OperatorCall,
    PaperGapState, PlainPaperFeeder, PrintId, SilentModeState, TankAuth, TankCondition, TankModel,
    build_ssr_command, build_ssr_reset_command, describe_busy_status, describe_operator_call,
    describe_service_call, describe_warning, parse_bscce,
};
pub use capability::{
    CigarInfo, CleaningCapability, DeviceCapability, InputBinCapability, MaintenanceCapability,
    MarginsHundredthsMm, PaperSizeCapability, PaperTypeCapability, PixelArea, PrintCapability,
    TestPrintCapability, parse_device_capability, parse_maintenance_capability,
    parse_print_capability,
};
pub use error::IvecError;
pub use status::{
    ActiveIvecJob, InkMarker, PrinterStatus, TrayMediaInfo, parse_status_response,
};
pub use xml::{
    DuplexMode, IvecJobMetadata, MismatchMode, NS_CIJN, NS_IVEC, NS_VCN, OperationResponse,
    PrintColorMode, PrintJobConfig, PrintQuality, SendDataFormat, ServiceType, build_cancel_job,
    build_end_job, build_get_capability, build_get_status, build_mode_shift_control,
    build_mode_shift_enter, build_power_off, build_power_on, build_send_data,
    build_set_configuration, build_set_job_configuration, build_set_page_configuration,
    build_start_job, parse_operation_response,
};

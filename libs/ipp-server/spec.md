# `printmaster-ipp-server` Specification

## Purpose

Provide a pure-Rust, runtime-independent **RFC 8010 / RFC 8011 IPP 2.0 / IPP Everywhere** binary codec and printer state engine tailored to the Canon MAXIFY MB5150, enabling native macOS/iOS/Linux/Windows printing with full resolution (`300`/`600` dpi), quality (`draft`/`normal`/`high`), duplex, media type, and live ink marker exposure.

## Public API

- **Codec (`codec.rs`):**
  - `IppRequest`, `IppResponse`, `IppAttributeGroup`, `IppAttribute`, `IppValue` (including `Integer`, `Boolean`, `Enum`, `OctetString`, `Resolution`, `RangeOfInteger`, `Collection`, `Text`, `Name`, `Keyword`, `Uri`, `UriScheme`, `Charset`, `NaturalLanguage`, `MimeMediaType`, `NoValue`, `Unknown`, `Unsupported`).
  - `IppRequest::decode(&[u8]) -> Result<IppRequest, IppError>` — parses binary IPP request plus trailing document bytes (`document_data`).
  - `IppResponse::encode(&self) -> Result<Vec<u8>, IppError>` — encodes RFC 8010 binary IPP response with nested collections and `1setOf` multi-value attributes.
  - `IppResponse::decode(&[u8]) -> Result<IppResponse, IppError>` — lossless decoder for verification and tests.
- **Model (`model.rs`):**
  - `PrinterConfig`, `MarkerSupply`, `PrinterRuntimeState`, `IppJobRecord`, `IppJobState`, `JobTicket`, `JobDispatchRequest`, `JobDispatchResult`.
  - `PrintDispatcher` trait: `dispatch(&self, req: JobDispatchRequest) -> Result<JobDispatchResult, String>`.
- **Handler (`handler.rs`):**
  - `IppPrinterEngine`: thread-safe IPP 2.0 request processor implementing:
    - `Get-Printer-Attributes` (`0x000B`) with `requested-attributes` filtering and live ink markers + `media-col-default`/`media-col-ready`
    - `Validate-Job` (`0x0004`)
    - `Create-Job` (`0x0005`)
    - `Send-Document` (`0x0006`)
    - `Print-Job` (`0x0002`)
    - `Get-Job-Attributes` (`0x0009`)
    - `Get-Jobs` (`0x000A`)
    - `Cancel-Job` (`0x0008`)
  - Clean terminal-state enforcement: `Send-Document` and `Cancel-Job` reject terminal jobs (`Completed`/`Canceled`/`Aborted`) with `client-error-not-possible` (`0x0404`).

## Dependencies

- `serde`, `thiserror`.

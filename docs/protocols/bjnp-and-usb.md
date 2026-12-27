# Canon BJNP / BJNP2 / BJNPe & USB Transport Specification

Reverse-engineered from Canon's macOS driver (`canonijnetwork` v11.0.0, `CIJUSBClassDriver2`, `CIJUSBClassDriver3`) using REA 7.2.0 + Kuna 1.1000, and verified live against the Canon MAXIFY MB5150 (`10.0.0.208` / `000000E46A90.local`).

---

## 1. BJNP / BJNP2 / BJNPe Network Transport

### 1.1 Ports & Discovery

* **Service advertisement (mDNS):** `_canon-bjnp1._tcp.local.` → port `8611` (`txtvers=1 priority=20 note=`).
* **UDP Ports:**
  * `8611`: Print (`dev_type = 0x01` request, `0x81` response).
  * `8612`: Scan (`dev_type = 0x02` request, `0x82` response).
* **Active UDP discovery** (`canonijnetwork` `sub_100001644`, `sub_1000019bc`):
  * Broadcasts `0x0101` (`DISCOVER`) to each Ethernet/Wi-Fi interface's subnet broadcast address on UDP `8611` **and** multicasts to `224.0.0.1:8611`.
  * Listens for 3 seconds (5 seconds during targeted lookup).
* **TCP Port `8611` lifecycle (verified live & in `sub_100006424`):**
  * **TCP `8611` is closed while the printer is idle.**
  * The client MUST first send `0x0110` (`START_PRINT_JOB`) over **UDP `8611`** and receive a non-zero `session_id` in the `0x8110` response.
  * Once `session_id != 0`, the printer accepts a TCP connection on port `8611` (configured with `TCP_NODELAY = 1`).
  * Closing a session sends `0x0111` (`END_PRINT_JOB`) over UDP `8611`, then shuts down and closes TCP `8611`.

### 1.2 Wire Header Format (16 Bytes, Big-Endian)

Verified from `sub_100003164` (host→wire byte swap) and `sub_100002fd4` (wire→host byte swap):

| Offset | Size | Field | Description |
|---:|---:|---|---|
| `0` | 4 | `magic` | ASCII `"BJNP"` (`0x42 0x4A 0x4E 0x50`) |
| `4` | 1 | `dev_type` | `0x01` print req, `0x81` print resp; `0x02` scan req, `0x82` scan resp |
| `5` | 1 | `command` | Command code (see §1.3) |
| `6` | 2 | `status` | Request: `0x0000`. Response: `0x0000` OK, `0x8502` busy (retry after 1s), `0x8300` legacy busy |
| `8` | 2 | `seq_no` | Monotonically incrementing 16-bit sequence number; echoed in response |
| `10` | 2 | `session_id` | `0x0000` outside session; assigned by printer in `0x8110` response |
| `12` | 4 | `payload_len` | Byte length of payload following this 16-byte header (`u32` big-endian) |

Response validation (`sub_1000062cc`):
* `resp.type_cmd == (req.type_cmd | 0x8000)`
* `resp.seq_no == req.seq_no`
* `resp.session_id == req.session_id` (except for `0x0110`, which returns the newly allocated `session_id`)
* `resp.status == 0x0000`

### 1.3 Command Table (Print Channel, `dev_type = 0x01`)

| Req `type_cmd` | Resp | Transport | Request Payload | Response Payload | Live MB5150 Verification |
|---|---|---|---|---|---|
| `0x0101` | `0x8101` | UDP | Empty (0 B) | 16 B: `u16 hw_type=1`, `u16 proto=0x0800`, `u8 mac_len=6`, `u8 ip_len=4`, `[u8; 6] mac`, `[u8; 4] ipv4` | Verified (`50:03:cf:e4:6a:90`, `10.0.0.208`) |
| `0x0110` | `0x8110` | UDP | **392 B (`0x188`)**: `u32` retry_count, `u32` flags (`0x80000000` if queuing enabled else previous ticket), `[u8; 64]` host (UTF-16BE), `[u8; 64]` user (UTF-16BE), `[u8; 256]` title (UTF-16BE) | 4 B: `u32` ticket/queue ID; header `session_id` allocated | Decoded from `sub_100006424` |
| `0x0111` | `0x8111` | UDP | Empty (0 B) | Empty (0 B) | Decoded from `sub_100006700` |
| `0x0112` | `0x8112` | UDP | Empty (0 B) | **388 B (`0x184`)**: `u32` job_status/id, `[u8; 64]` host (UTF-16BE), `[u8; 64]` user (UTF-16BE), `[u8; 256]` title (UTF-16BE) | Verified live (388 B zeros at idle) |
| `0x0120` | `0x8120` | TCP if session open, else UDP | Empty (0 B) | Variable (up to 64 KiB): IVEC XML `GetStatusResponse` | Verified live (2,817 B IVEC XML + `BSCCe`) |
| `0x0121` | `0x8121` | **TCP only** (requires `session_id != 0`) | Raw job bytes (IVEC / PWG / BJL / BJRaster3), up to negotiated chunk size | 4 B: `u32` `bytes_accepted` | Decoded from `sub_100006bb0` |
| `0x0130` | `0x8130` | TCP if session open, else UDP | 4 B: `u32` ticket (or `0x00000000`) | `u16` total_len (includes 2 B prefix) + IEEE 1284 Device ID ASCII | Verified live (232 B) |
| `0x0131` | `0x8131` | TCP if session open, else UDP | Empty (0 B) | Empty (0 B) — soft reset / abort active job | Decoded from `sub_100004a48` |
| `0x0150` | `0x8150` | UDP | Empty (0 B) | 4 B: `u16` BJNPe version (`>= 0x0100`) + 2 B metadata (`0x786d` = `"xm"`) | Verified live (`0x0100`, `"xm"`) |
| `0x0151` | `0x8151` | TCP if session open, else UDP | Empty (0 B) | 4 B: `u32` max data chunk size in bytes | Verified live (`65536` bytes = 64 KiB!) |

### 1.4 BJNPe High-Throughput Streaming & Backpressure

Verified from `sub_100005184`, `sub_100006a70`, `sub_100006b18`, and `sub_100006bb0`:

1. Fetch Device ID (`0x0130`) and check `SOJ:` for `BJNPe`.
2. Query `0x0150` (`BJNPe` version). If `version >= 0x0100`, query `0x0151` (`max_data_size`).
   * On the MB5150, `0x0151` returns **`65536` bytes** (16× the legacy `4096`-byte BJNP buffer).
   * Fall back to `4096` bytes if `BJNPe` is absent or negotiation fails.
3. For each chunk written with `0x0121` over TCP:
   * The printer responds with `0x8121` containing `bytes_accepted: u32`.
   * If `bytes_accepted == 0` (printer buffer full), sleep **40 ms** (`dat_100007ec8 = 40_000_000 ns`) and resend the same chunk.
   * If `0 < bytes_accepted < chunk.len()`, advance the slice by `bytes_accepted` and send the remainder.
4. UDP reliability (`sub_100005da8`): 2-second timeout per attempt, up to 5 attempts (3 attempts during discovery).
5. TCP reliability (`sub_100005da8`): 30-second read timeout per command (`timeout = 0x1e`).

---

## 2. USB Printer Class Transport

Reverse-engineered from `CIJUSBClassDriver2` and `CIJUSBClassDriver3` (`0x1f64`–`0x3a00`):

* **USB Interface Selection:** Standard **USB Printer Class** (`bInterfaceClass = 0x07`, `bInterfaceSubClass = 0x01`), selecting the alternate setting matching **`bInterfaceProtocol = 0x02` (Bidirectional)** (falls back to `0x01` unidirectional if needed).
* **Canon Vendor ID:** `0x04A9`.
* **Endpoints:** Bulk OUT (`transferType = Bulk`, `direction = Out`) for sending job/IVEC/BJL/BJRaster3 streams; Bulk IN (`transferType = Bulk`, `direction = In`) for reading back IVEC XML status/responses.
* **Control Transfers (Interface Recipient):**
  * `GET_DEVICE_ID`: `bmRequestType = 0xA1`, `bRequest = 0x00`, `wValue = config_index`, `wIndex = (interface << 8) | alt_setting`, `wLength = 1024` (re-issued with exact `u16` big-endian length if `>= 1024`).
  * `GET_PORT_STATUS`: `bmRequestType = 0xA1`, `bRequest = 0x01`, `wValue = 0`, `wIndex = interface`, `wLength = 1`.
  * `SOFT_RESET`: `bmRequestType = 0x21`, `bRequest = 0x02`, `wValue = 0`, `wIndex = interface`, `wLength = 0`.
* **Bulk Read Buffering & Throttling:**
  * `CIJUSBClassDriver2` uses a `4096`-byte (`0x1000`) read buffer; **`CIJUSBClassDriver3` uses a `32768`-byte (`0x8000`) read buffer** — the sole functional difference between the two plugins.
  * When a Bulk IN read returns 0 bytes, Canon throttles polling for `500 ms` (`500_000_000 ns`); after an error, sleeps `250 ms` (`250_000 us`).
  * Stall recovery (`sub_302c`): abort pipe + clear halt/stall on both IN and OUT endpoints.

---

## 3. CHMP HTTP Command Transport (Verified Live on MB5150)

The MB5150 advertises `CHMP` in its IEEE 1284 Device ID (`SOJ:BJNP2,BJNPe,CHMP;`) and serves Canon's HTTP Management Protocol on TCP port `80` (`Server: KS_HTTP/1.0`):

* **Endpoint:** `/canon/ij/command2/port1` (print/device/maintenance IVEC channel).
* **Required Headers:**
  * `X-CHMP-Version: 1.0.0` (omitting `X-CHMP-Version` or sending `Content-Type: text/xml` returns `HTTP 406 Not Acceptable`).
  * `Content-Type: application/octet-stream` on `POST`.
* **Half-Duplex Exchange Pattern (on a single HTTP/1.1 Keep-Alive TCP socket):**
  1. `POST /canon/ij/command2/port1` with the IVEC XML request body and `Content-Length`. The printer responds with `HTTP/1.1 200 OK` and an empty body (no `Content-Length` header).
  2. Immediately send `GET /canon/ij/command2/port1` (with `X-CHMP-Version: 1.0.0`) on the same connection. The printer responds with `HTTP/1.1 200 OK`, `Transfer-Encoding: chunked`, containing the IVEC XML response (`GetCapabilityResponse`, `GetStatusResponse`, etc.).
* **Verified Live:** Successfully retrieved `GetCapabilityResponse` for `servicetype="print"` (11,073 B), `servicetype="maintenance"` (1,342 B), and `servicetype="device"` (1,258 B) directly from `10.0.0.208:80`.

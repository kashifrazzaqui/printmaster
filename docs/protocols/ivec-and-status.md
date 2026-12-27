# Canon IVEC, BSCCe, and BJL Maintenance Protocol Specification (MAXIFY MB5150)

> Verified directly from decompiled macOS Canon driver binaries (`Command2CanonIJ`, `BJStatus2`, `CIJUtilityCommand`), Canon model resource tables (`470.sts`, `0.sts`, `470CIJCommandInfo.ucmd`, `CIJCommandInfo.ucmd`), and live read-only probes against a Canon MAXIFY MB5150 (`MB5100 series`, model ID `470`, firmware `4.011`) over BJNP (`10.0.0.208:8611`) and CHMP (`http://10.0.0.208/canon/ij/command2/port1`).

---

## 1. Protocol Layers Overview

The MAXIFY MB5150 speaks three interlocking control/telemetry protocols above the transport layer (BJNP/BJNPe, USB Printer Class, or CHMP HTTP):

1. **IVEC XML (`http://www.canon.com/ns/cmd/2008/07/common/`):** Job envelope (`PowerOn`, `PowerOff`, `StartJob`, `EndJob`, `VendorCmd`/`ModeShift`), capability discovery (`GetCapability`), status polling (`GetStatus`), and native print/maintenance commands.
2. **BSCCe (Canon Extended Status String):** Compact semicolon-delimited telemetry embedded inside IVEC `GetStatusResponse` (`<cijn:ReadData><![CDATA[...]]></cijn:ReadData>`) and selected via `ESC [ K` Status Set Request (`SSR`) frames.
3. **BJL (Bubble Jet Language):** Line-oriented ASCII commands wrapped inside `ESC @` + `ESC [ K` + `BJLSTART` ... `BJLEND`, sent after IVEC `VendorCmd` `ModeShift(1)` to trigger full maintenance operations (head cleaning, deep/system cleaning, agitation, nozzle check, alignment, roller/platen/sheet cleaning) and persistent device settings.

---

## 2. IVEC XML Framing and Operations

### 2.1 XML Namespaces

| Prefix | Namespace URI | Role |
|---|---|---|
| `ivec` | `http://www.canon.com/ns/cmd/2008/07/common/` | Standard IVEC operations, job IDs, status, paper/ink metadata |
| `vcn` | `http://www.canon.com/ns/cmd/2008/07/canon/` | Canon vendor extensions (`ModeShift`, `msi`, `tca`, `hri`, `pdr`, `cigar_info`) |
| `cijn` | `http://www.canon.com/ns/wdp/2008/01/print/` | Embedded `IJPrinterStatus` (`BSCCe` payload) inside `GetStatusResponse` |

### 2.2 Verified Request Templates (from `Command2CanonIJ` + Live CHMP Probes)

All IVEC requests share the root envelope:
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents>...</ivec:contents></cmd>
```
(`VendorCmd` also declares `xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/"` on `<cmd>`.)

#### `GetStatus`
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>GetStatus</ivec:operation><ivec:param_set servicetype="print"></ivec:param_set></ivec:contents></cmd>
```
*(Note: Over BJNP UDP `0x0120`, the printer returns a full `GetStatusResponse` directly without needing to send this XML request. Over CHMP HTTP or USB/Bluetooth streams, sending `GetStatus` returns the same XML.)*

#### `GetCapability` (verified live over CHMP for `print`, `maintenance`, `device`)
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>GetCapability</ivec:operation><ivec:param_set servicetype="{print|maintenance|device}"></ivec:param_set></ivec:contents></cmd>
```

#### `PowerOn` (wake from sleep, `STA` high nibble `== 0x02`)
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>PowerOn</ivec:operation><ivec:param_set servicetype="device"><ivec:poweronmode>ModeA</ivec:poweronmode></ivec:param_set></ivec:contents></cmd>
```

#### `PowerOff` (234-byte command at `Command2CanonIJ` `0x10002f0cb`)
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>PowerOff</ivec:operation><ivec:param_set servicetype="device"></ivec:param_set></ivec:contents></cmd>
```

#### `StartJob` (minimal and full metadata variants)
Minimal (`bidi` is `"1"` for bidirectional transports, `"0"` for unidirectional):
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>StartJob</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>00000001</ivec:jobID><ivec:bidi>1</ivec:bidi></ivec:param_set></ivec:contents></cmd>
```
With job metadata (CDATA-wrapped UTF-8 strings):
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>StartJob</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>00000001</ivec:jobID><ivec:bidi>1</ivec:bidi><ivec:jobname><![CDATA[{jobname}]]></ivec:jobname><ivec:username><![CDATA[{username}]]></ivec:username><ivec:computername><![CDATA[{computername}]]></ivec:computername><ivec:job_description><![CDATA[{uuid_or_desc}]]></ivec:job_description></ivec:param_set></ivec:contents></cmd>
```
The printer responds with `StartJobResponse` containing `<ivec:response>OK</ivec:response>` and a printer-assigned `<ivec:jobID>` (for example `"00000001"`). Subsequent `VendorCmd` and `EndJob` requests in the same job MUST substitute this returned `jobID`.

#### `VendorCmd` — `ModeShift`
- **Mode 1 (enter BJL / BJRaster3 stream inside an active job):**
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/" xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>{job_id}</ivec:jobID><vcn:ijoperation>ModeShift</vcn:ijoperation><vcn:ijmode>1</vcn:ijmode></ivec:param_set></ivec:contents></cmd>
```
- **Mode 2 (out-of-job control mode, used before `SSRCommand` / `SSRResetCommand`):**
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/" xmlns:vcn="http://www.canon.com/ns/cmd/2008/07/canon/"><ivec:contents><ivec:operation>VendorCmd</ivec:operation><ivec:param_set servicetype="print"><vcn:ijoperation>ModeShift</vcn:ijoperation><vcn:ijmode>2</vcn:ijmode></ivec:param_set></ivec:contents></cmd>
```

#### `EndJob`
```xml
<?xml version="1.0" encoding="utf-8" ?><cmd xmlns:ivec="http://www.canon.com/ns/cmd/2008/07/common/"><ivec:contents><ivec:operation>EndJob</ivec:operation><ivec:param_set servicetype="print"><ivec:jobID>{job_id}</ivec:jobID></ivec:param_set></ivec:contents></cmd>
```

### 2.3 Response Checking (`CIJStatusBufferIVECImpl`)

For every IVEC request `<op>`, the printer replies with `<ivec:operation>{op}Response</ivec:operation>`.
- Success is `<ivec:response>OK</ivec:response>` under `servicetype="print"` (or `servicetype="device"` for `PowerOn`/`PowerOff`).
- On non-OK responses, the failure reason is carried in `<ivec:response_detail>`.

---

## 3. Live MB5150 `GetStatusResponse` & `GetCapabilityResponse` Schemas

### 3.1 `GetStatusResponse` (Verified Live — 2,817 bytes from MB5150)

Key structured XML elements returned under `<ivec:param_set servicetype="print">`:
- `<ivec:response>`: `"OK"`
- `<ivec:status>`: printer high-level state (`"idle"`, `"processing"`, `"stopped"`, etc.)
- `<ivec:status_detail>` / `<ivec:status_detail_list>`: optional detail tokens
- `<ivec:current_support_code>`: active Canon support code when in error/warning state (empty at idle)
- `<cijn:IJPrinterStatus>`:
  - `<cijn:Name>BSCCe</cijn:Name>`
  - `<cijn:ReadData><![CDATA[...]]></cijn:ReadData>` (391 bytes at idle on MB5150)
  - `<cijn:NumberOfBytes>391</cijn:NumberOfBytes>`
- Tray media registration (attribute `physicalinputbin="inputbin_p1"`):
  - `<ivec:currentpapertype physicalinputbin="inputbin_p1">stationery</ivec:currentpapertype>`
  - `<ivec:currentpapersize physicalinputbin="inputbin_p1">iso_a4_210x297mm</ivec:currentpapersize>`
  - `<ivec:current_papersize_width physicalinputbin="inputbin_p1">21000</ivec:current_papersize_width>` (hundredths of mm -> 210.00 mm)
  - `<ivec:current_papersize_height physicalinputbin="inputbin_p1">29700</ivec:current_papersize_height>` (hundredths of mm -> 297.00 mm)
- `<ivec:marker_info>` containing ordered `<ivec:ink>` entries:
  - `<ivec:model><![CDATA[PGI-2500<Y>SETUP]]></ivec:model>`
  - `<ivec:color>` (`Y`, `BK`, `C`, `M`)
  - `<ivec:icon>` (`none`, `low`, `out`, `unknown`, etc.)
  - `<ivec:level>` (`0..100` integer percent, or unknown sentinel)
  - `<vcn:tca>` (`AC` = active/authentic cartridge)
  - `<ivec:order>` (`1..4`: Y, BK, C, M)
- `<vcn:hri>` (`D` = region code), `<vcn:pdr>` (`4` = destination code)
- `<vcn:msi>`: structured mirror of BSCCe `MSI` (`<vcn:item type="D">auto</vcn:item>`, `E=2`, `H=fsf`, `J=OFF`, `K=21000700`)
- `<ivec:jobinfo>` (empty at idle; populated with `jobID` attribute + `<ivec:username>`, `<ivec:computername>`, `<ivec:job_description>` during active jobs)
- Second `<ivec:param_set servicetype="maintenance">` carrying `<ivec:jobinfo/>`.

### 3.2 `GetCapabilityResponse` (Verified Live via CHMP)

- **`servicetype="device"` (1,258 bytes):**
  - `manufacturer`: `CANON`, `model`: `MB5100 series`, `serialnumber`: `243F9A`, `product_serialnumber`: `AHLL23003`, `firmver`: `4.011`
  - `service`: `print,maintenance,pli,remotesetup`
  - `vcn:pdr`: `4`, `vcn:hri`: `D`, `vcn:bininfo_settable/` (cassette paper registration writable)
- **`servicetype="print"` (11,073 bytes):**
  - `support_data_format`: `JPEG,RAW,JPEGPAGE,PWGRaster,CIGARBAND,CCIGAR`
  - `vcn:cigar_info`: `total_mem_size_bytes=18350080` (17.5 MiB), `deco_buffer_size=4`, `max_printarea_width=4800` (at 600 dpi)
  - `max_pixels=9600,19200`, `min_pixels=16,16`
  - 27 supported paper sizes with per-size `printarea_border` (600 dpi pixels) and `margin_border` (0.01 mm: top, left, bottom, right), plus `printarea_duplex` & `margin_duplex` for `na_letter_8.5x11in` and `iso_a4_210x297mm`
  - 12 supported paper types (`stationery`, `photographic`, `custom-media-type-canon-{3,6,9,11,12,14,15,17,18,43}`), all borderless `OFF` in IVEC mode, `printcolormode` `color,monochrome`, `duplexprint` `ON,OFF` on `stationery` (`stapleside`: `longside,shortside`)
  - `physicalinputbin`: `inputbin_p1` (`CASSETTE_07`)
  - `printquality type="simple"`: `auto,best,normal`
- **`servicetype="maintenance"` (1,342 bytes):**
  - `mismatch_mode`: `auto,none`
  - Native IVEC `Cleaning`: `type="regular"`, `inkgroup="all"`
  - Native IVEC `TestPrint`: `type="nozzle_check"` and `type="auto_registration"` (`inputbin_p1`, A4/Letter, `stationery`, 1 sheet)

---

## 4. BSCCe Telemetry Format & Field Reference

BSCCe is an ASCII string of `KEY:VALUE;` records (all fields verified from `BJStatus2.c` and `470.sts`).

### 4.1 Status Set Request (`SSR`) Binary Framing (`470.sts`)

To request the full MB5100 BSCCe key set (or reset to defaults), Canon sends an `ESC [ K` frame (after `ModeShift(2)` on IVEC printers):

- **Full SSR Command (`470.sts` `SSRCommand`, 93 bytes):**
  ```
  1b 5b 4b 58 00 00 1e 00 56  "SSR=DJS,DBS,DWS,DOC,DSC,BST,PID,CHD,LVR,MID,CTK,CIR,FSI,HRI,MSI,PDR,HRC,TCA,DSI,TNI;"
  ```
  Framing: `ESC [ K` + `le16(payload_len = 0x0058 = 88)` + `0x00 0x1e` (status request opcode) + `be16(body_len + 2 = 0x0056 = 86)` + ASCII `SSR=...;`.
- **Reset SSR Command (`470.sts` `SSRResetCommand`, 16 bytes):**
  ```
  1b 5b 4b 0b 00 00 1e 00 09  "SSR=DF;"
  ```
*(Note: The MB5150 already returns all 20 MB5100 BSCCe keys in its default UDP `0x0120` `GetStatusResponse`.)*

### 4.2 Complete BSCCe Key Reference (MB5150)

Live idle sample from MB5150:
```
BST:00;PID:00,00,00;CHD:CL;LVR:GAL,AT;MID:243F9A;CTK:Y,SET,/,BK,SET,/,C,SET,/,M,SET;CIR:Y=070,BK=030,C=070,M=070;DJS:NO;DBS:NO;DWS:NO;DOC:4,00,NO;DSC:NO;FSI:04;HRI:D;MSI:DAT,E2,HFSF,JOFF,K21000700;PDR:4;HRC:NO;TCA:Y,AC,/,BK,AC,/,C,AC,/,M,AC;DSI:21,000A,/,31,0013,/,22,0000,/,32,0000,/,2F,00E0,/,3F,01BC;TNI:Y,PGI-2500<Y>SETUP,/,BK,PGI-2500<BK>SETUP,/,C,PGI-2500<C>SETUP,/,M,PGI-2500<M>SETUP;
```

| Key | Format | Meaning (Verified from `BJStatus2.c` & `470.sts`) |
|---|---|---|
| `BST` | 2-digit hex `u8` | Base status bitmask. Bit 7 (`0x80`): BJL/active processing (`BJLJobDone` requires `DBS==NO && !(BST & 0x80)`). Bits 5..3 (`0x38`): busy flags (`PrinterIsBusy` checks `(BST & 0x38) != 0 \|\| DBS != NO`). Idle requires `(BST & 0xB8) == 0`. |
| `PID` | `hh,hh` (v1) or `hh,hh,hh` (v2) | Active print page tracking: `(phase, active_page, completed_page)`. Idle when all three bytes are `0x00`. |
| `CHD` | CSV tokens (1–2) | Installed print head type (`CL` = color/full head on MB5100, `NO` = missing). |
| `LVR` | `key,val` pairs separated by `,/,` | Lever/gap states. `GAL,AT` = gap/abrasion lever auto. |
| `MID` | hex/alnum string | Machine/engine serial ID (`243F9A`, matches `ivec:serialnumber`). |
| `CTK` | `<color>,<state>` separated by `,/,` | Ink cartridge installation/level state per color (`SET` = installed/OK, `NO` = not installed, `LOW`, `IO` = ink out, `EMP`, `UK`, etc.). Color codes: `BK`/`K`=0x0B, `CL`/`CLH`=0x0C, `Y`=0x0D, `M`=0x0E, `C`=0x0F, `R`=0x10, `G`=0x11, `GY`=0x12, `LK`=0x1F, `LY`=0x21, `LM`=0x22, `LC`=0x23, `LD`=0x32, `PBK`=0x33, `MBK`=0x34, `DGY`=0x35, `LGY`=0x36, `CO`=0x3C. |
| `CIR` | `<color>=<000..100\|UK>` CSV | Remaining ink level percentage per color (`Y=070,BK=030,C=070,M=070`). `UK` parses to unknown (`None`). |
| `DJS` | ASCII token | Device Job Status: `NO` (no job), `S1` / `WP` (preparing), `PR` (printing), `LD` (loading). |
| `DBS` | ASCII token | Device Busy Status: `NO` (idle), `WU` (warming up), `CL` (cleaning print head), `FD` (aligning print head), `TP` (printing test page), `TCO` (preparing ink tank replacement), `CC`/`CC1`/`CC2`/`TC`/`TCC`/`SS` (preparing/cartridge op), `DS` (performing another operation), `OB` (busy), `AU` (used by another host), `SD`/`SL` (shutting down). |
| `DWS` | CSV tokens | Device Warning Status: `NO` (none), `1500` (ink low), `1900` (print head overheated), `1910` (busy), etc. |
| `DOC` | `<hex_group>,<hex_detail>,<code>` (repeated) | Device Operator Call (user-recoverable error): `4,00,NO` = no error. Supported MB5100 codes include `1003` (no paper), `1200` (cover open), `1300`/`1303`/`1313`/`1314` (paper jam), `1309`/`1310`/`1319` (duplex mismatch), `1600`/`1688`/`1755` (ink low/out), `1660`/`1754`/`4100` (tank unrecognized/not installed/non-genuine), `1700`/`1701` (ink absorber almost full), `1871` (cassette missing), `2110`/`2120` (cassette paper registration mismatch/incomplete), `2500` (auto head alignment error), `4103` (invalid print settings), `JBCC` (job canceled on printer). |
| `DSC` | ASCII token | Device Service Call (fatal hardware error): `NO` (none), `5011`/`5012` (scanner/hardware), `5100` (carriage), `5200` (head temp), `5B00`/`5B01` (ink absorber full), `6000` (line feed), `6800` (EEPROM), `B200`/`B203` (print head hardware fault), `C000` (drive/cam). |
| `FSI` | hex `u16` | Function/feature set identifier (`04` on MB5150). |
| `HRI` | ASCII token | Head Region Information (`D` on European MB5150 -> PGI-2500 region). |
| `MSI` | CSV `<letter><val>` tokens | Maintenance Settings Info (see Section 4.3). |
| `PDR` | hex `u16` | Printer Destination Region (`4` on European MB5150). |
| `HRC` | ASCII token | Head Replacement / Rank Calibration status (`NO` at idle). |
| `TCA` | `<color>,<auth>` separated by `,/,` | Tank Cartridge Authentication/Condition (`AC` = active/genuine). |
| `DSI` | `<hex_id>,<hex_val>` separated by `,/,` | Device Sheet/Usage Info counters. Parsed by `TBJStatusDSI::SetStatusRawData` as `(u32 id, u32 value)` hex pairs. Live MB5150 reports `21=10`, `31=19`, `22=0`, `32=0`, `2F=224`, `3F=444`. *(Note: `Command2CanonIJ` only queries `0x11` as `PrintNumber`; exact semantic labels for `0x21/0x31/0x22/0x32/0x2F/0x3F` are not present in the driver binaries and must be preserved as raw typed `(id, count)` pairs without guessing.)* |
| `TNI` | `<color>,<model>` separated by `,/,` | Tank Name Info (`PGI-2500<Y>SETUP`, `PGI-2500XL<BK>`, etc.). |

### 4.3 Device ID `STA` Byte Decoding (`TBJStatusSTA`)

The IEEE 1284 Device ID includes `STA:<hh>;` (for example `STA:10`):
- **High nibble (`sta >> 4`):** `0x01` = powered on / awake (`PrinterStatusIsValid` requires `hi == 1 && DBS != "WU"`), `0x02` = sleep (`PrinterIsSleeped`), `0x03` = error/warning state, bit 3 (`0x08`) = fatal error.
- **Low nibble (`sta & 0x0F`):** bit 0 (`0x01`) = `PrinterIsUsed` (active session / panel busy).

### 4.4 `MSI` Maintenance Settings Decoding (`TBJStatusMSI` + `Command2CanonIJ`)

| Code | Wire Format | Parsed Meaning | Live MB5150 Example |
|---|---|---|---|
| `A` | `AON` / `AOFF` | Auto Power On (`bool`) | *(not emitted if unsupported)* |
| `B` | `BOFF` / `B<mins>` | Auto Power Off minutes (`0` = off) | — |
| `C` | `COFF` / `C<mins>` | Auto Power Off (battery) minutes (`0` = off) | — |
| `D` | `DAT` / `DCW` (XML: `auto`/`wide`) | Prevent Paper Abrasion / Paper Gap (`AT` = auto/off, `CW` = wide/on) | `DAT` (`auto`) |
| `E` | `E<0..5>` | Ink Drying Wait Level (`u8`) | `E2` (`2`) |
| `F` | `FON` / `FOFF` | Detect Paper Width / Paper Size Detection (`bool`) | — |
| `G` | `GON` / `GOFF` | Auto Ink Agitation / Maintenance (`bool`) | — |
| `H` | `HASF` / `HFSF` (XML: `asf`/`fsf`) | Plain Paper Feeder (`ASF` = feeder1/rear, `FSF` = feeder2/front cassette) | `HFSF` (`fsf`) |
| `I` | `ION` / `IOFF` | Prevent Paper Jam (`bool`) | — |
| `J` | `JOFF` / `JON` / `JTIME` | Silent Mode (`Off`, `On`, `Scheduled`) | `JOFF` (`Off`) |
| `K` | `K<HHMM><HHMM>` | Silent Mode schedule (`KS` start `HHMM`, `KE` end `HHMM`) | `K21000700` (`21:00`–`07:00`) |
| `L` | `LON` / `LOFF` | Prevent Double Feed (`bool`) | — |
| `M` | `MON` / `MOFF` | Ink Level Detection (`bool`) | — |

---

## 5. BJL Maintenance & Settings Wire Format

### 5.1 BJL Envelope Bytes (Verified from `CIJUtilityCommand` `0x7084..0x70b0`)

Every BJL maintenance or setting payload is constructed as:
```
[ESC @]                        1b 40                                           (2 bytes, _CIJMode_EMULATION)
[ESC [ K 02 00 00 1f BJLSTART] 1b 5b 4b 02 00 00 1f 42 4a 4c 53 54 41 52 54 0a (16 bytes, _CIJMode_BJLSTART)
[CONTROLMODE=COMMON\n]         43 4f 4e 54 52 4f 4c 4d 4f 44 45 3d 43 4f 4d 4d 4f 4e 0a (19 bytes, _CIJMode_Control)
[<command line>\n ...]         ASCII command lines terminated by LF (0x0a)
[BJLEND\n]                     42 4a 4c 45 4e 44 0a                            (7 bytes, _CIJMode_BJLEND)
```
*(Note: Some commands such as `@POWEROFF` omit `CONTROLMODE=COMMON\n` on non-IVEC models; on IVEC printers like the MB5150, `Command2CanonIJ` sends the IVEC `<ivec:operation>PowerOff</ivec:operation>` XML directly instead of BJL `@POWEROFF`.)*

### 5.2 IVEC Execution Sequence for Maintenance & Settings (`IJUtilityJobManager`)

On an IVEC printer (MB5150), `Command2CanonIJ` executes a maintenance or setting payload over an open session (BJNP TCP `8611` or USB bulk):

1. Check `STA`: if sleeping (`hi == 0x02`), send IVEC `PowerOn` (`ModeA`) and wait for `PowerOnResponse == OK`.
2. Wait until printer is not in use (`(STA & 0x01) == 0`) and idle (`DJS == "NO"`, `PID == (0,0,0)`, `(BST & 0xB8) == 0`).
3. Send IVEC `StartJob` (`servicetype="print"`, `bidi="1"`), wait for `StartJobResponse == OK`, and capture the returned `<ivec:jobID>`.
4. Send IVEC `VendorCmd` (`ModeShift`, `ijmode="1"`, with captured `jobID`) and wait for `VendorCmdResponse == OK`.
5. Write the BJL payload bytes (Section 5.1) and flush.
6. For maintenance jobs, poll status until `BJLJobStarted` and then `BJLJobDone` (`DBS == "NO" && !(BST & 0x80)`).
7. Send IVEC `EndJob` (with captured `jobID`) and wait for `EndJobResponse == OK`.
8. Close transport session cleanly.

### 5.3 Verified MB5100 (`470CIJCommandInfo.ucmd` + `CIJCommandInfo.ucmd`) Commands

#### Maintenance Commands
| Operation | BJL Command Line | Notes |
|---|---|---|
| Regular Head Cleaning (All / Black / Color) | `@CLEANING=1ALL` / `1K` / `1CMY` | MB5100 groups: All, Black (`BK`), Color (`C/M/Y`) |
| Deep Cleaning (All / Black / Color) | `@CLEANING=2ALL` / `2K` / `2CMY` | High ink consumption |
| Ink Flush / System Cleaning | `@CLEANING=4ALL` | Heavy ink consumption |
| Ink Agitation | `@CLEANING=3ALL` | Mixes pigment ink |
| Nozzle Check Pattern | `@TESTPRINT=NOZZLECHECK` | Prints 1 sheet from cassette |
| Auto Print Head Alignment | `@TESTPRINT=REGI_AUTO1` | Prints & scans alignment sheet |
| Manual Head Alignment Pattern 1 / 2 | `@TESTPRINT=REGI1` / `@TESTPRINT=REGI2` | Manual alignment sheets |
| Head Alignment Value Check | `@TESTPRINT=REGICHECK` | Prints current alignment values |
| Roller Cleaning | `@ROLLERCLEANING=ROLLER` | Feed roller cleaning |
| Bottom Plate Cleaning | `@ROLLERCLEANING=PLATEN` | Folded A4/Letter sheet |
| Sheet Cleaning | `@ROLLERCLEANING=SHEET` | — |
| Set Manual Alignment Values | `SETREGI2=<col><signed_int>,...` | Columns `1A..1M`, `2N..2T` (e.g. `1A+0,1B-1`) |

#### Persistent Device Settings Commands
| Setting | BJL Command Line | Values |
|---|---|---|
| Silent Mode | `SETSILENT=<mode>` | `ON`, `OFF`, `TIME` |
| Silent Mode Schedule | `SETSILENTTIME=<HHMMHHMM>` | 8-digit start+end (e.g. `21000700`) |
| Ink Drying Wait Level | `DRYLEVEL=<n>` | `0`..`5` (default `2`) |
| Paper Gap / Prevent Abrasion | `PAPERGAP=<mode>` | `AUTO`, `WIDE` |
| Auto Power On | `AUTOPOWERON=<mode>` | `ENABLE`, `DISABLE` |
| Auto Power Off | `AUTOPOWEROFF=<val>` | `DISABLE` or minutes (`15`, `30`, `60`, `120`, `240`) |
| Plain Paper Feeder | `SETPPFEEDER=<src>` | `ASF`, `FSF` |
| Paper Size / Width Detection | `PSDETECTION=<mode>` | `ON`, `OFF` |
| Media Detection | `MEDIADETECTION=<mode>` | `ON`, `OFF` |
| Paper Edge Detection | `PEDGEDETECTION=<mode>` | `ON`, `OFF` |
| Ink Level Detection | `INKDETECTION=<mode>` | `ON`, `OFF` |
| Prevent Double Feed | `PREVENTWFEED=<mode>` | `ON`, `OFF` |
| Prevent Paper Jam | `PREVENTPAPERJAM=<mode>` | `ON`, `OFF` |

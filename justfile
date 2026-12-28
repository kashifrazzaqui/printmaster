# PrintMaster — Canon MAXIFY MB5150 recipes
# Override defaults via env vars (PRINTMASTER_HOST, PRINTMASTER_PORT, PRINTMASTER_PROTOCOL)
# or inline: `just host=10.0.0.208 status`

host := env("PRINTMASTER_HOST", "10.0.0.208")
port := env("PRINTMASTER_PORT", "6310")
queue := env("PRINTMASTER_QUEUE", "Canon_MB5150_PrintMaster")
canon_queue := env("CANON_QUEUE", "Canon_MB5100_series")
protocol := env("PRINTMASTER_PROTOCOL", "pwg")
codesign_id := env("PRINTMASTER_CODESIGN_ID", "")
plist_path := env("HOME") / "Library/LaunchAgents/com.printmaster.daemon.plist"
log_dir := env("HOME") / "Library/Logs/PrintMaster"

# Use installed release binaries in ~/.cargo/bin when present, otherwise run via cargo.
pm := if path_exists(env("HOME") / ".cargo/bin/printmaster") == "true" {
    env("HOME") / ".cargo/bin/printmaster"
} else {
    "cargo run --quiet -p printmaster-cli --"
}
pmd := if path_exists(env("HOME") / ".cargo/bin/printmasterd") == "true" {
    env("HOME") / ".cargo/bin/printmasterd"
} else {
    "cargo run --quiet -p printmasterd --"
}

# List all available recipes
default:
    @just --list

# Build and install optimized `printmaster` and `printmasterd` binaries into ~/.cargo/bin
# Optionally set PRINTMASTER_CODESIGN_ID (e.g. a Developer ID cert) so macOS Local Network approval persists across rebuilds.
install:
    cargo install --path apps/printmaster-cli --locked
    cargo install --path apps/printmasterd --locked
    @if [ -n "{{codesign_id}}" ]; then codesign --force --sign "{{codesign_id}}" --identifier com.printmaster.daemon "{{env("HOME")}}/.cargo/bin/printmasterd"; fi

# Uninstall `printmaster` and `printmasterd` from ~/.cargo/bin
uninstall:
    cargo uninstall printmaster-cli || true
    cargo uninstall printmasterd || true

# Run all workspace tests and strict Clippy lints
check:
    cargo test --workspace
    cargo clippy --workspace --all-targets -- -D warnings

# Discover Canon printers on LAN (BJNP) and USB
discover:
    {{pm}} discover

# Show live ink levels, paper trays, settings, errors, and counters
status:
    {{pm}} --host {{host}} status

# Show native firmware print, maintenance, and device capabilities
capabilities service="all":
    {{pm}} --host {{host}} capabilities --service {{service}}

# Show persistent device settings (silent mode, dry wait, paper gap, auto power)
settings:
    {{pm}} --host {{host}} settings

# Show live eSCL v2.5 scanner state and ADF paper sensor
scan-status:
    {{pm}} --host {{host}} scan status

# Show live eSCL v2.5 flatbed and single-pass duplex ADF capabilities
scan-caps:
    {{pm}} --host {{host}} scan capabilities

# Preview a 600 dpi monochrome test page without sending packets (safe dry-run)
test-print-dry proto=protocol:
    {{pm}} --host {{host}} print --protocol {{proto}} --test-page --mono

# Print a 600 dpi monochrome test page to the printer (live)
test-print proto=protocol:
    {{pm}} --host {{host}} print --protocol {{proto}} --test-page --mono --execute

# Print an image (.png, .jpg, .bmp) or .pwg file to the printer (live)
print-file file proto=protocol *args:
    {{pm}} --host {{host}} print --protocol {{proto}} {{args}} --execute "{{file}}"

# Print a folded saddle-stitch 2-up duplex booklet from image/.pwg files (live)
booklet *files:
    {{pm}} --host {{host}} print --protocol pwg --booklet --execute {{files}}

# Scan from flatbed or ADF (source: platen|adf|adf-duplex, format: jpeg|pdf)
scan out="scan.jpg" source="platen" dpi="300" format="jpeg":
    {{pm}} --host {{host}} scan run --source {{source}} --dpi {{dpi}} --format {{format}} --output "{{out}}" --execute

# Scan a stack of double-sided sheets from the single-pass duplex ADF to PDF
scan-adf out="scan.pdf" dpi="300":
    {{pm}} --host {{host}} scan run --source adf-duplex --dpi {{dpi}} --format pdf --output "{{out}}" --execute

# Smart scan duplex ADF stack: BackgroundReduction + drop blank backs + deskew + offline macOS Vision OCR -> searchable PDF
scan-ocr out="searchable.pdf" dpi="300":
    {{pm}} --host {{host}} scan run --source adf-duplex --dpi {{dpi}} --background-reduction --drop-blank --deskew --ocr --merge-pdf "{{out}}" --execute

# 1-Click Photocopy from flatbed or ADF (source: platen|adf|adf-duplex, duplex_out: off|long-edge|short-edge)
copy source="adf-duplex" duplex_out="long-edge" copies="1":
    {{pm}} --host {{host}} copy --source {{source}} --duplex-out {{duplex_out}} --copies {{copies}} --mono --drop-blank --deskew --enhance-contrast --execute

# Print a 3 mm CMYK Nozzle Guardian micro-strip via the running daemon (reuses scrap sheet slot 0..9)
nozzle-strip:
    curl -sS -X POST "http://127.0.0.1:{{port}}/api/nozzle-guardian/strip" -H "Content-Type: application/json" -d '{"paper_size":"a4","execute":true}'

# Fetch Prometheus / Home Assistant metrics from the running daemon
metrics:
    curl -sS "http://127.0.0.1:{{port}}/metrics"

# Preview nozzle check wire frames (safe dry-run)
nozzle-check-dry:
    {{pm}} --host {{host}} maint nozzle-check

# Print a hardware nozzle check pattern (live)
nozzle-check:
    {{pm}} --host {{host}} maint nozzle-check --execute

# Run printhead cleaning (group: all|black|color) (live)
clean group="all":
    {{pm}} --host {{host}} maint clean --group {{group}} --execute

# Run the IPP 2.0 daemon + Web UI in safe dry-run mode (http://127.0.0.1:{{port}}/)
daemon:
    {{pmd}} --printer-host {{host}} --port {{port}} --protocol {{protocol}}

# Run the IPP 2.0 daemon + Web UI in live hardware mode (localhost only)
daemon-live:
    {{pmd}} --printer-host {{host}} --port {{port}} --protocol {{protocol}} --live

# Run the IPP 2.0 / AirPrint daemon bound to all LAN interfaces (live mode)
daemon-lan:
    {{pmd}} --printer-host {{host}} --bind 0.0.0.0 --port {{port}} --protocol {{protocol}} --live

# Open the companion Web UI in the default browser
open-ui:
    open "http://127.0.0.1:{{port}}/"

# Register the running local printmasterd daemon in macOS Printers & Scanners (CUPS IPP Everywhere)
add-printer:
    lpadmin -p "{{queue}}" -E -v "ipp://127.0.0.1:{{port}}/ipp/print" -m everywhere -D "Canon MAXIFY MB5150 (PrintMaster)"
    @echo "Added macOS printer queue '{{queue}}' -> ipp://127.0.0.1:{{port}}/ipp/print"

# Remove the PrintMaster queue from macOS Printers & Scanners
remove-printer:
    lpadmin -x "{{queue}}"

# Show all macOS CUPS printers, default queue, and enabled/disabled state
printers:
    lpstat -p -d -v

# Set PrintMaster as the default macOS printer (keeps Canon's queue installed)
set-default:
    lpoptions -d "{{queue}}"

# Switch the default macOS printer back to Canon's manufacturer queue
set-default-canon:
    lpoptions -d "{{canon_queue}}"

# Pause & reject new jobs on Canon's manufacturer queue (non-destructive, easy to re-enable)
disable-canon:
    cupsreject "{{canon_queue}}"
    cupsdisable "{{canon_queue}}"
    @echo "Disabled '{{canon_queue}}' (driver stays installed; run 'just enable-canon' to re-enable)"

# Re-enable Canon's manufacturer queue
enable-canon:
    cupsaccept "{{canon_queue}}"
    cupsenable "{{canon_queue}}"
    @echo "Re-enabled '{{canon_queue}}'"

# Install & start a macOS LaunchAgent so printmasterd runs automatically at login (live mode)
service-install: install
    mkdir -p "{{log_dir}}" "$(dirname "{{plist_path}}")"
    @printf '%s\n' \
      '<?xml version="1.0" encoding="UTF-8"?>' \
      '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
      '<plist version="1.0">' \
      '<dict>' \
      '  <key>Label</key><string>com.printmaster.daemon</string>' \
      '  <key>ProgramArguments</key>' \
      '  <array>' \
      '    <string>{{env("HOME")}}/.cargo/bin/printmasterd</string>' \
      '    <string>--printer-host</string><string>{{host}}</string>' \
      '    <string>--port</string><string>{{port}}</string>' \
      '    <string>--protocol</string><string>{{protocol}}</string>' \
      '    <string>--live</string>' \
      '  </array>' \
      '  <key>RunAtLoad</key><true/>' \
      '  <key>KeepAlive</key><true/>' \
      '  <key>ProcessType</key><string>Interactive</string>' \
      '  <key>StandardOutPath</key><string>{{log_dir}}/stdout.log</string>' \
      '  <key>StandardErrorPath</key><string>{{log_dir}}/stderr.log</string>' \
      '</dict>' \
      '</plist>' > "{{plist_path}}"
    launchctl bootout "gui/$(id -u)/com.printmaster.daemon" 2>/dev/null || true
    sleep 1
    launchctl bootstrap "gui/$(id -u)" "{{plist_path}}"
    @echo "Started com.printmaster.daemon -> http://127.0.0.1:{{port}}/"

# Stop and remove the macOS LaunchAgent
service-uninstall:
    launchctl bootout "gui/$(id -u)/com.printmaster.daemon" 2>/dev/null || true
    rm -f "{{plist_path}}"
    @echo "Removed com.printmaster.daemon"

# Show recent LaunchAgent daemon logs
service-logs:
    tail -n 50 "{{log_dir}}/stderr.log"

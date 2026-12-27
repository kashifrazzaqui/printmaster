# PrintMaster

Fast, open-source Rust driver, IPP Everywhere Printer Application, scanner client, and maintenance toolkit for the **Canon MAXIFY MB5150** (MB5100 series).

## Project Status

Preparation complete:
- Live printer baseline captured (IPP 2.0, eSCL v2.5, mDNS, BJNP UDP 8611/8612 + IVEC status).
- Reverse-engineering toolchain installed and verified (`rea-agents 7.2.0`, `kuna 1.1000`, `ghidra 12.2` + OpenJDK 25, `tshark 5.0.1`).
- Thin `arm64` and `x86_64` Mach-O slices of Canon's local macOS driver staged in gitignored `.re/`.

See [docs/research-and-architecture.md](docs/research-and-architecture.md) and [DECISIONS.md](DECISIONS.md) for verified findings, architecture, and the phased roadmap.

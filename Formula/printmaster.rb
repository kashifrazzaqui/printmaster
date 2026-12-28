class Printmaster < Formula
  desc "Fast Rust IPP 2.0 / AirPrint driver and eSCL scanner for Canon MAXIFY MB5150"
  homepage "https://github.com/kashifrazzaqui/printmaster"
  license :cannot_represent
  head "https://github.com/kashifrazzaqui/printmaster.git", branch: "main"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args(path: "apps/printmaster-cli")
    system "cargo", "install", *std_cargo_args(path: "apps/printmasterd")
  end

  service do
    run [opt_bin/"printmasterd", "--port", "6310", "--protocol", "pwg", "--live"]
    keep_alive true
    process_type :interactive
    log_path var/"log/printmasterd.log"
    error_log_path var/"log/printmasterd.err.log"
  end

  def caveats
    <<~EOS
      Start the local IPP 2.0 / AirPrint daemon + Web UI (http://127.0.0.1:6310/):
        brew services start printmaster

      Register the printer in macOS Printers & Scanners:
        lpadmin -p Canon_MB5150_PrintMaster -E \\
          -v ipp://127.0.0.1:6310/ipp/print -m everywhere \\
          -D "Canon MAXIFY MB5150 (PrintMaster)"

      `printmasterd` auto-discovers your Canon MB5150 over LAN (or set PRINTMASTER_HOST=<IP>).
      On macOS 15+, allow Local Network access for `printmasterd` if prompted.
    EOS
  end

  test do
    assert_match "printmaster", shell_output("#{bin}/printmaster --version")
    assert_match "printmasterd", shell_output("#{bin}/printmasterd --version")
  end
end

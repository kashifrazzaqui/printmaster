//! Native macOS notification dispatcher with per-event cooldown deduplication and bounded waits.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Thread-safe notification dispatcher that deduplicates repeated alerts via per-key cooldowns.
pub struct MacNotifier {
    last_sent: Mutex<HashMap<String, Instant>>,
    suppressed: bool,
}

impl MacNotifier {
    /// Create a live macOS notifier (auto-suppressed when `PRINTMASTER_DISABLE_NOTIFY=1` or in unit tests).
    pub fn new() -> Self {
        let env_disabled = std::env::var("PRINTMASTER_DISABLE_NOTIFY")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Self {
            last_sent: Mutex::new(HashMap::new()),
            suppressed: cfg!(test) || env_disabled,
        }
    }

    /// Create an explicitly suppressed notifier for isolated tests.
    #[cfg(test)]
    pub fn disabled() -> Self {
        Self {
            last_sent: Mutex::new(HashMap::new()),
            suppressed: true,
        }
    }

    /// Fire a macOS Notification Center alert unless `dedup_key` fired within `cooldown`.
    ///
    /// Runs asynchronously in a detached thread with a bounded 5-second timeout so it never
    /// blocks an IPP or HTTP request. Returns `true` if the alert passed cooldown checks.
    pub fn send_dedup(
        &self,
        dedup_key: &str,
        subtitle: &str,
        message: &str,
        cooldown: Duration,
    ) -> bool {
        if let Ok(mut map) = self.last_sent.lock() {
            let now = Instant::now();
            if !cooldown.is_zero() {
                if let Some(&prev) = map.get(dedup_key) {
                    if now.duration_since(prev) < cooldown {
                        return false;
                    }
                }
            }
            map.insert(dedup_key.to_string(), now);
        }

        if self.suppressed {
            return true;
        }

        #[cfg(target_os = "macos")]
        {
            let sub = escape_applescript_str(subtitle);
            let msg = escape_applescript_str(message);
            let script = format!(
                "display notification \"{msg}\" with title \"PrintMaster\" subtitle \"{sub}\""
            );
            std::thread::spawn(move || {
                use std::process::{Command, Stdio};
                let Ok(mut child) = Command::new("osascript")
                    .arg("-e")
                    .arg(&script)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    return;
                };
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) => {
                            if Instant::now() >= deadline {
                                let _ = child.kill();
                                let _ = child.wait();
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            });
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = (subtitle, message);
        }

        true
    }
}

#[cfg(target_os = "macos")]
fn escape_applescript_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_deduplicate_notifications_within_cooldown_window() {
        let n = MacNotifier::disabled();
        assert!(n.send_dedup("low_ink:BK", "Low Ink", "Black at 10%", Duration::from_secs(60)));
        assert!(!n.send_dedup("low_ink:BK", "Low Ink", "Black at 10%", Duration::from_secs(60)));
        assert!(n.send_dedup("low_ink:C", "Low Ink", "Cyan at 10%", Duration::from_secs(60)));
        assert!(n.send_dedup("job_done", "Print Done", "OK", Duration::ZERO));
        assert!(n.send_dedup("job_done", "Print Done", "OK", Duration::ZERO));
    }
}

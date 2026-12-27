//! Shared helpers of the `runner_*` tests.

#![allow(dead_code)]

/// The ids of the running ping processes whose command line contains `args`.
#[cfg(windows)]
pub fn ping_pids(args: &str) -> std::collections::BTreeSet<u32> {
    let script = format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.Name -eq 'PING.EXE' -and $_.CommandLine -like '*{args}*' }} | ForEach-Object {{ $_.ProcessId }}"
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

/// Kills the listed processes when dropped, also when an assertion fails.
#[cfg(windows)]
pub struct KillOnDrop(pub Vec<u32>);

#[cfg(windows)]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for pid in &self.0 {
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

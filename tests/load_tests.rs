//! Integration tests for whole-machine CPU load and memory measurement.

use std::time::{Duration, Instant};

use phase::load::{CpuTimes, DEFAULT_WINDOW, LoadMeter, MemoryStatus, available_memory};

fn approx_eq(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-9
}

#[test]
fn idle_half_and_full_usage_from_samples() {
    let base = Instant::now();
    let t15 = base + DEFAULT_WINDOW;

    // Idle: kernel grows exclusively by idle time, user does not grow.
    let mut idle_meter = LoadMeter::new();
    assert_eq!(
        idle_meter.record(
            base,
            CpuTimes {
                idle: 1_000,
                kernel: 1_500,
                user: 500,
            },
        ),
        None
    );
    let idle = idle_meter
        .record(
            t15,
            CpuTimes {
                idle: 2_000,
                kernel: 2_500,
                user: 500,
            },
        )
        .expect("full 15s window should yield a value");
    assert!(approx_eq(idle, 0.0), "expected 0.0, got {idle}");

    // Half busy: total delta = 800 (kernel) + 200 (user) = 1000;
    // idle delta = 500 -> busy = 500 -> 0.5.
    let mut half_meter = LoadMeter::new();
    assert_eq!(
        half_meter.record(
            base,
            CpuTimes {
                idle: 100,
                kernel: 200,
                user: 300,
            },
        ),
        None
    );
    let half = half_meter
        .record(
            t15,
            CpuTimes {
                idle: 600,
                kernel: 1_000,
                user: 500,
            },
        )
        .expect("full 15s window should yield a value");
    assert!(approx_eq(half, 0.5), "expected 0.5, got {half}");

    // Full busy: idle does not grow, kernel grows by 300, user grows by 700.
    let mut full_meter = LoadMeter::new();
    assert_eq!(
        full_meter.record(
            base,
            CpuTimes {
                idle: 400,
                kernel: 600,
                user: 100,
            },
        ),
        None
    );
    let full = full_meter
        .record(
            t15,
            CpuTimes {
                idle: 400,
                kernel: 900,
                user: 800,
            },
        )
        .expect("full 15s window should yield a value");
    assert!(approx_eq(full, 1.0), "expected 1.0, got {full}");
}

#[test]
fn window_too_short_returns_none() {
    let base = Instant::now();
    let mut meter = LoadMeter::new();

    assert_eq!(
        meter.record(
            base,
            CpuTimes {
                idle: 0,
                kernel: 0,
                user: 0,
            },
        ),
        None
    );
    assert_eq!(
        meter.record(
            base + Duration::from_secs(5),
            CpuTimes {
                idle: 250,
                kernel: 500,
                user: 500,
            },
        ),
        None
    );
    assert_eq!(
        meter.record(
            base + Duration::from_secs(14) + Duration::from_millis(999),
            CpuTimes {
                idle: 749,
                kernel: 1_499,
                user: 1_499,
            },
        ),
        None
    );
    assert_eq!(meter.usage(), None);

    let at_window = meter
        .record(
            base + DEFAULT_WINDOW,
            CpuTimes {
                idle: 750,
                kernel: 1_500,
                user: 1_500,
            },
        )
        .expect("reaching 15s should yield a value");
    assert!(approx_eq(at_window, 0.75), "expected 0.75, got {at_window}");
}

#[test]
fn sliding_window_averages_only_last_15_seconds() {
    let base = Instant::now();
    let mut meter = LoadMeter::new();

    // 0..15s: 100% busy (100 user ticks per second).
    for sec in 0..=15 {
        let times = CpuTimes {
            idle: 0,
            kernel: 0,
            user: sec * 100,
        };
        let usage = meter.record(base + Duration::from_secs(sec), times);
        if sec < 15 {
            assert_eq!(usage, None);
        } else {
            let u = usage.expect("15s reached");
            assert!(approx_eq(u, 1.0), "expected 1.0 at 15s, got {u}");
        }
    }

    // 16..30s: 100% idle (100 idle+kernel ticks per second, user unchanged).
    for offset in 1..=15 {
        let sec = 15 + offset;
        let times = CpuTimes {
            idle: offset * 100,
            kernel: offset * 100,
            user: 1_500,
        };
        let u = meter
            .record(base + Duration::from_secs(sec), times)
            .expect("window remains full");
        if offset == 15 {
            assert!(approx_eq(u, 0.0), "expected 0.0 at 30s, got {u}");
        }
    }
}

#[test]
fn clock_going_backwards_returns_none_and_recovers() {
    let base = Instant::now();
    let mut meter = LoadMeter::new();

    assert_eq!(
        meter.record(
            base + Duration::from_secs(10),
            CpuTimes {
                idle: 0,
                kernel: 0,
                user: 0,
            },
        ),
        None
    );
    let before = meter
        .record(
            base + Duration::from_secs(25),
            CpuTimes {
                idle: 500,
                kernel: 500,
                user: 500,
            },
        )
        .expect("valid 15s window");
    assert!(approx_eq(before, 0.5));

    // Timestamp jumps backwards from +25s to +20s: must return None, not panic.
    assert_eq!(
        meter.record(
            base + Duration::from_secs(20),
            CpuTimes {
                idle: 600,
                kernel: 600,
                user: 600,
            },
        ),
        None
    );
    assert_eq!(meter.usage(), None);

    // After another full 15s from the reset point (+20s -> +35s), it recovers.
    let recovered = meter
        .record(
            base + Duration::from_secs(35),
            CpuTimes {
                idle: 600,
                kernel: 600,
                user: 1_600,
            },
        )
        .expect("should recover after a fresh 15s window");
    assert!(approx_eq(recovered, 1.0));
}

#[test]
fn counters_going_backwards_or_zero_delta_return_none() {
    let base = Instant::now();
    let t15 = base + DEFAULT_WINDOW;
    let start = CpuTimes {
        idle: 1_000,
        kernel: 2_000,
        user: 1_000,
    };

    let bad_samples = [
        // idle decreased
        CpuTimes {
            idle: 999,
            kernel: 2_500,
            user: 1_500,
        },
        // kernel decreased
        CpuTimes {
            idle: 1_000,
            kernel: 1_999,
            user: 1_500,
        },
        // user decreased
        CpuTimes {
            idle: 1_100,
            kernel: 2_500,
            user: 999,
        },
        // idle grew faster than kernel (non-idle kernel went backwards)
        CpuTimes {
            idle: 1_500,
            kernel: 2_200,
            user: 1_500,
        },
        // zero elapsed CPU ticks
        start,
    ];

    for bad in bad_samples {
        let mut meter = LoadMeter::new();
        assert_eq!(meter.record(base, start), None);
        assert_eq!(
            meter.record(t15, bad),
            None,
            "expected None for bad sample {bad:?}"
        );
    }
}

#[test]
fn memory_status_limits_phys_by_free_commit() {
    let phys_smaller = MemoryStatus {
        avail_phys: 4_000_000_000,
        avail_page_file: 12_000_000_000,
    };
    assert_eq!(phys_smaller.available_bytes(), 4_000_000_000);

    let commit_smaller = MemoryStatus {
        avail_phys: 12_000_000_000,
        avail_page_file: 3_000_000_000,
    };
    assert_eq!(commit_smaller.available_bytes(), 3_000_000_000);
}

#[cfg(windows)]
#[test]
fn real_windows_calls_return_plausible_values() {
    let mem = available_memory().expect("GlobalMemoryStatusEx should succeed on Windows");
    assert!(mem > 0, "available memory should be positive, got {mem}");

    // Default 15s meter starts with None on its first sample.
    let mut default_meter = LoadMeter::new();
    assert_eq!(default_meter.sample(), None);

    // Short-window meter yields a plausible CPU share in 0.0..=1.0.
    let mut meter = LoadMeter::with_window(Duration::from_millis(80));
    assert_eq!(meter.sample(), None);
    std::thread::sleep(Duration::from_millis(120));
    let usage = meter
        .sample()
        .expect("GetSystemTimes should yield a CPU share after window elapses");
    assert!(
        (0.0..=1.0).contains(&usage),
        "CPU usage must be in 0.0..=1.0, got {usage}"
    );
}

#[cfg(not(windows))]
#[test]
fn non_windows_calls_return_none() {
    assert_eq!(available_memory(), None);
    let mut meter = LoadMeter::with_window(Duration::ZERO);
    assert_eq!(meter.sample(), None);
}

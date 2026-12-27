//! The helper process of the `retry_alone_*` tests.

use super::*;

/// The name of the helper `name` of this file, for `--exact`. The helpers are
/// in the support file, so every program that starts one also has it.
pub fn helper_name(name: &str) -> String {
    let (_, module) = module_path!().split_once("::").unwrap();
    format!("{module}::{name}")
}

/// Not a test by itself: the body of `test_cmd`. Call N writes its variables to
/// `N.json` and follows `N.txt`: `write <file>`, `commit <message>`,
/// `cover <task>` and `exit <code>` are done, every other line is printed.
#[test]
#[ignore = "a helper that other tests start"]
fn helper_process() {
    use std::io::Write;

    let plans = Path::new(PLANS);
    if !plans.is_dir() {
        return;
    }
    let call = calls_in(plans) + 1;
    let mut seen = json!({});
    for name in SAME_VARS
        .into_iter()
        .chain(["PHASE_RERUN_STEPS", "PHASE_RETRY_ALONE"])
    {
        seen[name] = json!(std::env::var(name).ok());
    }
    if let Some(list) = std::env::var_os("PHASE_CHANGED_FILES_PATH") {
        seen["list"] = json!(fs::read_to_string(list).unwrap());
    }
    fs::write(plans.join(format!("{call}.json")), seen.to_string()).unwrap();

    let plan = fs::read_to_string(plans.join(format!("{call}.txt"))).unwrap();
    println!();
    for line in plan.lines() {
        match line.split_once(' ') {
            Some(("write", file)) => fs::write(file, "written by test_cmd\n").unwrap(),
            Some(("commit", message)) => git(
                Path::new("."),
                &["commit", "-q", "--allow-empty", "-m", message],
            ),
            Some(("cover", task)) => {
                let report = std::env::var_os("PHASE_COVERED_CHECKS_PATH").unwrap();
                fs::write(report, format!("{task}\n")).unwrap();
            }
            Some(("exit", code)) => {
                std::io::stdout().flush().unwrap();
                std::process::exit(code.parse().unwrap());
            }
            _ => println!("{line}"),
        }
    }
}

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const DETOURS_SOURCES: &[&str] = &[
    "detours.cpp",
    "modules.cpp",
    "disasm.cpp",
    "image.cpp",
    "creatwth.cpp",
    "disolx86.cpp",
    "disolx64.cpp",
    "disolia64.cpp",
    "disolarm.cpp",
    "disolarm64.cpp",
];

fn main() -> ExitCode {
    println!("cargo:rustc-check-cfg=cfg(has_trace_bins)");
    println!("cargo:rustc-check-cfg=cfg(has_trace32)");

    println!("cargo:rerun-if-changed=tracer");
    println!("cargo:rerun-if-changed=tracer/windows");
    println!("cargo:rerun-if-changed=tracer/windows/hook.cpp");
    println!("cargo:rerun-if-changed=tracer/windows/launch.cpp");
    println!("cargo:rerun-if-changed=tracer/windows/detours");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return ExitCode::SUCCESS;
    }

    match build_windows_tracer() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn build_windows_tracer() -> Result<(), String> {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .map_err(|err| format!("CARGO_MANIFEST_DIR is not set: {err}"))?;
    let out_dir = env::var("OUT_DIR")
        .map(PathBuf::from)
        .map_err(|err| format!("OUT_DIR is not set: {err}"))?;

    let tracer_dir = manifest_dir.join("tracer").join("windows");
    let detours_dir = tracer_dir.join("detours");
    let hook_cpp = tracer_dir.join("hook.cpp");
    let launch_cpp = tracer_dir.join("launch.cpp");

    let def_path = out_dir.join("phase_trace.def");
    fs::write(&def_path, "EXPORTS\n    DetourFinishHelperProcess @1\n")
        .map_err(|err| format!("failed to write {}: {err}", def_path.display()))?;

    // 64-bit DLL and launcher EXE (required on Windows MSVC).
    let x64_target = "x86_64-pc-windows-msvc";
    let cl64 = cc::windows_registry::find_tool(x64_target, "cl.exe")
        .ok_or_else(|| "could not find x64 MSVC cl.exe".to_string())?;
    let link64 = cc::windows_registry::find_tool(x64_target, "link.exe")
        .ok_or_else(|| "could not find x64 MSVC link.exe".to_string())?;

    let obj64_dir = out_dir.join("obj64");
    fs::create_dir_all(&obj64_dir)
        .map_err(|err| format!("failed to create {}: {err}", obj64_dir.display()))?;

    let detours_objs64 = compile_detours(&cl64, &detours_dir, &obj64_dir)?;
    let hook_obj64 = compile_one(&cl64, &detours_dir, &hook_cpp, &obj64_dir)?;
    let launch_obj64 = compile_one(&cl64, &detours_dir, &launch_cpp, &obj64_dir)?;

    let mut dll64_objs = detours_objs64.clone();
    dll64_objs.push(hook_obj64);
    let dll64_out = out_dir.join("phase_trace64.dll");
    link_dll(&link64, &dll64_objs, &def_path, &dll64_out)?;

    let mut launch_objs = detours_objs64;
    launch_objs.push(launch_obj64);
    let launch_out = out_dir.join("phase_trace_launch.exe");
    link_exe(&link64, &launch_objs, &launch_out)?;

    println!("cargo:rustc-cfg=has_trace_bins");

    // 32-bit DLL for 32-bit child processes (optional if x86 MSVC toolchain is missing).
    match build_trace32(&detours_dir, &hook_cpp, &def_path, &out_dir) {
        Ok(()) => {
            println!("cargo:rustc-cfg=has_trace32");
        }
        Err(reason) => {
            println!(
                "cargo:warning=x86 MSVC toolchain unavailable ({reason}); building only 64-bit tracer DLL"
            );
        }
    }

    Ok(())
}

fn build_trace32(
    detours_dir: &Path,
    hook_cpp: &Path,
    def_path: &Path,
    out_dir: &Path,
) -> Result<(), String> {
    let x86_target = "i686-pc-windows-msvc";
    let cl32 = cc::windows_registry::find_tool(x86_target, "cl.exe")
        .ok_or_else(|| "cl.exe for i686-pc-windows-msvc not found".to_string())?;
    let link32 = cc::windows_registry::find_tool(x86_target, "link.exe")
        .ok_or_else(|| "link.exe for i686-pc-windows-msvc not found".to_string())?;

    let obj32_dir = out_dir.join("obj32");
    fs::create_dir_all(&obj32_dir)
        .map_err(|err| format!("failed to create {}: {err}", obj32_dir.display()))?;

    let mut objs = compile_detours(&cl32, detours_dir, &obj32_dir)?;
    objs.push(compile_one(&cl32, detours_dir, hook_cpp, &obj32_dir)?);

    let dll32_out = out_dir.join("phase_trace32.dll");
    link_dll(&link32, &objs, def_path, &dll32_out)?;
    Ok(())
}

fn compile_detours(
    cl: &cc::Tool,
    detours_dir: &Path,
    obj_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let mut sources = Vec::with_capacity(DETOURS_SOURCES.len());
    let mut objs = Vec::with_capacity(DETOURS_SOURCES.len());
    for file in DETOURS_SOURCES {
        let src = detours_dir.join(file);
        let stem = Path::new(file)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| format!("invalid source filename: {file}"))?;
        sources.push(src);
        objs.push(obj_dir.join(format!("{stem}.obj")));
    }
    compile_batch(cl, detours_dir, &sources, obj_dir)?;
    Ok(objs)
}

fn compile_one(
    cl: &cc::Tool,
    detours_dir: &Path,
    src: &Path,
    obj_dir: &Path,
) -> Result<PathBuf, String> {
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid source filename: {}", src.display()))?;
    compile_batch(cl, detours_dir, &[src.to_path_buf()], obj_dir)?;
    Ok(obj_dir.join(format!("{stem}.obj")))
}

fn compile_batch(
    cl: &cc::Tool,
    detours_dir: &Path,
    sources: &[PathBuf],
    obj_dir: &Path,
) -> Result<(), String> {
    let mut cmd = cl.to_command();
    let mut fo = obj_dir.as_os_str().to_os_string();
    fo.push("\\");
    cmd.args([
        "/nologo",
        "/c",
        "/O2",
        "/MT",
        "/Gy",
        "/EHsc",
        "/W3",
        "/DWIN32_LEAN_AND_MEAN",
        "/D_WIN32_WINNT=0x0601",
    ]);
    cmd.arg(format!("/I{}", detours_dir.display()));
    cmd.arg(format!("/Fo{}", Path::new(&fo).display()));
    for src in sources {
        cmd.arg(src);
    }

    let output = cmd
        .output()
        .map_err(|err| format!("failed to run cl.exe: {err}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "cl.exe failed ({}):\n{stdout}{stderr}",
            output.status
        ));
    }
    Ok(())
}

fn link_dll(
    link: &cc::Tool,
    objs: &[PathBuf],
    def_path: &Path,
    out_path: &Path,
) -> Result<(), String> {
    let mut cmd = link.to_command();
    cmd.args(["/nologo", "/DLL", "/OPT:REF", "/OPT:ICF"]);
    cmd.arg(format!("/DEF:{}", def_path.display()));
    cmd.arg(format!("/OUT:{}", out_path.display()));
    for obj in objs {
        cmd.arg(obj);
    }
    cmd.arg("kernel32.lib");

    let output = cmd
        .output()
        .map_err(|err| format!("failed to run link.exe: {err}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "link.exe (DLL {}) failed ({}):\n{stdout}{stderr}",
            out_path.display(),
            output.status
        ));
    }
    Ok(())
}

fn link_exe(link: &cc::Tool, objs: &[PathBuf], out_path: &Path) -> Result<(), String> {
    let mut cmd = link.to_command();
    cmd.args(["/nologo", "/SUBSYSTEM:CONSOLE", "/OPT:REF", "/OPT:ICF"]);
    cmd.arg(format!("/OUT:{}", out_path.display()));
    for obj in objs {
        cmd.arg(obj);
    }
    cmd.arg("kernel32.lib");

    let output = cmd
        .output()
        .map_err(|err| format!("failed to run link.exe: {err}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "link.exe (EXE {}) failed ({}):\n{stdout}{stderr}",
            out_path.display(),
            output.status
        ));
    }
    Ok(())
}

#include <windows.h>
#include <detours.h>

#include <cstdio>
#include <string>
#include <vector>

namespace {

bool parse_next_token(const wchar_t*& p, std::wstring& out) {
    while (*p == L' ' || *p == L'\t') {
        ++p;
    }
    if (*p == L'\0') {
        return false;
    }
    out.clear();
    bool in_quotes = false;
    while (*p != L'\0') {
        if (*p == L'"') {
            in_quotes = !in_quotes;
            ++p;
            continue;
        }
        if (!in_quotes && (*p == L' ' || *p == L'\t')) {
            break;
        }
        out.push_back(*p);
        ++p;
    }
    return true;
}

std::string wide_to_ansi_path(const std::wstring& wide) {
    if (wide.empty()) {
        return std::string();
    }

    auto try_acp = [](const std::wstring& input, bool& used_default) -> std::string {
        BOOL defaulted = FALSE;
        int needed = WideCharToMultiByte(
            CP_ACP,
            WC_NO_BEST_FIT_CHARS,
            input.c_str(),
            static_cast<int>(input.size()),
            nullptr,
            0,
            nullptr,
            &defaulted);
        if (needed <= 0) {
            used_default = true;
            return std::string();
        }
        std::string out(static_cast<size_t>(needed), '\0');
        defaulted = FALSE;
        WideCharToMultiByte(
            CP_ACP,
            WC_NO_BEST_FIT_CHARS,
            input.c_str(),
            static_cast<int>(input.size()),
            &out[0],
            needed,
            nullptr,
            &defaulted);
        used_default = (defaulted != FALSE);
        return out;
    };

    bool used_default = false;
    std::string direct = try_acp(wide, used_default);
    if (!direct.empty() && !used_default) {
        return direct;
    }

    // Shorten only the parent directory so the filename keeps its "64." / "32."
    // suffix for Detours cross-bitness helper injection.
    size_t slash = wide.find_last_of(L"\\/");
    if (slash != std::wstring::npos && slash > 0) {
        std::wstring dir = wide.substr(0, slash);
        std::wstring file = wide.substr(slash);
        DWORD short_len = GetShortPathNameW(dir.c_str(), nullptr, 0);
        if (short_len > 0) {
            std::vector<wchar_t> short_buf(short_len);
            DWORD written = GetShortPathNameW(dir.c_str(), short_buf.data(), short_len);
            if (written > 0 && written < short_len) {
                std::wstring combined(short_buf.data(), written);
                combined.append(file);
                bool combined_default = false;
                std::string ansi = try_acp(combined, combined_default);
                if (!ansi.empty() && !combined_default) {
                    return ansi;
                }
            }
        }
    }

    int needed = WideCharToMultiByte(
        CP_ACP,
        0,
        wide.c_str(),
        static_cast<int>(wide.size()),
        nullptr,
        0,
        nullptr,
        nullptr);
    if (needed <= 0) {
        return std::string();
    }
    std::string out(static_cast<size_t>(needed), '\0');
    WideCharToMultiByte(
        CP_ACP,
        0,
        wide.c_str(),
        static_cast<int>(wide.size()),
        &out[0],
        needed,
        nullptr,
        nullptr);
    return out;
}

void append_launch_log(const std::wstring& log_dir, const std::string& line) {
    std::wstring path = log_dir;
    if (!path.empty() && path.back() != L'\\' && path.back() != L'/') {
        path.push_back(L'\\');
    }
    path.append(L"launch.log");

    HANDLE file = CreateFileW(
        path.c_str(),
        FILE_APPEND_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        return;
    }
    DWORD written = 0;
    WriteFile(file, line.data(), static_cast<DWORD>(line.size()), &written, nullptr);
    CloseHandle(file);
}

int wait_and_close(PROCESS_INFORMATION& pi) {
    WaitForSingleObject(pi.hProcess, INFINITE);
    DWORD exit_code = 1;
    GetExitCodeProcess(pi.hProcess, &exit_code);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return static_cast<int>(exit_code);
}

}  // namespace

int wmain() {
    const wchar_t* p = GetCommandLineW();
    std::wstring self_exe;
    std::wstring dll64;
    std::wstring dll32;
    std::wstring log_dir;

    if (!parse_next_token(p, self_exe) || !parse_next_token(p, dll64) ||
        !parse_next_token(p, dll32) || !parse_next_token(p, log_dir)) {
        fprintf(
            stderr,
            "usage: phase_trace_launch.exe <dll64> <dll32> <log dir> <command line>\n");
        return 2;
    }

    while (*p == L' ' || *p == L'\t') {
        ++p;
    }
    if (*p == L'\0') {
        fprintf(
            stderr,
            "usage: phase_trace_launch.exe <dll64> <dll32> <log dir> <command line>\n");
        return 2;
    }
    std::wstring command_line(p);

    CreateDirectoryW(log_dir.c_str(), nullptr);
    SetEnvironmentVariableW(L"PHASE_TRACE_DIR", log_dir.c_str());
    SetEnvironmentVariableW(L"PHASE_TRACE_DLL64", dll64.c_str());
    if (!dll32.empty() && dll32 != L"-") {
        SetEnvironmentVariableW(L"PHASE_TRACE_DLL32", dll32.c_str());
    }

    std::string dll64_ansi = wide_to_ansi_path(dll64);
    LPCSTR dlls[1] = {dll64_ansi.c_str()};

    STARTUPINFOW si = {};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi = {};

    std::vector<wchar_t> cmd_buf(command_line.begin(), command_line.end());
    cmd_buf.push_back(L'\0');

    BOOL ok = FALSE;
    if (!dll64_ansi.empty()) {
        ok = DetourCreateProcessWithDllsW(
            nullptr,
            cmd_buf.data(),
            nullptr,
            nullptr,
            TRUE,
            0,
            nullptr,
            nullptr,
            &si,
            &pi,
            1,
            dlls,
            nullptr);
    } else {
        SetLastError(ERROR_INVALID_PARAMETER);
    }

    if (ok) {
        char buf[64];
        sprintf_s(buf, "C %lu\n", static_cast<unsigned long>(pi.dwProcessId));
        append_launch_log(log_dir, buf);
        return wait_and_close(pi);
    }

    DWORD inject_err = GetLastError();
    char reason[128];
    sprintf_s(
        reason,
        "U DetourCreateProcessWithDllsW failed (error %lu)\n",
        static_cast<unsigned long>(inject_err));
    append_launch_log(log_dir, reason);

    // Fallback: still run the command untraced so the caller gets its output and exit code.
    std::vector<wchar_t> fallback_buf(command_line.begin(), command_line.end());
    fallback_buf.push_back(L'\0');
    ZeroMemory(&pi, sizeof(pi));
    if (!CreateProcessW(
            nullptr,
            fallback_buf.data(),
            nullptr,
            nullptr,
            TRUE,
            0,
            nullptr,
            nullptr,
            &si,
            &pi)) {
        DWORD run_err = GetLastError();
        fprintf(
            stderr,
            "phase_trace_launch: CreateProcessW failed (error %lu)\n",
            static_cast<unsigned long>(run_err));
        return 1;
    }
    return wait_and_close(pi);
}

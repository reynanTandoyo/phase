#include <windows.h>
#include <detours.h>

#include <cstdio>
#include <set>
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

constexpr DWORD kJobDrainTimeoutMs = 500;

int wait_and_close(PROCESS_INFORMATION& pi) {
    WaitForSingleObject(pi.hProcess, INFINITE);
    DWORD exit_code = 1;
    GetExitCodeProcess(pi.hProcess, &exit_code);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return static_cast<int>(exit_code);
}

void drain_job_pids(HANDLE iocp, const std::wstring& log_dir) {
    if (iocp == nullptr) {
        return;
    }

    std::set<DWORD> job_pids;
    bool active_zero = false;
    ULONGLONG deadline = GetTickCount64() + kJobDrainTimeoutMs;

    for (;;) {
        DWORD timeout = 0;
        if (!active_zero) {
            ULONGLONG now = GetTickCount64();
            timeout = (now < deadline) ? static_cast<DWORD>(deadline - now) : 0;
        }

        DWORD msg_id = 0;
        ULONG_PTR completion_key = 0;
        LPOVERLAPPED overlapped = nullptr;
        BOOL dequeued = GetQueuedCompletionStatus(
            iocp,
            &msg_id,
            &completion_key,
            &overlapped,
            timeout);
        if (!dequeued) {
            break;
        }

        if (msg_id == JOB_OBJECT_MSG_NEW_PROCESS) {
            DWORD pid = static_cast<DWORD>(reinterpret_cast<ULONG_PTR>(overlapped));
            if (pid != 0) {
                job_pids.insert(pid);
            }
        } else if (msg_id == JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO) {
            active_zero = true;
        }
    }

    if (!job_pids.empty()) {
        std::string lines;
        lines.reserve(job_pids.size() * 16);
        for (DWORD pid : job_pids) {
            char buf[64];
            int len = sprintf_s(buf, "J %lu\n", static_cast<unsigned long>(pid));
            if (len > 0) {
                lines.append(buf, static_cast<size_t>(len));
            }
        }
        append_launch_log(log_dir, lines);
    }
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

    HANDLE job = CreateJobObjectW(nullptr, nullptr);
    HANDLE iocp = nullptr;
    DWORD job_err = 0;
    if (job == nullptr) {
        job_err = GetLastError();
    } else {
        iocp = CreateIoCompletionPort(INVALID_HANDLE_VALUE, nullptr, 0, 1);
        if (iocp == nullptr) {
            job_err = GetLastError();
            CloseHandle(job);
            job = nullptr;
        } else {
            JOBOBJECT_ASSOCIATE_COMPLETION_PORT assoc = {};
            assoc.CompletionKey = job;
            assoc.CompletionPort = iocp;
            if (!SetInformationJobObject(
                    job,
                    JobObjectAssociateCompletionPortInformation,
                    &assoc,
                    sizeof(assoc))) {
                job_err = GetLastError();
                CloseHandle(iocp);
                CloseHandle(job);
                iocp = nullptr;
                job = nullptr;
            }
        }
    }

    BOOL ok = FALSE;
    if (!dll64_ansi.empty()) {
        ok = DetourCreateProcessWithDllsW(
            nullptr,
            cmd_buf.data(),
            nullptr,
            nullptr,
            TRUE,
            CREATE_SUSPENDED,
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
        bool job_active = false;
        if (job != nullptr) {
            if (AssignProcessToJobObject(job, pi.hProcess)) {
                job_active = true;
            } else {
                job_err = GetLastError();
            }
        }
        if (!job_active) {
            char reason[128];
            sprintf_s(
                reason,
                "U job object unavailable (error %lu)\n",
                static_cast<unsigned long>(job_err));
            append_launch_log(log_dir, reason);
        }

        char buf[64];
        sprintf_s(buf, "C %lu\n", static_cast<unsigned long>(pi.dwProcessId));
        append_launch_log(log_dir, buf);

        ResumeThread(pi.hThread);
        int exit_code = wait_and_close(pi);
        if (job_active) {
            drain_job_pids(iocp, log_dir);
        }
        if (iocp != nullptr) {
            CloseHandle(iocp);
        }
        if (job != nullptr) {
            CloseHandle(job);
        }
        return exit_code;
    }

    DWORD inject_err = GetLastError();
    if (iocp != nullptr) {
        CloseHandle(iocp);
    }
    if (job != nullptr) {
        CloseHandle(job);
    }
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

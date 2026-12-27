#include <windows.h>
#include <detours.h>

#include <cstdio>
#include <cstring>
#include <map>
#include <string>
#include <vector>

namespace {

// The settings of the tracer DLL, laid out as in hook.cpp.
// {E2D25976-E522-4BEF-9000-8D3D47C44802}
constexpr GUID kPhaseTracePayloadGuid = {
    0xe2d25976,
    0xe522,
    0x4bef,
    {0x90, 0x00, 0x8d, 0x3d, 0x47, 0xc4, 0x48, 0x02},
};

struct PhaseTracePayloadHeader {
    // A handle that the traced process has of the launcher's event.
    DWORD lost_log_event;
    DWORD log_dir_chars;
    DWORD dll64_chars;
    DWORD dll32_chars;
};

std::vector<BYTE> encode_trace_payload(
    HANDLE lost_log_event,
    const std::wstring& log_dir,
    const std::wstring& dll64,
    const std::wstring& dll32) {
    PhaseTracePayloadHeader hdr = {};
    hdr.lost_log_event = static_cast<DWORD>(reinterpret_cast<ULONG_PTR>(lost_log_event));
    hdr.log_dir_chars = static_cast<DWORD>(log_dir.size());
    hdr.dll64_chars = static_cast<DWORD>(dll64.size());
    hdr.dll32_chars = static_cast<DWORD>(dll32.size());

    size_t total_bytes = sizeof(hdr) +
        (log_dir.size() + dll64.size() + dll32.size()) * sizeof(wchar_t);
    std::vector<BYTE> buf(total_bytes);
    BYTE* dst = buf.data();
    std::memcpy(dst, &hdr, sizeof(hdr));
    dst += sizeof(hdr);
    if (!log_dir.empty()) {
        size_t n = log_dir.size() * sizeof(wchar_t);
        std::memcpy(dst, log_dir.data(), n);
        dst += n;
    }
    if (!dll64.empty()) {
        size_t n = dll64.size() * sizeof(wchar_t);
        std::memcpy(dst, dll64.data(), n);
        dst += n;
    }
    if (!dll32.empty()) {
        size_t n = dll32.size() * sizeof(wchar_t);
        std::memcpy(dst, dll32.data(), n);
    }
    return buf;
}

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

// The launcher ends with this code ("PHTR") instead of that of the command when
// launch.log misses a line, for example because the disk is full. phase knows
// it (TRACE_LOST_EXIT_CODE in trace_windows.rs).
constexpr int kTraceLostExitCode = 0x50485452;

bool g_launch_log_incomplete = false;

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
        g_launch_log_incomplete = true;
        return;
    }
    DWORD written = 0;
    if (!WriteFile(file, line.data(), static_cast<DWORD>(line.size()), &written, nullptr) ||
        written != line.size()) {
        g_launch_log_incomplete = true;
    }
    CloseHandle(file);
}

// The exit code of the launcher for a command that ended with `exit_code`.
int launcher_exit_code(int exit_code) {
    if (!g_launch_log_incomplete) {
        return exit_code;
    }
    fprintf(
        stderr,
        "phase_trace_launch: cannot write launch.log (the command ended with exit code %d)\n",
        exit_code);
    return kTraceLostExitCode;
}

constexpr DWORD kJobDrainTimeoutMs = 500;
constexpr DWORD kJobPollIntervalMs = 20;

// A process seen entering the job, with what could be read about it.
struct JobProcess {
    DWORD pid = 0;
    // 0 when it could not be read.
    ULONGLONG created = 0;
    std::wstring image;
    // Open until the process has ended, because Windows forgets the exit code
    // with the last handle.
    HANDLE process = nullptr;
    // STILL_ACTIVE while the process runs or when the code could not be read.
    DWORD exit_code = STILL_ACTIVE;
};

struct JobTracker {
    HANDLE job = nullptr;
    // In the order they entered the job. Several can have the same ID: Windows
    // gives it away again soon after its process ended.
    std::vector<JobProcess> processes;
    // Process ID -> the index of the last process that had it.
    std::map<DWORD, size_t> last;
    bool active_zero = false;
};

// The creation time of a process, 0 when Windows does not tell it.
ULONGLONG query_creation_time(HANDLE process) {
    FILETIME created = {};
    FILETIME exited = {};
    FILETIME kernel = {};
    FILETIME user = {};
    if (!GetProcessTimes(process, &created, &exited, &kernel, &user)) {
        return 0;
    }
    ULARGE_INTEGER time = {};
    time.LowPart = created.dwLowDateTime;
    time.HighPart = created.dwHighDateTime;
    return time.QuadPart;
}

// How the log names a process, as in the hook: `<pid>@<creation time>`, or the
// ID alone without a time.
std::string process_key(DWORD pid, ULONGLONG created) {
    std::string key = std::to_string(pid);
    if (created != 0) {
        key += '@';
        key += std::to_string(created);
    }
    return key;
}

std::wstring query_image_path(HANDLE process) {
    std::vector<wchar_t> buf(32768);
    DWORD size = static_cast<DWORD>(buf.size());
    std::wstring image;
    if (QueryFullProcessImageNameW(process, 0, buf.data(), &size) && size > 0 &&
        size < buf.size()) {
        image.assign(buf.data(), size);
    }
    return image;
}

// Opens the process of `job` with this ID and reads what Windows tells about it.
// A process that is not in the job got the ID after the one that entered it had
// ended.
JobProcess query_job_process(DWORD pid, HANDLE job) {
    JobProcess found;
    found.pid = pid;
    HANDLE process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (process == nullptr) {
        return found;
    }
    BOOL in_job = FALSE;
    if (IsProcessInJob(process, job, &in_job) && in_job) {
        found.created = query_creation_time(process);
        found.image = query_image_path(process);
        found.process = process;
    } else {
        CloseHandle(process);
    }
    return found;
}

void close_job_process(JobProcess& process) {
    if (process.process != nullptr) {
        CloseHandle(process.process);
        process.process = nullptr;
    }
}

// Reads the exit code once the process has ended and then closes its handle, so
// that Windows can give its ID away again.
void read_exit_code(JobProcess& process) {
    DWORD exit_code = STILL_ACTIVE;
    if (process.process != nullptr && GetExitCodeProcess(process.process, &exit_code) &&
        exit_code != STILL_ACTIVE) {
        process.exit_code = exit_code;
        close_job_process(process);
    }
}

std::string wide_to_utf8(const std::wstring& wide) {
    if (wide.empty()) {
        return std::string();
    }
    int needed = WideCharToMultiByte(
        CP_UTF8,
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
        CP_UTF8,
        0,
        wide.c_str(),
        static_cast<int>(wide.size()),
        &out[0],
        needed,
        nullptr,
        nullptr);
    return out;
}

// Handles one completion packet. A new process is opened right away: a short
// lived process (the conhost.exe of a console child) is gone a moment later.
void handle_job_message(JobTracker& tracker, DWORD msg_id, LPOVERLAPPED overlapped) {
    DWORD pid = static_cast<DWORD>(reinterpret_cast<ULONG_PTR>(overlapped));
    if (msg_id == JOB_OBJECT_MSG_NEW_PROCESS) {
        if (pid != 0) {
            JobProcess process = query_job_process(pid, tracker.job);
            auto last = tracker.last.find(pid);
            if (last != tracker.last.end() && process.created != 0) {
                // Windows reports each process once. The same time again means
                // that the earlier process had ended before it was opened, and
                // that this one was read in its place.
                JobProcess& earlier = tracker.processes[last->second];
                if (earlier.created == process.created) {
                    close_job_process(earlier);
                    earlier = JobProcess();
                    earlier.pid = pid;
                }
            }
            tracker.last[pid] = tracker.processes.size();
            tracker.processes.push_back(process);
        }
    } else if (
        msg_id == JOB_OBJECT_MSG_EXIT_PROCESS || msg_id == JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS) {
        auto last = tracker.last.find(pid);
        if (last != tracker.last.end()) {
            read_exit_code(tracker.processes[last->second]);
        }
    } else if (msg_id == JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO) {
        tracker.active_zero = true;
    }
}

// Waits for the launched process while it records the job's new processes.
int wait_and_close(
    PROCESS_INFORMATION& pi,
    HANDLE iocp = nullptr,
    JobTracker* tracker = nullptr) {
    if (iocp == nullptr || tracker == nullptr) {
        WaitForSingleObject(pi.hProcess, INFINITE);
    } else {
        while (WaitForSingleObject(pi.hProcess, 0) == WAIT_TIMEOUT) {
            DWORD msg_id = 0;
            ULONG_PTR completion_key = 0;
            LPOVERLAPPED overlapped = nullptr;
            if (GetQueuedCompletionStatus(
                    iocp,
                    &msg_id,
                    &completion_key,
                    &overlapped,
                    kJobPollIntervalMs)) {
                handle_job_message(*tracker, msg_id, overlapped);
            }
        }
    }
    DWORD exit_code = 1;
    GetExitCodeProcess(pi.hProcess, &exit_code);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return static_cast<int>(exit_code);
}

// Reads the last messages of the job and writes a line for each process that
// entered it: `J <process> [exit:<code>] <image path>`. There is no exit code
// when the process still runs or when it was gone before it could be opened.
void drain_job_pids(HANDLE iocp, const std::wstring& log_dir, JobTracker& tracker) {
    if (iocp == nullptr) {
        return;
    }

    ULONGLONG deadline = GetTickCount64() + kJobDrainTimeoutMs;

    for (;;) {
        DWORD timeout = 0;
        if (!tracker.active_zero) {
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
        handle_job_message(tracker, msg_id, overlapped);
    }

    if (!tracker.processes.empty()) {
        std::string lines;
        for (JobProcess& process : tracker.processes) {
            read_exit_code(process);
            close_job_process(process);
            lines.append("J " + process_key(process.pid, process.created));
            if (process.exit_code != STILL_ACTIVE) {
                lines.append(" exit:" + std::to_string(process.exit_code));
            }
            std::string image = wide_to_utf8(process.image);
            if (!image.empty()) {
                lines.push_back(' ');
                lines.append(image);
            }
            lines.push_back('\n');
        }
        append_launch_log(log_dir, lines);
    }
}

// Reads a whole UTF-8 file (an optional BOM is skipped) into `out`.
bool read_utf8_file(const std::wstring& path, std::wstring& out) {
    HANDLE file = CreateFileW(
        path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        return false;
    }
    std::string bytes;
    char buf[4096];
    DWORD read = 0;
    bool ok = true;
    for (;;) {
        if (!ReadFile(file, buf, sizeof(buf), &read, nullptr)) {
            ok = false;
            break;
        }
        if (read == 0) {
            break;
        }
        bytes.append(buf, read);
    }
    CloseHandle(file);
    if (!ok) {
        return false;
    }
    size_t start = 0;
    if (bytes.size() >= 3 && static_cast<unsigned char>(bytes[0]) == 0xEF &&
        static_cast<unsigned char>(bytes[1]) == 0xBB && static_cast<unsigned char>(bytes[2]) == 0xBF) {
        start = 3;
    }
    if (bytes.size() == start) {
        out.clear();
        return true;
    }
    int len = static_cast<int>(bytes.size() - start);
    int needed = MultiByteToWideChar(CP_UTF8, 0, bytes.data() + start, len, nullptr, 0);
    if (needed <= 0) {
        return false;
    }
    out.assign(static_cast<size_t>(needed), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, bytes.data() + start, len, &out[0], needed);
    return true;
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

    // '--command-file <path>': the command is read from a UTF-8 file and run
    // as 'cmd.exe /d /s /c "<command>"', so cmd parses it exactly once, as an
    // untraced run does. Passing it on this command line instead would put it
    // through the cmd that starts the launcher as well, which reads its
    // quotes, pipes and redirections a second time.
    {
        const wchar_t* q = p;
        std::wstring flag;
        std::wstring command_file;
        if (parse_next_token(q, flag) && flag == L"--command-file" &&
            parse_next_token(q, command_file)) {
            std::wstring command;
            if (!read_utf8_file(command_file, command)) {
                fprintf(stderr, "phase_trace_launch: cannot read the command file\n");
                return 2;
            }
            command_line = L"cmd.exe /d /s /c \"" + command + L"\"";
        }
    }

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

        // A process sets this event when its log misses something. That needs
        // neither the disk nor any right, because each process gets a handle.
        HANDLE lost_log_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        HANDLE child_event = nullptr;
        DWORD settings_err = NO_ERROR;
        bool ready = lost_log_event != nullptr &&
            DuplicateHandle(
                GetCurrentProcess(),
                lost_log_event,
                pi.hProcess,
                &child_event,
                EVENT_MODIFY_STATE,
                FALSE,
                0);
        if (!ready) {
            settings_err = GetLastError();
        }
        std::wstring payload_dll32 = (dll32 == L"-") ? std::wstring() : dll32;
        std::vector<BYTE> payload = encode_trace_payload(child_event, log_dir, dll64, payload_dll32);
        if (!DetourCopyPayloadToProcess(
                pi.hProcess,
                kPhaseTracePayloadGuid,
                payload.data(),
                static_cast<DWORD>(payload.size()))) {
            settings_err = GetLastError();
            ready = false;
        }

        // As in the hook: `C <process> [ready] <image path>`, and a reason with
        // the same program when it lacks something.
        std::string image = wide_to_utf8(query_image_path(pi.hProcess));
        std::string lines = "C " + process_key(pi.dwProcessId, query_creation_time(pi.hProcess));
        if (ready) {
            lines += " ready";
        }
        if (!image.empty()) {
            lines += ' ' + image;
        }
        lines += '\n';
        if (!ready) {
            lines += "U child " + std::to_string(pi.dwProcessId) +
                (image.empty() ? "" : " (" + image + ')') +
                " could not get the tracer settings (error " + std::to_string(settings_err) + ")\n";
        }
        append_launch_log(log_dir, lines);

        ResumeThread(pi.hThread);
        JobTracker tracker;
        tracker.job = job;
        int exit_code = job_active ? wait_and_close(pi, iocp, &tracker) : wait_and_close(pi);
        if (job_active) {
            drain_job_pids(iocp, log_dir, tracker);
        }
        if (lost_log_event != nullptr) {
            if (WaitForSingleObject(lost_log_event, 0) == WAIT_OBJECT_0) {
                append_launch_log(log_dir, "U a traced process could not write its log\n");
            }
            CloseHandle(lost_log_event);
        }
        if (iocp != nullptr) {
            CloseHandle(iocp);
        }
        if (job != nullptr) {
            CloseHandle(job);
        }
        return launcher_exit_code(exit_code);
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
    return launcher_exit_code(wait_and_close(pi));
}

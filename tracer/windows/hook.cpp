#include <windows.h>
#include <winternl.h>
#include <detours.h>

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <cwctype>
#include <new>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

namespace {

constexpr NTSTATUS kStatusObjectNameNotFound = static_cast<NTSTATUS>(0xC0000034L);
constexpr NTSTATUS kStatusObjectPathNotFound = static_cast<NTSTATUS>(0xC000003AL);
constexpr NTSTATUS kStatusNoSuchFile = static_cast<NTSTATUS>(0xC000000FL);
constexpr NTSTATUS kStatusNoMoreFiles = static_cast<NTSTATUS>(0x80000006L);
// The buffer was too small for the whole entry, but the caller has its start.
constexpr NTSTATUS kStatusBufferOverflow = static_cast<NTSTATUS>(0x80000005L);

// NtQueryDirectoryFileEx, QueryFlags: SL_RESTART_SCAN.
constexpr ULONG kRestartScan = 0x00000001UL;

constexpr ULONG kFileSupersede = 0;
constexpr ULONG kFileOpen = 1;
constexpr ULONG kFileCreate = 2;
constexpr ULONG kFileOpenIf = 3;
constexpr ULONG kFileOverwrite = 4;
constexpr ULONG kFileOverwriteIf = 5;
constexpr ULONG_PTR kFileCreatedInfo = 2;
constexpr ULONG kFileDeleteOnClose = 0x00001000UL;

constexpr ACCESS_MASK kWriteAccessMask =
    GENERIC_WRITE | GENERIC_ALL | FILE_WRITE_DATA | FILE_APPEND_DATA | DELETE;

typedef NTSTATUS(NTAPI* PFN_NtCreateFile)(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    PLARGE_INTEGER AllocationSize,
    ULONG FileAttributes,
    ULONG ShareAccess,
    ULONG CreateDisposition,
    ULONG CreateOptions,
    PVOID EaBuffer,
    ULONG EaLength);

typedef NTSTATUS(NTAPI* PFN_NtOpenFile)(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    ULONG ShareAccess,
    ULONG OpenOptions);

typedef NTSTATUS(NTAPI* PFN_NtQueryAttributesFile)(
    POBJECT_ATTRIBUTES ObjectAttributes,
    PVOID FileInformation);

typedef NTSTATUS(NTAPI* PFN_NtQueryFullAttributesFile)(
    POBJECT_ATTRIBUTES ObjectAttributes,
    PVOID FileInformation);

// Newer Windows (GetFileInformationByName, used by os.stat in Python 3.12+):
// queries a file by name without opening a handle.
typedef NTSTATUS(NTAPI* PFN_NtQueryInformationByName)(
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass);

typedef NTSTATUS(NTAPI* PFN_NtSetInformationFile)(
    HANDLE FileHandle,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass);

typedef NTSTATUS(NTAPI* PFN_NtQueryDirectoryFile)(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    BOOLEAN ReturnSingleEntry,
    PUNICODE_STRING FileName,
    BOOLEAN RestartScan);

typedef NTSTATUS(NTAPI* PFN_NtQueryDirectoryFileEx)(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    ULONG QueryFlags,
    PUNICODE_STRING FileName);

typedef BOOL(WINAPI* PFN_CreateProcessInternalW)(
    HANDLE hToken,
    LPCWSTR lpApplicationName,
    LPWSTR lpCommandLine,
    LPSECURITY_ATTRIBUTES lpProcessAttributes,
    LPSECURITY_ATTRIBUTES lpThreadAttributes,
    BOOL bInheritHandles,
    DWORD dwCreationFlags,
    LPVOID lpEnvironment,
    LPCWSTR lpCurrentDirectory,
    LPSTARTUPINFOW lpStartupInfo,
    LPPROCESS_INFORMATION lpProcessInformation,
    PHANDLE hNewToken);

typedef BOOL(WINAPI* PFN_SetEnvironmentVariableW)(LPCWSTR lpName, LPCWSTR lpValue);

typedef NTSTATUS(NTAPI* PFN_NtQueryInformationProcess)(
    HANDLE ProcessHandle,
    PROCESSINFOCLASS ProcessInformationClass,
    PVOID ProcessInformation,
    ULONG ProcessInformationLength,
    PULONG ReturnLength);

// {E2D25976-E522-4BEF-9000-8D3D47C44802}
// Each layout of the settings has a GUID of its own: a process can also hold
// those of another phase version, when a traced test runs phase itself.
constexpr GUID kPhaseTracePayloadGuid = {
    0xe2d25976,
    0xe522,
    0x4bef,
    {0x90, 0x00, 0x8d, 0x3d, 0x47, 0xc4, 0x48, 0x02},
};

struct PhaseTracePayloadHeader {
    // TraceSettings::lost_log_event. A handle has 32 bits in every process.
    DWORD lost_log_event;
    DWORD log_dir_chars;
    DWORD dll64_chars;
    DWORD dll32_chars;
};

struct TraceSettings {
    // An event of the launcher, set by a process whose log misses something.
    // The launcher then marks the run as untraceable. This must not depend on
    // the disk, which may be full, or on the rights of the process, which may
    // run in a sandbox that can open neither its log nor a named event: so the
    // one that starts a process puts an open handle into it.
    HANDLE lost_log_event = nullptr;
    std::wstring log_dir;
    std::wstring dll64;
    std::wstring dll32;
};

void report_lost_log(HANDLE lost_log_event) {
    if (lost_log_event != nullptr) {
        SetEvent(lost_log_event);
    }
}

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

bool decode_trace_payload(const void* data, DWORD size, TraceSettings& out) {
    if (data == nullptr || size < sizeof(PhaseTracePayloadHeader)) {
        return false;
    }
    PhaseTracePayloadHeader hdr = {};
    std::memcpy(&hdr, data, sizeof(hdr));
    size_t remaining = static_cast<size_t>(size) - sizeof(hdr);
    if (remaining % sizeof(wchar_t) != 0) {
        return false;
    }
    size_t max_chars = remaining / sizeof(wchar_t);
    size_t log_chars = hdr.log_dir_chars;
    size_t dll64_chars = hdr.dll64_chars;
    size_t dll32_chars = hdr.dll32_chars;
    if (log_chars > max_chars || dll64_chars > max_chars - log_chars ||
        dll32_chars != max_chars - log_chars - dll64_chars) {
        return false;
    }
    const auto* chars =
        reinterpret_cast<const wchar_t*>(static_cast<const BYTE*>(data) + sizeof(hdr));
    out.lost_log_event = reinterpret_cast<HANDLE>(static_cast<ULONG_PTR>(hdr.lost_log_event));
    out.log_dir.assign(chars, log_chars);
    chars += log_chars;
    out.dll64.assign(chars, dll64_chars);
    chars += dll64_chars;
    out.dll32.assign(chars, dll32_chars);
    return !out.log_dir.empty();
}

std::wstring read_env_var(const wchar_t* name) {
    wchar_t buf[4096];
    DWORD len = GetEnvironmentVariableW(
        name, buf, static_cast<DWORD>(sizeof(buf) / sizeof(buf[0])));
    if (len == 0 || len >= static_cast<DWORD>(sizeof(buf) / sizeof(buf[0]))) {
        return std::wstring();
    }
    return std::wstring(buf, len);
}

// Reads the settings that were put into this process, or those in its
// environment. A program of a traced test that runs the tracer itself has the
// settings of two launchers. It logs for the first one only, so the other one
// is told that this process is missing.
bool load_trace_settings(TraceSettings& out) {
    bool found = false;
    HMODULE module = nullptr;
    while ((module = DetourEnumerateModules(module)) != nullptr) {
        DWORD cb_data = 0;
        PVOID pv_data = DetourFindPayload(module, kPhaseTracePayloadGuid, &cb_data);
        TraceSettings settings;
        if (pv_data == nullptr || !decode_trace_payload(pv_data, cb_data, settings)) {
            continue;
        }
        if (!found) {
            found = true;
            out = std::move(settings);
        } else if (settings.log_dir != out.log_dir) {
            report_lost_log(settings.lost_log_event);
        }
    }
    if (found) {
        return true;
    }

    out.log_dir = read_env_var(L"PHASE_TRACE_DIR");
    if (out.log_dir.empty()) {
        return false;
    }
    out.dll64 = read_env_var(L"PHASE_TRACE_DLL64");
    out.dll32 = read_env_var(L"PHASE_TRACE_DLL32");
    if (out.dll32 == L"-") {
        out.dll32.clear();
    }
    return true;
}

struct TracerState {
    HANDLE log_file = INVALID_HANDLE_VALUE;
    CRITICAL_SECTION log_cs = {};
    bool cs_initialized = false;

    // See TraceSettings.
    HANDLE lost_log_event = nullptr;
    bool write_failed = false;

    // Lower-cased raw names already logged as unresolved (see record_unresolved_path).
    std::unordered_set<std::string> unresolved_names;

    std::unordered_set<std::string> seen_paths;
    // Open folder handle -> the name or pattern its entries were last asked for
    // with; empty for all of them (see handle_directory_query).
    std::unordered_map<ULONG_PTR, std::wstring> queried_folders;
    // The names this process looks for when it is where.exe; empty otherwise
    // (see read_where_names). Does not change once the hooks are attached.
    std::vector<std::wstring> where_names;

    std::vector<std::pair<std::wstring, std::wstring>> drive_map;
    bool drive_map_loaded = false;

    std::wstring log_dir;
    std::wstring dll64;
    std::wstring dll32;

    std::string self_dll_ansi;

    // Children that have the DLL and its settings, by a handle of their own and
    // the name of their `C` line, until their exit code is logged (see
    // log_ended_children_locked).
    std::vector<std::pair<HANDLE, std::string>> children;

    volatile LONG detaching = 0;
};

TracerState* g_state = nullptr;
DWORD g_tls_index = TLS_OUT_OF_INDEXES;
bool g_hooked = false;

PFN_NtCreateFile g_real_nt_create_file = nullptr;
PFN_NtOpenFile g_real_nt_open_file = nullptr;
PFN_NtQueryAttributesFile g_real_nt_query_attributes_file = nullptr;
PFN_NtQueryFullAttributesFile g_real_nt_query_full_attributes_file = nullptr;
PFN_NtQueryInformationByName g_real_nt_query_information_by_name = nullptr;
PFN_NtSetInformationFile g_real_nt_set_information_file = nullptr;
PFN_NtQueryDirectoryFile g_real_nt_query_directory_file = nullptr;
PFN_NtQueryDirectoryFileEx g_real_nt_query_directory_file_ex = nullptr;
PFN_CreateProcessInternalW g_real_create_process_internal_w = nullptr;
PFN_SetEnvironmentVariableW g_real_set_environment_variable_w = nullptr;

bool is_in_hook() {
    if (g_tls_index == TLS_OUT_OF_INDEXES) {
        return false;
    }
    return TlsGetValue(g_tls_index) != nullptr;
}

void set_in_hook(bool active) {
    if (g_tls_index != TLS_OUT_OF_INDEXES) {
        TlsSetValue(g_tls_index, active ? reinterpret_cast<LPVOID>(1) : nullptr);
    }
}

struct HookGuard {
    HookGuard() { set_in_hook(true); }
    ~HookGuard() { set_in_hook(false); }
};

bool is_ascii_alpha(wchar_t ch) {
    return (ch >= L'A' && ch <= L'Z') || (ch >= L'a' && ch <= L'z');
}

wchar_t to_ascii_upper(wchar_t ch) {
    if (ch >= L'a' && ch <= L'z') {
        return static_cast<wchar_t>(ch - L'a' + L'A');
    }
    return ch;
}

std::string wide_to_utf8(const wchar_t* wide, int len) {
    if (wide == nullptr || len == 0) {
        return std::string();
    }
    int needed = WideCharToMultiByte(CP_UTF8, 0, wide, len, nullptr, 0, nullptr, nullptr);
    if (needed <= 0) {
        return std::string();
    }
    std::string out(static_cast<size_t>(needed), '\0');
    WideCharToMultiByte(CP_UTF8, 0, wide, len, &out[0], needed, nullptr, nullptr);
    return out;
}

std::string wide_to_ansi_path_preserving_filename(const std::wstring& wide) {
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

    // Only shorten the parent directory so the filename (e.g. phase_trace64.dll)
    // keeps its "64." / "32." suffix for Detours cross-bitness helper injection.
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

    // Last resort: plain CP_ACP conversion.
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

bool write_all_to_handle(HANDLE file, const char* ptr, size_t remaining) {
    while (remaining > 0) {
        DWORD chunk = remaining > 0x7FFFFFFFu ? 0x7FFFFFFFu : static_cast<DWORD>(remaining);
        DWORD written = 0;
        if (!WriteFile(file, ptr, chunk, &written, nullptr) || written == 0) {
            return false;
        }
        ptr += written;
        remaining -= written;
    }
    return true;
}

// Every hook writes its log line here, synchronously and before it returns to
// its caller. The parser relies on this: a process killed at any moment (for
// example by TerminateProcess or taskkill /f) never used a file whose line is
// missing from its log, so a missing `E` line does not make a trace
// untraceable. Only a failed write loses lines, and the launcher is told so.
void write_log_line_locked(TracerState* state, const char* data, size_t size) {
    if (state == nullptr || state->log_file == INVALID_HANDLE_VALUE || size == 0) {
        return;
    }
    if (state->write_failed) {
        return;
    }
    if (!write_all_to_handle(state->log_file, data, size)) {
        state->write_failed = true;
        report_lost_log(state->lost_log_event);
    }
}

void write_raw_line(const std::string& line) {
    TracerState* state = g_state;
    if (state == nullptr || state->log_file == INVALID_HANDLE_VALUE || !state->cs_initialized) {
        return;
    }
    EnterCriticalSection(&state->log_cs);
    write_log_line_locked(state, line.data(), line.size());
    LeaveCriticalSection(&state->log_cs);
}

// A process logs at most this many distinct unresolved names, so one that opens
// many such paths cannot flood its log.
constexpr size_t kMaxUnresolvedNamesPerProcess = 5;

// Logs `U unresolved path: <api> <raw name>` (the name as UTF-8) for a file
// the hook could not resolve to a drive or UNC path. The parser keeps the text
// after `U ` as the untraceable reason, so --explain and --dry-run show it.
void record_unresolved_path(const char* api, const std::wstring& raw_name) {
    TracerState* state = g_state;
    if (state == nullptr || state->log_file == INVALID_HANDLE_VALUE || !state->cs_initialized) {
        return;
    }
    std::string name = wide_to_utf8(raw_name.data(), static_cast<int>(raw_name.size()));
    if (name.empty()) {
        name = "(name unknown)";
    }
    // A control character would end the log line early, so it becomes '?'.
    for (char& ch : name) {
        if (static_cast<unsigned char>(ch) < 0x20) {
            ch = '?';
        }
    }
    std::string key;
    key.reserve(name.size());
    for (unsigned char ch : name) {
        if (ch >= 'A' && ch <= 'Z') {
            key.push_back(static_cast<char>(ch + ('a' - 'A')));
        } else {
            key.push_back(static_cast<char>(ch));
        }
    }

    EnterCriticalSection(&state->log_cs);
    if (state->unresolved_names.size() < kMaxUnresolvedNamesPerProcess &&
        state->unresolved_names.insert(std::move(key)).second) {
        std::string line = "U unresolved path: ";
        line += api;
        line += ' ';
        line += name;
        line += '\n';
        write_log_line_locked(state, line.data(), line.size());
    }
    LeaveCriticalSection(&state->log_cs);
}

void record_path_event(char kind, const std::wstring& path) {
    TracerState* state = g_state;
    if (state == nullptr || path.empty() || state->log_file == INVALID_HANDLE_VALUE ||
        !state->cs_initialized) {
        return;
    }

    std::string utf8 = wide_to_utf8(path.data(), static_cast<int>(path.size()));
    if (utf8.empty()) {
        return;
    }

    std::string key;
    key.reserve(utf8.size() + 1);
    key.push_back(kind);
    for (unsigned char ch : utf8) {
        if (ch >= 'A' && ch <= 'Z') {
            key.push_back(static_cast<char>(ch + ('a' - 'A')));
        } else {
            key.push_back(static_cast<char>(ch));
        }
    }

    EnterCriticalSection(&state->log_cs);
    auto inserted = state->seen_paths.insert(std::move(key));
    if (inserted.second) {
        std::string line;
        line.reserve(utf8.size() + 3);
        line.push_back(kind);
        line.push_back(' ');
        line.append(utf8);
        line.push_back('\n');
        write_log_line_locked(state, line.data(), line.size());
    }
    LeaveCriticalSection(&state->log_cs);
}

void forget_queried_folder(HANDLE handle) {
    TracerState* state = g_state;
    if (state == nullptr || !state->cs_initialized || handle == nullptr ||
        handle == INVALID_HANDLE_VALUE) {
        return;
    }
    EnterCriticalSection(&state->log_cs);
    state->queried_folders.erase(reinterpret_cast<ULONG_PTR>(handle));
    LeaveCriticalSection(&state->log_cs);
}

// Whether a query for `name` (empty: no name given) can return entries of the
// folder `handle` that no earlier query on it asked for.
//
// NT keeps the name of the first query for the life of the handle and ignores
// that of the later ones. Only when the scan starts again may another name count,
// which depends on the file system, so both are logged then.
bool is_new_folder_query(HANDLE handle, const std::wstring& name, bool restart) {
    TracerState* state = g_state;
    if (state == nullptr || !state->cs_initialized) {
        return false;
    }
    EnterCriticalSection(&state->log_cs);
    auto known = state->queried_folders.find(reinterpret_cast<ULONG_PTR>(handle));
    bool is_new =
        known == state->queried_folders.end() || (restart && known->second != name);
    LeaveCriticalSection(&state->log_cs);
    return is_new;
}

void remember_folder_query(HANDLE handle, const std::wstring& name) {
    TracerState* state = g_state;
    if (state == nullptr || !state->cs_initialized) {
        return;
    }
    EnterCriticalSection(&state->log_cs);
    state->queried_folders[reinterpret_cast<ULONG_PTR>(handle)] = name;
    LeaveCriticalSection(&state->log_cs);
}

DWORD get_parent_pid() {
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    if (ntdll == nullptr) {
        return 0;
    }
    auto query_info = reinterpret_cast<PFN_NtQueryInformationProcess>(
        GetProcAddress(ntdll, "NtQueryInformationProcess"));
    if (query_info == nullptr) {
        return 0;
    }
    PROCESS_BASIC_INFORMATION pbi = {};
    ULONG ret_len = 0;
    NTSTATUS status = query_info(
        GetCurrentProcess(),
        ProcessBasicInformation,
        &pbi,
        sizeof(pbi),
        &ret_len);
    if (!NT_SUCCESS(status)) {
        return 0;
    }
    return static_cast<DWORD>(reinterpret_cast<ULONG_PTR>(pbi.Reserved3));
}

std::wstring get_module_path(HMODULE module) {
    std::vector<wchar_t> buf(1024);
    for (;;) {
        DWORD len = GetModuleFileNameW(module, buf.data(), static_cast<DWORD>(buf.size()));
        if (len == 0) {
            return std::wstring();
        }
        if (len < buf.size() - 1) {
            return std::wstring(buf.data(), len);
        }
        if (buf.size() >= 32768) {
            return std::wstring(buf.data(), len);
        }
        buf.resize(buf.size() * 2);
    }
}

void populate_drive_map_locked(TracerState* state) {
    state->drive_map.clear();
    wchar_t drive_name[3] = {L'A', L':', L'\0'};
    wchar_t target[1024];
    for (wchar_t letter = L'A'; letter <= L'Z'; ++letter) {
        drive_name[0] = letter;
        DWORD len = QueryDosDeviceW(
            drive_name,
            target,
            static_cast<DWORD>(sizeof(target) / sizeof(target[0])));
        if (len > 0) {
            std::wstring dev(target);
            if (!dev.empty()) {
                if (dev.back() == L'\\' && dev.size() > 1) {
                    dev.pop_back();
                }
                state->drive_map.emplace_back(std::move(dev), std::wstring(drive_name, 2));
            }
        }
    }
    std::sort(
        state->drive_map.begin(),
        state->drive_map.end(),
        [](const std::pair<std::wstring, std::wstring>& a,
           const std::pair<std::wstring, std::wstring>& b) {
            return a.first.size() > b.first.size();
        });
    state->drive_map_loaded = true;
}

bool map_device_to_drive(const std::wstring& nt_path, std::wstring& out) {
    TracerState* state = g_state;
    if (state == nullptr || !state->cs_initialized) {
        return false;
    }

    auto try_match = [&]() -> bool {
        for (const auto& entry : state->drive_map) {
            const std::wstring& prefix = entry.first;
            if (nt_path.size() >= prefix.size() &&
                _wcsnicmp(nt_path.c_str(), prefix.c_str(), prefix.size()) == 0 &&
                (nt_path.size() == prefix.size() || nt_path[prefix.size()] == L'\\')) {
                out = entry.second;
                if (nt_path.size() == prefix.size()) {
                    out.push_back(L'\\');
                } else {
                    out.append(nt_path, prefix.size(), std::wstring::npos);
                }
                return true;
            }
        }
        return false;
    };

    EnterCriticalSection(&state->log_cs);
    if (!state->drive_map_loaded) {
        populate_drive_map_locked(state);
    }
    bool matched = try_match();
    LeaveCriticalSection(&state->log_cs);
    return matched;
}

void clean_dos_path(std::wstring& path) {
    for (wchar_t& ch : path) {
        if (ch == L'/') {
            ch = L'\\';
        }
    }
    if (path.size() >= 2 && is_ascii_alpha(path[0]) && path[1] == L':') {
        path[0] = to_ascii_upper(path[0]);
    }
    while (path.size() > 3 && path.back() == L'\\') {
        path.pop_back();
    }
}

enum class ResolveResult {
    Resolved,
    NonDiskDevice,
    Unresolved,
};

bool map_volume_guid_to_drive(const std::wstring& path, std::wstring& out) {
    // Expects \\?\Volume{...} or \??\Volume{...} (optional \rest).
    size_t brace = path.find(L'}', 11);
    if (brace == std::wstring::npos) {
        return false;
    }
    if (brace + 1 < path.size() && path[brace + 1] != L'\\') {
        return false;
    }

    std::wstring vol_name = L"\\\\?\\";
    vol_name.append(path, 4, brace - 4 + 1);
    vol_name.push_back(L'\\');

    wchar_t stack_buf[512];
    DWORD ret_len = 0;
    BOOL ok = GetVolumePathNamesForVolumeNameW(
        vol_name.c_str(),
        stack_buf,
        static_cast<DWORD>(sizeof(stack_buf) / sizeof(stack_buf[0])),
        &ret_len);

    std::vector<wchar_t> heap_buf;
    const wchar_t* names = stack_buf;
    if (!ok) {
        if (GetLastError() != ERROR_MORE_DATA || ret_len == 0) {
            return false;
        }
        heap_buf.resize(static_cast<size_t>(ret_len) + 2, L'\0');
        ok = GetVolumePathNamesForVolumeNameW(
            vol_name.c_str(),
            heap_buf.data(),
            static_cast<DWORD>(heap_buf.size()),
            &ret_len);
        if (!ok) {
            return false;
        }
        names = heap_buf.data();
    }

    std::wstring chosen;
    for (const wchar_t* p = names; *p != L'\0'; p += wcslen(p) + 1) {
        size_t entry_len = wcslen(p);
        if (entry_len == 3 && is_ascii_alpha(p[0]) && p[1] == L':' && p[2] == L'\\') {
            chosen.assign(p, entry_len);
            break;
        }
        if (chosen.empty() && entry_len > 0) {
            chosen.assign(p, entry_len);
        }
    }
    if (chosen.empty()) {
        return false;
    }

    out = std::move(chosen);
    if (brace + 1 < path.size()) {
        size_t rest_start = brace + 2;
        if (rest_start < path.size()) {
            if (!out.empty() && out.back() != L'\\') {
                out.push_back(L'\\');
            }
            out.append(path, rest_start, std::wstring::npos);
        }
    }
    clean_dos_path(out);
    return true;
}

bool is_disk_nt_device(const std::wstring& path) {
    static const wchar_t* kDiskPrefixes[] = {
        L"\\Device\\HarddiskVolume",
        L"\\Device\\CdRom",
        L"\\Device\\Ramdisk",
        L"\\Device\\VhdHardDisk",
    };
    for (const wchar_t* prefix : kDiskPrefixes) {
        size_t len = wcslen(prefix);
        if (path.size() >= len && _wcsnicmp(path.c_str(), prefix, len) == 0) {
            return true;
        }
    }
    return false;
}

ResolveResult normalize_dos_path_classified(const wchar_t* raw, size_t len, std::wstring& out) {
    if (raw == nullptr || len == 0) {
        return ResolveResult::Unresolved;
    }
    std::wstring path(raw, len);
    for (wchar_t& ch : path) {
        if (ch == L'/') {
            ch = L'\\';
        }
    }

    if (path.size() >= 8 &&
        (_wcsnicmp(path.c_str(), L"\\\\?\\UNC\\", 8) == 0 ||
         _wcsnicmp(path.c_str(), L"\\??\\UNC\\", 8) == 0)) {
        out = L"\\\\";
        out.append(path, 8, std::wstring::npos);
        clean_dos_path(out);
        return out.size() > 2 ? ResolveResult::Resolved : ResolveResult::Unresolved;
    }

    if (path.size() >= 11 && _wcsnicmp(path.c_str(), L"\\??\\Global\\", 11) == 0) {
        std::wstring inner = L"\\??\\";
        inner.append(path, 11, std::wstring::npos);
        return normalize_dos_path_classified(inner.data(), inner.size(), out);
    }

    if (path.size() >= 15 &&
        (_wcsnicmp(path.c_str(), L"\\\\?\\GLOBALROOT\\", 15) == 0 ||
         _wcsnicmp(path.c_str(), L"\\??\\GLOBALROOT\\", 15) == 0)) {
        std::wstring inner = path.substr(14);
        return normalize_dos_path_classified(inner.data(), inner.size(), out);
    }

    if (path.size() >= 4 &&
        (wcsncmp(path.c_str(), L"\\\\?\\", 4) == 0 ||
         wcsncmp(path.c_str(), L"\\??\\", 4) == 0)) {
        if (path.size() >= 6 && is_ascii_alpha(path[4]) && path[5] == L':') {
            out = path.substr(4);
            if (out.size() == 2) {
                out.push_back(L'\\');
            }
            clean_dos_path(out);
            return ResolveResult::Resolved;
        }
        if (path.size() >= 11 && _wcsnicmp(path.c_str() + 4, L"Volume{", 7) == 0) {
            if (map_volume_guid_to_drive(path, out)) {
                return ResolveResult::Resolved;
            }
            return ResolveResult::Unresolved;
        }
        // Other DOS-device namespace entries (pipes, consoles, NUL, device interfaces).
        return ResolveResult::NonDiskDevice;
    }

    if (path.size() >= 4 && wcsncmp(path.c_str(), L"\\\\.\\", 4) == 0) {
        // Device namespace (pipes, consoles, NUL, physical drives).
        return ResolveResult::NonDiskDevice;
    }

    if (path.size() >= 12 && _wcsnicmp(path.c_str(), L"\\Device\\Mup\\", 12) == 0) {
        out = L"\\\\";
        out.append(path, 12, std::wstring::npos);
        clean_dos_path(out);
        return out.size() > 2 ? ResolveResult::Resolved : ResolveResult::Unresolved;
    }

    if (path.size() >= 8 && _wcsnicmp(path.c_str(), L"\\Device\\", 8) == 0) {
        if (map_device_to_drive(path, out)) {
            clean_dos_path(out);
            return ResolveResult::Resolved;
        }
        if (is_disk_nt_device(path)) {
            return ResolveResult::Unresolved;
        }
        // Non-drive device (NamedPipe, ConDrv, Null, Afd, CNG, KsecDD, etc.).
        return ResolveResult::NonDiskDevice;
    }

    if (path.size() >= 2 && is_ascii_alpha(path[0]) && path[1] == L':') {
        if (path.size() == 2) {
            out = path;
            out.push_back(L'\\');
            clean_dos_path(out);
            return ResolveResult::Resolved;
        }
        if (path[2] == L'\\') {
            out = std::move(path);
            clean_dos_path(out);
            return ResolveResult::Resolved;
        }
        return ResolveResult::Unresolved;
    }

    if (path.size() > 2 && path[0] == L'\\' && path[1] == L'\\') {
        out = std::move(path);
        clean_dos_path(out);
        return ResolveResult::Resolved;
    }

    return ResolveResult::Unresolved;
}

bool normalize_dos_path(const wchar_t* raw, size_t len, std::wstring& out) {
    return normalize_dos_path_classified(raw, len, out) == ResolveResult::Resolved;
}

// The path GetFinalPathNameByHandleW reports, before it is normalized.
bool get_final_path_raw(HANDLE handle, DWORD flags, std::wstring& raw) {
    wchar_t stack_buf[1024];
    DWORD len = GetFinalPathNameByHandleW(
        handle,
        stack_buf,
        static_cast<DWORD>(sizeof(stack_buf) / sizeof(stack_buf[0])),
        flags);
    if (len == 0) {
        return false;
    }
    if (len < static_cast<DWORD>(sizeof(stack_buf) / sizeof(stack_buf[0]))) {
        raw.assign(stack_buf, len);
        return true;
    }
    std::vector<wchar_t> heap_buf(static_cast<size_t>(len) + 1);
    DWORD len2 = GetFinalPathNameByHandleW(
        handle,
        heap_buf.data(),
        static_cast<DWORD>(heap_buf.size()),
        flags);
    if (len2 == 0 || len2 >= heap_buf.size()) {
        return false;
    }
    raw.assign(heap_buf.data(), len2);
    return true;
}

bool get_handle_path_with_flags(HANDLE handle, DWORD flags, std::wstring& out) {
    std::wstring raw;
    if (!get_final_path_raw(handle, flags, raw)) {
        return false;
    }
    return normalize_dos_path(raw.data(), raw.size(), out);
}

bool get_handle_path(HANDLE handle, std::wstring& out) {
    if (handle == nullptr || handle == INVALID_HANDLE_VALUE) {
        return false;
    }
    DWORD file_type = GetFileType(handle);
    if (file_type == FILE_TYPE_CHAR || file_type == FILE_TYPE_PIPE) {
        return false;
    }

    if (get_handle_path_with_flags(handle, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS, out)) {
        return true;
    }
    return get_handle_path_with_flags(handle, FILE_NAME_NORMALIZED | VOLUME_NAME_GUID, out);
}

// The raw path of an open handle, for the log when it does not normalize (for
// example a \\?\GLOBALROOT\ path). Returns false when the handle has no path.
bool get_handle_raw_path(HANDLE handle, std::wstring& raw) {
    if (handle == nullptr || handle == INVALID_HANDLE_VALUE) {
        return false;
    }
    if (get_final_path_raw(handle, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS, raw)) {
        return true;
    }
    return get_final_path_raw(handle, FILE_NAME_NORMALIZED | VOLUME_NAME_GUID, raw);
}

bool join_relative_path(const std::wstring& base, const wchar_t* rel, size_t rel_len, std::wstring& out) {
    if (base.empty()) {
        return false;
    }
    if (rel == nullptr || rel_len == 0) {
        out = base;
        clean_dos_path(out);
        return true;
    }
    size_t start = 0;
    while (start < rel_len && (rel[start] == L'\\' || rel[start] == L'/')) {
        ++start;
    }
    out = base;
    if (!out.empty() && out.back() != L'\\' && out.back() != L'/') {
        out.push_back(L'\\');
    }
    out.append(rel + start, rel_len - start);
    clean_dos_path(out);
    return true;
}

ResolveResult resolve_object_attributes_classified(POBJECT_ATTRIBUTES oa, std::wstring& out) {
    if (oa == nullptr) {
        return ResolveResult::Unresolved;
    }
    const wchar_t* name_buf = nullptr;
    size_t name_len = 0;
    if (oa->ObjectName != nullptr && oa->ObjectName->Buffer != nullptr && oa->ObjectName->Length > 0) {
        name_buf = oa->ObjectName->Buffer;
        name_len = oa->ObjectName->Length / sizeof(wchar_t);
    }

    if (oa->RootDirectory != nullptr) {
        DWORD root_type = GetFileType(oa->RootDirectory);
        if (root_type == FILE_TYPE_CHAR || root_type == FILE_TYPE_PIPE) {
            return ResolveResult::NonDiskDevice;
        }
        std::wstring root_path;
        if (!get_handle_path(oa->RootDirectory, root_path)) {
            return ResolveResult::Unresolved;
        }
        return join_relative_path(root_path, name_buf, name_len, out)
            ? ResolveResult::Resolved
            : ResolveResult::Unresolved;
    }

    if (name_buf == nullptr || name_len == 0) {
        return ResolveResult::Unresolved;
    }
    return normalize_dos_path_classified(name_buf, name_len, out);
}

bool resolve_object_attributes(POBJECT_ATTRIBUTES oa, std::wstring& out) {
    return resolve_object_attributes_classified(oa, out) == ResolveResult::Resolved;
}

// A name as the call gave it, joined to the raw path of its RootDirectory when
// it is relative to one. Only for the log: the result is not normalized.
std::wstring raw_name_under_root(HANDLE root, const wchar_t* name, size_t name_len) {
    std::wstring raw_name;
    if (name != nullptr && name_len > 0) {
        raw_name.assign(name, name_len);
    }
    std::wstring root_raw;
    if (root == nullptr || !get_handle_raw_path(root, root_raw)) {
        return raw_name;
    }
    std::wstring joined;
    if (join_relative_path(root_raw, raw_name.data(), raw_name.size(), joined)) {
        return joined;
    }
    return raw_name;
}

std::wstring object_attributes_raw_name(POBJECT_ATTRIBUTES oa) {
    if (oa == nullptr) {
        return std::wstring();
    }
    const wchar_t* name = nullptr;
    size_t name_len = 0;
    if (oa->ObjectName != nullptr && oa->ObjectName->Buffer != nullptr && oa->ObjectName->Length > 0) {
        name = oa->ObjectName->Buffer;
        name_len = oa->ObjectName->Length / sizeof(wchar_t);
    }
    return raw_name_under_root(oa->RootDirectory, name, name_len);
}

// Two device names GetFileType calls a disk although they are no files:
// the control device of the DFS client (`net use` opens it) and a whole disk
// opened without access to its data (the linker asks a disk for its name).
// Only these exact names, so a path below them is not one of them.
// The same holds for the interface path of a volume opened without access to
// its data (GitHub #69): `STORAGE#Volume#...#{GUID_DEVINTERFACE_VOLUME}`.
bool is_known_device_name(const std::wstring& name, ACCESS_MASK desired_access) {
    const wchar_t* text = name.c_str();
    if (_wcsicmp(text, L"\\Device\\DfsClient") == 0 ||
        _wcsicmp(text, L"\\??\\DfsClient") == 0 ||
        _wcsicmp(text, L"\\\\.\\DfsClient") == 0) {
        return true;
    }
    constexpr size_t kPrefixLen = 4;
    // A raw read of the disk or volume could read any file on it.
    constexpr ACCESS_MASK kDataAccessMask =
        kWriteAccessMask | GENERIC_READ | FILE_READ_DATA | MAXIMUM_ALLOWED;
    const bool no_data_access = (desired_access & kDataAccessMask) == 0;

    constexpr wchar_t kVolume[] = L"STORAGE#Volume#";
    constexpr size_t kVolumeLen = std::size(kVolume) - 1;
    constexpr wchar_t kVolumeEnd[] = L"#{53f5630d-b6bf-11d0-94f2-00a0c91efb8b}";
    constexpr size_t kVolumeEndLen = std::size(kVolumeEnd) - 1;
    if (name.size() >= kPrefixLen + kVolumeLen + kVolumeEndLen &&
        (wcsncmp(text, L"\\??\\", kPrefixLen) == 0 ||
         wcsncmp(text, L"\\\\?\\", kPrefixLen) == 0 ||
         wcsncmp(text, L"\\\\.\\", kPrefixLen) == 0) &&
        _wcsnicmp(text + kPrefixLen, kVolume, kVolumeLen) == 0 &&
        _wcsicmp(text + name.size() - kVolumeEndLen, kVolumeEnd) == 0 &&
        name.find(L'\\', kPrefixLen) == std::wstring::npos) {
        return no_data_access;
    }

    constexpr size_t kDriveLen = 13;  // "PhysicalDrive"
    if (name.size() <= kPrefixLen + kDriveLen ||
        (wcsncmp(text, L"\\??\\", kPrefixLen) != 0 &&
         wcsncmp(text, L"\\\\.\\", kPrefixLen) != 0) ||
        _wcsnicmp(text + kPrefixLen, L"PhysicalDrive", kDriveLen) != 0) {
        return false;
    }
    for (size_t i = kPrefixLen + kDriveLen; i < name.size(); ++i) {
        if (name[i] < L'0' || name[i] > L'9') {
            return false;
        }
    }
    return no_data_access;
}

void record_open_paths(
    HANDLE handle,
    POBJECT_ATTRIBUTES oa,
    ACCESS_MASK desired_access,
    char kind,
    const char* api) {
    if (handle == nullptr || handle == INVALID_HANDLE_VALUE) {
        return;
    }
    SetLastError(NO_ERROR);
    DWORD file_type = GetFileType(handle);
    DWORD ft_err = GetLastError();
    if (file_type == FILE_TYPE_CHAR || file_type == FILE_TYPE_PIPE) {
        return;
    }

    std::wstring final_path;
    bool has_final = get_handle_path(handle, final_path);

    std::wstring requested_path;
    ResolveResult req_res = resolve_object_attributes_classified(oa, requested_path);
    bool has_requested = (req_res == ResolveResult::Resolved && !requested_path.empty());

    if (has_final) {
        record_path_event(kind, final_path);
    }
    if (has_requested &&
        (!has_final || _wcsicmp(requested_path.c_str(), final_path.c_str()) != 0)) {
        record_path_event(kind, requested_path);
    }

    if (!has_final && !has_requested) {
        if (is_known_device_name(object_attributes_raw_name(oa), desired_access)) {
            return;
        }
        if (file_type == FILE_TYPE_DISK ||
            (file_type == FILE_TYPE_UNKNOWN && ft_err != NO_ERROR &&
             req_res != ResolveResult::NonDiskDevice)) {
            // The handle's own path is the file that was opened; the requested
            // name is the fallback when the handle reports no path.
            std::wstring raw_name;
            if (!get_handle_raw_path(handle, raw_name)) {
                raw_name = object_attributes_raw_name(oa);
            }
            record_unresolved_path(api, raw_name);
        }
    }
}

bool is_not_found_status(NTSTATUS status) {
    return status == kStatusObjectNameNotFound || status == kStatusObjectPathNotFound;
}

bool is_write_create(
    ACCESS_MASK desired_access,
    ULONG create_disposition,
    ULONG create_options,
    PIO_STATUS_BLOCK io_status) {
    if ((desired_access & kWriteAccessMask) != 0) {
        return true;
    }
    if ((create_options & kFileDeleteOnClose) != 0) {
        return true;
    }
    if (create_disposition == kFileSupersede ||
        create_disposition == kFileCreate ||
        create_disposition == kFileOverwrite ||
        create_disposition == kFileOverwriteIf) {
        return true;
    }
    if (create_disposition == kFileOpenIf && io_status != nullptr &&
        io_status->Information == kFileCreatedInfo) {
        return true;
    }
    return false;
}

bool is_write_open(ACCESS_MASK desired_access, ULONG open_options) {
    return (desired_access & kWriteAccessMask) != 0 ||
           (open_options & kFileDeleteOnClose) != 0;
}

// GitHub #68: write rights on a folder that was already there write nothing.
// What is then created in the folder is logged with its own path. True only for
// such an open: not when this call created the folder, and not when the handle
// can delete it. False when the handle cannot be queried.
bool is_open_of_existing_folder(
    HANDLE handle,
    ACCESS_MASK desired_access,
    ULONG create_disposition,
    ULONG create_options,
    PIO_STATUS_BLOCK io_status) {
    if ((desired_access & (DELETE | GENERIC_ALL)) != 0 ||
        (create_options & kFileDeleteOnClose) != 0 ||
        create_disposition == kFileCreate ||
        create_disposition == kFileSupersede ||
        io_status == nullptr || io_status->Information == kFileCreatedInfo) {
        return false;
    }
    FILE_STANDARD_INFO info = {};
    return GetFileInformationByHandleEx(handle, FileStandardInfo, &info, sizeof(info)) &&
           info.Directory;
}

bool has_wildcards(const std::wstring& name) {
    return name.find_first_of(L"*?<>\"") != std::wstring::npos;
}

// Logs what a query for the entries of a folder asked for:
//
// - a name without wildcards: `O <path>` or `A <path>`, as for an open;
// - a pattern: `S <folder>|<pattern>`. No file name can hold a `|`. The pattern
//   is written as NT got it: Win32 has changed `pnpm.*` to `pnpm"*` by then;
// - no name or `*`, so all entries: `L <folder>`.
//
// where.exe is the exception to the last one (GitHub #88): it asks for all
// entries of every PATH folder and compares them itself. When its command line
// has only plain names (see plain_where_names), just the entries `<name>` and
// `<name>.<extension>` can change what it finds. So it logs `S <folder>|<name>`
// and `S <folder>|<name>.*` for each name instead of `L <folder>`. With any
// other command line it logs the whole folder.
void handle_directory_query(
    HANDLE file_handle,
    PUNICODE_STRING file_name,
    bool restart,
    NTSTATUS status) {
    if (file_handle == nullptr || file_handle == INVALID_HANDLE_VALUE) {
        return;
    }
    bool found = NT_SUCCESS(status) || status == kStatusBufferOverflow;
    bool nothing_there = status == kStatusNoSuchFile || status == kStatusNoMoreFiles ||
        is_not_found_status(status);
    if (!found && !nothing_there) {
        return;
    }

    std::wstring name;
    if (file_name != nullptr && file_name->Buffer != nullptr) {
        name.assign(file_name->Buffer, file_name->Length / sizeof(wchar_t));
    }
    bool is_exact = !name.empty() && !has_wildcards(name);
    bool is_new = is_new_folder_query(file_handle, name, restart);
    if (is_new && found) {
        // Not after a query that found nothing: whether NT keeps its name is not
        // known, so what comes next on this handle is logged as well.
        remember_folder_query(file_handle, name);
    }
    if (!is_new && !is_exact) {
        return;
    }

    std::wstring folder;
    if (!get_handle_path(file_handle, folder)) {
        return;
    }
    if (is_exact) {
        std::wstring path;
        if (join_relative_path(folder, name.data(), name.size(), path)) {
            record_path_event(found ? 'O' : 'A', path);
        }
        return;
    }
    // A control character would end the log line early. No file name has one, but
    // the whole folder is always right.
    bool is_loggable = std::none_of(
        name.begin(), name.end(), [](wchar_t ch) { return ch < 0x20; });
    if (name.empty() || name == L"*" || !is_loggable) {
        const std::vector<std::wstring>& where_names = g_state->where_names;
        if (where_names.empty()) {
            record_path_event('L', folder);
        }
        for (const std::wstring& wanted : where_names) {
            record_path_event('S', folder + L'|' + wanted);
            record_path_event('S', folder + L'|' + wanted + L".*");
        }
    } else {
        record_path_event('S', folder + L'|' + name);
    }
}

NTSTATUS NTAPI Hook_NtCreateFile(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    PLARGE_INTEGER AllocationSize,
    ULONG FileAttributes,
    ULONG ShareAccess,
    ULONG CreateDisposition,
    ULONG CreateOptions,
    PVOID EaBuffer,
    ULONG EaLength) {
    if (is_in_hook()) {
        return g_real_nt_create_file(
            FileHandle,
            DesiredAccess,
            ObjectAttributes,
            IoStatusBlock,
            AllocationSize,
            FileAttributes,
            ShareAccess,
            CreateDisposition,
            CreateOptions,
            EaBuffer,
            EaLength);
    }

    HookGuard guard;
    NTSTATUS status = g_real_nt_create_file(
        FileHandle,
        DesiredAccess,
        ObjectAttributes,
        IoStatusBlock,
        AllocationSize,
        FileAttributes,
        ShareAccess,
        CreateDisposition,
        CreateOptions,
        EaBuffer,
        EaLength);
    DWORD saved_error = GetLastError();

    if (NT_SUCCESS(status)) {
        HANDLE handle = (FileHandle != nullptr) ? *FileHandle : INVALID_HANDLE_VALUE;
        forget_queried_folder(handle);
        char kind = is_write_create(DesiredAccess, CreateDisposition, CreateOptions, IoStatusBlock)
            ? 'W'
            : 'O';
        if (kind == 'W' && is_open_of_existing_folder(
                handle, DesiredAccess, CreateDisposition, CreateOptions, IoStatusBlock)) {
            kind = 'O';
        }
        record_open_paths(handle, ObjectAttributes, DesiredAccess, kind, "NtCreateFile");
    } else if (is_not_found_status(status)) {
        std::wstring path;
        if (resolve_object_attributes(ObjectAttributes, path)) {
            record_path_event('A', path);
        }
    }

    SetLastError(saved_error);
    return status;
}

NTSTATUS NTAPI Hook_NtOpenFile(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    ULONG ShareAccess,
    ULONG OpenOptions) {
    if (is_in_hook()) {
        return g_real_nt_open_file(
            FileHandle,
            DesiredAccess,
            ObjectAttributes,
            IoStatusBlock,
            ShareAccess,
            OpenOptions);
    }

    HookGuard guard;
    NTSTATUS status = g_real_nt_open_file(
        FileHandle,
        DesiredAccess,
        ObjectAttributes,
        IoStatusBlock,
        ShareAccess,
        OpenOptions);
    DWORD saved_error = GetLastError();

    if (NT_SUCCESS(status)) {
        HANDLE handle = (FileHandle != nullptr) ? *FileHandle : INVALID_HANDLE_VALUE;
        forget_queried_folder(handle);
        char kind = is_write_open(DesiredAccess, OpenOptions) ? 'W' : 'O';
        // NtOpenFile has no disposition: it only opens what is there.
        if (kind == 'W' && is_open_of_existing_folder(
                handle, DesiredAccess, kFileOpen, OpenOptions, IoStatusBlock)) {
            kind = 'O';
        }
        record_open_paths(handle, ObjectAttributes, DesiredAccess, kind, "NtOpenFile");
    } else if (is_not_found_status(status)) {
        std::wstring path;
        if (resolve_object_attributes(ObjectAttributes, path)) {
            record_path_event('A', path);
        }
    }

    SetLastError(saved_error);
    return status;
}

NTSTATUS NTAPI Hook_NtQueryAttributesFile(
    POBJECT_ATTRIBUTES ObjectAttributes,
    PVOID FileInformation) {
    if (is_in_hook()) {
        return g_real_nt_query_attributes_file(ObjectAttributes, FileInformation);
    }

    HookGuard guard;
    NTSTATUS status = g_real_nt_query_attributes_file(ObjectAttributes, FileInformation);
    DWORD saved_error = GetLastError();

    if (NT_SUCCESS(status)) {
        std::wstring path;
        ResolveResult res = resolve_object_attributes_classified(ObjectAttributes, path);
        if (res == ResolveResult::Resolved && !path.empty()) {
            record_path_event('O', path);
        } else if (res == ResolveResult::Unresolved) {
            record_unresolved_path(
                "NtQueryAttributesFile",
                object_attributes_raw_name(ObjectAttributes));
        }
    } else if (is_not_found_status(status)) {
        std::wstring path;
        if (resolve_object_attributes(ObjectAttributes, path)) {
            record_path_event('A', path);
        }
    }

    SetLastError(saved_error);
    return status;
}

NTSTATUS NTAPI Hook_NtQueryFullAttributesFile(
    POBJECT_ATTRIBUTES ObjectAttributes,
    PVOID FileInformation) {
    if (is_in_hook()) {
        return g_real_nt_query_full_attributes_file(ObjectAttributes, FileInformation);
    }

    HookGuard guard;
    NTSTATUS status = g_real_nt_query_full_attributes_file(ObjectAttributes, FileInformation);
    DWORD saved_error = GetLastError();

    if (NT_SUCCESS(status)) {
        std::wstring path;
        ResolveResult res = resolve_object_attributes_classified(ObjectAttributes, path);
        if (res == ResolveResult::Resolved && !path.empty()) {
            record_path_event('O', path);
        } else if (res == ResolveResult::Unresolved) {
            record_unresolved_path(
                "NtQueryFullAttributesFile",
                object_attributes_raw_name(ObjectAttributes));
        }
    } else if (is_not_found_status(status)) {
        std::wstring path;
        if (resolve_object_attributes(ObjectAttributes, path)) {
            record_path_event('A', path);
        }
    }

    SetLastError(saved_error);
    return status;
}

NTSTATUS NTAPI Hook_NtQueryInformationByName(
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass) {
    if (is_in_hook()) {
        return g_real_nt_query_information_by_name(
            ObjectAttributes, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }

    HookGuard guard;
    NTSTATUS status = g_real_nt_query_information_by_name(
        ObjectAttributes, IoStatusBlock, FileInformation, Length, FileInformationClass);
    DWORD saved_error = GetLastError();

    if (NT_SUCCESS(status)) {
        std::wstring path;
        ResolveResult res = resolve_object_attributes_classified(ObjectAttributes, path);
        if (res == ResolveResult::Resolved && !path.empty()) {
            record_path_event('O', path);
        } else if (res == ResolveResult::Unresolved) {
            record_unresolved_path(
                "NtQueryInformationByName",
                object_attributes_raw_name(ObjectAttributes));
        }
    } else if (is_not_found_status(status)) {
        std::wstring path;
        if (resolve_object_attributes(ObjectAttributes, path)) {
            record_path_event('A', path);
        }
    }

    SetLastError(saved_error);
    return status;
}

// FILE_RENAME_INFORMATION and FILE_LINK_INFORMATION share this layout (the
// first member is a BOOLEAN or, for the Ex classes, ULONG flags; both take
// pointer alignment before RootDirectory).
struct PhaseRenameInformation {
    union {
        BOOLEAN ReplaceIfExists;
        ULONG Flags;
    };
    HANDLE RootDirectory;
    ULONG FileNameLength;
    WCHAR FileName[1];
};

constexpr ULONG kFileRenameInformation = 10;
constexpr ULONG kFileLinkInformation = 11;
constexpr ULONG kFileRenameInformationEx = 65;
constexpr ULONG kFileLinkInformationEx = 72;

// The destination of a rename or hard link: a full path, a path relative to
// RootDirectory, or a bare name in the source file's folder.
bool rename_destination(HANDLE source, const PhaseRenameInformation* info, ULONG length, std::wstring& out) {
    if (info == nullptr || length < offsetof(PhaseRenameInformation, FileName)) {
        return false;
    }
    size_t name_len = info->FileNameLength / sizeof(wchar_t);
    if (offsetof(PhaseRenameInformation, FileName) + info->FileNameLength > length || name_len == 0) {
        return false;
    }
    const wchar_t* name = info->FileName;
    if (info->RootDirectory != nullptr) {
        std::wstring root;
        if (!get_handle_path(info->RootDirectory, root)) {
            return false;
        }
        return join_relative_path(root, name, name_len, out);
    }
    bool has_separator = false;
    for (size_t i = 0; i < name_len; ++i) {
        if (name[i] == L'\\' || name[i] == L'/') {
            has_separator = true;
            break;
        }
    }
    if (has_separator) {
        return normalize_dos_path(name, name_len, out);
    }
    std::wstring source_path;
    if (!get_handle_path(source, source_path)) {
        return false;
    }
    size_t slash = source_path.find_last_of(L"\\/");
    if (slash == std::wstring::npos) {
        return false;
    }
    return join_relative_path(source_path.substr(0, slash), name, name_len, out);
}

// The rename or link target as the call gave it, for the log.
std::wstring rename_target_raw_name(const PhaseRenameInformation* info, ULONG length) {
    if (info == nullptr || length < offsetof(PhaseRenameInformation, FileName)) {
        return std::wstring();
    }
    size_t name_len = info->FileNameLength / sizeof(wchar_t);
    if (offsetof(PhaseRenameInformation, FileName) + info->FileNameLength > length || name_len == 0) {
        return std::wstring();
    }
    return raw_name_under_root(info->RootDirectory, info->FileName, name_len);
}

NTSTATUS NTAPI Hook_NtSetInformationFile(
    HANDLE FileHandle,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass) {
    bool is_rename = FileInformationClass == kFileRenameInformation ||
                     FileInformationClass == kFileRenameInformationEx ||
                     FileInformationClass == kFileLinkInformation ||
                     FileInformationClass == kFileLinkInformationEx;
    if (is_in_hook() || !is_rename) {
        return g_real_nt_set_information_file(
            FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }

    HookGuard guard;
    // Resolve the source before the call: after a rename the handle names the
    // destination.
    std::wstring source_path;
    bool have_source = get_handle_path(FileHandle, source_path);
    // The source's raw path names the file in the log when the target does not
    // resolve and the source does not normalize either.
    std::wstring source_raw;
    if (!have_source) {
        get_handle_raw_path(FileHandle, source_raw);
    }
    std::wstring destination;
    bool have_destination = rename_destination(
        FileHandle,
        static_cast<const PhaseRenameInformation*>(FileInformation),
        Length,
        destination);

    NTSTATUS status = g_real_nt_set_information_file(
        FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    DWORD saved_error = GetLastError();

    if (NT_SUCCESS(status)) {
        if (have_destination && !destination.empty()) {
            record_path_event('W', destination);
        } else {
            std::wstring raw_name = rename_target_raw_name(
                static_cast<const PhaseRenameInformation*>(FileInformation), Length);
            if (raw_name.empty()) {
                raw_name = have_source ? source_path : source_raw;
            }
            record_unresolved_path("NtSetInformationFile", raw_name);
        }
        bool is_link = FileInformationClass == kFileLinkInformation ||
                       FileInformationClass == kFileLinkInformationEx;
        if (!is_link && have_source && !source_path.empty()) {
            record_path_event('W', source_path);
        }
    }

    SetLastError(saved_error);
    return status;
}

NTSTATUS NTAPI Hook_NtQueryDirectoryFile(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    BOOLEAN ReturnSingleEntry,
    PUNICODE_STRING FileName,
    BOOLEAN RestartScan) {
    if (is_in_hook()) {
        return g_real_nt_query_directory_file(
            FileHandle,
            Event,
            ApcRoutine,
            ApcContext,
            IoStatusBlock,
            FileInformation,
            Length,
            FileInformationClass,
            ReturnSingleEntry,
            FileName,
            RestartScan);
    }

    HookGuard guard;
    NTSTATUS status = g_real_nt_query_directory_file(
        FileHandle,
        Event,
        ApcRoutine,
        ApcContext,
        IoStatusBlock,
        FileInformation,
        Length,
        FileInformationClass,
        ReturnSingleEntry,
        FileName,
        RestartScan);
    DWORD saved_error = GetLastError();

    handle_directory_query(FileHandle, FileName, RestartScan != FALSE, status);

    SetLastError(saved_error);
    return status;
}

NTSTATUS NTAPI Hook_NtQueryDirectoryFileEx(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    ULONG QueryFlags,
    PUNICODE_STRING FileName) {
    if (is_in_hook()) {
        return g_real_nt_query_directory_file_ex(
            FileHandle,
            Event,
            ApcRoutine,
            ApcContext,
            IoStatusBlock,
            FileInformation,
            Length,
            FileInformationClass,
            QueryFlags,
            FileName);
    }

    HookGuard guard;
    NTSTATUS status = g_real_nt_query_directory_file_ex(
        FileHandle,
        Event,
        ApcRoutine,
        ApcContext,
        IoStatusBlock,
        FileInformation,
        Length,
        FileInformationClass,
        QueryFlags,
        FileName);
    DWORD saved_error = GetLastError();

    handle_directory_query(FileHandle, FileName, (QueryFlags & kRestartScan) != 0, status);

    SetLastError(saved_error);
    return status;
}

// How the log names a process: `<pid>@<creation time>`, or the ID alone when
// Windows does not tell the time. Windows gives an ID away again soon after its
// process ended, so only both together name one process. The time is the same
// number for everyone who asks.
std::string process_key(DWORD pid, HANDLE process) {
    std::string key = std::to_string(pid);
    FILETIME created = {};
    FILETIME exited = {};
    FILETIME kernel = {};
    FILETIME user = {};
    if (process != nullptr && GetProcessTimes(process, &created, &exited, &kernel, &user)) {
        ULARGE_INTEGER time = {};
        time.LowPart = created.dwLowDateTime;
        time.HighPart = created.dwHighDateTime;
        if (time.QuadPart != 0) {
            key += '@';
            key += std::to_string(time.QuadPart);
        }
    }
    return key;
}

// The image path of a process as UTF-8, empty when Windows does not tell it.
std::string process_image_utf8(HANDLE process) {
    std::vector<wchar_t> buf(1024);
    for (;;) {
        DWORD size = static_cast<DWORD>(buf.size());
        if (QueryFullProcessImageNameW(process, 0, buf.data(), &size)) {
            return wide_to_utf8(buf.data(), static_cast<int>(size));
        }
        if (GetLastError() != ERROR_INSUFFICIENT_BUFFER || buf.size() >= 32768) {
            return std::string();
        }
        buf.resize(32768);
    }
}

#ifdef _WIN64
// Reserves the 64 KB block at which Detours 4.0.1 gives up on `process`.
//
// Detours looks for room for its import table from `end` upwards: the base of
// the program plus the section sizes in its header. When `end` is in the first
// page of a free 64 KB block, Detours takes the start of that block, which is
// below `end`, reads the negative distance as more than 4 GB and fails without
// an error code. 8 of the 245 programs in usr\bin of Git for Windows 2.47 have
// such sizes, bash.exe and sh.exe among them (FND-056). With the block
// reserved, Detours takes the next one.
//
// Returns null when this is not the reason Detours failed. The caller releases
// the block. When a 32-bit process starts such a program, Detours runs in its
// 64-bit helper instead and still gives up; the reason then names the program.
void* reserve_block_detours_stops_at(HANDLE process) {
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    if (ntdll == nullptr) {
        return nullptr;
    }
    auto query_info = reinterpret_cast<PFN_NtQueryInformationProcess>(
        GetProcAddress(ntdll, "NtQueryInformationProcess"));
    if (query_info == nullptr) {
        return nullptr;
    }
    PROCESS_BASIC_INFORMATION pbi = {};
    ULONG ret_len = 0;
    if (!NT_SUCCESS(query_info(process, ProcessBasicInformation, &pbi, sizeof(pbi), &ret_len)) ||
        pbi.PebBaseAddress == nullptr) {
        return nullptr;
    }

    // PEB.ImageBaseAddress, which winternl.h calls Reserved3[1].
    BYTE* image = nullptr;
    const BYTE* image_field =
        reinterpret_cast<const BYTE*>(pbi.PebBaseAddress) + offsetof(PEB, Reserved3) + sizeof(PVOID);
    IMAGE_DOS_HEADER dos = {};
    IMAGE_NT_HEADERS64 nt = {};
    if (!ReadProcessMemory(process, image_field, &image, sizeof(image), nullptr) ||
        image == nullptr ||
        !ReadProcessMemory(process, image, &dos, sizeof(dos), nullptr) ||
        dos.e_magic != IMAGE_DOS_SIGNATURE ||
        !ReadProcessMemory(process, image + dos.e_lfanew, &nt, sizeof(nt), nullptr) ||
        nt.Signature != IMAGE_NT_SIGNATURE ||
        nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC) {
        return nullptr;
    }
    // Detours may have changed the header of a .NET program before it gave up,
    // so it must not run on one twice.
    if (nt.OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_COM_DESCRIPTOR].VirtualAddress != 0) {
        return nullptr;
    }

    BYTE* end = image + nt.OptionalHeader.BaseOfCode;
    end += nt.OptionalHeader.SizeOfCode;
    end += nt.OptionalHeader.SizeOfInitializedData;
    end += nt.OptionalHeader.SizeOfUninitializedData;

    constexpr ULONG_PTR kBlockSize = 0x10000;
    constexpr ULONG_PTR kPageSize = 0x1000;
    ULONG_PTR offset = reinterpret_cast<ULONG_PTR>(end) % kBlockSize;
    if (offset == 0 || offset >= kPageSize) {
        return nullptr;
    }
    // Fails when the block is not free: Detours then did not stop at it.
    return VirtualAllocEx(process, end - offset, kPageSize, MEM_RESERVE, PAGE_NOACCESS);
}
#endif

// Adds the tracer DLL to the import table of a suspended process that has as
// many bits as this one. On failure `error` is the Windows error code, 0 when
// Detours gave none.
//
// This also traces a fork of an MSYS2 program (a subshell of bash). MSYS2
// starts the same program again with CreateProcessW, which gives the copy its
// own tracer DLL and log, and then copies its own memory and that of the
// program into it, but not the memory of a DLL that is not built with MSYS2.
bool add_tracer_dll(HANDLE process, LPCSTR dll, DWORD& error) {
    SetLastError(NO_ERROR);
    if (DetourUpdateProcessWithDll(process, &dll, 1)) {
        return true;
    }
    error = GetLastError();
#ifdef _WIN64
    // Detours has changed nothing in a native program before it has found its
    // room, so it can run again.
    void* block = reserve_block_detours_stops_at(process);
    if (block != nullptr) {
        SetLastError(NO_ERROR);
        bool added = DetourUpdateProcessWithDll(process, &dll, 1) != FALSE;
        if (!added) {
            error = GetLastError();
        }
        VirtualFreeEx(process, block, 0, MEM_RELEASE);
        return added;
    }
#endif
    return false;
}

// Puts the tracer settings into a suspended process that has the tracer DLL.
// Returns false, with the Windows error code in `error`, when the process lacks
// them or could not tell the launcher that its log was lost.
bool copy_trace_settings(const TracerState& state, HANDLE process, DWORD& error) {
    HANDLE lost_log_event = nullptr;
    bool complete = false;
    if (state.lost_log_event == nullptr) {
        error = ERROR_INVALID_HANDLE;
    } else if (DuplicateHandle(
                   GetCurrentProcess(),
                   state.lost_log_event,
                   process,
                   &lost_log_event,
                   EVENT_MODIFY_STATE,
                   FALSE,
                   0)) {
        complete = true;
    } else {
        error = GetLastError();
    }
    std::vector<BYTE> payload =
        encode_trace_payload(lost_log_event, state.log_dir, state.dll64, state.dll32);
    if (!DetourCopyPayloadToProcess(
            process,
            kPhaseTracePayloadGuid,
            payload.data(),
            static_cast<DWORD>(payload.size()))) {
        error = GetLastError();
        complete = false;
    }
    return complete;
}

BOOL WINAPI create_helper_process_w(
    LPCWSTR lpApplicationName,
    LPWSTR lpCommandLine,
    LPSECURITY_ATTRIBUTES lpProcessAttributes,
    LPSECURITY_ATTRIBUTES lpThreadAttributes,
    BOOL bInheritHandles,
    DWORD dwCreationFlags,
    LPVOID lpEnvironment,
    LPCWSTR lpCurrentDirectory,
    LPSTARTUPINFOW lpStartupInfo,
    LPPROCESS_INFORMATION lpProcessInformation) {
    BOOL ok = CreateProcessW(
        lpApplicationName,
        lpCommandLine,
        lpProcessAttributes,
        lpThreadAttributes,
        bInheritHandles,
        dwCreationFlags,
        lpEnvironment,
        lpCurrentDirectory,
        lpStartupInfo,
        lpProcessInformation);
    if (ok && lpProcessInformation != nullptr && lpProcessInformation->hProcess != nullptr) {
        TracerState* state = g_state;
        if (state != nullptr) {
            // Without the event: the launcher lists a helper that cannot write
            // its line as an unknown process.
            std::vector<BYTE> payload =
                encode_trace_payload(nullptr, state->log_dir, state->dll64, state->dll32);
            DetourCopyPayloadToProcess(
                lpProcessInformation->hProcess,
                kPhaseTracePayloadGuid,
                payload.data(),
                static_cast<DWORD>(payload.size()));
        }
    }
    return ok;
}

void remember_child(TracerState* state, HANDLE process, const std::string& key);

BOOL WINAPI Hook_CreateProcessInternalW(
    HANDLE hToken,
    LPCWSTR lpApplicationName,
    LPWSTR lpCommandLine,
    LPSECURITY_ATTRIBUTES lpProcessAttributes,
    LPSECURITY_ATTRIBUTES lpThreadAttributes,
    BOOL bInheritHandles,
    DWORD dwCreationFlags,
    LPVOID lpEnvironment,
    LPCWSTR lpCurrentDirectory,
    LPSTARTUPINFOW lpStartupInfo,
    LPPROCESS_INFORMATION lpProcessInformation,
    PHANDLE hNewToken) {
    if (is_in_hook()) {
        return g_real_create_process_internal_w(
            hToken,
            lpApplicationName,
            lpCommandLine,
            lpProcessAttributes,
            lpThreadAttributes,
            bInheritHandles,
            dwCreationFlags,
            lpEnvironment,
            lpCurrentDirectory,
            lpStartupInfo,
            lpProcessInformation,
            hNewToken);
    }

    HookGuard guard;
    PROCESS_INFORMATION local_pi = {};
    LPPROCESS_INFORMATION pi = (lpProcessInformation != nullptr) ? lpProcessInformation : &local_pi;

    BOOL ok = g_real_create_process_internal_w(
        hToken,
        lpApplicationName,
        lpCommandLine,
        lpProcessAttributes,
        lpThreadAttributes,
        bInheritHandles,
        dwCreationFlags | CREATE_SUSPENDED,
        lpEnvironment,
        lpCurrentDirectory,
        lpStartupInfo,
        pi,
        hNewToken);
    DWORD saved_error = GetLastError();

    if (!ok) {
        SetLastError(saved_error);
        return FALSE;
    }

    TracerState* state = g_state;
    if (state != nullptr) {
        bool injected = false;
        DWORD inject_err = ERROR_INVALID_PARAMETER;
        DWORD helper_err = NO_ERROR;
        if (!state->self_dll_ansi.empty()) {
            LPCSTR dlls[1] = {state->self_dll_ansi.c_str()};
            injected = add_tracer_dll(pi->hProcess, dlls[0], inject_err);
            if (!injected) {
                // A process with other bits than this one: rundll32.exe with
                // those bits adds the other DLL.
                SetLastError(NO_ERROR);
                injected = DetourProcessViaHelperDllsW(
                               pi->dwProcessId,
                               1,
                               dlls,
                               create_helper_process_w) != FALSE;
                helper_err = GetLastError();
            }
        }
        DWORD settings_err = NO_ERROR;
        bool ready = injected && copy_trace_settings(*state, pi->hProcess, settings_err);

        // `C <process> [ready] <image path>`, written before the child runs.
        // `ready`: the child has the DLL and its settings, so it logs all it
        // does; without a log it was ended before its first own instruction.
        // Else a reason with the same program says what it lacks.
        std::string image = process_image_utf8(pi->hProcess);
        std::string key = process_key(pi->dwProcessId, pi->hProcess);
        std::string lines = "C " + key;
        if (ready) {
            lines += " ready";
        }
        if (!image.empty()) {
            lines += ' ' + image;
        }
        lines += '\n';
        if (!ready) {
            lines += "U child " + std::to_string(pi->dwProcessId);
            if (!image.empty()) {
                lines += " (" + image + ')';
            }
            if (!injected) {
                lines += " could not get tracer DLL (error " + std::to_string(inject_err) +
                    ", helper error " + std::to_string(helper_err) + ")\n";
            } else {
                lines += " could not get the tracer settings (error " +
                    std::to_string(settings_err) + ")\n";
            }
        }
        write_raw_line(lines);
        if (ready) {
            remember_child(state, pi->hProcess, key);
        }
    }

    if ((dwCreationFlags & CREATE_SUSPENDED) == 0 && pi->hThread != nullptr) {
        ResumeThread(pi->hThread);
    }

    if (lpProcessInformation == nullptr) {
        if (local_pi.hThread != nullptr) {
            CloseHandle(local_pi.hThread);
        }
        if (local_pi.hProcess != nullptr) {
            CloseHandle(local_pi.hProcess);
        }
    }

    SetLastError(saved_error);
    return TRUE;
}

// Vitest gives each worker process a number, in a message after its start, and
// the worker sets this variable to it (DEC-084). A child inherits the variable
// but does not set it.
constexpr wchar_t kWorkerNumberVariable[] = L"VITEST_WORKER_ID";

// Writes `V <pid> <value>` once for each value the variable gets, so that the
// parser knows which test file this process ran. No other variable is logged:
// it could hold a secret.
BOOL WINAPI Hook_SetEnvironmentVariableW(LPCWSTR lpName, LPCWSTR lpValue) {
    if (is_in_hook()) {
        return g_real_set_environment_variable_w(lpName, lpValue);
    }

    HookGuard guard;
    BOOL ok = g_real_set_environment_variable_w(lpName, lpValue);
    DWORD saved_error = GetLastError();

    // Without a value the variable was deleted.
    if (ok && lpName != nullptr && lpValue != nullptr &&
        _wcsicmp(lpName, kWorkerNumberVariable) == 0) {
        std::wstring text = std::to_wstring(GetCurrentProcessId()) + L' ' + lpValue;
        // A control character would end the log line early.
        std::replace_if(
            text.begin(), text.end(), [](wchar_t ch) { return ch < 0x20; }, L'?');
        record_path_event('V', text);
    }

    SetLastError(saved_error);
    return ok;
}

HANDLE open_pid_log_handle(const std::wstring& log_dir) {
    if (log_dir.empty()) {
        return INVALID_HANDLE_VALUE;
    }

    DWORD pid = GetCurrentProcessId();
    wchar_t file_name[64];
    swprintf_s(file_name, L"%lu.log", static_cast<unsigned long>(pid));

    std::wstring log_path = log_dir;
    if (!log_path.empty() && log_path.back() != L'\\' && log_path.back() != L'/') {
        log_path.push_back(L'\\');
    }
    log_path.append(file_name);

    return CreateFileW(
        log_path.c_str(),
        FILE_APPEND_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
}

bool open_process_log(TracerState* state) {
    state->log_file = open_pid_log_handle(state->log_dir);
    return state->log_file != INVALID_HANDLE_VALUE;
}

void write_helper_marker() {
    TraceSettings settings;
    if (!load_trace_settings(settings)) {
        return;
    }
    HANDLE file = open_pid_log_handle(settings.log_dir);
    if (file == INVALID_HANDLE_VALUE) {
        return;
    }
    std::string line = "H " + process_key(GetCurrentProcessId(), GetCurrentProcess()) + '\n';
    write_all_to_handle(file, line.data(), line.size());
    CloseHandle(file);
}

// Writes `P <process> <parent> <image path>`. The parent may have ended by now,
// and its ID may even name a newer process: the parser sees that from the time.
void write_process_header() {
    DWORD ppid = get_parent_pid();
    HANDLE parent = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, ppid);
    std::wstring exe = get_module_path(nullptr);

    std::string line = "P " + process_key(GetCurrentProcessId(), GetCurrentProcess()) + ' ' +
        process_key(ppid, parent) + ' ';
    if (parent != nullptr) {
        CloseHandle(parent);
    }
    line.append(wide_to_utf8(exe.data(), static_cast<int>(exe.size())));
    line.push_back('\n');
    write_raw_line(line);
}

// A listener.dart is about 3 KB; a file above this size is not one.
constexpr LONGLONG kMaxListenerBytes = 64 * 1024;

bool is_flutter_tester(const std::wstring& exe) {
    size_t slash = exe.find_last_of(L"\\/");
    size_t name = (slash == std::wstring::npos) ? 0 : slash + 1;
    return _wcsicmp(exe.c_str() + name, L"flutter_tester.exe") == 0;
}

// The arguments of a command line without the program name, split by the rules
// of the C runtime. CommandLineToArgvW does the same, but it is in shell32.dll,
// which must not be loaded from DllMain.
std::vector<std::wstring> split_arguments(const wchar_t* p) {
    auto is_blank = [](wchar_t ch) { return ch == L' ' || ch == L'\t'; };

    // In the program name a backslash is always an ordinary character.
    bool in_quotes = false;
    while (*p != L'\0' && (in_quotes || !is_blank(*p))) {
        if (*p == L'"') {
            in_quotes = !in_quotes;
        }
        ++p;
    }

    std::vector<std::wstring> arguments;
    for (;;) {
        while (is_blank(*p)) {
            ++p;
        }
        if (*p == L'\0') {
            return arguments;
        }
        arguments.emplace_back();
        std::wstring& out = arguments.back();
        in_quotes = false;
        while (*p != L'\0' && (in_quotes || !is_blank(*p))) {
            size_t backslashes = 0;
            while (*p == L'\\') {
                ++backslashes;
                ++p;
            }
            if (*p != L'"') {
                out.append(backslashes, L'\\');
                if (*p != L'\0' && (in_quotes || !is_blank(*p))) {
                    out.push_back(*p);
                    ++p;
                }
                continue;
            }
            // Before a quote two backslashes mean one, and a single one left
            // over makes the quote an ordinary character.
            out.append(backslashes / 2, L'\\');
            if (backslashes % 2 != 0) {
                out.push_back(L'"');
            } else if (in_quotes && p[1] == L'"') {
                out.push_back(L'"');
                ++p;
            } else {
                in_quotes = !in_quotes;
            }
            ++p;
        }
    }
}

bool is_system_where(const std::wstring& exe) {
    wchar_t root[MAX_PATH];
    // SystemRoot as Windows has it; the environment variable can be changed.
    UINT len = GetSystemWindowsDirectoryW(root, MAX_PATH);
    if (len == 0 || len >= MAX_PATH) {
        return false;
    }
    std::wstring folder(root, len);
    if (folder.back() != L'\\') {
        folder.push_back(L'\\');
    }
    return _wcsicmp(exe.c_str(), (folder + L"System32\\where.exe").c_str()) == 0 ||
        _wcsicmp(exe.c_str(), (folder + L"SysWOW64\\where.exe").c_str()) == 0;
}

// The names in the arguments of where.exe when they are all plain: no wildcard,
// no folder, no `$variable:` and no switch but /Q, /F and /T, which change only
// what it prints. Empty for all others, for which the whole folder counts.
std::vector<std::wstring> plain_where_names(const std::vector<std::wstring>& arguments) {
    std::vector<std::wstring> names;
    for (const std::wstring& argument : arguments) {
        if (_wcsicmp(argument.c_str(), L"/Q") == 0 || _wcsicmp(argument.c_str(), L"/F") == 0 ||
            _wcsicmp(argument.c_str(), L"/T") == 0) {
            continue;
        }
        // `-` can start a switch too, and Win32 drops a dot or blank at the end.
        // The other signs cannot be in a file name or mean more in a pattern.
        bool is_plain = !argument.empty() && argument.front() != L'-' &&
            argument.back() != L'.' && argument.back() != L' ' &&
            argument.find_first_of(L"$:\\/*?<>\"|") == std::wstring::npos &&
            std::none_of(
                argument.begin(), argument.end(), [](wchar_t ch) { return ch < 0x20; });
        if (!is_plain) {
            return {};
        }
        names.push_back(argument);
    }
    return names;
}

// Remembers what this process looks for when it is the where.exe of Windows (see
// handle_directory_query). Call this before attach_hooks.
void read_where_names(TracerState* state) {
    try {
        if (is_system_where(get_module_path(nullptr))) {
            state->where_names = plain_where_names(split_arguments(GetCommandLineW()));
        }
    } catch (...) {
        // Out of memory: whole folders are logged, which is always right.
    }
}

// Reads a UTF-8 file of at most kMaxListenerBytes. It shares every access, so
// flutter test can delete the file at any time.
bool read_listener(const std::wstring& path, std::string& out) {
    HANDLE file = CreateFileW(
        path.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        return false;
    }
    LARGE_INTEGER size = {};
    bool ok = GetFileType(file) == FILE_TYPE_DISK && GetFileSizeEx(file, &size) &&
        size.QuadPart > 0 && size.QuadPart <= kMaxListenerBytes;
    if (ok) {
        out.assign(static_cast<size_t>(size.QuadPart), '\0');
        size_t filled = 0;
        while (ok && filled < out.size()) {
            DWORD read = 0;
            ok = ReadFile(
                     file,
                     &out[filled],
                     static_cast<DWORD>(out.size() - filled),
                     &read,
                     nullptr) &&
                read > 0;
            filled += read;
        }
    }
    CloseHandle(file);
    return ok &&
        MultiByteToWideChar(
            CP_UTF8,
            MB_ERR_INVALID_CHARS,
            out.data(),
            static_cast<int>(out.size()),
            nullptr,
            0) > 0;
}

// The URI in the line `import '<uri>' as test;`, which flutter test writes for
// the one test file a listener.dart runs. Returns false when there is no such
// line or more than one.
bool find_test_import(const std::string& text, std::string& uri) {
    constexpr char kPrefix[] = "import '";
    constexpr char kSuffix[] = "' as test;";
    constexpr size_t kPrefixLen = sizeof(kPrefix) - 1;
    constexpr size_t kSuffixLen = sizeof(kSuffix) - 1;

    size_t found = 0;
    size_t start = 0;
    while (start < text.size()) {
        size_t end = text.find('\n', start);
        if (end == std::string::npos) {
            end = text.size();
        }
        size_t len = end - start;
        if (len > 0 && text[start + len - 1] == '\r') {
            --len;
        }
        if (len > kPrefixLen + kSuffixLen &&
            text.compare(start, kPrefixLen, kPrefix) == 0 &&
            text.compare(start + len - kSuffixLen, kSuffixLen, kSuffix) == 0) {
            ++found;
            uri = text.substr(start + kPrefixLen, len - kPrefixLen - kSuffixLen);
        }
        start = end + 1;
    }
    return found == 1;
}

// Writes `T <pid> <uri>` when this process is a flutter_tester.exe: the test
// file it runs (DEC-078). flutter test starts one tester per test file, with
// <folder>\listener.dart.dill as the last argument, and deletes the folder when
// the file is finished, so it must be read here. Any problem writes no line;
// the parser then does not split the run.
//
// Call this before attach_hooks, so that the read is not in the log.
void write_test_file_line() {
    try {
        if (!is_flutter_tester(get_module_path(nullptr))) {
            return;
        }
        std::vector<std::wstring> arguments = split_arguments(GetCommandLineW());
        if (arguments.empty()) {
            return;
        }
        std::wstring path = arguments.back();
        constexpr wchar_t kDill[] = L".dill";
        constexpr size_t kDillLen = sizeof(kDill) / sizeof(kDill[0]) - 1;
        if (path.size() <= kDillLen ||
            _wcsicmp(path.c_str() + path.size() - kDillLen, kDill) != 0) {
            return;
        }
        path.resize(path.size() - kDillLen);

        std::string text;
        std::string uri;
        if (!read_listener(path, text) || !find_test_import(text, uri)) {
            return;
        }
        char prefix[32];
        sprintf_s(prefix, "T %lu ", static_cast<unsigned long>(GetCurrentProcessId()));
        write_raw_line(prefix + uri + '\n');
    } catch (...) {
        // Out of memory: the traced process must not notice.
    }
}

// Logs `X <process> <exit code>` for each child that has ended. The launcher
// sees a process enter the job, but one that is killed at once can be gone before
// the launcher opens it, and then nothing else tells that it ended (T-413).
void log_ended_children_locked(TracerState* state) {
    size_t kept = 0;
    for (size_t i = 0; i < state->children.size(); ++i) {
        DWORD exit_code = STILL_ACTIVE;
        HANDLE child = state->children[i].first;
        if (GetExitCodeProcess(child, &exit_code) && exit_code == STILL_ACTIVE) {
            if (kept != i) {
                state->children[kept] = std::move(state->children[i]);
            }
            ++kept;
            continue;
        }
        if (exit_code != STILL_ACTIVE) {
            std::string line =
                "X " + state->children[i].second + ' ' + std::to_string(exit_code) + '\n';
            write_log_line_locked(state, line.data(), line.size());
        }
        CloseHandle(child);
    }
    state->children.resize(kept);
}

// Keeps a handle of `process`, which its `C` line calls `key`, and logs the
// children that have ended by now, so that their handles do not pile up.
void remember_child(TracerState* state, HANDLE process, const std::string& key) {
    HANDLE own = GetCurrentProcess();
    HANDLE copy = nullptr;
    if (!state->cs_initialized ||
        !DuplicateHandle(own, process, own, &copy, PROCESS_QUERY_LIMITED_INFORMATION, FALSE, 0)) {
        return;
    }
    EnterCriticalSection(&state->log_cs);
    log_ended_children_locked(state);
    state->children.emplace_back(copy, key);
    LeaveCriticalSection(&state->log_cs);
}

// The `E` line is for information only: a killed process never writes it, and
// its log is still complete (see write_log_line_locked).
void write_end_marker(TracerState* state, bool use_try_lock) {
    if (state == nullptr || state->log_file == INVALID_HANDLE_VALUE) {
        return;
    }
    char end_line[64];
    int len = sprintf_s(end_line, "E %lu\n", static_cast<unsigned long>(GetCurrentProcessId()));
    if (len <= 0) {
        return;
    }
    if (use_try_lock) {
        if (state->cs_initialized && TryEnterCriticalSection(&state->log_cs)) {
            log_ended_children_locked(state);
            write_log_line_locked(state, end_line, static_cast<size_t>(len));
            LeaveCriticalSection(&state->log_cs);
        } else {
            write_log_line_locked(state, end_line, static_cast<size_t>(len));
        }
    } else {
        if (state->cs_initialized) {
            EnterCriticalSection(&state->log_cs);
            log_ended_children_locked(state);
            write_log_line_locked(state, end_line, static_cast<size_t>(len));
            LeaveCriticalSection(&state->log_cs);
        } else {
            write_log_line_locked(state, end_line, static_cast<size_t>(len));
        }
    }
}

// Finds an export of kernelbase.dll, which kernel32.dll only passes calls on to,
// or of kernel32.dll itself where kernelbase.dll does not have it.
FARPROC find_kernel_export(const char* name) {
    for (const wchar_t* dll : {L"kernelbase.dll", L"kernel32.dll"}) {
        HMODULE module = GetModuleHandleW(dll);
        FARPROC found = (module != nullptr) ? GetProcAddress(module, name) : nullptr;
        if (found != nullptr) {
            return found;
        }
    }
    return nullptr;
}

void attach_hooks() {
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    if (ntdll == nullptr) {
        return;
    }

    g_real_nt_create_file =
        reinterpret_cast<PFN_NtCreateFile>(GetProcAddress(ntdll, "NtCreateFile"));
    g_real_nt_open_file =
        reinterpret_cast<PFN_NtOpenFile>(GetProcAddress(ntdll, "NtOpenFile"));
    g_real_nt_query_attributes_file = reinterpret_cast<PFN_NtQueryAttributesFile>(
        GetProcAddress(ntdll, "NtQueryAttributesFile"));
    g_real_nt_query_full_attributes_file = reinterpret_cast<PFN_NtQueryFullAttributesFile>(
        GetProcAddress(ntdll, "NtQueryFullAttributesFile"));
    // Not exported on older Windows; hooked when present.
    g_real_nt_query_information_by_name = reinterpret_cast<PFN_NtQueryInformationByName>(
        GetProcAddress(ntdll, "NtQueryInformationByName"));
    g_real_nt_set_information_file = reinterpret_cast<PFN_NtSetInformationFile>(
        GetProcAddress(ntdll, "NtSetInformationFile"));
    g_real_nt_query_directory_file = reinterpret_cast<PFN_NtQueryDirectoryFile>(
        GetProcAddress(ntdll, "NtQueryDirectoryFile"));
    g_real_nt_query_directory_file_ex = reinterpret_cast<PFN_NtQueryDirectoryFileEx>(
        GetProcAddress(ntdll, "NtQueryDirectoryFileEx"));

    g_real_create_process_internal_w = reinterpret_cast<PFN_CreateProcessInternalW>(
        find_kernel_export("CreateProcessInternalW"));
    g_real_set_environment_variable_w = reinterpret_cast<PFN_SetEnvironmentVariableW>(
        find_kernel_export("SetEnvironmentVariableW"));

    DetourTransactionBegin();
    DetourUpdateThread(GetCurrentThread());

    if (g_real_nt_create_file != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_create_file),
            reinterpret_cast<PVOID>(Hook_NtCreateFile));
    }
    if (g_real_nt_open_file != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_open_file),
            reinterpret_cast<PVOID>(Hook_NtOpenFile));
    }
    if (g_real_nt_query_attributes_file != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_attributes_file),
            reinterpret_cast<PVOID>(Hook_NtQueryAttributesFile));
    }
    if (g_real_nt_query_full_attributes_file != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_full_attributes_file),
            reinterpret_cast<PVOID>(Hook_NtQueryFullAttributesFile));
    }
    if (g_real_nt_query_information_by_name != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_information_by_name),
            reinterpret_cast<PVOID>(Hook_NtQueryInformationByName));
    }
    if (g_real_nt_set_information_file != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_set_information_file),
            reinterpret_cast<PVOID>(Hook_NtSetInformationFile));
    }
    if (g_real_nt_query_directory_file != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_directory_file),
            reinterpret_cast<PVOID>(Hook_NtQueryDirectoryFile));
    }
    if (g_real_nt_query_directory_file_ex != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_directory_file_ex),
            reinterpret_cast<PVOID>(Hook_NtQueryDirectoryFileEx));
    }
    if (g_real_create_process_internal_w != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_create_process_internal_w),
            reinterpret_cast<PVOID>(Hook_CreateProcessInternalW));
    }
    if (g_real_set_environment_variable_w != nullptr) {
        DetourAttach(
            reinterpret_cast<PVOID*>(&g_real_set_environment_variable_w),
            reinterpret_cast<PVOID>(Hook_SetEnvironmentVariableW));
    }

    if (DetourTransactionCommit() == NO_ERROR) {
        g_hooked = true;
    }
}

void detach_hooks() {
    if (!g_hooked) {
        return;
    }
    DetourTransactionBegin();
    DetourUpdateThread(GetCurrentThread());

    if (g_real_nt_create_file != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_create_file),
            reinterpret_cast<PVOID>(Hook_NtCreateFile));
    }
    if (g_real_nt_open_file != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_open_file),
            reinterpret_cast<PVOID>(Hook_NtOpenFile));
    }
    if (g_real_nt_query_attributes_file != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_attributes_file),
            reinterpret_cast<PVOID>(Hook_NtQueryAttributesFile));
    }
    if (g_real_nt_query_full_attributes_file != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_full_attributes_file),
            reinterpret_cast<PVOID>(Hook_NtQueryFullAttributesFile));
    }
    if (g_real_nt_query_information_by_name != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_information_by_name),
            reinterpret_cast<PVOID>(Hook_NtQueryInformationByName));
    }
    if (g_real_nt_set_information_file != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_set_information_file),
            reinterpret_cast<PVOID>(Hook_NtSetInformationFile));
    }
    if (g_real_nt_query_directory_file != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_directory_file),
            reinterpret_cast<PVOID>(Hook_NtQueryDirectoryFile));
    }
    if (g_real_nt_query_directory_file_ex != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_nt_query_directory_file_ex),
            reinterpret_cast<PVOID>(Hook_NtQueryDirectoryFileEx));
    }
    if (g_real_create_process_internal_w != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_create_process_internal_w),
            reinterpret_cast<PVOID>(Hook_CreateProcessInternalW));
    }
    if (g_real_set_environment_variable_w != nullptr) {
        DetourDetach(
            reinterpret_cast<PVOID*>(&g_real_set_environment_variable_w),
            reinterpret_cast<PVOID>(Hook_SetEnvironmentVariableW));
    }

    DetourTransactionCommit();
    g_hooked = false;
}

}  // namespace

BOOL WINAPI DllMain(HINSTANCE hinstDLL, DWORD fdwReason, LPVOID lpvReserved) {
    if (DetourIsHelperProcess()) {
        if (fdwReason == DLL_PROCESS_ATTACH) {
            write_helper_marker();
        }
        return TRUE;
    }

    switch (fdwReason) {
        case DLL_PROCESS_ATTACH: {
            DisableThreadLibraryCalls(hinstDLL);
            DetourRestoreAfterWith();
            g_tls_index = TlsAlloc();
            set_in_hook(true);

            TraceSettings settings;
            bool has_settings = load_trace_settings(settings);
            bool has_log = false;

            TracerState* state = new (std::nothrow) TracerState();
            if (state != nullptr) {
                InitializeCriticalSection(&state->log_cs);
                state->cs_initialized = true;
                g_state = state;

                if (has_settings) {
                    state->lost_log_event = settings.lost_log_event;
                    state->log_dir = settings.log_dir;
                    state->dll64 = settings.dll64;
                    state->dll32 = settings.dll32;
#ifdef _WIN64
                    const std::wstring& configured_dll = state->dll64;
#else
                    const std::wstring& configured_dll = state->dll32;
#endif
                    std::wstring self_dll =
                        !configured_dll.empty() ? configured_dll : get_module_path(hinstDLL);
                    state->self_dll_ansi = wide_to_ansi_path_preserving_filename(self_dll);

                    has_log = open_process_log(state);
                    if (has_log) {
                        write_process_header();
                        write_test_file_line();
                        read_where_names(state);
                        attach_hooks();
                    }
                }
            }
            if (has_settings && !has_log) {
                report_lost_log(settings.lost_log_event);
            }

            set_in_hook(false);
            break;
        }

        case DLL_PROCESS_DETACH: {
            set_in_hook(true);
            TracerState* state = g_state;
            if (state != nullptr) {
                InterlockedExchange(&state->detaching, 1);

                if (lpvReserved == nullptr) {
                    detach_hooks();
                    write_end_marker(state, false);

                    if (state->log_file != INVALID_HANDLE_VALUE) {
                        CloseHandle(state->log_file);
                        state->log_file = INVALID_HANDLE_VALUE;
                    }
                    if (state->cs_initialized) {
                        DeleteCriticalSection(&state->log_cs);
                        state->cs_initialized = false;
                    }
                    g_state = nullptr;
                    delete state;
                } else {
                    // Process is exiting: other threads have already been terminated by the OS.
                    write_end_marker(state, true);
                    if (state->log_file != INVALID_HANDLE_VALUE) {
                        CloseHandle(state->log_file);
                        state->log_file = INVALID_HANDLE_VALUE;
                    }
                }
            }

            if (lpvReserved == nullptr && g_tls_index != TLS_OUT_OF_INDEXES) {
                TlsFree(g_tls_index);
                g_tls_index = TLS_OUT_OF_INDEXES;
            }
            break;
        }

        default:
            break;
    }

    return TRUE;
}

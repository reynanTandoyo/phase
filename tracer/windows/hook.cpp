#include <windows.h>
#include <winternl.h>
#include <detours.h>

#include <cstdio>
#include <string>
#include <vector>

namespace {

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

typedef NTSTATUS(NTAPI* PFN_NtQueryInformationProcess)(
    HANDLE ProcessHandle,
    PROCESSINFOCLASS ProcessInformationClass,
    PVOID ProcessInformation,
    ULONG ProcessInformationLength,
    PULONG ReturnLength);

PFN_NtCreateFile g_real_nt_create_file = nullptr;
HANDLE g_log_file = INVALID_HANDLE_VALUE;
CRITICAL_SECTION g_log_cs;
bool g_cs_initialized = false;
bool g_hooked = false;
DWORD g_tls_index = TLS_OUT_OF_INDEXES;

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

void write_log_line(const std::string& line) {
    if (g_log_file == INVALID_HANDLE_VALUE || !g_cs_initialized) {
        return;
    }
    EnterCriticalSection(&g_log_cs);
    DWORD written = 0;
    WriteFile(
        g_log_file,
        line.data(),
        static_cast<DWORD>(line.size()),
        &written,
        nullptr);
    LeaveCriticalSection(&g_log_cs);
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

std::wstring get_exe_path() {
    std::vector<wchar_t> buf(1024);
    for (;;) {
        DWORD len = GetModuleFileNameW(nullptr, buf.data(), static_cast<DWORD>(buf.size()));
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

std::wstring normalize_dos_path(const wchar_t* raw, DWORD len) {
    if (len >= 8 && _wcsnicmp(raw, L"\\\\?\\UNC\\", 8) == 0) {
        std::wstring out = L"\\\\";
        out.append(raw + 8, len - 8);
        return out;
    }
    if (len >= 6 && wcsncmp(raw, L"\\\\?\\", 4) == 0 && raw[5] == L':') {
        return std::wstring(raw + 4, len - 4);
    }
    return std::wstring(raw, len);
}

bool get_handle_path(HANDLE handle, std::wstring& out) {
    wchar_t stack_buf[1024];
    DWORD len = GetFinalPathNameByHandleW(
        handle,
        stack_buf,
        static_cast<DWORD>(sizeof(stack_buf) / sizeof(stack_buf[0])),
        FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    if (len == 0) {
        return false;
    }
    if (len < static_cast<DWORD>(sizeof(stack_buf) / sizeof(stack_buf[0]))) {
        out = normalize_dos_path(stack_buf, len);
        return true;
    }
    std::vector<wchar_t> heap_buf(static_cast<size_t>(len) + 1);
    DWORD len2 = GetFinalPathNameByHandleW(
        handle,
        heap_buf.data(),
        static_cast<DWORD>(heap_buf.size()),
        FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    if (len2 == 0 || len2 >= heap_buf.size()) {
        return false;
    }
    out = normalize_dos_path(heap_buf.data(), len2);
    return true;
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

    set_in_hook(true);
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

    if (NT_SUCCESS(status) && FileHandle != nullptr && *FileHandle != nullptr &&
        *FileHandle != INVALID_HANDLE_VALUE) {
        std::wstring path;
        if (get_handle_path(*FileHandle, path) && !path.empty()) {
            std::string utf8 = wide_to_utf8(path.data(), static_cast<int>(path.size()));
            if (!utf8.empty()) {
                std::string line;
                line.reserve(utf8.size() + 3);
                line.append("O ");
                line.append(utf8);
                line.push_back('\n');
                write_log_line(line);
            }
        }
    }

    SetLastError(saved_error);
    set_in_hook(false);
    return status;
}

bool open_process_log() {
    wchar_t dir_buf[4096];
    DWORD dir_len = GetEnvironmentVariableW(
        L"PHASE_TRACE_DIR",
        dir_buf,
        static_cast<DWORD>(sizeof(dir_buf) / sizeof(dir_buf[0])));
    if (dir_len == 0 || dir_len >= static_cast<DWORD>(sizeof(dir_buf) / sizeof(dir_buf[0]))) {
        return false;
    }

    DWORD pid = GetCurrentProcessId();
    wchar_t file_name[64];
    swprintf_s(file_name, L"%lu.log", static_cast<unsigned long>(pid));

    std::wstring log_path(dir_buf, dir_len);
    if (!log_path.empty() && log_path.back() != L'\\' && log_path.back() != L'/') {
        log_path.push_back(L'\\');
    }
    log_path.append(file_name);

    g_log_file = CreateFileW(
        log_path.c_str(),
        FILE_APPEND_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    return g_log_file != INVALID_HANDLE_VALUE;
}

void write_process_header() {
    DWORD pid = GetCurrentProcessId();
    DWORD ppid = get_parent_pid();
    std::wstring exe = get_exe_path();
    std::string exe_utf8 = wide_to_utf8(exe.data(), static_cast<int>(exe.size()));

    char prefix[64];
    sprintf_s(
        prefix,
        "P %lu %lu ",
        static_cast<unsigned long>(pid),
        static_cast<unsigned long>(ppid));
    std::string line(prefix);
    line.append(exe_utf8);
    line.push_back('\n');
    write_log_line(line);
}

void attach_hooks() {
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    if (ntdll == nullptr) {
        return;
    }
    g_real_nt_create_file =
        reinterpret_cast<PFN_NtCreateFile>(GetProcAddress(ntdll, "NtCreateFile"));
    if (g_real_nt_create_file == nullptr) {
        return;
    }

    DetourTransactionBegin();
    DetourUpdateThread(GetCurrentThread());
    DetourAttach(
        reinterpret_cast<PVOID*>(&g_real_nt_create_file),
        reinterpret_cast<PVOID>(Hook_NtCreateFile));
    if (DetourTransactionCommit() == NO_ERROR) {
        g_hooked = true;
    }
}

void detach_hooks() {
    if (!g_hooked || g_real_nt_create_file == nullptr) {
        return;
    }
    DetourTransactionBegin();
    DetourUpdateThread(GetCurrentThread());
    DetourDetach(
        reinterpret_cast<PVOID*>(&g_real_nt_create_file),
        reinterpret_cast<PVOID>(Hook_NtCreateFile));
    DetourTransactionCommit();
    g_hooked = false;
}

}  // namespace

BOOL WINAPI DllMain(HINSTANCE hinstDLL, DWORD fdwReason, LPVOID lpvReserved) {
    if (DetourIsHelperProcess()) {
        return TRUE;
    }

    switch (fdwReason) {
        case DLL_PROCESS_ATTACH:
            DisableThreadLibraryCalls(hinstDLL);
            DetourRestoreAfterWith();
            g_tls_index = TlsAlloc();
            InitializeCriticalSection(&g_log_cs);
            g_cs_initialized = true;
            set_in_hook(true);
            if (open_process_log()) {
                write_process_header();
                attach_hooks();
            }
            set_in_hook(false);
            break;

        case DLL_PROCESS_DETACH:
            set_in_hook(true);
            if (lpvReserved == nullptr) {
                detach_hooks();
            }
            if (g_log_file != INVALID_HANDLE_VALUE) {
                CloseHandle(g_log_file);
                g_log_file = INVALID_HANDLE_VALUE;
            }
            if (g_cs_initialized) {
                DeleteCriticalSection(&g_log_cs);
                g_cs_initialized = false;
            }
            if (g_tls_index != TLS_OUT_OF_INDEXES) {
                TlsFree(g_tls_index);
                g_tls_index = TLS_OUT_OF_INDEXES;
            }
            break;

        default:
            break;
    }

    return TRUE;
}

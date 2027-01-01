#include "..\sdk\anthem_plugin.h"
#include <string.h>
#include <wchar.h>
#include <windows.h>

static int enabled = 0;
static int settings_loaded = 0;
static wchar_t settings_path[32768];

static int ensure_directory(const wchar_t *path) {
    DWORD attributes;
    if (CreateDirectoryW(path, NULL)) return 1;
    if (GetLastError() != ERROR_ALREADY_EXISTS) return 0;
    attributes = GetFileAttributesW(path);
    return attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY);
}

static int load_settings(void) {
    wchar_t appdata[32768];
    wchar_t folder[32768];
    DWORD length, read_count;
    char data[2];
    HANDLE file;
    if (settings_loaded) return 1;
    length = GetEnvironmentVariableW(L"APPDATA", appdata, 32768);
    if (length == 0 || length >= 32768) return 0;
    if (wcslen(appdata) + wcslen(L"\\AnthemModLoader\\plugin-data\\hello-plugin\\settings.txt") >= 32768)
        return 0;
    if (swprintf_s(folder, 32768, L"%ls\\AnthemModLoader", appdata) < 0 ||
        !ensure_directory(folder)) return 0;
    if (swprintf_s(folder, 32768, L"%ls\\AnthemModLoader\\plugin-data", appdata) < 0 ||
        !ensure_directory(folder)) return 0;
    if (swprintf_s(folder, 32768, L"%ls\\AnthemModLoader\\plugin-data\\hello-plugin", appdata) < 0 ||
        !ensure_directory(folder)) return 0;
    if (swprintf_s(settings_path, 32768, L"%ls\\settings.txt", folder) < 0) return 0;
    file = CreateFileW(settings_path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
                       FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) {
        if (GetLastError() != ERROR_FILE_NOT_FOUND) return 0;
        settings_loaded = 1;
        return 1;
    }
    if (!ReadFile(file, data, sizeof(data), &read_count, NULL)) {
        CloseHandle(file);
        return 0;
    }
    if (!CloseHandle(file) || read_count != 1 || (data[0] != '0' && data[0] != '1')) return 0;
    enabled = data[0] == '1';
    settings_loaded = 1;
    return 1;
}

static int save_settings(int value) {
    wchar_t temporary[32768];
    DWORD written, attempt;
    char data = value ? '1' : '0';
    HANDLE file = INVALID_HANDLE_VALUE;
    if (!load_settings()) return 0;
    if (wcslen(settings_path) + 32 >= 32768) return 0;
    for (attempt = 0; attempt < 100; ++attempt) {
        if (swprintf_s(temporary, 32768, L"%ls.%lu.%lu.tmp", settings_path,
                       (unsigned long)GetCurrentProcessId(), (unsigned long)attempt) < 0) return 0;
        file = CreateFileW(temporary, GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
        if (file != INVALID_HANDLE_VALUE) break;
        if (GetLastError() != ERROR_FILE_EXISTS) return 0;
    }
    if (file == INVALID_HANDLE_VALUE) return 0;
    if (!WriteFile(file, &data, 1, &written, NULL) || written != 1 || !FlushFileBuffers(file)) {
        CloseHandle(file);
        DeleteFileW(temporary);
        return 0;
    }
    if (!CloseHandle(file) || !MoveFileExW(temporary, settings_path,
                                           MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        DeleteFileW(temporary);
        return 0;
    }
    enabled = value;
    return 1;
}

static const char *invoke(const char *request) {
    if (strstr(request, "\"method\":\"contributions\"")) {
        return "{\"tabs\":[{\"id\":\"hello\",\"label\":\"Hello Plugin\"}],"
               "\"settings\":[{\"id\":\"settings\",\"label\":\"Hello settings\"}],"
               "\"actions\":["
               "{\"id\":\"toolbar\",\"label\":\"Hello toolbar\",\"surface\":\"installed_toolbar\"},"
               "{\"id\":\"game\",\"label\":\"Hello game\",\"surface\":\"installed_game\"},"
               "{\"id\":\"detail\",\"label\":\"Hello detail\",\"surface\":\"installed_detail\"},"
               "{\"id\":\"installed_menu\",\"label\":\"Hello installed menu\",\"surface\":\"installed_context\"},"
               "{\"id\":\"shop_menu\",\"label\":\"Hello shop menu\",\"surface\":\"shop_context\"},"
               "{\"id\":\"installed_req\",\"label\":\"Hello requirement\",\"surface\":\"installed_requirements\"},"
               "{\"id\":\"shop_req\",\"label\":\"Hello requirement\",\"surface\":\"shop_requirements\"}],"
               "\"panels\":["
               "{\"id\":\"installed_info\",\"label\":\"Hello information\",\"surface\":\"installed_requirements\"},"
               "{\"id\":\"shop_info\",\"label\":\"Hello information\",\"surface\":\"shop_requirements\"}],"
               "\"themes\":[{\"id\":\"hello-theme\",\"label\":\"Hello Theme\","
               "\"layout\":\"compact\",\"colors\":{\"opacity\":100,"
               "\"accent\":[60,180,200],\"background\":[18,35,43]}}],"
               "\"languages\":[{\"id\":\"hello-language\",\"label\":\"Hello Language\","
               "\"translations\":{\"Settings\":\"Hello settings\","
               "\"Theme\":\"Hello theme\",\"Game version: {p0}\":\"Hello version: {p0}\"}}],"
               "\"fonts\":[{\"id\":\"hello-font\",\"label\":\"Hello Monospace\","
               "\"builtin\":\"monospace\"}],"
               "\"games\":[{\"id\":\"hello-game\",\"name\":\"Hello Game (example)\","
               "\"mods_folder\":\"hello-mods\",\"title_id\":\"DEADBEEF\"}]}";
    }
    if (strstr(request, "\"method\":\"render\"")) {
        if (strstr(request, "\"surface\":\"settings\"")) {
            if (!load_settings()) return "{\"error\":\"Could not load Hello Plugin settings\"}";
            return enabled
                ? "{\"widgets\":[{\"type\":\"checkbox\",\"id\":\"demo\","
                  "\"label\":\"Example checkbox\",\"value\":true}]}"
                : "{\"widgets\":[{\"type\":\"checkbox\",\"id\":\"demo\","
                  "\"label\":\"Example checkbox\",\"value\":false}]}";
        }
        if (strstr(request, "\"surface\":\"installed_requirements\"") ||
            strstr(request, "\"surface\":\"shop_requirements\"")) {
            return "{\"widgets\":[{\"type\":\"label\",\"text\":\"Example plugin information.\"}]}";
        }
        return "{\"widgets\":[{\"type\":\"heading\",\"text\":\"Hello Plugin\"},"
               "{\"type\":\"label\",\"text\":\"Hello from a native plugin.\"},"
               "{\"type\":\"button\",\"id\":\"hello\",\"label\":\"Say hello\"}]}";
    }
    if (strstr(request, "\"method\":\"event\"")) {
        if (strstr(request, "\"id\":\"demo\"")) {
            int value;
            if (strstr(request, "\"value\":true")) value = 1;
            else if (strstr(request, "\"value\":false")) value = 0;
            else return "{\"error\":\"Invalid checkbox value\"}";
            if (!save_settings(value)) return "{\"error\":\"Could not save Hello Plugin settings\"}";
            return "{}";
        }
        if (strstr(request, "\"id\":\"hello\"")) {
            return "{\"status\":\"Hello from the plugin!\"}";
        }
    }
    if (strstr(request, "\"method\":\"action\"")) {
        return "{\"status\":\"Hello from a plugin action!\"}";
    }
    return "{\"error\":\"Unsupported request\"}";
}

static const anthem_plugin_descriptor_v1 descriptor = {
    sizeof(anthem_plugin_descriptor_v1),
    ANTHEM_PLUGIN_ABI_VERSION,
    "hello-plugin",
    "Hello Plugin",
    "Anthem Mod Manager",
    "1.0.0",
    "example/hello-plugin",
    "A demonstration plugin for testing the plugin interface.",
    invoke
};

ANTHEM_PLUGIN_EXPORT const anthem_plugin_descriptor_v1 *anthem_plugin_v1(void) {
    return &descriptor;
}

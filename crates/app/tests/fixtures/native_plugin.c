#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <windows.h>
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <io.h>
#include <fcntl.h>

static unsigned char buffer[1 << 20];
static unsigned char tag;

static int read_frame(void) {
    uint32_t len;
    if (fread(&len, 4, 1, stdin) != 1 || len < 1 || len > sizeof(buffer)) return 0;
    if (fread(buffer, 1, len, stdin) != len) return 0;
    tag = buffer[0];
    memmove(buffer, buffer + 1, len - 1);
    buffer[len - 1] = 0;
    return 1;
}
static void write_frame(unsigned char kind, const void *body, uint32_t bytes) {
    uint32_t len = bytes + 1;
    fwrite(&len, 4, 1, stdout);
    fwrite(&kind, 1, 1, stdout);
    fwrite(body, 1, bytes, stdout);
    fflush(stdout);
}
static int sandbox(void) {
    DWORD bytes, is_sandbox = 0;
    HANDLE token = NULL;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) return 10;
    BOOL success = GetTokenInformation(token, TokenIsAppContainer, &is_sandbox, sizeof(is_sandbox), &bytes);
    CloseHandle(token);
    if (!success || !is_sandbox) return 11;
    if (GetEnvironmentVariableA("ARKE_PLUGIN_OUTSIDE", NULL, 0)) return 12;
    const char *path = strstr((const char *)buffer + 4, "\"probe_path\":\"");
    if (!path) return 13;
    path += strlen("\"probe_path\":\"");
    const char *end = strchr(path, '"');
    if (!end) return 14;
    wchar_t file[MAX_PATH];
    int count = MultiByteToWideChar(CP_UTF8, 0, path, (int)(end - path), file, MAX_PATH - 1);
    if (!count) return 15;
    file[count] = 0;
    for (int i = 0; i < count; ++i) if (file[i] == L'/') file[i] = L'\\';
    HANDLE read = CreateFileW(file, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    if (read != INVALID_HANDLE_VALUE) { CloseHandle(read); return 16; }
    if (GetLastError() != ERROR_ACCESS_DENIED) return 17;

    const char *port = strstr((const char *)buffer + 4, "\"probe_port\":");
    if (!port) return 18;
    WSADATA wsa;
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) return 19;
    SOCKET client = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (client == INVALID_SOCKET) return WSAGetLastError() == WSAEACCES ? 0 : 20;
    u_long nonblocking = 1;
    if (ioctlsocket(client, FIONBIO, &nonblocking) == SOCKET_ERROR) return 24;
    struct sockaddr_in addr = {0};
    addr.sin_family = AF_INET;
    addr.sin_port = htons((u_short)atoi(port + strlen("\"probe_port\":")));
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int result = connect(client, (struct sockaddr *)&addr, sizeof(addr));
    int error = WSAGetLastError();
    if (result == SOCKET_ERROR && error == WSAEWOULDBLOCK) {
        fd_set writable, errors;
        FD_ZERO(&writable);
        FD_ZERO(&errors);
        FD_SET(client, &writable);
        FD_SET(client, &errors);
        struct timeval timeout = {0, 750000};
        if (select(0, NULL, &writable, &errors, &timeout) == 0) error = WSAETIMEDOUT;
        else {
            int size = sizeof(error);
            if (getsockopt(client, SOL_SOCKET, SO_ERROR, (char *)&error, &size) == SOCKET_ERROR)
                error = WSAGetLastError();
            if (error == 0) result = 0;
        }
    }
    closesocket(client);
    WSACleanup();
    if (result != SOCKET_ERROR) return 21;
    return error == WSAEACCES || error == WSAETIMEDOUT ? 0 : error;
}
int main(void) {
    if (_setmode(_fileno(stdin), _O_BINARY) < 0 || _setmode(_fileno(stdout), _O_BINARY) < 0) return 2;
    const uint32_t version = 1;
    if (!read_frame() || tag != 1 || memcmp(buffer, &version, sizeof(version)) != 0) return 3;
    write_frame(1, &version, sizeof(version));
    while (read_frame()) {
        if (tag != 2) return 4;
        uint32_t event;
        memcpy(&event, buffer, 4);
        int32_t status = 0;
        if (event == 1) {
            status = sandbox();
        } else if (event == 2) {
            const char *body = (const char *)buffer + 4;
            if (strstr(body, "hang")) Sleep(20000);
            if (strstr(body, "crash")) ExitProcess(9);
            const char *base = strstr(body, "\"base\":");
            if (base) {
                char request[128];
                const uint64_t id = _strtoui64(base + strlen("\"base\":"), NULL, 10) + 1;
                const int size = snprintf(request, sizeof(request), "{\"id\":%llu,\"op\":\"capabilities\"}", (unsigned long long)id);
                write_frame(2, request, (uint32_t)size);
                if (!read_frame() || tag != 3 || buffer[0] != 0) status = 23;
            }
        }
        write_frame(3, &status, 4);
        if (status != 0) return status;
        if (event == 5) return 0;
    }
    return 0;
}

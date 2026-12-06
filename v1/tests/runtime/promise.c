// An external Win32 owner enters WM_RENDERFORMAT and never completes rendering.
#include <windows.h>
#include <stdio.h>

static void mark(const char *name) {
    FILE *f = fopen(name, "wb");
    if (!f) ExitProcess(1);
    fclose(f);
}

static LRESULT CALLBACK owner_proc(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == WM_RENDERFORMAT) {
        mark("requested");
        Sleep(INFINITE);
    }
    return DefWindowProcW(w, msg, wp, lp);
}

int main(void) {
    WNDCLASSW cls = {0};
    cls.lpfnWndProc = owner_proc;
    cls.hInstance = GetModuleHandleW(NULL);
    cls.lpszClassName = L"ClipboardRsAcceptanceOwner";
    if (!RegisterClassW(&cls)) return 1;
    HWND w = CreateWindowW(cls.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE,
                           NULL, cls.hInstance, NULL);
    if (!w || !OpenClipboard(w) || !EmptyClipboard()) return 1;
    SetClipboardData(CF_UNICODETEXT, NULL);
    if (!CloseClipboard() || !IsClipboardFormatAvailable(CF_UNICODETEXT)) return 1;
    mark("ready");
    MSG msg;
    while (GetMessageW(&msg, NULL, 0, 0) > 0) DispatchMessageW(&msg);
    return 0;
}

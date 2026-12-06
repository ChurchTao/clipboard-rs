// One synchronous native payload request at a time in a disposable process.
// The parent owns the session and all writes. Only this process may be killed
// when an external provider stops responding. All supported targets are LE.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { DATA, MISSING, CHANGED, TOO_LARGE, INVALID, NATIVE_ERROR };

static int respond(uint64_t status, uint64_t length, const void *bytes) {
    uint64_t header[] = {status, length};
    if (fwrite(header, sizeof(header), 1, stdout) != 1) return 0;
    if (bytes && length && fwrite(bytes, 1, (size_t)length, stdout) != length) return 0;
    return fflush(stdout) == 0;
}

#ifdef _WIN32
#include <windows.h>
#include <fcntl.h>
#include <io.h>

static DWORD WINAPI watch_parent(void *handle) {
    WaitForSingleObject(handle, INFINITE);
    ExitProcess(0);
}

static int setup(unsigned long pid) {
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
    HANDLE parent = OpenProcess(SYNCHRONIZE, FALSE, pid);
    if (!parent) return 0;
    HANDLE watch = CreateThread(NULL, 0, watch_parent, parent, 0, NULL);
    if (!watch) return 0;
    CloseHandle(watch);
    return 1;
}

static int read_data(uint64_t revision, uint64_t format, uint64_t limit, const char *name) {
    (void)name;
    while (!OpenClipboard(NULL)) {
        DWORD e = GetLastError();
        if (e != ERROR_ACCESS_DENIED) return respond(NATIVE_ERROR, e, NULL);
        Sleep(2);
    }
    unsigned status = DATA;
    size_t size = 0;
    void *copy = NULL;
    if (revision && GetClipboardSequenceNumber() != revision) {
        status = CHANGED;
    } else if (!IsClipboardFormatAvailable((UINT)format)) {
        status = MISSING;
    } else {
        HANDLE memory = GetClipboardData((UINT)format);
        size = memory ? GlobalSize(memory) : 0;
        if (!size) status = INVALID;
        else if ((uint64_t)size > limit) status = TOO_LARGE;
        else {
            void *ptr = GlobalLock(memory);
            if (!ptr) status = INVALID;
            else {
                copy = malloc(size);
                if (copy) memcpy(copy, ptr, size);
                else status = TOO_LARGE;
                GlobalUnlock(memory);
            }
        }
    }
    CloseClipboard();
    int ok = respond(status, status == DATA ? size : 0, copy);
    free(copy);
    return ok;
}
#else
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include <dispatch/dispatch.h>
#include <unistd.h>

static int setup(unsigned long pid) {
    dispatch_source_t parent = dispatch_source_create(DISPATCH_SOURCE_TYPE_PROC, pid,
        DISPATCH_PROC_EXIT, dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0));
    if (!parent) return 0;
    dispatch_source_set_event_handler(parent, ^{ _exit(0); });
    // Retain the event source for the life of the helper.
    static dispatch_source_t watch;
    watch = parent;
    dispatch_resume(parent);
    return getppid() == (pid_t)pid;
}

static int read_data(uint64_t revision, uint64_t index, uint64_t limit, const char *name) {
    @autoreleasepool {
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        if ((uint64_t)board.changeCount != revision) return respond(CHANGED, 0, NULL);
        NSData *data;
        if (strcmp(name, "public.file-url") == 0) {
            // Read the published URL bytes, including references to files that
            // have not been created. AppKit can filter representations when
            // handing file URLs to another process.
            PasteboardRef pasteboard = NULL;
            PasteboardItemID item = NULL;
            CFDataRef bytes = NULL;
            OSStatus err = PasteboardCreate(kPasteboardClipboard, &pasteboard);
            if (err == noErr) {
                PasteboardSynchronize(pasteboard);
                err = PasteboardGetItemIdentifier(pasteboard, index + 1, &item);
                if (err == noErr)
                    err = PasteboardCopyItemFlavorData(pasteboard, item, CFSTR("public.file-url"), &bytes);
                CFRelease(pasteboard);
            }
            data = CFBridgingRelease(bytes);
        } else {
            NSArray<NSPasteboardItem *> *items = board.pasteboardItems;
            if (index >= items.count) return respond(MISSING, 0, NULL);
            data = [items[(NSUInteger)index] dataForType:[NSString stringWithUTF8String:name]];
        }
        if ((uint64_t)board.changeCount != revision) return respond(CHANGED, 0, NULL);
        if (!data) return respond(MISSING, 0, NULL);
        if (data.length > limit) return respond(TOO_LARGE, 0, NULL);
        return respond(DATA, data.length, data.bytes);
    }
}
#endif

int main(int argc, char **argv) {
    if (argc != 2 || !setup(strtoul(argv[1], NULL, 10))) return 1;
    uint64_t request[4];
    while (fread(request, sizeof(request), 1, stdin) == 1) {
        if (request[3] > SIZE_MAX - 1) return 1;
        size_t len = (size_t)request[3];
        char *name = calloc(len + 1, 1);
        if (!name) return 1;
        int ok = fread(name, 1, len, stdin) == len &&
            read_data(request[0], request[1], request[2], name);
        free(name);
        if (!ok) return 1;
    }
    return 0;
}

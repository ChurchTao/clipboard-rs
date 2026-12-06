// An external pasteboard owner advertises text but never supplies the promised bytes.
#import <AppKit/AppKit.h>
#include <unistd.h>

@interface Provider : NSObject <NSPasteboardItemDataProvider>
@end
@implementation Provider
- (void)pasteboard:(NSPasteboard *)board item:(NSPasteboardItem *)item
        provideDataForType:(NSPasteboardType)type {
    [NSData.data writeToFile:@"requested" atomically:YES];
    for (;;) pause();
}
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        __attribute__((objc_precise_lifetime)) Provider *provider = [Provider new];
        __attribute__((objc_precise_lifetime)) NSPasteboardItem *item = [NSPasteboardItem new];
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        if (![item setDataProvider:provider forTypes:@[NSPasteboardTypeString]]) return 1;
        [board clearContents];
        if (![board writeObjects:@[item]]) return 1;
        [NSData.data writeToFile:@"ready" atomically:YES];
        [NSApp run];
    }
    return 0;
}

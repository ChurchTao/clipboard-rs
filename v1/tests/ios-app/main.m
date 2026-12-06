#import <UIKit/UIKit.h>
#include <stdbool.h>
#include <stdint.h>

extern bool main_thread_contract(void);
extern bool background_contract(void);

extern bool lifecycle_contract(void (*ready)(void), int32_t (*observed)(uint64_t));

// All lifecycle state below is accessed on the UIKit main queue.
static NSUInteger backgrounds, observations;
static NSInteger baseline;
static NSTimeInterval enteredForeground;
static bool watching;

static void mark(NSString *name) {
    NSURL *dir = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory
                                                      inDomains:NSUserDomainMask].firstObject;
    [NSData.data writeToURL:[dir URLByAppendingPathComponent:name] atomically:YES];
}

static void ready(void) {
    dispatch_sync(dispatch_get_main_queue(), ^{
        watching = true;
        baseline = UIPasteboard.generalPasteboard.changeCount;
        mark(@"watching");
    });
}

static int32_t observed(uint64_t sequence) {
    __block int32_t result = -1;
    dispatch_sync(dispatch_get_main_queue(), ^{
        if (UIApplication.sharedApplication.applicationState != UIApplicationStateActive) return;
        if (backgrounds == observations) {
            result = (int32_t)observations;
            return;
        }
        NSInteger current = UIPasteboard.generalPasteboard.changeCount;
        if (current <= baseline || backgrounds != observations + 1) return;
        observations++;
        NSTimeInterval delay = NSProcessInfo.processInfo.systemUptime - enteredForeground;
        fprintf(stderr, "LIFECYCLE cycle=%lu sequence=%llu generation=%ld->%ld foreground_to_event_ms=%.1f\n",
                (unsigned long)observations, (unsigned long long)sequence, (long)baseline, (long)current, 1000*delay);
        fflush(stderr);
        baseline = current;
        result = (int32_t)observations;
        mark([NSString stringWithFormat:@"observed-%lu", (unsigned long)observations]);
    });
    return result;
}

@interface SceneDelegate : UIResponder <UIWindowSceneDelegate>
@property (nonatomic, strong) UIWindow *window;
@end

@implementation SceneDelegate
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = [UIViewController new];
    [self.window makeKeyAndVisible];
}
- (void)sceneDidEnterBackground:(UIScene *)scene {
    if (watching) mark([NSString stringWithFormat:@"background-%lu", (unsigned long)++backgrounds]);
}
- (void)sceneWillEnterForeground:(UIScene *)scene {
    enteredForeground = NSProcessInfo.processInfo.systemUptime;
}
- (void)sceneDidBecomeActive:(UIScene *)scene {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSURL *dir = [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory
                                                          inDomains:NSUserDomainMask].firstObject;
        NSURL *log = [dir URLByAppendingPathComponent:@"contract.log"];
        freopen(log.fileSystemRepresentation, "w", stderr);
        bool guarded = main_thread_contract();
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            bool ok = guarded && background_contract() && lifecycle_contract(ready, observed);
            fflush(stderr);
            [(ok ? @"PASS" : @"FAIL") writeToURL:[dir URLByAppendingPathComponent:@"result"]
                                      atomically:YES encoding:NSUTF8StringEncoding error:nil];
        });
    });
}
@end

@interface AppDelegate : UIResponder <UIApplicationDelegate>
@end
@implementation AppDelegate
- (UISceneConfiguration *)application:(UIApplication *)app
        configurationForConnectingSceneSession:(UISceneSession *)session
        options:(UISceneConnectionOptions *)options {
    UISceneConfiguration *config = [[UISceneConfiguration alloc] initWithName:nil
                                                                  sessionRole:session.role];
    config.delegateClass = SceneDelegate.class;
    return config;
}
@end

int main(int argc, char **argv) {
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, NSStringFromClass(AppDelegate.class)); }
}

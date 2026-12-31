#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>

API_AVAILABLE(macos(10.14))
@interface MacDropNotifications : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation MacDropNotifications
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completion {
    if (@available(macOS 11, *)) {
        completion(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList |
                   UNNotificationPresentationOptionSound);
    } else {
        completion(UNNotificationPresentationOptionAlert | UNNotificationPresentationOptionSound);
    }
}
@end

// Only a packaged app has an identity that Notification Center can use.
// In particular, never ask for permission on behalf of cargo or a test runner.
API_AVAILABLE(macos(10.14))
static UNUserNotificationCenter *macdrop_center(void) {
    if (![NSBundle.mainBundle.bundlePath.pathExtension isEqualToString:@"app"] ||
        !NSBundle.mainBundle.bundleIdentifier.length) return nil;
    static MacDropNotifications *delegate;
    if (!delegate) delegate = [MacDropNotifications new];
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    center.delegate = delegate;
    return center;
}

void macdrop_enable_notifications(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (@available(macOS 10.14, *)) {
            [macdrop_center() requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound
                                           completionHandler:^(BOOL granted, NSError *error) {
                if (error) NSLog(@"MacDrop notification authorization: %@", error);
                else if (!granted) NSLog(@"MacDrop notifications disabled in System Settings");
            }];
        }
    });
}

void macdrop_notify(const char *title, const char *body) {
    @autoreleasepool {
        NSString *heading = [NSString stringWithUTF8String:title];
        NSString *message = [NSString stringWithUTF8String:body];
        dispatch_async(dispatch_get_main_queue(), ^{
            if (@available(macOS 10.14, *)) {
                UNMutableNotificationContent *content = [UNMutableNotificationContent new];
                content.title = heading;
                content.body = message;
                content.sound = UNNotificationSound.defaultSound;
                UNNotificationRequest *request = [UNNotificationRequest
                    requestWithIdentifier:NSUUID.UUID.UUIDString content:content trigger:nil];
                [macdrop_center() addNotificationRequest:request withCompletionHandler:^(NSError *error) {
                    if (error) NSLog(@"MacDrop notification delivery: %@", error);
                }];
            } else {
                // macOS 10.13 predates UserNotifications.
                NSUserNotification *legacy = [NSUserNotification new];
                legacy.title = heading;
                legacy.informativeText = message;
                [NSUserNotificationCenter.defaultUserNotificationCenter deliverNotification:legacy];
            }
        });
    }
}

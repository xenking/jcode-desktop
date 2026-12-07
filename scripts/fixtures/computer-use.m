#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static void reportWindowWhenPresented(NSWindow *window) {
    CGWindowID windowID = (CGWindowID)window.windowNumber;
    NSArray *entries = CFBridgingRelease(
        CGWindowListCopyWindowInfo(kCGWindowListOptionIncludingWindow, windowID));
    for (NSDictionary *entry in entries) {
        if ([entry[(id)kCGWindowNumber] unsignedIntValue] != windowID ||
            [entry[(id)kCGWindowOwnerPID] intValue] != getpid()) continue;
        CGRect bounds;
        if (!CGRectMakeWithDictionaryRepresentation(
                (__bridge CFDictionaryRef)entry[(id)kCGWindowBounds], &bounds)) continue;
        NSRect frame = window.frame;
        CGFloat top = CGDisplayBounds(CGMainDisplayID()).size.height - NSMaxY(frame);
        if (fabs(bounds.origin.x - frame.origin.x) < 1 && fabs(bounds.origin.y - top) < 1 &&
            fabs(bounds.size.width - frame.size.width) < 1 && fabs(bounds.size.height - frame.size.height) < 1) {
            printf("%u\n", windowID);
            fflush(stdout);
            return;
        }
    }
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        reportWindowWhenPresented(window);
    });
}

@interface Fixture : NSObject
@property NSTextField *value;
- (void)press:(id)sender;
@end

@implementation Fixture
- (void)press:(id)sender {
    self.value.stringValue = @"pressed-first";
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc == 2 && strcmp(argv[1], "--check-aqua") == 0) {
            NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
            return [session[@"kCGSessionLoginDoneKey"] boolValue] &&
                   ![session[@"CGSSessionScreenIsLocked"] boolValue] ? 0 : 77;
        }
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(170, 150, 450, 180)
                                                       styleMask:NSWindowStyleMaskTitled
                                                         backing:NSBackingStoreBuffered defer:NO];
        window.title = @"Jcode Computer Use Acceptance";
        Fixture *fixture = [Fixture new];
        fixture.value = [NSTextField textFieldWithString:@"first-original"];
        fixture.value.frame = NSMakeRect(30, 95, 335, 24);
        fixture.value.accessibilityLabel = @"First input";
        [window.contentView addSubview:fixture.value];
        NSButton *button = [NSButton buttonWithTitle:@"Fixture button" target:fixture action:@selector(press:)];
        button.frame = NSMakeRect(30, 55, 180, 24);
        [window.contentView addSubview:button];
        [window orderFront:nil];
        [NSFileHandle.fileHandleWithStandardInput setReadabilityHandler:^(NSFileHandle *handle) {
            NSData *data = handle.availableData;
            dispatch_async(dispatch_get_main_queue(), ^{
                if (data.length == 0) {
                    [app terminate:nil];
                } else {
                    puts(fixture.value.stringValue.UTF8String);
                    fflush(stdout);
                }
            });
        }];
        dispatch_async(dispatch_get_main_queue(), ^{
            reportWindowWhenPresented(window);
        });
        [app run];
    }
}

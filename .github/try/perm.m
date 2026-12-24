// Temporary: what macOS lets a program do that is said to need its leave.
// The last argument says which: check | ask | take | reset
#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <IOKit/hid/IOHIDLib.h>
#import <IOKit/hidsystem/IOHIDLib.h>
#include <dlfcn.h>
#include <spawn.h>
#include <sys/wait.h>
extern char **environ;
static int taps, values, globals; static char keys[200];

static void check(void) {
  printf("status: listen %d post %d (0 yes, 1 no, 2 not asked) | screen %d | events listen %d post %d | accessibility %d | microphone %ld camera %ld (3 yes, 2 no, 0 not asked)\n",
    IOHIDCheckAccess(kIOHIDRequestTypeListenEvent), IOHIDCheckAccess(kIOHIDRequestTypePostEvent), CGPreflightScreenCaptureAccess(),
    CGPreflightListenEventAccess(), CGPreflightPostEventAccess(), AXIsProcessTrusted(),
    (long)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio], (long)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo]);
}
static CGEventRef tapped(CGEventTapProxy p, CGEventType t, CGEventRef e, void *u) {
  if (t == kCGEventKeyDown) { UniChar c[4]; UniCharCount n = 0; CGEventKeyboardGetUnicodeString(e, 4, &n, c); if (n && taps < 190) keys[taps++] = c[0] < 128 ? c[0] : '?'; }
  return e;
}
static void value(void *c, IOReturn r, void *s, IOHIDValueRef v) { values++; }

static int shows(void) {
  // Our own window is of one colour that nothing else is.
  CGImageRef (*list)(CGRect, uint32_t, uint32_t, uint32_t) = dlsym(RTLD_DEFAULT, "CGWindowListCreateImage");
  CGImageRef image = list ? list(CGRectInfinite, 1, 0, 0) : NULL;
  if (!image) return -1;
  NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:image];
  int found = 0;
  for (NSInteger y = 0; y < rep.pixelsHigh; y += 8) for (NSInteger x = 0; x < rep.pixelsWide; x += 8) {
    NSColor *c = [[rep colorAtX:x y:y] colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
    if (c.redComponent > 0.85 && c.greenComponent < 0.3 && c.blueComponent > 0.85) found++;
  }
  return found;
}

int main(int argc, char **argv) { @autoreleasepool {
  setvbuf(stdout, NULL, _IOLBF, 0);
  NSString *what = @(argv[argc - 1]);
  if ([what isEqual:@"target"]) {
    [NSApplication sharedApplication]; [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
    NSWindow *w = [[NSWindow alloc] initWithContentRect:NSMakeRect(100, 100, 500, 300) styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
    w.title = @"Target"; NSTextView *t = [[NSTextView alloc] initWithFrame:w.contentView.bounds];
    t.backgroundColor = [NSColor colorWithSRGBRed:1 green:0 blue:1 alpha:1]; w.contentView = t;
    [w makeKeyAndOrderFront:nil]; [w makeFirstResponder:t]; [NSApp activateIgnoringOtherApps:YES];
    [NSTimer scheduledTimerWithTimeInterval:3 repeats:YES block:^(NSTimer *x) { printf("target has: %s\n", t.string.UTF8String); }];
    [NSApp run];
  }
  check();
  if ([what isEqual:@"ask"]) {
    printf("asks: listen %d\n", IOHIDRequestAccess(kIOHIDRequestTypeListenEvent)); sleep(3);
    printf("asks: screen %d\n", CGRequestScreenCaptureAccess()); sleep(3);
    printf("asks: events %d\n", CGRequestListenEventAccess()); sleep(3);
    printf("asks: accessibility %d\n", AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)@{(__bridge id)kAXTrustedCheckOptionPrompt: @YES})); sleep(3);
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL yes) { printf("asks: microphone answered %d\n", yes); }]; sleep(4);
    check();
  }
  if ([what isEqual:@"camera"]) { [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL yes) { printf("asks: camera answered %d\n", yes); }]; sleep(4); printf("still here\n"); }
  if ([what isEqual:@"take"]) {
    IOHIDManagerRef m = IOHIDManagerCreate(NULL, 0);
    IOHIDManagerSetDeviceMatching(m, (__bridge CFDictionaryRef)@{@kIOHIDDeviceUsagePageKey: @1, @kIOHIDDeviceUsageKey: @6});
    IOHIDManagerRegisterInputValueCallback(m, value, NULL);
    IOHIDManagerScheduleWithRunLoop(m, CFRunLoopGetCurrent(), kCFRunLoopDefaultMode);
    IOReturn opened = IOHIDManagerOpen(m, 0);
    NSSet *all = CFBridgingRelease(IOHIDManagerCopyDevices(m));
    printf("take: keyboards seen %lu, opening them 0x%x\n", (unsigned long)all.count, opened);
    for (id d in all) { IOHIDDeviceRef one = (__bridge IOHIDDeviceRef)d; printf("take:   %s, alone 0x%x\n", [(__bridge id)IOHIDDeviceGetProperty(one, CFSTR(kIOHIDProductKey)) description].UTF8String, IOHIDDeviceOpen(one, 0)); }
    CFMachPortRef tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionListenOnly, CGEventMaskBit(kCGEventKeyDown), tapped, NULL);
    printf("take: tap %s\n", tap ? "made" : "refused");
    if (tap) { CFRunLoopAddSource(CFRunLoopGetCurrent(), CFMachPortCreateRunLoopSource(NULL, tap, 0), kCFRunLoopDefaultMode); }
    [NSApplication sharedApplication];
    [NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^(NSEvent *e) { globals++; }];
    int polled = 0; bool was[128] = {0};
    NSDate *till = [NSDate dateWithTimeIntervalSinceNow:14];
    printf("TAKING\n");
    while (till.timeIntervalSinceNow > 0) {
      NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:[NSDate dateWithTimeIntervalSinceNow:0.004] inMode:NSDefaultRunLoopMode dequeue:YES]; if (e) [NSApp sendEvent:e];
      for (int k = 0; k < 128; k++) { bool now = CGEventSourceKeyState(kCGEventSourceStateCombinedSessionState, k); if (now && !was[k]) polled++; was[k] = now; }
    }
    printf("take: keys by tap %d \"%s\" | by the devices %d | by a monitor %d | by asking which are down %d\n", taps, keys, values, globals, polled);
    printf("take: picture of the other window: %d points (-1 no picture)\n", shows());
    CFArrayRef names = CGWindowListCopyWindowInfo(1, 0); int titled = 0;
    for (NSDictionary *w in (__bridge NSArray *)names) if ([w[@"kCGWindowName"] isEqual:@"Target"]) titled++;
    printf("take: windows %ld, the other's title read %d\n", names ? CFArrayGetCount(names) : -1, titled);
  }
  if ([what isEqual:@"reset"]) {
    for (int i = 0; i < 2; i++) {
      char *const args[2][5] = {{"/usr/bin/tccutil", "reset", "Microphone", "try.target", NULL}, {"/usr/bin/tccutil", "reset", "ScreenCapture", "try.target", NULL}};
      pid_t p; int r = posix_spawn(&p, args[i][0], NULL, NULL, args[i], environ), s = 0; if (!r) waitpid(p, &s, 0);
      printf("reset: %s start %d ended %d\n", args[i][2], r, WIFEXITED(s) ? WEXITSTATUS(s) : -WTERMSIG(s));
    }
    int (*reset)(CFStringRef) = dlsym(dlopen("/System/Library/PrivateFrameworks/TCC.framework/TCC", RTLD_NOW), "TCCAccessReset");
    printf("reset: by itself %d\n", reset ? reset(CFSTR("kTCCServiceReminders")) : -1);
  }
  fflush(stdout); _exit(0);
} }

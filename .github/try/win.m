// Temporary: the windows that are open, as "program|x,y|widthxheight".
#import <AppKit/AppKit.h>
int main(void) { @autoreleasepool {
  for (NSDictionary *w in CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, 0))) {
    if ([w[@"kCGWindowLayer"] intValue] != 0) continue;
    NSDictionary *b = w[@"kCGWindowBounds"];
    printf("%s|%d,%d|%dx%d\n", [w[@"kCGWindowOwnerName"] UTF8String], [b[@"X"] intValue], [b[@"Y"] intValue], [b[@"Width"] intValue], [b[@"Height"] intValue]);
  }
} }

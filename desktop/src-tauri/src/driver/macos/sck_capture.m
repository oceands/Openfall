#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <stdint.h>
#include <stdlib.h>

static int render_cgimage_to_rgba(
    CGImageRef image,
    uint8_t **out_rgba,
    uint32_t *out_w,
    uint32_t *out_h
) {
    if (!image || !out_rgba || !out_w || !out_h) {
        return -1;
    }
    size_t w = CGImageGetWidth(image);
    size_t h = CGImageGetHeight(image);
    if (w == 0 || h == 0) {
        return -2;
    }
    size_t bytes_per_row = w * 4;
    uint8_t *buf = (uint8_t *)malloc(bytes_per_row * h);
    if (!buf) {
        return -3;
    }

    CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
    CGContextRef ctx = CGBitmapContextCreate(
        buf,
        w,
        h,
        8,
        bytes_per_row,
        cs,
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big
    );
    if (cs) {
        CGColorSpaceRelease(cs);
    }
    if (!ctx) {
        free(buf);
        return -4;
    }

    CGRect rect = CGRectMake(0, 0, (CGFloat)w, (CGFloat)h);
    CGContextDrawImage(ctx, rect, image);
    CGContextRelease(ctx);

    *out_rgba = buf;
    *out_w = (uint32_t)w;
    *out_h = (uint32_t)h;
    return 0;
}

static int capture_with_filter(
    SCContentFilter *filter,
    size_t width_px,
    size_t height_px,
    uint8_t **out_rgba,
    uint32_t *out_w,
    uint32_t *out_h
) API_AVAILABLE(macos(14.0)) {
    SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
    cfg.width = width_px > 0 ? width_px : 1920;
    cfg.height = height_px > 0 ? height_px : 1080;
    cfg.capturesAudio = NO;
    cfg.showsCursor = NO;
    cfg.pixelFormat = kCVPixelFormatType_32BGRA;

    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    __block CGImageRef captured = NULL;
    __block int err_code = 0;

    [SCScreenshotManager captureImageWithFilter:filter
                                  configuration:cfg
                              completionHandler:^(CGImageRef image, NSError *error) {
        if (error != nil || image == NULL) {
            err_code = -10;
        } else {
            captured = (CGImageRef)CFRetain(image);
        }
        dispatch_semaphore_signal(sem);
    }];

    dispatch_time_t timeout = dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC);
    if (dispatch_semaphore_wait(sem, timeout) != 0) {
        if (captured) {
            CFRelease(captured);
        }
        return -11;
    }
    if (err_code != 0 || !captured) {
        if (captured) {
            CFRelease(captured);
        }
        return err_code != 0 ? err_code : -12;
    }

    int rc = render_cgimage_to_rgba(captured, out_rgba, out_w, out_h);
    CFRelease(captured);
    return rc;
}

static SCShareableContent *fetch_shareable_content(void) API_AVAILABLE(macos(12.3)) {
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    __block SCShareableContent *result = nil;

    [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                              onScreenWindowsOnly:YES
                                                completionHandler:^(SCShareableContent *content, NSError *error) {
        if (error == nil) {
            result = content;
        }
        dispatch_semaphore_signal(sem);
    }];

    dispatch_time_t timeout = dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC);
    if (dispatch_semaphore_wait(sem, timeout) != 0) {
        return nil;
    }
    return result;
}

int openfall_sck_capture_display(
    uint8_t **out_rgba,
    uint32_t *out_w,
    uint32_t *out_h
) {
    if (@available(macOS 14.0, *)) {
        @autoreleasepool {
            SCShareableContent *content = fetch_shareable_content();
            if (!content || content.displays.count == 0) {
                return -20;
            }
            SCDisplay *display = content.displays.firstObject;
            for (SCDisplay *candidate in content.displays) {
                if (candidate.displayID == CGMainDisplayID()) { display = candidate; break; }
            }
            NSMutableArray<SCWindow *> *assistantWindows = [NSMutableArray array];
            pid_t ownPid = NSProcessInfo.processInfo.processIdentifier;
            for (SCWindow *window in content.windows) {
                if (window.owningApplication.processID == ownPid) {
                    [assistantWindows addObject:window];
                }
            }
            SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display
                                                              excludingWindows:assistantWindows];
            return capture_with_filter(
                filter,
                (size_t)display.width,
                (size_t)display.height,
                out_rgba,
                out_w,
                out_h
            );
        }
    }
    return -99;
}

int openfall_sck_capture_window_for_pid(
    uint32_t pid,
    uint8_t **out_rgba,
    uint32_t *out_w,
    uint32_t *out_h
) {
    if (@available(macOS 14.0, *)) {
        @autoreleasepool {
            SCShareableContent *content = fetch_shareable_content();
            if (!content) {
                return -20;
            }
            SCWindow *target = nil;
            for (SCWindow *win in content.windows) {
                if (win.owningApplication != nil &&
                    (uint32_t)win.owningApplication.processID == pid &&
                    win.isOnScreen &&
                    win.frame.size.width > 1.0 &&
                    win.frame.size.height > 1.0) {
                    target = win;
                    break;
                }
            }
            if (!target) {
                return -21;
            }
            SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:target];
            return capture_with_filter(
                filter,
                (size_t)target.frame.size.width,
                (size_t)target.frame.size.height,
                out_rgba,
                out_w,
                out_h
            );
        }
    }
    return -99;
}

void openfall_sck_free(uint8_t *ptr) {
    if (ptr) {
        free(ptr);
    }
}

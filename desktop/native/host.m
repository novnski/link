// AppKit host for Link's GPUI platform. This file owns the NSWindow and
// retained layer tree only. It never receives credentials or application data.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <stdbool.h>

typedef struct {
    float x, y, w, h, scale, mouse_x, mouse_y;
    uint32_t flags, screen;
    bool active, visible, zoomed, fullscreen;
} Geometry;
typedef struct {
    uint32_t kind, flags;
    float x, y, dx, dy;
    int32_t count;
    const char *key, *chars;
} Input;
typedef struct {
    float x, y, w, h;
} Area;
extern bool link_dispatch(const void *state, const Input *info);

enum {
    Frame = 1,
    Resize,
    KeyFocus,
    Visibility,
    Hover,
    Move,
    Screen,
    Appearance,
    Close,
    MayClose,
    KeyDown,
    KeyUp,
    Press,
    Release,
    Motion,
    Scroll,
    Flags
};

@interface LinkWindow : NSWindow
@end
@implementation LinkWindow
- (BOOL)canBecomeKeyWindow {
    return YES;
}
- (BOOL)canBecomeMainWindow {
    return YES;
}
@end

@class LinkHost;
@interface LinkContent : NSView
@property(nonatomic, weak) LinkHost *host;
@end

@interface LinkRegion : CALayer
@property(nonatomic, strong) NSMutableArray<CALayer *> *parts;
@property(nonatomic) NSUInteger used;
@end
@implementation LinkRegion
- (instancetype)init {
    if ((self = [super init])) {
        _parts = [NSMutableArray array];
        self.anchorPoint = CGPointZero;
        self.masksToBounds = YES;
    }
    return self;
}
@end

@interface LinkText : CATextLayer
@property(nonatomic) uint32_t weight;
@end
@implementation LinkText
@end
@interface LinkMark : CAShapeLayer
@property(nonatomic) uint32_t symbol;
@property(nonatomic) float side;
@end
@implementation LinkMark
@end

@interface LinkHost : NSObject <NSWindowDelegate>
@property(nonatomic, strong) LinkWindow *window;
@property(nonatomic, strong) LinkContent *view;
@property(nonatomic, strong) CALayer *canvas;
@property(nonatomic, strong) NSArray<LinkRegion *> *regions;
@property(nonatomic, strong) LinkRegion *region;
@property(nonatomic) const void *state;

@property(nonatomic) CGFloat scale;
@property(nonatomic) BOOL scheduled, geometryDirty;
@property(nonatomic) NSSize presentedSize;
@property(nonatomic) CGFloat presentedScale;
@property(nonatomic) BOOL closed;
- (BOOL)send:(Input)input;
- (void)invalidate;
- (void)resize;
@end

static uint32_t modifiers(NSEventModifierFlags m) {
    return ((m & NSEventModifierFlagControl) ? 1 : 0) | ((m & NSEventModifierFlagOption) ? 2 : 0) |
           ((m & NSEventModifierFlagShift) ? 4 : 0) | ((m & NSEventModifierFlagCommand) ? 8 : 0) |
           ((m & NSEventModifierFlagCapsLock) ? 16 : 0);
}

@implementation LinkContent {
    NSTrackingArea *_tracking;
}
- (BOOL)isFlipped {
    return YES;
}
- (void)setFrameSize:(NSSize)size {
    [super setFrameSize:size];
    [self.host resize];
}
- (void)viewDidChangeBackingProperties {
    [super viewDidChangeBackingProperties];
    [self.host resize];
}
- (BOOL)acceptsFirstResponder {
    return YES;
}
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking)
        [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
                                             options:NSTrackingActiveAlways | NSTrackingInVisibleRect |
                                                     NSTrackingMouseEnteredAndExited | NSTrackingMouseMoved
                                               owner:self
                                            userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (void)viewDidChangeEffectiveAppearance {
    [super viewDidChangeEffectiveAppearance];
    [self.host send:(Input){.kind = Appearance}];
}
- (void)mouseEntered:(NSEvent *)e {
    [self.host send:(Input){.kind = Hover, .count = 1}];
}
- (void)mouseExited:(NSEvent *)e {
    [self.host send:(Input){.kind = Motion, .x = -1, .y = -1}];
    [self.host send:(Input){.kind = Hover}];
    [NSCursor.arrowCursor set];
}
- (void)pointer:(NSEvent *)e kind:(uint32_t)kind {
    NSPoint p = [self convertPoint:e.locationInWindow fromView:nil];
    Input input = {.kind = kind, .x = p.x, .y = p.y, .flags = modifiers(e.modifierFlags)};
    if (kind == Scroll) {
        CGFloat factor = e.hasPreciseScrollingDeltas ? 1 : 28;
        input.dx = e.scrollingDeltaX * factor;
        input.dy = e.scrollingDeltaY * factor;
    } else if (kind == Motion) {
        input.count = e.type == NSEventTypeLeftMouseDragged;
    } else {
        input.count = (int)e.clickCount;
        if (e.buttonNumber == 1)
            input.flags |= 32;
    }
    [self.host send:input];
}
- (void)mouseDown:(NSEvent *)e {
    [self pointer:e kind:Press];
}
- (void)mouseUp:(NSEvent *)e {
    [self pointer:e kind:Release];
}
- (void)rightMouseDown:(NSEvent *)e {
    [self pointer:e kind:Press];
}
- (void)rightMouseUp:(NSEvent *)e {
    [self pointer:e kind:Release];
}
- (void)mouseMoved:(NSEvent *)e {
    [self pointer:e kind:Motion];
}
- (void)mouseDragged:(NSEvent *)e {
    [self pointer:e kind:Motion];
}
- (void)scrollWheel:(NSEvent *)e {
    [self pointer:e kind:Scroll];
}
- (void)flagsChanged:(NSEvent *)e {
    [self.host send:(Input){.kind = Flags, .flags = modifiers(e.modifierFlags)}];
}
- (BOOL)key:(NSEvent *)e kind:(uint32_t)kind {
    NSString *key = nil, *chars = nil;
    switch (e.keyCode) {
    case 36:
    case 76:
        key = @"enter";
        break;
    case 48:
        key = @"tab";
        break;
    case 51:
        key = @"backspace";
        break;
    case 53:
        key = @"escape";
        break;
    case 117:
        key = @"delete";
        break;
    case 115:
        key = @"home";
        break;
    case 119:
        key = @"end";
        break;
    case 116:
        key = @"pageup";
        break;
    case 121:
        key = @"pagedown";
        break;
    case 123:
        key = @"left";
        break;
    case 124:
        key = @"right";
        break;
    case 125:
        key = @"down";
        break;
    case 126:
        key = @"up";
        break;
    default:
        key = e.charactersIgnoringModifiers.lowercaseString;
        if (!(e.modifierFlags & (NSEventModifierFlagCommand | NSEventModifierFlagControl)))
            chars = e.characters;
        if (e.keyCode == 49)
            key = @"space";
    }
    if (!key.length)
        return NO;
    return [self.host send:(Input){.kind = kind,
                                   .flags = modifiers(e.modifierFlags),
                                   .key = key.UTF8String,
                                   .chars = chars.UTF8String,
                                   .count = e.isARepeat}];
}
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    if ((e.modifierFlags & NSEventModifierFlagCommand) && [self key:e kind:KeyDown])
        return YES;
    return [super performKeyEquivalent:e];
}
- (void)keyDown:(NSEvent *)e {
    [self key:e kind:KeyDown];
}
- (void)keyUp:(NSEvent *)e {
    [self key:e kind:KeyUp];
}
@end

@implementation LinkHost
- (BOOL)send:(Input)input {
    if (!_state)
        return NO;
    return link_dispatch(_state, &input);
}
- (void)invalidate {
    if (_scheduled || _closed || !_state)
        return;
    _scheduled = YES;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!self.state || self.closed) {
            self.scheduled = NO;
            return;
        }
        @autoreleasepool {
            // AppKit can deliver several size, backing and screen callbacks
            // synchronously inside a GPUI update. Deliver the final bounds once
            // the update unwinds. Keep layer size and hit testing in points.
            NSSize size = self.view.bounds.size;
            CGFloat scale = self.window.backingScaleFactor;
            BOOL changed =
                self.geometryDirty || !NSEqualSizes(size, self.presentedSize) || scale != self.presentedScale;
            if (changed) {
                self.geometryDirty = NO;
                self.presentedSize = size;
                self.presentedScale = scale;
                [CATransaction begin];
                [CATransaction setDisableActions:YES];
                self.canvas.frame = self.view.bounds;
                self.view.layer.contentsScale = scale;
                self.canvas.contentsScale = scale;
                [self send:(Input){.kind = Resize, .x = size.width, .y = size.height, .dx = scale}];
                [CATransaction commit];
            }
            self.scheduled = NO;
            [self send:(Input){.kind = Frame, .count = changed}];
        }
    });
}
- (void)resize {
    self.geometryDirty = YES;
    [self invalidate];
}
- (void)windowDidResize:(NSNotification *)n {
    [self resize];
}
- (void)windowDidChangeBackingProperties:(NSNotification *)n {
    [self resize];
}
- (void)windowDidChangeScreen:(NSNotification *)n {
    [self resize];
    [self send:(Input){.kind = Screen}];
}
- (void)windowDidMove:(NSNotification *)n {
    [self send:(Input){.kind = Move}];
}
- (void)windowDidBecomeKey:(NSNotification *)n {
    [self send:(Input){.kind = KeyFocus, .count = 1}];
}
- (void)windowDidResignKey:(NSNotification *)n {
    [self send:(Input){.kind = KeyFocus}];
}
- (void)windowDidChangeOcclusionState:(NSNotification *)n {
    [self send:(Input){.kind = Visibility,
                       .count = (_window.occlusionState & NSWindowOcclusionStateVisible) != 0}];
    [self invalidate];
}
- (BOOL)windowShouldClose:(NSWindow *)w {
    return [self send:(Input){.kind = MayClose}];
}
- (void)windowWillClose:(NSNotification *)n {
    self.closed = YES;
    [self send:(Input){.kind = Close}];
}
@end

static LinkHost *getHost(void *ptr) {
    return (__bridge LinkHost *)ptr;
}
void *link_window_new(float w, float h, float minW, float minH) {
    @autoreleasepool {
        LinkHost *host = [LinkHost new];
        NSWindowStyleMask flags = NSWindowStyleMaskBorderless | NSWindowStyleMaskResizable |
                                  NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskClosable;
        NSRect area = NSMakeRect(0, 0, w, h);
        LinkWindow *window = [[LinkWindow alloc] initWithContentRect:area
                                                           styleMask:flags
                                                             backing:NSBackingStoreBuffered
                                                               defer:YES];
        if (!window)
            return NULL;
        host.window = window;
        window.releasedWhenClosed = NO;
        window.acceptsMouseMovedEvents = YES;
        window.collectionBehavior = NSWindowCollectionBehaviorFullScreenPrimary;
        window.contentMinSize = NSMakeSize(minW, minH);
        window.title = @"Link";
        [window center];
        LinkContent *view = [[LinkContent alloc] initWithFrame:area];
        host.view = view;
        view.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        view.host = host;
        view.layer = [CALayer layer];
        view.wantsLayer = YES;
        window.opaque = NO;
        window.backgroundColor = NSColor.clearColor;
        window.hasShadow = YES;
        view.layer.masksToBounds = YES;
        view.layer.cornerRadius = 16;
        view.layer.cornerCurve = kCACornerCurveContinuous;
        view.layer.backgroundColor = [NSColor colorWithWhite:.085 alpha:1].CGColor;
        window.contentView = view;
        host.canvas = [CALayer layer];
        host.canvas.frame = area;
        host.canvas.autoresizingMask = kCALayerWidthSizable | kCALayerHeightSizable;
        host.canvas.geometryFlipped = NO;
        [view.layer addSublayer:host.canvas];
        host.regions = @[ [LinkRegion layer], [LinkRegion layer], [LinkRegion layer] ];
        for (LinkRegion *region in host.regions)
            [host.canvas addSublayer:region];
        return (__bridge_retained void *)host;
    }
}
void link_window_attach(void *ptr, const void *state, bool show, bool focus) {
    LinkHost *host = getHost(ptr);
    host.state = state;
    host.window.delegate = host;
    [host.window makeFirstResponder:host.view];
    if (show && focus)
        [host.window makeKeyAndOrderFront:nil];
    else if (show)
        [host.window orderBack:nil];
    [host invalidate];
}
void link_window_release(void *ptr) {
    LinkHost *host = (__bridge_transfer LinkHost *)ptr;
    host.state = NULL;
    host.window.delegate = nil;
    host.view.host = nil;
    if (!host.closed)
        [host.window close];
}
void *link_window_object(void *ptr) {
    return (__bridge void *)getHost(ptr).window;
}
void *link_window_view(void *ptr) {
    return (__bridge void *)getHost(ptr).view;
}
bool link_window_active(void) {
    return NSApp.keyWindow != nil;
}
void link_window_geometry(void *ptr, Geometry *out) {
    LinkHost *host = getHost(ptr);
    NSWindow *w = host.window;
    NSPoint p = [host.view convertPoint:w.mouseLocationOutsideOfEventStream fromView:nil];
    NSRect f = w.frame, screen = w.screen.frame, v = host.view.bounds;
    *out = (Geometry){f.origin.x,
                      NSMaxY(screen) - NSMaxY(f),
                      v.size.width,
                      v.size.height,
                      w.backingScaleFactor,
                      p.x,
                      p.y,
                      modifiers(NSEvent.modifierFlags),
                      [w.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue],
                      w.isKeyWindow,
                      (w.occlusionState & NSWindowOcclusionStateVisible) != 0,
                      w.isZoomed,
                      (w.styleMask & NSWindowStyleMaskFullScreen) != 0};
}
void link_cursor(uint32_t n) {
    NSCursor *cursor = n == 1   ? NSCursor.pointingHandCursor
                       : n == 2 ? NSCursor.IBeamCursor
                                : NSCursor.arrowCursor;
    if (NSCursor.currentCursor != cursor)
        [cursor set];
}
void link_window_invalidate(void *ptr) {
    [getHost(ptr) invalidate];
}
void link_window_title(void *ptr, const char *title) {
    getHost(ptr).window.title = [NSString stringWithUTF8String:title];
}
void link_window_resize(void *ptr, float w, float h) {
    LinkHost *host = getHost(ptr);
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!host.state || host.closed)
            return;
        [host.window setContentSize:NSMakeSize(w, h)];
        [host resize];
    });
}
void link_window_action(void *ptr, uint32_t action) {
    NSWindow *win = getHost(ptr).window;
    NSEvent *event = NSApp.currentEvent;
    dispatch_async(dispatch_get_main_queue(), ^{
        switch (action) {
        case 1:
            [win makeKeyAndOrderFront:nil];
            break;
        case 2:
            [win miniaturize:nil];
            break;
        case 3:
            [win zoom:nil];
            break;
        case 4:
            [win toggleFullScreen:nil];
            break;
        case 5:
            if (event.type == NSEventTypeLeftMouseDown)
                [win performWindowDragWithEvent:event];
            break;
        }
    });
}

// Reuse layer objects and immutable ink values across presentations. Each
// scroll region has its own local clipping bounds. Never rasterize the window.
static CGColorRef ink(uint32_t value) {
    static NSMutableDictionary *colors;
    if (!value)
        return NULL;
    if (!colors)
        colors = [NSMutableDictionary dictionary];
    id color = colors[@(value)];
    if (!color) {
        NSColor *c = [NSColor colorWithSRGBRed:(value >> 24) / 255.
                                         green:((value >> 16) & 255) / 255.
                                          blue:((value >> 8) & 255) / 255.
                                         alpha:(value & 255) / 255.];
        color = (__bridge id)c.CGColor;
        colors[@(value)] = color;
    }
    return (__bridge CGColorRef)color;
}
static CGRect boundsFor(Area f, CGFloat scale) {
    return CGRectMake(round(f.x * scale) / scale, round(f.y * scale) / scale, ceil(f.w * scale) / scale,
                      ceil(f.h * scale) / scale);
}
void link_begin(void *ptr) {
    LinkHost *host = getHost(ptr);
    host.scale = MAX(host.window.backingScaleFactor, 1);
    host.view.layer.cornerRadius = (host.window.styleMask & NSWindowStyleMaskFullScreen) ? 0 : 16;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
}
void link_region(void *ptr, uint32_t index, Area clip) {
    LinkHost *host = getHost(ptr);
    LinkRegion *group = host.regions[index];
    host.region = group;
    group.used = 0;
    CGRect r = boundsFor(clip, host.scale);
    if (!CGRectEqualToRect(group.bounds, r))
        group.bounds = r;
    if (!CGPointEqualToPoint(group.position, r.origin))
        group.position = r.origin;
}
static id next(LinkHost *host, Class type, CGRect frame) {
    LinkRegion *parent = host.region;
    NSUInteger index = parent.used++;
    NSMutableArray *items = parent.parts;
    CALayer *layer = index < items.count ? items[index] : nil;
    if (!layer || layer.class != type) {
        CALayer *old = layer;
        layer = [type layer];
        if (old) {
            [parent replaceSublayer:old with:layer];
            items[index] = layer;
        } else {
            [items addObject:layer];
            [parent addSublayer:layer];
        }
    }
    if (!CGRectEqualToRect(layer.frame, frame))
        layer.frame = frame;
    if (layer.contentsScale != host.scale)
        layer.contentsScale = host.scale;
    return layer;
}
void link_box(void *ptr, Area frame, uint32_t fill, float radius, uint32_t border) {
    LinkHost *host = getHost(ptr);
    CALayer *l = next(host, CALayer.class, boundsFor(frame, host.scale));
    CGColorRef color = ink(fill);
    if (l.backgroundColor != color)
        l.backgroundColor = color;
    if (l.cornerRadius != radius)
        l.cornerRadius = radius;
    if (l.borderColor != ink(border))
        l.borderColor = ink(border);
    CGFloat width = border ? 1 : 0;
    if (l.borderWidth != width)
        l.borderWidth = width;
}
void link_text(void *ptr, Area frame, const unsigned char *bytes, size_t len, uint32_t color, float size,
               uint32_t weight, uint32_t align) {
    LinkHost *host = getHost(ptr);
    NSFont *font = weight == 3 ? [NSFont monospacedSystemFontOfSize:size weight:NSFontWeightRegular]
                               : [NSFont systemFontOfSize:size
                                                   weight:weight == 2   ? NSFontWeightSemibold
                                                          : weight == 1 ? NSFontWeightMedium
                                                                        : NSFontWeightRegular];
    CGFloat height = ceil(font.ascender - font.descender + font.leading) + 1;
    frame.y += (frame.h - height) / 2;
    frame.h = height;
    // Wide, nearly empty columns should not own full-width backing stores.
    // Reserve space for each UTF-8 byte plus the edge overhang, and keep the
    // text anchored when its alignment isn't left.
    CGFloat maxWidth = ceil(size * 1.16 * len) + 5;
    if (frame.w > maxWidth) {
        if (align == 1)
            frame.x += (frame.w - maxWidth) / 2;
        else if (align == 2)
            frame.x += frame.w - maxWidth;
        frame.w = maxWidth;
    }
    LinkText *text = next(host, LinkText.class, boundsFor(frame, host.scale));
    if (text.contentsScale != host.scale)
        text.contentsScale = host.scale;
    if (text.fontSize != size || text.weight != weight || !text.font) {
        text.font = (__bridge CFTypeRef)font;
        text.fontSize = size;
        text.weight = weight;
    }
    if (text.foregroundColor != ink(color))
        text.foregroundColor = ink(color);
    NSString *alignment = align == 1 ? kCAAlignmentCenter : align == 2 ? kCAAlignmentRight : kCAAlignmentLeft;
    if (text.alignmentMode != alignment)
        text.alignmentMode = alignment;
    if (text.truncationMode != kCATruncationEnd)
        text.truncationMode = kCATruncationEnd;
    NSString *string = [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
    if (![string isEqual:text.string])
        text.string = string;
}
#include "symbols.h"
void link_symbol(void *ptr, Area frame, uint32_t icon, uint32_t color) {
    LinkHost *host = getHost(ptr);
    LinkMark *l = next(host, LinkMark.class, boundsFor(frame, host.scale));
    if (!l.path || l.symbol != icon + 1 || l.side != frame.w) {
        l.side = frame.w;
        CGPathRef path = symbolPath(icon, frame.w / 20.);
        l.path = path;
        CGPathRelease(path);
        l.symbol = icon + 1;
        l.lineJoin = kCALineJoinRound;
        l.lineCap = kCALineCapRound;
        l.lineWidth = frame.w / 20. * (icon < 2 ? 2.9 : 1.65);
        l.fillColor = NULL;
    }
    if (l.strokeColor != ink(color))
        l.strokeColor = ink(color);
}
void link_end(void *ptr) {
    LinkHost *host = getHost(ptr);
    for (LinkRegion *region in host.regions) {
        while (region.parts.count > region.used) {
            [region.parts.lastObject removeFromSuperlayer];
            [region.parts removeLastObject];
        }
    }
    [CATransaction commit];
}

// Check the *presented* canvas, including its background and footer. Reading
// the window's outer frame alone misses a stale layout after live resize.
bool link_covers_view(void *nativeView, float width, float height) {
    LinkContent *v = (__bridge LinkContent *)nativeView;
    LinkHost *h = v.host;
    LinkRegion *chrome = h.regions.firstObject;
    LinkRegion *body = h.regions[1];
    NSSize expected = NSMakeSize(width, height);
    return NSEqualSizes(h.window.contentView.bounds.size, expected) &&
           NSEqualSizes(v.layer.bounds.size, expected) && NSEqualSizes(h.canvas.frame.size, expected) &&
           NSEqualSizes(chrome.frame.size, expected) &&
           NSEqualSizes(chrome.parts.firstObject.frame.size, expected) && body.frame.size.width == width &&
           NSMaxY(body.frame) == height - 44 && h.scale == h.window.backingScaleFactor;
}

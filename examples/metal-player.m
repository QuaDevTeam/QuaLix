// macOS reference host. Build from the command in docs/hosts.md.
#import <Cocoa/Cocoa.h>
#import <MetalKit/MetalKit.h>
#import <QuartzCore/QuartzCore.h>
#include <stdatomic.h>
#include <string.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#include "qualix.h"

#import "metal/render.h"

@interface Player : NSObject <MTKViewDelegate, NSWindowDelegate> {
    int _fd;
    QlxDecoder *_decoder;
    QlxInfo _info;
    id<MTLTexture> _source;
    id<MTLBuffer> _shared;
    id<MTLCommandQueue> _queue;
    id<MTLRenderPipelineState> _pipeline;
    NSUInteger _loops;
    uint64_t _submitted, _ordinal;
    atomic_uint_fast64_t _presented;
    double _start, _gpu, _upload, _decode;
    double _firstPresent, _maxLag;
    uint64_t _firstPresentFrame, _latePresent;
    NSMutableArray<NSArray<NSNumber *> *> *_presentationEvents;
    NSUInteger _uploadBytes, _peakMetal;
    BOOL _ended, _timestamps;
}
- (instancetype)initWithFile:(NSString *)path view:(MTKView *)view loops:(NSUInteger)loops;
- (void)paceView:(MTKView *)view onScreen:(NSScreen *)screen;
@end

@implementation Player
- (instancetype)initWithFile:(NSString *)path view:(MTKView *)view loops:(NSUInteger)loops {
    if (!(self = [super init])) return nil;
    _fd = open(path.fileSystemRepresentation, O_RDONLY);
    uint8_t header[32];
    struct stat st;
    if (_fd < 0 || fstat(_fd, &st) || st.st_size <= 0 ||
        readFileAt(&_fd, 0, header, sizeof(header)) != sizeof(header) || qlx_probe(header, sizeof(header), &_info)) {
        NSLog(@"Cannot open QLX asset"); return nil;
    }
    _loops = loops;
    _timestamps = YES;
    atomic_init(&_presented, 0);
    _queue = [view.device newCommandQueue];
    BOOL hdr = _info.color != QLX_SRGB8;
    if ([NSProcessInfo.processInfo.environment[@"QLX_TRACE_PRESENTATION"] boolValue])
        _presentationEvents = [NSMutableArray array];
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:
        hdr ? MTLPixelFormatRGB10A2Unorm : MTLPixelFormatRGBA8Unorm_sRGB
        width:_info.width height:_info.height mipmapped:NO];
    desc.storageMode = view.device.hasUnifiedMemory ? MTLStorageModeShared : MTLStorageModeManaged;
    desc.usage = MTLTextureUsageShaderRead;
    NSUInteger stride = (NSUInteger)_info.width * 4, bytes = stride * _info.height;
    if (bytes > QLX_DEFAULT_BUDGET) return nil;
    NSUInteger alignment = [view.device minimumLinearTextureAlignmentForPixelFormat:desc.pixelFormat];
    BOOL copyUpload = [NSProcessInfo.processInfo.environment[@"QLX_METAL_COPY_UPLOAD"] boolValue];
    if (!copyUpload && view.device.hasUnifiedMemory && alignment && stride % alignment == 0) {
        _shared = [view.device newBufferWithLength:bytes options:MTLResourceStorageModeShared];
        _source = [_shared newTextureWithDescriptor:desc offset:0 bytesPerRow:stride];
    }
    if (_source) {
        // The texture reads the exact initialized bytes lent to Rust.
        memset(_shared.contents, 0, bytes);
    } else {
        _shared = nil;
        _source = [view.device newTextureWithDescriptor:desc];
    }
    int32_t status = qlx_open_stream(readFileAt, &_fd, st.st_size, QLX_DEFAULT_BUDGET,
                                     _shared.contents, _shared ? bytes : 0, &_decoder, &_info);
    if (status) { NSLog(@"Cannot initialize video surface"); return nil; }
    view.colorPixelFormat = MTLPixelFormatRGBA16Float;
    CAMetalLayer *layer = (CAMetalLayer *)view.layer;
    layer.wantsExtendedDynamicRangeContent = hdr;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(
        hdr ? kCGColorSpaceExtendedLinearITUR_2020 : kCGColorSpaceExtendedLinearSRGB);
    layer.colorspace = space;
    CGColorSpaceRelease(space);
    if (_info.color == QLX_PQ10) {
        layer.EDRMetadata = [CAEDRMetadata HDR10MetadataWithDisplayInfo:nil contentInfo:nil opticalOutputScale:100];
    } else if (_info.color == QLX_HLG10) {
        layer.EDRMetadata = CAEDRMetadata.HLGMetadata;
    }
    _pipeline = makePipeline(view.device);
    if (!_source || !_queue || !_pipeline) { NSLog(@"Cannot create Metal resources"); return nil; }
    return self;
}

- (void)paceView:(MTKView *)view onScreen:(NSScreen *)screen {
    // MTKView selects divisors of the refresh rate. Asking a 144 Hz screen
    // for 120 Hz can yield 72 Hz. Tick at the lowest divisor above clip rate
    // and select the presented frame from its rational timeline.
    NSInteger refresh = MAX(1, screen.maximumFramesPerSecond);
    NSInteger divisor = MAX(1, (NSInteger)floor((double)refresh * _info.fps_den / _info.fps_num));
    view.preferredFramesPerSecond = (NSInteger)ceil((double)refresh / divisor);
}
- (void)windowDidChangeScreen:(NSNotification *)note {
    NSWindow *window = note.object;
    if (window.screen) [self paceView:(MTKView *)window.contentView onScreen:window.screen];
}
- (void)dealloc { qlx_close(_decoder); if (_fd >= 0) close(_fd); }
- (void)mtkView:(MTKView *)view drawableSizeWillChange:(CGSize)size {}
- (void)windowWillClose:(NSNotification *)n { [NSApp terminate:nil]; }

- (void)drawInMTKView:(MTKView *)view {
    if (_ended) return;
    const double now = CACurrentMediaTime();
    const double rate = (double)_info.fps_num / _info.fps_den;
    uint64_t due = _submitted ? (uint64_t)((now - _start) * rate) : 0;
    uint64_t total = (uint64_t)_info.frames * _loops;
    if (due >= total && _ordinal + 1 >= total) {
        _ended = YES;
        view.paused = YES;
        // Give delivered drawables time to report presentation to Metal.
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 200 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            @synchronized (self) {
                CAMetalLayer *layer = (CAMetalLayer *)view.layer;
                NSDictionary *metrics = @{
                    @"frames_in_timeline": @(total), @"submitted": @(self->_submitted),
                    @"present_callbacks": @(atomic_load(&self->_presented)),
                    @"max_present_lag_ms_from_first": @(self->_maxLag * 1000),
                    @"present_lag_over_one_frame": @(self->_latePresent),
                    @"unsubmitted_frames": @(total - self->_submitted),
                    @"timeline_wall_s": @(now - self->_start), @"decode_s": @(self->_decode),
                    @"cpu_upload_s": @(self->_upload), @"uploaded_bytes": @(self->_uploadBytes),
                    @"gpu_commands_s": self->_timestamps ? @(self->_gpu) : NSNull.null,
                    @"shared_decoder_texture": @(self->_shared != nil),
                    @"source_texture_bytes": @(self->_shared ? self->_shared.allocatedSize : self->_source.allocatedSize),
                    @"device_allocated_bytes_peak_sample": @(self->_peakMetal),
                    @"color_profile": @(self->_info.color), @"drawable_width": @(view.drawableSize.width),
                    @"layer_color_space": (__bridge NSString *)CGColorSpaceGetName(layer.colorspace) ?: @"",
                    @"layer_wants_edr": @(layer.wantsExtendedDynamicRangeContent),
                    @"layer_has_edr_metadata": @(layer.EDRMetadata != nil),
                    @"drawable_height": @(view.drawableSize.height), @"device": view.device.name,
                    @"screen_refresh_hz": @(view.window.screen.maximumFramesPerSecond),
                    @"view_requested_hz": @(view.preferredFramesPerSecond),
                    @"screen_edr_headroom": @(view.window.screen.maximumExtendedDynamicRangeColorComponentValue)
                };
                NSMutableDictionary *report = [metrics mutableCopy];
                if (self->_presentationEvents) {
                    report[@"presentation_trace"] = @{
                        @"kind": @"presentation", @"width": @(self->_info.width), @"height": @(self->_info.height),
                        @"color": @(self->_info.color), @"clip_frames": @(self->_info.frames),
                        @"fps_num": @(self->_info.fps_num), @"fps_den": @(self->_info.fps_den),
                        @"timeline_frames": @(total), @"events": self->_presentationEvents
                    };
                }
                NSData *json = [NSJSONSerialization dataWithJSONObject:report options:0 error:nil];
                fwrite(json.bytes, 1, json.length, stdout); puts(""); fflush(stdout);
            }
            [NSApp terminate:nil];
        });
        return;
    }
    if (_submitted && due <= _ordinal) return;
    // Recover one late callback on the next refresh; sustained lag still seeks
    // to the clock. The final drawable is submitted before ending the stream.
    uint64_t index = MIN(due, total - 1);
    if (_submitted && index <= _ordinal + 2) index = _ordinal + 1;
    MTLRenderPassDescriptor *pass = view.currentRenderPassDescriptor;
    id<CAMetalDrawable> drawable = view.currentDrawable;
    if (!pass || !drawable) return;
    if (!_submitted) _start = CACurrentMediaTime();
    QlxFrame frame;
    double decodeStart = CACurrentMediaTime();
    if (qlx_decode(_decoder, (uint32_t)(index % _info.frames), &frame)) {
        fprintf(stderr, "Invalid frame packet\n"); exit(2);
    }
    _decode += CACurrentMediaTime() - decodeStart;
    if (!_shared && frame.end_row > frame.first_row) {
        NSUInteger stride = (NSUInteger)_info.width * 4;
        NSUInteger rows = frame.end_row - frame.first_row;
        double uploadStart = CACurrentMediaTime();
        [_source replaceRegion:MTLRegionMake2D(0, frame.first_row, _info.width, rows)
            mipmapLevel:0 withBytes:frame.pixels + stride * frame.first_row bytesPerRow:stride];
        _upload += CACurrentMediaTime() - uploadStart;
        _uploadBytes += stride * rows;
    }
    id<MTLCommandBuffer> cmd = [_queue commandBuffer];
    id<MTLRenderCommandEncoder> draw = [cmd renderCommandEncoderWithDescriptor:pass];
    double w = view.drawableSize.width, h = view.drawableSize.height;
    double scale = MIN(w / _info.width, h / _info.height);
    double dw = _info.width * scale, dh = _info.height * scale;
    [draw setViewport:(MTLViewport){(w-dw)/2, (h-dh)/2, dw, dh, 0, 1}];
    [draw setRenderPipelineState:_pipeline];
    [draw setFragmentTexture:_source atIndex:0];
    [draw setFragmentBytes:&_info.color length:sizeof(_info.color) atIndex:0];
    const float matte = 0;
    [draw setFragmentBytes:&matte length:sizeof(matte) atIndex:1];
    [draw drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    [draw endEncoding];
    [drawable addPresentedHandler:^(id<MTLDrawable> d) {
        if (d.presentedTime > 0) {
            @synchronized (self) {
                if (self->_presentationEvents)
                    [self->_presentationEvents addObject:@[@(d.presentedTime - self->_start), @(index)]];
                if (!atomic_load(&self->_presented)) {
                    self->_firstPresent = d.presentedTime;
                    self->_firstPresentFrame = index;
                }
                double lag = d.presentedTime - self->_firstPresent -
                             ((double)index - self->_firstPresentFrame) / rate;
                self->_maxLag = MAX(self->_maxLag, lag);
                if (lag > 1.0/rate) self->_latePresent++;
                atomic_fetch_add(&self->_presented, 1);
            }
        }
    }];
    [cmd presentDrawable:drawable];
    [cmd commit];
    // A single shared source texture can be modified again only after sampling.
    [cmd waitUntilCompleted];
    if (cmd.status != MTLCommandBufferStatusCompleted) { NSLog(@"%@", cmd.error); exit(2); }
    if (cmd.GPUEndTime > cmd.GPUStartTime) _gpu += cmd.GPUEndTime - cmd.GPUStartTime;
    else _timestamps = NO;
    _peakMetal = MAX(_peakMetal, view.device.currentAllocatedSize);
    _ordinal = index;
    _submitted++;
}
@end

int main(int argc, const char **argv) {
    @autoreleasepool {
        if (argc == 2 && strcmp(argv[1], "--check-hdr") == 0) return probeHDR(MTLCreateSystemDefaultDevice());
        if (argc >= 2 && strcmp(argv[1], "--capture-linear") == 0) {
            if (argc == 4 || (argc == 5 && strcmp(argv[4], "black") == 0))
                return captureLinear(argv[2], argv[3], NO);
            if (argc == 5 && strcmp(argv[4], "white") == 0) return captureLinear(argv[2], argv[3], YES);
            fprintf(stderr, "usage: qualix-player --capture-linear movie.qlx output.rgba16f [black|white]\n");
            return 2;
        }
        BOOL fullscreen = argc == 4 && strcmp(argv[3], "--fullscreen") == 0;
        if (argc < 2 || argc > 4 || (argc == 4 && !fullscreen)) {
            fprintf(stderr, "usage: qualix-player movie.qlx [loops [--fullscreen]]\n"); return 2;
        }
        NSInteger loops = argc >= 3 ? @(argv[2]).integerValue : 1;
        if (loops < 1 || loops > 10000) return 2;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!device) { fprintf(stderr, "Metal unavailable\n"); return 2; }
        NSRect rect = fullscreen ? NSScreen.mainScreen.frame : NSMakeRect(0, 0, 960, 540);
        NSWindowStyleMask style = fullscreen ? NSWindowStyleMaskBorderless :
            NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskResizable;
        NSWindow *window = [[NSWindow alloc] initWithContentRect:rect
            styleMask:style
            backing:NSBackingStoreBuffered defer:NO];
        MTKView *view = [[MTKView alloc] initWithFrame:rect device:device];
        Player * __attribute__((objc_precise_lifetime)) player = [[Player alloc] initWithFile:@(argv[1]) view:view loops:loops];
        if (!player) return 2;
        view.delegate = player; window.delegate = player;
        window.title = @"QuaLix";
        window.contentView = view;
        if (!fullscreen) [window center];
        [window makeKeyAndOrderFront:nil]; [NSApp activateIgnoringOtherApps:YES];
        [player paceView:view onScreen:window.screen];
        [NSApp run];
    }
    return 0;
}

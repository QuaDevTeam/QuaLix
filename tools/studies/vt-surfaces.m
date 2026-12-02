// Measure synchronous VideoToolbox decoding into native displayable surfaces.
// Pass a compressed MP4/MOV track. No pixel conversion, readback or drawing.
#import <AVFoundation/AVFoundation.h>
#import <VideoToolbox/VideoToolbox.h>
#include <time.h>

typedef struct {
    NSUInteger frames;
    size_t surfaceBytes;
    OSType format;
    OSStatus error;
} Output;

static void decoded(void *context, void *ref, OSStatus status, VTDecodeInfoFlags flags,
                    CVImageBufferRef image, CMTime pts, CMTime duration) {
    Output *out = context;
    if (status || !image || (flags & kVTDecodeInfo_FrameDropped)) {
        out->error = status ? status : -1;
        return;
    }
    out->frames++;
    out->surfaceBytes = MAX(out->surfaceBytes, CVPixelBufferGetDataSize(image));
    out->format = CVPixelBufferGetPixelFormatType(image);
}

static int measure(NSString *path) {
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:[NSURL fileURLWithPath:path] options:nil];
    AVAssetTrack *track = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
    NSError *error = nil;
    AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:asset error:&error];
    if (!reader || !track) return 1;
    AVAssetReaderTrackOutput *packets = [[AVAssetReaderTrackOutput alloc] initWithTrack:track outputSettings:nil];
    packets.alwaysCopiesSampleData = NO;
    [reader addOutput:packets];
    if (![reader startReading]) return 1;
    Output out = {0};
    VTDecompressionOutputCallbackRecord callback = {decoded, &out};
    VTDecompressionSessionRef session = NULL;
    NSDictionary *requireHW = @{(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: @YES};
    NSDictionary *attrs = @{(__bridge NSString *)kCVPixelBufferMetalCompatibilityKey: @YES};
    NSMutableArray<NSNumber *> *times = [NSMutableArray array];
    OSStatus status = noErr;
    const char *stage = "read";
    CMSampleBufferRef sample;
    while ((sample = [packets copyNextSampleBuffer])) {
        if (CMSampleBufferGetNumSamples(sample) == 0) {
            CFRelease(sample); // AVAssetReader also emits timeline markers.
            continue;
        }
        if (!session) {
            stage = "create";
            status = VTDecompressionSessionCreate(NULL, CMSampleBufferGetFormatDescription(sample),
                (__bridge CFDictionaryRef)requireHW, (__bridge CFDictionaryRef)attrs, &callback, &session);
            if (!status) {
                stage = "verify hardware";
                CFTypeRef active = NULL;
                status = VTSessionCopyProperty(session, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
                                               NULL, &active);
                if (!status && (!active || !CFEqual(active, kCFBooleanTrue))) status = -1;
                if (active) CFRelease(active);
            }
        }
        uint64_t start = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        if (!status) {
            stage = "decode";
            status = VTDecompressionSessionDecodeFrame(session, sample, 0, NULL, NULL);
        }
        if (!status) {
            stage = "wait";
            status = VTDecompressionSessionWaitForAsynchronousFrames(session);
        }
        [times addObject:@(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - start)];
        CFRelease(sample);
        if (status || out.error) break;
    }
    if (session) {
        if (!status) status = VTDecompressionSessionFinishDelayedFrames(session);
        if (!status) status = VTDecompressionSessionWaitForAsynchronousFrames(session);
        VTDecompressionSessionInvalidate(session);
        CFRelease(session);
    }
    if (status || out.error || reader.status != AVAssetReaderStatusCompleted || !out.frames ||
        times.count != out.frames) {
        fprintf(stderr, "VideoToolbox %s status %d, callback %d, output %lu/%lu, reader %s\n",
                stage, (int)status, (int)out.error, (unsigned long)out.frames, (unsigned long)times.count,
                reader.error.description.UTF8String ?: "");
        return 1;
    }
    NSArray<NSNumber *> *sorted = [times sortedArrayUsingSelector:@selector(compare:)];
    printf("{\"hardware_session\":true,\"frames\":%lu,\"submit_wait_p95_ns\":%llu,"
           "\"surface_bytes\":%zu,\"format_fourcc\":\"%c%c%c%c\"}\n",
           (unsigned long)out.frames, sorted[(times.count * 95 + 99) / 100 - 1].unsignedLongLongValue,
           out.surfaceBytes, (int)(out.format >> 24), (int)(out.format >> 16 & 255),
           (int)(out.format >> 8 & 255), (int)(out.format & 255));
    return 0;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        return argc == 2 ? measure([NSString stringWithUTF8String:argv[1]]) : 1;
    }
}

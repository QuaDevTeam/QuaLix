#import "render.h"
#include "qualix.h"
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

static NSString *shaderSource(void) {
    return @"#include <metal_stdlib>\n"
    "using namespace metal;\n"
    "struct V { float4 p [[position]]; float2 uv; };\n"
    "vertex V vertex_main(uint id [[vertex_id]]) {\n"
    "  float2 uv = float2((id << 1) & 2, id & 2);\n"
    "  return { float4(uv * float2(2,-2) + float2(-1,1),0,1), uv }; }\n"
    "fragment float4 color_main(V v [[stage_in]], texture2d<float> tex [[texture(0)]],\n"
    "                           constant uint& color [[buffer(0)]], constant float& matte [[buffer(1)]]) {\n"
    "  constexpr sampler s(coord::normalized, address::clamp_to_edge, filter::nearest);\n"
    "  float4 p = tex.sample(s,v.uv); float3 c = p.rgb;\n"
    "  if (color == 2) {\n" // BT.2100 PQ EOTF, 1.0 in the layer represents 100 cd/m2.
    "    float3 n = pow(c, float3(32.0/2523.0));\n"
    "    c = 100.0 * pow(max(n - 3424.0/4096.0, 0.0) /\n"
    "        (2413.0/128.0 - (2392.0/128.0)*n),float3(16384.0/2610.0));\n"
    "  } else if (color == 3) {\n" // HLG inverse OETF; Core Animation applies the display OOTF.
    "    c = select(c*c/3.0, (exp((c-0.55991073)/0.17883277)+0.28466892)/12.0, c>0.5);\n"
    "  }\n"
    "  return float4(c*p.a + matte*(1.0-p.a),1.0); }\n";
}

id<MTLRenderPipelineState> makePipeline(id<MTLDevice> device) {
    NSError *error = nil;
    id<MTLLibrary> lib = [device newLibraryWithSource:shaderSource() options:nil error:&error];
    if (!lib) { NSLog(@"%@", error); return nil; }
    MTLRenderPipelineDescriptor *pipe = [MTLRenderPipelineDescriptor new];
    pipe.vertexFunction = [lib newFunctionWithName:@"vertex_main"];
    pipe.fragmentFunction = [lib newFunctionWithName:@"color_main"];
    pipe.colorAttachments[0].pixelFormat = MTLPixelFormatRGBA16Float;
    id<MTLRenderPipelineState> result = [device newRenderPipelineStateWithDescriptor:pipe error:&error];
    if (!result) NSLog(@"%@", error);
    return result;
}

static BOOL renderOffscreen(id<MTLCommandQueue> queue, id<MTLRenderPipelineState> pipeline,
                            id<MTLTexture> input, id<MTLTexture> output, uint32_t color, float matte) {
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor new];
    pass.colorAttachments[0].texture = output;
    pass.colorAttachments[0].loadAction = MTLLoadActionDontCare;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    id<MTLCommandBuffer> cmd = [queue commandBuffer];
    id<MTLRenderCommandEncoder> draw = [cmd renderCommandEncoderWithDescriptor:pass];
    [draw setRenderPipelineState:pipeline];
    [draw setFragmentTexture:input atIndex:0];
    [draw setFragmentBytes:&color length:sizeof(color) atIndex:0];
    [draw setFragmentBytes:&matte length:sizeof(matte) atIndex:1];
    [draw drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    [draw endEncoding];
    if (output.storageMode == MTLStorageModeManaged) {
        id<MTLBlitCommandEncoder> blit = [cmd blitCommandEncoder];
        [blit synchronizeResource:output]; [blit endEncoding];
    }
    [cmd commit]; [cmd waitUntilCompleted];
    return cmd.status == MTLCommandBufferStatusCompleted;
}

// Check the actual presentation shader at three independent BT.2100 code
// values using float16 readback. This measurement is upstream of the display.
int probeHDR(id<MTLDevice> device) {
    id<MTLRenderPipelineState> pipeline = makePipeline(device);
    id<MTLCommandQueue> queue = [device newCommandQueue];
    if (!pipeline || !queue) return 2;
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:
        MTLPixelFormatRGB10A2Unorm width:1 height:1 mipmapped:NO];
    desc.storageMode = device.hasUnifiedMemory ? MTLStorageModeShared : MTLStorageModeManaged;
    desc.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> input = [device newTextureWithDescriptor:desc];
    desc.pixelFormat = MTLPixelFormatRGBA16Float;
    desc.usage = MTLTextureUsageRenderTarget;
    id<MTLTexture> output = [device newTextureWithDescriptor:desc];
    if (!input || !output) return 2;
    uint32_t word = 64u | (512u << 10) | (940u << 20) | (3u << 30);
    [input replaceRegion:MTLRegionMake2D(0,0,1,1) mipmapLevel:0 withBytes:&word bytesPerRow:4];
    const double expected[2][3] = {{0.0010085351,0.92698470,46.54397320},
                                  {0.0013046302,0.08349648,0.64393420}};
    NSMutableDictionary *result = [NSMutableDictionary new];
    for (uint32_t color = QLX_PQ10; color <= QLX_HLG10; color++) {
        if (!renderOffscreen(queue, pipeline, input, output, color, 0)) return 2;
        _Float16 pixel[4] = {0};
        [output getBytes:pixel bytesPerRow:8 fromRegion:MTLRegionMake2D(0,0,1,1) mipmapLevel:0];
        for (int i = 0; i < 3; i++) {
            double ref = expected[color-QLX_PQ10][i];
            if (!isfinite((double)pixel[i]) || fabs((double)pixel[i] - ref) > ref * 0.002) return 1;
        }
        if (pixel[3] != 1) return 1;
        result[color == QLX_PQ10 ? @"pq_linear_100_nits" : @"hlg_scene_linear"] =
            @[@((double)pixel[0]), @((double)pixel[1]), @((double)pixel[2])];
    }
    result[@"input_rgb10"] = @[@64,@512,@940];
    NSData *json = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
    fwrite(json.bytes,1,json.length,stdout); puts("");
    return 0;
}

ptrdiff_t readFileAt(void *context, uint64_t offset, uint8_t *dest, size_t size) {
    ssize_t n;
    do { n = pread(*(int *)context, dest, size, (off_t)offset); } while (n < 0 && errno == EINTR);
    return n;
}

// Capture in the same linear space sent to the layer, with optional reference white.
static BOOL writeLinearFrames(QlxDecoder *clip, QlxInfo info, FILE *file, BOOL white) {
    id<MTLDevice> device = MTLCreateSystemDefaultDevice();
    id<MTLCommandQueue> queue = [device newCommandQueue];
    id<MTLRenderPipelineState> pipeline = makePipeline(device);
    const MTLPixelFormat format = info.color == QLX_SRGB8 ? MTLPixelFormatRGBA8Unorm_sRGB : MTLPixelFormatRGB10A2Unorm;
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:format
        width:info.width height:info.height mipmapped:NO];
    desc.storageMode = device.hasUnifiedMemory ? MTLStorageModeShared : MTLStorageModeManaged;
    desc.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> input = [device newTextureWithDescriptor:desc];
    desc.pixelFormat = MTLPixelFormatRGBA16Float;
    desc.usage = MTLTextureUsageRenderTarget;
    id<MTLTexture> output = [device newTextureWithDescriptor:desc];
    if (!pipeline || !queue || !input || !output) return NO;
    NSUInteger stride = (NSUInteger)info.width * 8, size = stride * info.height;
    NSMutableData *readback = [NSMutableData dataWithLength:size];
    MTLRegion rect = MTLRegionMake2D(0, 0, info.width, info.height);
    float matte = !white ? 0 : info.color == QLX_SRGB8 ? 1 :
        info.color == QLX_PQ10 ? 2.03f : powf(0.203f, 1.0f/1.2f);
    for (uint32_t i = 0; i < info.frames; ++i) @autoreleasepool {
        QlxFrame f;
        if (qlx_decode(clip, i, &f)) return NO;
        [input replaceRegion:rect mipmapLevel:0 withBytes:f.pixels bytesPerRow:info.width * 4];
        if (!renderOffscreen(queue, pipeline, input, output, info.color, matte)) return NO;
        [output getBytes:readback.mutableBytes bytesPerRow:stride fromRegion:rect mipmapLevel:0];
        if (fwrite(readback.bytes, 1, size, file) != size) return NO;
    }
    return YES;
}

int captureLinear(const char *path, const char *dest, BOOL white) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) { perror(path); return 2; }
    struct stat st;
    QlxDecoder *clip = NULL;
    QlxInfo info;
    BOOL valid = fstat(fd, &st) == 0 && st.st_size > 0 &&
        qlx_open_stream(readFileAt, &fd, st.st_size, QLX_DEFAULT_BUDGET, NULL, 0, &clip, &info) == 0;
    FILE *file = valid ? fopen(dest, "wbx") : NULL;
    if (valid && !file) perror(dest);
    BOOL ok = file && writeLinearFrames(clip, info, file, white);
    if (file) {
        if (fclose(file) != 0) ok = NO;
        if (!ok) unlink(dest);
    }
    qlx_close(clip); close(fd);
    return ok ? 0 : 2;
}

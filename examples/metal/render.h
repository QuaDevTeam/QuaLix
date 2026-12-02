#pragma once
#import <Metal/Metal.h>
#include <stddef.h>

id<MTLRenderPipelineState> makePipeline(id<MTLDevice> device);
int probeHDR(id<MTLDevice> device);
int captureLinear(const char *path, const char *destination, BOOL white);
ptrdiff_t readFileAt(void *context, uint64_t offset, uint8_t *dest, size_t size);

#include "qualix.h"
#include <inttypes.h>
#include <stdio.h>

// Generated with: qualix solidify movie.qlx asset.c intro
extern const uint8_t qlx_asset_intro[];
extern const size_t qlx_asset_intro_size;

int main(void) {
    QlxDecoder *clip = NULL;
    QlxInfo info;
    if (qlx_open(qlx_asset_intro, qlx_asset_intro_size, QLX_DEFAULT_BUDGET, &clip, &info)) return 1;
    uint64_t hash = UINT64_C(14695981039346656037);
    for (uint32_t i = 0; i < info.frames; ++i) {
        QlxFrame frame;
        if (qlx_decode(clip, i, &frame)) { qlx_close(clip); return 1; }
        for (size_t j = 0; j < frame.length; ++j)
            hash = (hash ^ frame.pixels[j]) * UINT64_C(1099511628211);
    }
    printf("%" PRIu32 "x%" PRIu32 " frames=%" PRIu32 " fnv64=%016" PRIx64 "\n",
           info.width, info.height, info.frames, hash);
    qlx_close(clip);
    return 0;
}

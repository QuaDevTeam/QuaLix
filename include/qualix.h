#ifndef QUADEVTEAM_QUALIX_H
#define QUADEVTEAM_QUALIX_H
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct QlxDecoder QlxDecoder;
typedef enum { QLX_SRGB8 = 1, QLX_PQ10 = 2, QLX_HLG10 = 3 } QlxColor;
typedef struct {
    uint32_t width, height, fps_num, fps_den, frames, key_interval, color, drop_bits;
} QlxInfo;
typedef struct {
    const uint8_t *pixels;
    size_t length;
    uint32_t first_row, end_row;
} QlxFrame;

#define QLX_ADAPTIVE_QUANTIZATION 255u
#define QLX_DEFAULT_BUDGET ((size_t)160 * 1024 * 1024)
/* Inspect only the header, to select a texture format and size. */
int32_t qlx_probe(const uint8_t *bytes, size_t length, QlxInfo *out);
/* Borrow immutable asset bytes until close. Output slots must be disjoint.
   Returns 0 on success, -1 for argument errors, -2 for data or budget errors.
   Inputs may be unaligned slices of a larger pack. One caller per handle. */
int32_t qlx_open(const uint8_t *bytes, size_t length, size_t budget,
                 QlxDecoder **out, QlxInfo *info);
/* Use an initialized, contiguous width*height*4-byte buffer as the reference
   surface. Lend it exclusively until close. The asset, pixels and output slots
   must be disjoint. Finish GPU reads of a returned frame before decode/close. */
int32_t qlx_open_into(const uint8_t *bytes, size_t length, size_t budget,
                      uint8_t *pixels, size_t size, QlxDecoder **out, QlxInfo *info);
/* Offset is relative to the verified QLX member. Return bytes read or -1 for
   error. Retain context until close. A null/zero surface requests an owned
   frame. The budget here includes the stream reader's 64 KiB buffer. */
typedef ptrdiff_t (*QlxReadAt)(void *context, uint64_t offset, uint8_t *dest, size_t size);
int32_t qlx_open_stream(QlxReadAt read_at, void *context, uint64_t member_length, size_t budget,
                        uint8_t *pixels, size_t size, QlxDecoder **out, QlxInfo *info);
/* Out pixels are read-only, tightly packed, valid until next decode or close.
   Upload rows [first_row,end_row) if the texture contains the previous frame.
   A consumer creating a new texture must initialize it with the entire frame. */
int32_t qlx_decode(QlxDecoder *decoder, uint32_t number, QlxFrame *out);
void qlx_close(QlxDecoder *decoder);

#ifdef __cplusplus
}
#endif
#endif

#pragma once
#include "qualix.h"
#include "core/assets/Texture2D.h"

namespace qualix {
// Retain the QPK asset lease in the host until close(). One instance per stream.
class CreatorClip final {
public:
    CreatorClip() = default;
    CreatorClip(const CreatorClip&) = delete;
    CreatorClip& operator=(const CreatorClip&) = delete;
    ~CreatorClip() { close(); }

    bool open(const uint8_t* data, size_t size, size_t budget = QLX_DEFAULT_BUDGET) {
        QlxDecoder* next = nullptr;
        QlxInfo metadata{};
        if (qlx_open(data, size, budget, &next, &metadata) != 0) return false;
        close();
        decoder_ = next;
        info_ = metadata;
        return true;
    }
    const QlxInfo& info() const { return info_; }
    bool decode(uint32_t index, QlxFrame& frame) {
        return qlx_decode(decoder_, index, &frame) == 0;
    }
    // Ordinary Creator sprites expect RGBA8888. HDR material/render pipelines
    // consume decode() directly with the packed format and tagged transfer.
    bool upload_srgb(cc::Texture2D& target, uint32_t index, bool contains_previous = false) {
        if (info_.color != QLX_SRGB8 || target.getWidth() != info_.width ||
            target.getHeight() != info_.height || target.getPixelFormat() != cc::PixelFormat::RGBA8888)
            return false;
        QlxFrame frame{};
        if (!decode(index, frame)) return false;
        if (!contains_previous || frame.first_row < frame.end_row) target.uploadData(frame.pixels);
        return true;
    }
    void close() {
        qlx_close(decoder_);
        decoder_ = nullptr;
        info_ = {};
    }

private:
    QlxDecoder* decoder_ = nullptr;
    QlxInfo info_{};
};
} // namespace qualix

#include "FrameReader.h"

#include <algorithm>
#include <cstring>

namespace openwebcam {
namespace {

constexpr std::uint32_t FrameMagic = 0x314D4357;
constexpr int MaxWidth = 1920;
constexpr int MaxHeight = 1080;
constexpr int SourcePixelBytes = 4;
constexpr std::size_t HeaderBytes = 64;
constexpr std::size_t MaxFrameBytes = MaxWidth * MaxHeight * SourcePixelBytes;
constexpr ULONGLONG FreshnessMillis = 1200;
constexpr ULONGLONG RetryMillis = 250;

struct FrameHeader {
    std::uint32_t magic;
    std::int32_t width;
    std::int32_t height;
    std::int32_t stride;
    ULONGLONG updatedAt;
    std::uint64_t sequence;
};

static_assert(sizeof(FrameHeader) == 32 && offsetof(FrameHeader, updatedAt) == 16 &&
              offsetof(FrameHeader, sequence) == 24);

bool IsFresh(const FrameHeader& header, ULONGLONG now) {
    return header.magic == FrameMagic &&
           header.width > 0 && header.width <= MaxWidth &&
           header.height > 0 && header.height <= MaxHeight &&
           header.stride == header.width * SourcePixelBytes &&
           header.updatedAt <= now && now - header.updatedAt <= FreshnessMillis;
}

}  // namespace

FrameReader::FrameReader(const wchar_t* mappingName, const wchar_t* mutexName)
    : mappingName_(mappingName), mutexName_(mutexName), frame_(MaxFrameBytes) {}

FrameReader::~FrameReader() {
    Close();
}

void FrameReader::Close() noexcept {
    if (mappedBytes_) {
        UnmapViewOfFile(mappedBytes_);
        mappedBytes_ = nullptr;
    }
    if (mutex_) {
        CloseHandle(mutex_);
        mutex_ = nullptr;
    }
    width_ = 0;
    height_ = 0;
    retryAfter_ = 0;
    updatedAt_ = 0;
    sequence_ = 0;
}

bool FrameReader::Connect() {
    if (mappedBytes_) {
        return true;
    }
    const ULONGLONG now = GetTickCount64();
    if (now < retryAfter_) {
        return false;
    }
    retryAfter_ = now + RetryMillis;
    HANDLE mutex = OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, FALSE, mutexName_);
    if (!mutex) {
        return false;
    }
    HANDLE mapping = OpenFileMappingW(FILE_MAP_READ, FALSE, mappingName_);
    const BYTE* view = mapping ? static_cast<const BYTE*>(
        MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, HeaderBytes + MaxFrameBytes)) : nullptr;
    if (mapping) {
        CloseHandle(mapping);
    }
    if (!view) {
        CloseHandle(mutex);
        return false;
    }
    mutex_ = mutex;
    mappedBytes_ = view;
    return true;
}

void FrameReader::Refresh() {
    if (GetTickCount64() - updatedAt_ > FreshnessMillis) {
        width_ = 0;
        height_ = 0;
    }
    if (!Connect()) {
        return;
    }
    const DWORD waitResult = WaitForSingleObject(mutex_, 2);
    if (waitResult == WAIT_ABANDONED) {
        ReleaseMutex(mutex_);
        width_ = 0;
        height_ = 0;
        return;
    }
    if (waitResult != WAIT_OBJECT_0) {
        // Retain the last complete frame during brief writer contention.
        return;
    }

    FrameHeader header{};
    std::memcpy(&header, mappedBytes_, sizeof(header));
    if (IsFresh(header, GetTickCount64())) {
        if (updatedAt_ != header.updatedAt || sequence_ != header.sequence ||
            width_ != header.width || height_ != header.height) {
            std::memcpy(frame_.data(), mappedBytes_ + HeaderBytes,
                        static_cast<std::size_t>(header.stride) * header.height);
        }
        updatedAt_ = header.updatedAt;
        sequence_ = header.sequence;
        width_ = header.width;
        height_ = header.height;
    } else {
        width_ = 0;
        height_ = 0;
    }
    ReleaseMutex(mutex_);
}

void FrameReader::Render(BYTE* destination, int width, int height, int pixelBytes) const {
    const int destinationStride = (width * pixelBytes + 3) & ~3;
    if (width_ == 0) {
        std::memset(destination, 0, static_cast<std::size_t>(destinationStride) * height);
        return;
    }

    if (width_ == width && height_ == height && pixelBytes == SourcePixelBytes) {
        for (int y = 0; y < height; ++y) {
            std::memcpy(destination + (height - 1 - y) * destinationStride,
                        frame_.data() + y * destinationStride, destinationStride);
        }
        return;
    }

    const int fittedWidth = (std::max)(1, (std::min)(width, height * width_ / height_));
    const int fittedHeight = (std::max)(1, (std::min)(height, width * height_ / width_));
    const int left = (width - fittedWidth) / 2;
    const int top = (height - fittedHeight) / 2;
    if (left != 0 || top != 0 || fittedWidth != width || fittedHeight != height) {
        std::memset(destination, 0, static_cast<std::size_t>(destinationStride) * height);
    }

    // Shared rows are top-down. A positive-height DirectShow RGB bitmap is bottom-up.
    int sourceColumns[MaxWidth];
    for (int x = 0; x < fittedWidth; ++x) {
        sourceColumns[x] = x * width_ / fittedWidth * SourcePixelBytes;
    }
    for (int y = 0; y < fittedHeight; ++y) {
        const BYTE* sourceRow = frame_.data() + (y * height_ / fittedHeight) * width_ * SourcePixelBytes;
        BYTE* destinationRow = destination + (height - 1 - top - y) * destinationStride + left * pixelBytes;
        for (int x = 0; x < fittedWidth; ++x) {
            std::memcpy(destinationRow + x * pixelBytes, sourceRow + sourceColumns[x], pixelBytes);
        }
    }
}

}  // namespace openwebcam

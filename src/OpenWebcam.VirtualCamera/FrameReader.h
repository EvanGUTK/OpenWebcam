#pragma once

#include <Windows.h>

#include <cstddef>
#include <cstdint>
#include <vector>

namespace openwebcam {

inline constexpr wchar_t DefaultMappingName[] = L"Local\\OpenWebcam.Frame.v1";
inline constexpr wchar_t DefaultMutexName[] = L"Local\\OpenWebcam.FrameLock.v1";

class FrameReader {
public:
    explicit FrameReader(const wchar_t* mappingName = DefaultMappingName,
                         const wchar_t* mutexName = DefaultMutexName);
    ~FrameReader();
    FrameReader(const FrameReader&) = delete;
    FrameReader& operator=(const FrameReader&) = delete;

    void Refresh();
    void Render(BYTE* destination, int width, int height, int bytesPerPixel) const;
    void Close() noexcept;

private:
    bool Connect();

    const wchar_t* mappingName_;
    const wchar_t* mutexName_;
    HANDLE mutex_ = nullptr;
    const BYTE* mappedBytes_ = nullptr;
    ULONGLONG retryAfter_ = 0;
    ULONGLONG updatedAt_ = 0;
    std::uint64_t sequence_ = 0;
    std::vector<BYTE> frame_;
    int width_ = 0;
    int height_ = 0;
};

}  // namespace openwebcam

#include "FrameReader.h"

#include <algorithm>
#include <array>
#include <cstring>
#include <iostream>
#include <string>

namespace {

constexpr DWORD MappingBytes = 64 + 1920 * 1080 * 4;
constexpr std::size_t PixelOffset = 64;
constexpr std::uint32_t Ready = 0x314D4357;
constexpr std::array<BYTE, 4> Red{0, 0, 255, 255};
constexpr std::array<BYTE, 4> Green{0, 255, 0, 255};
constexpr std::array<BYTE, 4> Blue{255, 0, 0, 255};
constexpr std::array<BYTE, 4> White{255, 255, 255, 255};

template <typename Value>
void Write(BYTE* memory, std::size_t offset, const Value& value) {
    std::memcpy(memory + offset, &value, sizeof(value));
}

void Publish(BYTE* memory, ULONGLONG at, std::uint64_t sequence = 0,
             const std::array<BYTE, 4>& firstPixel = Red, std::int32_t stride = 8) {
    Write(memory, 0, std::uint32_t{0});
    Write(memory, 4, std::int32_t{2});
    Write(memory, 8, std::int32_t{2});
    Write(memory, 12, stride);
    Write(memory, 16, at);
    Write(memory, 24, sequence);
    Write(memory, PixelOffset, firstPixel);
    Write(memory, PixelOffset + 4, Green);
    Write(memory, PixelOffset + 8, Blue);
    Write(memory, PixelOffset + 12, White);
    Write(memory, 0, Ready);
}

template <std::size_t Size>
bool IsBlack(const std::array<BYTE, Size>& frame) {
    return std::all_of(frame.begin(), frame.end(), [](BYTE value) { return value == 0; });
}

bool Require(bool condition, const char* description) {
    if (!condition) {
        std::cerr << description << '\n';
    }
    return condition;
}

}  // namespace

int main() {
    const auto suffix = std::to_wstring(GetCurrentProcessId());
    const auto mutexName = L"Local\\OpenWebcam.FrameTestLock." + suffix;
    const auto mappingName = L"Local\\OpenWebcam.FrameTest." + suffix;
    HANDLE mutex = CreateMutexW(nullptr, FALSE, mutexName.c_str());
    HANDLE mapping = CreateFileMappingW(INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE, 0,
                                        MappingBytes, mappingName.c_str());
    auto* view = mapping ? static_cast<BYTE*>(MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0,
                                                           MappingBytes)) : nullptr;
    if (!Require(mutex && mapping && view, "Could not create the frame fixture.")) {
        return 1;
    }

    openwebcam::FrameReader reader(mappingName.c_str(), mutexName.c_str());
    std::array<BYTE, 32> frame{};
    frame.fill(255);
    reader.Refresh();
    reader.Render(frame.data(), 4, 2, 4);
    bool passed = Require(IsBlack(frame), "An idle camera must render black.");

    const ULONGLONG timestamp = GetTickCount64();
    Publish(view, timestamp, 1);
    reader.Refresh();
    reader.Render(frame.data(), 4, 2, 4);
    std::array<BYTE, 32> expected{};
    Write(expected.data(), 4, Blue);
    Write(expected.data(), 8, White);
    Write(expected.data(), 20, Red);
    Write(expected.data(), 24, Green);
    passed &= Require(frame == expected, "Expected centered, bottom-up RGB32 pixels.");

    Publish(view, timestamp, 2, Blue);
    reader.Refresh();
    reader.Render(frame.data(), 4, 2, 4);
    Write(expected.data(), 20, Blue);
    passed &= Require(frame == expected, "A new sequence in the same clock tick must replace the previous frame.");

    Publish(view, timestamp, 1, Green);
    reader.Refresh();
    reader.Render(frame.data(), 4, 2, 4);
    Write(expected.data(), 20, Green);
    passed &= Require(frame == expected, "A restarted publisher may use a lower sequence.");

    Publish(view, timestamp - 100);
    reader.Refresh();
    Publish(view, timestamp, 0, Blue);
    reader.Refresh();
    reader.Render(frame.data(), 4, 2, 4);
    Write(expected.data(), 20, Blue);
    passed &= Require(frame == expected, "A legacy publisher without a sequence still updates by timestamp.");

    Publish(view, GetTickCount64(), 0, Red, 4);
    reader.Refresh();
    reader.Render(frame.data(), 4, 2, 4);
    passed &= Require(IsBlack(frame), "An invalid source stride must render black.");

    Publish(view, GetTickCount64() - 1201);
    reader.Refresh();
    reader.Render(frame.data(), 4, 2, 4);
    passed &= Require(IsBlack(frame), "An expired frame must render black.");

    UnmapViewOfFile(view);
    CloseHandle(mapping);
    CloseHandle(mutex);
    return passed ? 0 : 1;
}

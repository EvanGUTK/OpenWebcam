#include <streams.h>
#include <ks.h>
#include <ksmedia.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cstddef>
#include <cstring>
#include <limits>
#include <memory>
#include <new>
#include <thread>

#include "FrameReader.h"

namespace {

constexpr GUID CameraClassId =
    {0x0209d96b, 0x6d6b, 0x416d, {0x84, 0x33, 0x05, 0xc1, 0x4a, 0x7d, 0x85, 0xbc}};
constexpr wchar_t CameraName[] = L"OpenWebcam";
constexpr REFERENCE_TIME TicksPerSecond = 10'000'000;

struct Mode {
    LONG width;
    LONG height;
    LONG framesPerSecond;
    WORD bits;

    constexpr REFERENCE_TIME FrameDuration() const { return TicksPerSecond / framesPerSecond; }
    constexpr LONG ImageSize() const { return ((width * (bits / 8) + 3) & ~3) * height; }
    const GUID& SubType() const { return bits == 32 ? MEDIASUBTYPE_RGB32 : MEDIASUBTYPE_RGB24; }
};

constexpr auto Modes = [] {
    std::array<Mode, 18> modes{};
    std::size_t index = 0;
    for (const WORD bits : {WORD{32}, WORD{24}}) {
        for (const auto& size : {std::array<LONG, 2>{1280, 720}, {1920, 1080}, {640, 480}}) {
            for (const LONG rate : {30, 60, 24}) {
                modes[index++] = Mode{size[0], size[1], rate, bits};
            }
        }
    }
    return modes;
}();

HRESULT MakeMediaType(const Mode& mode, CMediaType& mediaType) {
    VIDEOINFO info{};
    info.AvgTimePerFrame = mode.FrameDuration();
    info.dwBitRate = static_cast<DWORD>(mode.ImageSize()) * 8 * mode.framesPerSecond;
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = mode.width;
    info.bmiHeader.biHeight = mode.height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = mode.bits;
    info.bmiHeader.biCompression = BI_RGB;
    info.bmiHeader.biSizeImage = mode.ImageSize();

    mediaType.SetType(&MEDIATYPE_Video);
    mediaType.SetSubtype(&mode.SubType());
    mediaType.SetFormatType(&FORMAT_VideoInfo);
    mediaType.SetTemporalCompression(FALSE);
    mediaType.SetSampleSize(mode.ImageSize());
    return mediaType.SetFormat(reinterpret_cast<BYTE*>(&info), sizeof(info)) ? S_OK : E_OUTOFMEMORY;
}

const Mode* FindMode(const AM_MEDIA_TYPE& mediaType) {
    if (mediaType.majortype != MEDIATYPE_Video || mediaType.formattype != FORMAT_VideoInfo ||
        mediaType.cbFormat < sizeof(VIDEOINFOHEADER) || !mediaType.pbFormat) {
        return nullptr;
    }
    // RGB24 and RGB32 need only the header; a color table is optional.
    VIDEOINFOHEADER info{};
    std::memcpy(&info, mediaType.pbFormat, sizeof(info));
    const std::size_t bitmapBytes = mediaType.cbFormat - offsetof(VIDEOINFOHEADER, bmiHeader);
    if (info.bmiHeader.biSize < sizeof(BITMAPINFOHEADER) ||
        info.bmiHeader.biSize > bitmapBytes ||
        info.bmiHeader.biPlanes != 1 || info.bmiHeader.biCompression != BI_RGB) {
        return nullptr;
    }

    for (const auto& mode : Modes) {
        if (info.bmiHeader.biWidth == mode.width && info.bmiHeader.biHeight == mode.height &&
            info.bmiHeader.biBitCount == mode.bits && mediaType.subtype == mode.SubType() &&
            (info.AvgTimePerFrame == mode.FrameDuration() ||
             info.AvgTimePerFrame == mode.FrameDuration() + 1)) {
            return &mode;
        }
    }
    return nullptr;
}

class CameraPin final : public CSourceStream, public IAMStreamConfig, public IKsPropertySet {
public:
    CameraPin(HRESULT* result, CSource* filter)
        : CSourceStream(CameraName, result, filter, L"Capture") {}

    DECLARE_IUNKNOWN;

    STDMETHODIMP NonDelegatingQueryInterface(REFIID id, void** object) override {
        if (id == IID_IAMStreamConfig) {
            return GetInterface(static_cast<IAMStreamConfig*>(this), object);
        }
        if (id == IID_IKsPropertySet) {
            return GetInterface(static_cast<IKsPropertySet*>(this), object);
        }
        return CSourceStream::NonDelegatingQueryInterface(id, object);
    }

    STDMETHODIMP SetFormat(AM_MEDIA_TYPE* format) override {
        CAutoLock lock(m_pFilter->pStateLock());
        if (!m_pFilter->IsStopped()) {
            return VFW_E_NOT_STOPPED;
        }
        const Mode* requested = format ? FindMode(*format) : &Modes.front();
        if (!requested) {
            return VFW_E_INVALIDMEDIATYPE;
        }
        if (IsConnected() && requested != FindMode(m_mt)) {
            return VFW_E_ALREADY_CONNECTED;
        }
        preferred_ = format ? requested : nullptr;
        return S_OK;
    }

    STDMETHODIMP GetFormat(AM_MEDIA_TYPE** format) override {
        if (!format) {
            return E_POINTER;
        }
        *format = nullptr;
        CAutoLock lock(m_pFilter->pStateLock());
        if (IsConnected()) {
            *format = CreateMediaType(&m_mt);
            return *format ? S_OK : E_OUTOFMEMORY;
        }
        return CopyMode(preferred_ ? *preferred_ : Modes.front(), format);
    }

    STDMETHODIMP GetNumberOfCapabilities(int* count, int* size) override {
        if (!count || !size) {
            return E_POINTER;
        }
        *count = static_cast<int>(Modes.size());
        *size = sizeof(VIDEO_STREAM_CONFIG_CAPS);
        return S_OK;
    }

    STDMETHODIMP GetStreamCaps(int index, AM_MEDIA_TYPE** format, BYTE* capabilities) override {
        if (!format || !capabilities) {
            return E_POINTER;
        }
        *format = nullptr;
        if (index < 0) {
            return E_INVALIDARG;
        }
        if (static_cast<std::size_t>(index) >= Modes.size()) {
            return S_FALSE;
        }
        const auto& mode = Modes[index];
        VIDEO_STREAM_CONFIG_CAPS caps{};
        caps.guid = FORMAT_VideoInfo;
        caps.InputSize = {mode.width, mode.height};
        caps.MinCroppingSize = caps.MaxCroppingSize = caps.InputSize;
        caps.MinOutputSize = caps.MaxOutputSize = caps.InputSize;
        caps.CropGranularityX = caps.CropGranularityY = 1;
        caps.OutputGranularityX = caps.OutputGranularityY = 1;
        caps.MinFrameInterval = caps.MaxFrameInterval = mode.FrameDuration();
        const auto bitRate = static_cast<LONGLONG>(mode.ImageSize()) * 8 * mode.framesPerSecond;
        caps.MinBitsPerSecond = caps.MaxBitsPerSecond = static_cast<LONG>(
            (std::min)(bitRate, static_cast<LONGLONG>((std::numeric_limits<LONG>::max)())));
        std::memcpy(capabilities, &caps, sizeof(caps));
        return CopyMode(mode, format);
    }

    STDMETHODIMP Set(REFGUID, DWORD, void*, DWORD, void*, DWORD) override {
        return E_NOTIMPL;
    }

    STDMETHODIMP Get(REFGUID propertySet, DWORD property, void*, DWORD,
                     void* data, DWORD dataBytes, DWORD* returnedBytes) override {
        DWORD support = 0;
        const HRESULT result = QuerySupported(propertySet, property, &support);
        if (FAILED(result)) {
            return result;
        }
        if (returnedBytes) {
            *returnedBytes = sizeof(GUID);
        }
        if (!data) {
            return returnedBytes ? S_OK : E_POINTER;
        }
        if (dataBytes < sizeof(GUID)) {
            return E_UNEXPECTED;
        }
        std::memcpy(data, &PIN_CATEGORY_CAPTURE, sizeof(GUID));
        return S_OK;
    }

    STDMETHODIMP QuerySupported(REFGUID propertySet, DWORD property, DWORD* support) override {
        if (propertySet != AMPROPSETID_Pin) {
            return E_PROP_SET_UNSUPPORTED;
        }
        if (property != AMPROPERTY_PIN_CATEGORY) {
            return E_PROP_ID_UNSUPPORTED;
        }
        if (!support) {
            return E_POINTER;
        }
        *support = KSPROPERTY_SUPPORT_GET;
        return S_OK;
    }

protected:
    HRESULT GetMediaType(int index, CMediaType* mediaType) override {
        if (!mediaType) {
            return E_POINTER;
        }
        if (index < 0) {
            return E_INVALIDARG;
        }
        CAutoLock lock(m_pFilter->pStateLock());
        if (preferred_) {
            return index == 0 ? MakeMediaType(*preferred_, *mediaType) : VFW_S_NO_MORE_ITEMS;
        }
        if (static_cast<std::size_t>(index) >= Modes.size()) {
            return VFW_S_NO_MORE_ITEMS;
        }
        return MakeMediaType(Modes[index], *mediaType);
    }

    HRESULT CheckMediaType(const CMediaType* mediaType) override {
        if (!mediaType) {
            return E_POINTER;
        }
        CAutoLock lock(m_pFilter->pStateLock());
        const Mode* mode = FindMode(*mediaType);
        return mode && (!preferred_ || preferred_ == mode) ? S_OK : VFW_E_TYPE_NOT_ACCEPTED;
    }

    HRESULT DecideBufferSize(IMemAllocator* allocator, ALLOCATOR_PROPERTIES* requested) override {
        if (!allocator || !requested) {
            return E_POINTER;
        }
        const auto* mode = FindMode(m_mt);
        if (!mode) {
            return VFW_E_INVALIDMEDIATYPE;
        }
        requested->cBuffers = (std::max)(requested->cBuffers, 2L);
        requested->cbBuffer = (std::max)(requested->cbBuffer, mode->ImageSize());
        requested->cbAlign = (std::max)(requested->cbAlign, 1L);
        ALLOCATOR_PROPERTIES actual{};
        const HRESULT result = allocator->SetProperties(requested, &actual);
        if (FAILED(result)) {
            return result;
        }
        return actual.cbBuffer >= mode->ImageSize() && actual.cBuffers >= 1 ? S_OK : E_FAIL;
    }

    HRESULT OnThreadCreate() override {
        mode_ = FindMode(m_mt);
        if (!mode_) {
            return VFW_E_INVALIDMEDIATYPE;
        }
        try {
            reader_ = std::make_unique<openwebcam::FrameReader>();
        } catch (const std::bad_alloc&) {
            return E_OUTOFMEMORY;
        }
        nextFrame_ = Clock::now();
        nextSampleStart_ = 0;
        return S_OK;
    }

    HRESULT OnThreadDestroy() override {
        reader_.reset();
        return S_OK;
    }

    HRESULT FillBuffer(IMediaSample* sample) override {
        BYTE* destination = nullptr;
        const HRESULT result = sample->GetPointer(&destination);
        if (FAILED(result)) {
            return result;
        }
        if (sample->GetSize() < mode_->ImageSize()) {
            return E_FAIL;
        }

        const auto interval = std::chrono::nanoseconds(mode_->FrameDuration() * 100);
        const auto now = Clock::now();
        if (now > nextFrame_ + interval) {
            // Catch up after a stalled consumer without sending a burst of frames.
            nextSampleStart_ += std::chrono::duration_cast<std::chrono::nanoseconds>(
                now - nextFrame_).count() / 100;
            nextFrame_ = now;
        }
        std::this_thread::sleep_until(nextFrame_);
        nextFrame_ += interval;

        reader_->Refresh();
        reader_->Render(destination, mode_->width, mode_->height, mode_->bits / 8);
        sample->SetActualDataLength(mode_->ImageSize());
        REFERENCE_TIME start = nextSampleStart_;
        nextSampleStart_ += mode_->FrameDuration();
        sample->SetTime(&start, &nextSampleStart_);
        sample->SetSyncPoint(TRUE);
        return S_OK;
    }

private:
    static HRESULT CopyMode(const Mode& mode, AM_MEDIA_TYPE** result) {
        CMediaType mediaType;
        const HRESULT status = MakeMediaType(mode, mediaType);
        if (FAILED(status)) {
            return status;
        }
        *result = CreateMediaType(&mediaType);
        return *result ? S_OK : E_OUTOFMEMORY;
    }

    using Clock = std::chrono::steady_clock;
    const Mode* preferred_ = nullptr;
    const Mode* mode_ = nullptr;
    std::unique_ptr<openwebcam::FrameReader> reader_;
    Clock::time_point nextFrame_;
    REFERENCE_TIME nextSampleStart_ = 0;
};

class CameraFilter final : public CSource {
public:
    CameraFilter(LPUNKNOWN outer, HRESULT* result) : CSource(CameraName, outer, CameraClassId, result) {
        if (FAILED(*result)) {
            return;
        }
        if (!(new (std::nothrow) CameraPin(result, this))) {
            *result = E_OUTOFMEMORY;
        }
    }

    STDMETHODIMP GetState(DWORD wait, FILTER_STATE* state) override {
        const HRESULT result = CSource::GetState(wait, state);
        return result == S_OK && *state == State_Paused ? VFW_S_CANT_CUE : result;
    }
};

CUnknown* WINAPI CreateCamera(LPUNKNOWN outer, HRESULT* result) {
    auto* camera = new (std::nothrow) CameraFilter(outer, result);
    if (!camera) {
        *result = E_OUTOFMEMORY;
    }
    return camera;
}

}  // namespace

CFactoryTemplate g_Templates[] = {
    {CameraName, &CameraClassId, &CreateCamera, nullptr, nullptr},
};
int g_cTemplates = static_cast<int>(std::size(g_Templates));

extern "C" BOOL WINAPI DllEntryPoint(HINSTANCE instance, ULONG reason, LPVOID reserved);

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved) {
    return DllEntryPoint(instance, reason, reserved);
}

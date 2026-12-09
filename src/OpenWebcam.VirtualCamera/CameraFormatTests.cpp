#include <dshow.h>

#include <bit>
#include <iostream>
#include <memory>

namespace {

constexpr GUID CameraClassId =
    {0x0209d96b, 0x6d6b, 0x416d, {0x84, 0x33, 0x05, 0xc1, 0x4a, 0x7d, 0x85, 0xbc}};

template <typename Interface>
struct ReleaseCom {
    void operator()(Interface* object) const { object->Release(); }
};

bool Require(HRESULT actual, HRESULT expected, const char* description) {
    if (actual == expected) {
        return true;
    }
    std::cerr << description << ": expected 0x" << std::hex << expected << ", received 0x" << actual << '\n';
    return false;
}

bool TestCamera(HMODULE module) {
    using GetClassObject = HRESULT(WINAPI*)(REFCLSID, REFIID, void**);
    const auto entry = std::bit_cast<GetClassObject>(GetProcAddress(module, "DllGetClassObject"));
    if (!entry) {
        std::cerr << "Could not find the filter class factory entry point.\n";
        return false;
    }
    IClassFactory* factoryPointer = nullptr;
    if (!Require(entry(CameraClassId, IID_PPV_ARGS(&factoryPointer)), S_OK, "Create the class factory")) {
        return false;
    }
    const std::unique_ptr<IClassFactory, ReleaseCom<IClassFactory>> factory(factoryPointer);
    IBaseFilter* filterPointer = nullptr;
    if (!Require(factory->CreateInstance(nullptr, IID_PPV_ARGS(&filterPointer)), S_OK, "Create the filter")) {
        return false;
    }
    const std::unique_ptr<IBaseFilter, ReleaseCom<IBaseFilter>> filter(filterPointer);
    IEnumPins* enumerationPointer = nullptr;
    if (!Require(filter->EnumPins(&enumerationPointer), S_OK, "Enumerate output pins")) {
        return false;
    }
    const std::unique_ptr<IEnumPins, ReleaseCom<IEnumPins>> enumeration(enumerationPointer);
    IPin* pinPointer = nullptr;
    if (!Require(enumeration->Next(1, &pinPointer, nullptr), S_OK, "Find the capture pin")) {
        return false;
    }
    const std::unique_ptr<IPin, ReleaseCom<IPin>> pin(pinPointer);
    IAMStreamConfig* configPointer = nullptr;
    if (!Require(pin->QueryInterface(IID_PPV_ARGS(&configPointer)), S_OK, "Find the format interface")) {
        return false;
    }
    const std::unique_ptr<IAMStreamConfig, ReleaseCom<IAMStreamConfig>> config(configPointer);

    VIDEOINFOHEADER header{};
    header.AvgTimePerFrame = 10'000'000 / 30;
    header.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    header.bmiHeader.biWidth = 640;
    header.bmiHeader.biHeight = 480;
    header.bmiHeader.biPlanes = 1;
    header.bmiHeader.biBitCount = 24;
    header.bmiHeader.biCompression = BI_RGB;
    header.bmiHeader.biSizeImage = 640 * 480 * 3;

    AM_MEDIA_TYPE type{};
    type.majortype = MEDIATYPE_Video;
    type.subtype = MEDIASUBTYPE_RGB24;
    type.formattype = FORMAT_VideoInfo;
    type.bFixedSizeSamples = TRUE;
    type.lSampleSize = header.bmiHeader.biSizeImage;
    type.cbFormat = sizeof(header);
    type.pbFormat = reinterpret_cast<BYTE*>(&header);

    bool passed = Require(config->SetFormat(&type), S_OK, "Set a complete VIDEOINFOHEADER");
    passed &= Require(pin->QueryAccept(&type), S_OK, "Accept a complete VIDEOINFOHEADER");
    type.cbFormat--;
    passed &= Require(config->SetFormat(&type), VFW_E_INVALIDMEDIATYPE, "Reject a truncated VIDEOINFOHEADER");
    passed &= Require(pin->QueryAccept(&type), S_FALSE, "Decline a truncated VIDEOINFOHEADER");
    type.cbFormat++;
    header.bmiHeader.biSize++;
    passed &= Require(config->SetFormat(&type), VFW_E_INVALIDMEDIATYPE, "Reject a truncated bitmap header extension");
    return passed;
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    if (argc != 2) {
        return 1;
    }
    const HRESULT initialized = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    if (FAILED(initialized)) {
        std::cerr << "Could not initialize COM.\n";
        return 1;
    }
    HMODULE module = LoadLibraryW(argv[1]);
    const bool passed = module && TestCamera(module);
    if (module) {
        FreeLibrary(module);
    } else {
        std::cerr << "Could not load the filter library.\n";
    }
    CoUninitialize();
    return passed ? 0 : 1;
}

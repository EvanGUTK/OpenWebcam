cmake_minimum_required(VERSION 3.24)
project(OpenWebcamVirtualCamera LANGUAGES CXX)

if(NOT CMAKE_CXX_COMPILER_ID STREQUAL "MSVC")
    message(FATAL_ERROR "Build the filter with MSVC for Windows x64.")
endif()

include(CheckCXXSourceCompiles)
check_cxx_source_compiles([=[
    #if !defined(_M_X64) || defined(_M_ARM64EC)
    #error The compiler must target Windows x64.
    #endif
    int main() { return 0; }
]=] OPENWEBCAM_TARGETS_X64)
if(NOT OPENWEBCAM_TARGETS_X64)
    message(FATAL_ERROR "Build the filter with MSVC targeting Windows x64.")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")

set(directshow_directory "${CMAKE_CURRENT_SOURCE_DIR}/third_party/directshow")
file(GLOB directshow_sources "${directshow_directory}/*.cpp")
add_library(directshow_baseclasses STATIC ${directshow_sources})
set_property(TARGET directshow_baseclasses PROPERTY CXX_STANDARD 14)
target_include_directories(directshow_baseclasses SYSTEM PUBLIC "${directshow_directory}")
target_compile_definitions(directshow_baseclasses PUBLIC UNICODE _UNICODE WIN32_LEAN_AND_MEAN)
target_compile_options(directshow_baseclasses PRIVATE /W0 /permissive /Zc:strictStrings-)

add_library(OpenWebcamVirtualCamera SHARED CameraFilter.cpp FrameReader.cpp OpenWebcamVirtualCamera.def)
target_compile_definitions(OpenWebcamVirtualCamera PRIVATE NOMINMAX)
target_compile_options(OpenWebcamVirtualCamera PRIVATE /W4 /WX /permissive-)
target_link_libraries(OpenWebcamVirtualCamera PRIVATE directshow_baseclasses strmiids winmm ole32 oleaut32)

include(CTest)
if(BUILD_TESTING)
    add_executable(FrameReaderTests FrameReaderTests.cpp FrameReader.cpp)
    target_compile_definitions(FrameReaderTests PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
    target_compile_options(FrameReaderTests PRIVATE /W4 /WX /permissive-)
    add_test(NAME FrameReaderTests COMMAND FrameReaderTests)

    add_executable(CameraFormatTests CameraFormatTests.cpp)
    target_compile_definitions(CameraFormatTests PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX)
    target_compile_options(CameraFormatTests PRIVATE /W4 /WX /permissive-)
    target_link_libraries(CameraFormatTests PRIVATE strmiids ole32)
    add_dependencies(CameraFormatTests OpenWebcamVirtualCamera)
    add_test(NAME CameraFormatTests COMMAND CameraFormatTests $<TARGET_FILE:OpenWebcamVirtualCamera>)
endif()

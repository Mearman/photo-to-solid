# Builds the shim against an installed OCCT, for this project and for a user who changes either (A-016).
#
#   cmake -S shim -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=<installed OCCT> [-DWILLEME_MARKER=<text after the version that every export names>]
cmake_minimum_required(VERSION 3.24)
project(willeme_occt LANGUAGES CXX)

set(WILLEME_MARKER "" CACHE STRING "Text after the version of OCCT, which every export records")
# A search below a device's system root would miss the libraries that were built for it here.
find_package(OpenCASCADE REQUIRED CONFIG NO_CMAKE_FIND_ROOT_PATH)

add_library(willeme_occt SHARED occt.cpp)
target_compile_features(willeme_occt PRIVATE cxx_std_17)
target_compile_definitions(willeme_occt PRIVATE "WILLEME_MARKER=\"${WILLEME_MARKER}\"")
target_include_directories(willeme_occt SYSTEM PRIVATE "${OpenCASCADE_INCLUDE_DIR}")
# What the shim calls. OCCT's own build adds what these need.
target_link_libraries(willeme_occt PRIVATE TKDESTEP TKFillet TKMesh TKBO TKPrim TKShHealing)
# The libraries of OCCT lie beside this one, wherever a user puts the folder.
if(APPLE)
  set(beside "@loader_path")
else()
  set(beside "$ORIGIN")
endif()
set_target_properties(willeme_occt PROPERTIES CXX_VISIBILITY_PRESET hidden VISIBILITY_INLINES_HIDDEN ON BUILD_WITH_INSTALL_RPATH ON INSTALL_RPATH "${beside}" INSTALL_NAME_DIR "@rpath")

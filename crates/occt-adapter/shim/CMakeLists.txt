# Builds the shim against an installed OCCT, for this project and for a user who changes either (A-016).
#
#   cmake -S shim -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=<installed OCCT> [-DPHOTO_TO_SOLID_MARKER=<text after the version that every export names>]
cmake_minimum_required(VERSION 3.24)
project(photo_to_solid_occt LANGUAGES CXX)

set(PHOTO_TO_SOLID_MARKER "" CACHE STRING "Text after the version of OCCT, which every export records")
# A search below a device's system root would miss the libraries that were built for it here.
find_package(OpenCASCADE REQUIRED CONFIG NO_CMAKE_FIND_ROOT_PATH)

add_library(photo_to_solid_occt SHARED occt.cpp)
target_compile_features(photo_to_solid_occt PRIVATE cxx_std_17)
target_compile_definitions(photo_to_solid_occt PRIVATE "PHOTO_TO_SOLID_MARKER=\"${PHOTO_TO_SOLID_MARKER}\"")
target_include_directories(photo_to_solid_occt SYSTEM PRIVATE "${OpenCASCADE_INCLUDE_DIR}")
# What the shim calls. OCCT's own build adds what these need.
target_link_libraries(photo_to_solid_occt PRIVATE TKDESTEP TKFillet TKMesh TKBO TKPrim TKShHealing)
# The libraries of OCCT lie beside this one, wherever a user puts the folder.
if(APPLE)
  set(beside "@loader_path")
else()
  set(beside "$ORIGIN")
endif()
set_target_properties(photo_to_solid_occt PROPERTIES CXX_VISIBILITY_PRESET hidden VISIBILITY_INLINES_HIDDEN ON BUILD_WITH_INSTALL_RPATH ON INSTALL_RPATH "${beside}" INSTALL_NAME_DIR "@rpath")

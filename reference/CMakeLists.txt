# SPDX-License-Identifier: GPL-3.0-or-later
# Reference runner: the classic weather_routing_pi v1.15.45.7 routing core,
# built against wxBase only (no OpenCPN, no display). See README.md.
cmake_minimum_required(VERSION 3.16)
project(dhruva_reference CXX C)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release)
endif()
# -ffp-contract=off: no fused multiply-add, so results match the Rust port.
set(CMAKE_CXX_FLAGS_RELEASE "-O2 -ffp-contract=off")
set(CMAKE_C_FLAGS_RELEASE "-O2 -ffp-contract=off")

set(UP ${CMAKE_CURRENT_SOURCE_DIR}/upstream)
set(LIBS ${CMAKE_CURRENT_SOURCE_DIR}/opencpn-libs)
set(STUBS ${CMAKE_CURRENT_SOURCE_DIR}/stubs)
set(PATCHED ${CMAKE_CURRENT_SOURCE_DIR}/patched)

if(NOT EXISTS ${UP}/src/RouteMap.cpp OR NOT EXISTS ${LIBS}/api-18/ocpn_plugin.h)
  message(FATAL_ERROR "Run reference/fetch-upstream.sh first.")
endif()

# wx headers: the upstream headers use GUI types (wxColour, wxBitmap...) in
# declarations, so we compile with the full wx 3.2 header set but LINK
# wxBase only. A GUI call in the core would show up as a link error.
execute_process(COMMAND wx-config --cxxflags OUTPUT_VARIABLE WX_CXX OUTPUT_STRIP_TRAILING_WHITESPACE)
execute_process(COMMAND wx-config --libs base OUTPUT_VARIABLE WX_LIBS OUTPUT_STRIP_TRAILING_WHITESPACE)
separate_arguments(WX_CXX UNIX_COMMAND "${WX_CXX}")
separate_arguments(WX_LIBS UNIX_COMMAND "${WX_LIBS}")

# libtess2 (C), old jsoncpp and tinyxml: the copies upstream itself builds.
file(GLOB TESS_SRC ${LIBS}/libtess2/src/*.c)
add_library(tess2 STATIC ${TESS_SRC})
target_include_directories(tess2 PUBLIC ${LIBS}/libtess2/include)
target_compile_options(tess2 PRIVATE -w)

add_library(jsonlib STATIC
  ${LIBS}/jsonlib/src/json_reader.cpp
  ${LIBS}/jsonlib/src/json_value.cpp
  ${LIBS}/jsonlib/src/json_writer.cpp)
target_include_directories(jsonlib PUBLIC ${LIBS}/jsonlib/include)
target_compile_options(jsonlib PRIVATE -w)

add_library(tinyxml STATIC
  ${LIBS}/tinyxml/src/tinyxml.cpp
  ${LIBS}/tinyxml/src/tinyxmlerror.cpp
  ${LIBS}/tinyxml/src/tinyxmlparser.cpp)
target_include_directories(tinyxml PUBLIC ${LIBS}/tinyxml/include)
target_compile_definitions(tinyxml PUBLIC TIXML_USE_STL)
target_compile_options(tinyxml PRIVATE -w)

set(CORE_SRC
  RouteMap.cpp Position.cpp IsoRoute.cpp RoutePoint.cpp SunCalculator.cpp
  ConstraintChecker.cpp WeatherDataProvider.cpp Polar.cpp Boat.cpp
  georef.cpp zuFile.cpp PolygonRegion.cpp GribRecord.cpp Utilities.cpp cutil.cpp)

add_library(classic_core STATIC)
foreach(f ${CORE_SRC})
  if(EXISTS ${PATCHED}/${f})
    target_sources(classic_core PRIVATE ${PATCHED}/${f})
  else()
    target_sources(classic_core PRIVATE ${UP}/src/${f})
  endif()
endforeach()
# Stubs come first so they shadow nothing upstream but fill in what is missing.
target_include_directories(classic_core PUBLIC
  ${STUBS} ${UP}/include ${LIBS}/api-18 ${LIBS}/odapi)
# ocpn_plugin.h uses uint8_t without including <cstdint> (newer GCC no longer leaks it).
# -ffunction-sections + --gc-sections drop unused inline GUI code that the
# wx headers emit, so only wxBase is needed at link time.
target_compile_options(classic_core PUBLIC ${WX_CXX} -include cstdint
                       -ffunction-sections -fdata-sections)
# Upstream code is old: keep its warnings out of the log.
target_compile_options(classic_core PRIVATE -w)
target_link_libraries(classic_core PUBLIC jsonlib tinyxml tess2 ${WX_LIBS} z bz2)

add_library(ocpn_stubs STATIC stubs/ocpn_stubs.cpp)
target_link_libraries(ocpn_stubs PUBLIC classic_core)
target_compile_options(ocpn_stubs PRIVATE -w)

add_executable(runner runner.cpp)
target_link_libraries(runner PRIVATE classic_core ocpn_stubs -Wl,--gc-sections)

# Task A5: the classic Position::Propagate on fixed cases (see the file).
add_executable(propagate-harness propagate-harness.cpp)
target_link_libraries(propagate-harness PRIVATE classic_core ocpn_stubs -Wl,--gc-sections)

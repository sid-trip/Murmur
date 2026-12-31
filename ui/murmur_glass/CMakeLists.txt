cmake_minimum_required(VERSION 3.22)
project(murmur_glass VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(ECM 6.30.0 REQUIRED NO_MODULE)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH})

include(KDEInstallDirs)
include(KDECMakeSettings)
include(KDECompilerSettings NO_POLICY_SCOPE)

find_package(Qt6 6.11.0 REQUIRED COMPONENTS Core Gui Quick Widgets)
find_package(KF6 6.30.0 REQUIRED COMPONENTS Config CoreAddons WindowSystem)
find_package(KWin REQUIRED)

kcoreaddons_add_plugin(murmur_glass
    SOURCES
        murmur_glass.cpp
        murmur_glass.h
    INSTALL_NAMESPACE "kwin/effects/plugins"
)

target_link_libraries(murmur_glass PRIVATE
    KWin::kwin
    Qt6::Core
    Qt6::Gui
    KF6::CoreAddons
    KF6::ConfigCore
)

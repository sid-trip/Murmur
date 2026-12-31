QT += quick network
CONFIG += c++17
TARGET = murmur-ui

SOURCES += \
    src/main.cpp \
    src/MurmurBridge.cpp

HEADERS += \
    src/MurmurBridge.h

RESOURCES += \
    qml.qrc

qsb_vert.target = $$PWD/shaders/pill.vert.qsb
qsb_vert.depends = $$PWD/shaders/pill.vert
qsb_vert.commands = /usr/lib/qt6/bin/qsb --qt6 -o $$PWD/shaders/pill.vert.qsb $$PWD/shaders/pill.vert

qsb_frag.target = $$PWD/shaders/pill.frag.qsb
qsb_frag.depends = $$PWD/shaders/pill.frag
qsb_frag.commands = /usr/lib/qt6/bin/qsb --qt6 -o $$PWD/shaders/pill.frag.qsb $$PWD/shaders/pill.frag

QMAKE_EXTRA_TARGETS += qsb_vert qsb_frag
PRE_TARGETDEPS += $$PWD/shaders/pill.vert.qsb $$PWD/shaders/pill.frag.qsb

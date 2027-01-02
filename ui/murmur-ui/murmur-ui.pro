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

qsb_vert.target = shaders/pill.vert.qsb
qsb_vert.depends = $$PWD/shaders/pill.vert
qsb_vert.commands = $$[QT_HOST_BINS]/qsb --qt6 -o $$qsb_vert.target $$qsb_vert.depends

qsb_frag.target = shaders/pill.frag.qsb
qsb_frag.depends = $$PWD/shaders/pill.frag
qsb_frag.commands = $$[QT_HOST_BINS]/qsb --qt6 -o $$qsb_frag.target $$qsb_frag.depends

QMAKE_EXTRA_TARGETS += qsb_vert qsb_frag
PRE_TARGETDEPS += shaders/pill.vert.qsb shaders/pill.frag.qsb

import QtQuick
import QtQuick.Window
import org.kde.layershell 1.0 as LayerShellQt

Window {
    id: root
    width: 320
    height: 120
    color: "transparent"
    visible: false
    flags: Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus | Qt.WindowTransparentForInput

    LayerShellQt.Window.layer: LayerShellQt.Window.LayerOverlay
    LayerShellQt.Window.anchors: LayerShellQt.Window.AnchorTop
    LayerShellQt.Window.keyboardInteractivity: LayerShellQt.Window.KeyboardInteractivityNone
    LayerShellQt.Window.activateOnShow: false
    LayerShellQt.Window.exclusionZone: -1
    LayerShellQt.Window.margins.top: 8
    LayerShellQt.Window.scope: "murmur-pill"
    LayerShellQt.Window.wantsToBeOnActiveScreen: true

    property real elapsed: 0.0
    property real smoothedRms: 0.0
    property real smoothedWidthRms: 0.0
    property real smoothedVad: 0.0
    property real appearVal: 0.0
    property real dropVal: 0.0
    property real fadeVal: 0.0
    property real errorVal: 0.0

    function stateIndex() {
        switch (murmur.state) {
        case "listening": return 1.0;
        case "speaking": return 2.0;
        case "finalizing": return 3.0;
        default: return 0.0;
        }
    }

    FrameAnimation {
        running: root.visible
        onTriggered: {
            root.elapsed += frameTime;
            const kRms = murmur.rms > root.smoothedRms ? Math.min(1.0, frameTime * 18.0) : Math.min(1.0, frameTime * 8.0);
            const kWidth = murmur.rms > root.smoothedWidthRms ? Math.min(1.0, frameTime * 6.0) : Math.min(1.0, frameTime * 2.5);
            const vadTarget = murmur.vad ? 1.0 : 0.0;
            const kVad = vadTarget > root.smoothedVad ? Math.min(1.0, frameTime * 10.0) : Math.min(1.0, frameTime * 4.5);
            root.smoothedRms += (murmur.rms - root.smoothedRms) * kRms;
            root.smoothedWidthRms += (murmur.rms - root.smoothedWidthRms) * kWidth;
            root.smoothedVad += (vadTarget - root.smoothedVad) * kVad;
        }
    }

    NumberAnimation {
        id: appearAnim
        target: root
        property: "appearVal"
        from: 0.0
        to: 1.0
        duration: 180
        easing.type: Easing.OutCubic
    }

    NumberAnimation {
        id: dropAnim
        target: root
        property: "dropVal"
        from: 0.0
        to: 1.0
        duration: 310
        easing.type: Easing.Linear
        onFinished: {
            if (murmur.state === "idle") {
                root.visible = false;
                root.dropVal = 0.0;
                root.elapsed = 0.0;
                root.smoothedRms = 0.0;
                root.smoothedWidthRms = 0.0;
                root.smoothedVad = 0.0;
            }
        }
    }

    NumberAnimation {
        id: fadeAnim
        target: root
        property: "fadeVal"
        from: 0.0
        to: 1.0
        duration: 240
        easing.type: Easing.OutCubic
        onFinished: {
            if (murmur.state === "idle") {
                root.visible = false;
                root.fadeVal = 0.0;
                root.elapsed = 0.0;
                root.smoothedRms = 0.0;
                root.smoothedWidthRms = 0.0;
                root.smoothedVad = 0.0;
            }
        }
    }

    NumberAnimation {
        id: errorAnim
        target: root
        property: "errorVal"
        from: 1.0
        to: 0.0
        duration: 420
        easing.type: Easing.OutQuad
    }

    Connections {
        target: murmur

        function onStateChanged() {
            if (murmur.state !== "idle") {
                const wasDismissing = dropAnim.running || fadeAnim.running;
                dropAnim.stop();
                fadeAnim.stop();
                root.dropVal = 0.0;
                root.fadeVal = 0.0;
                if (!root.visible) {
                    root.smoothedRms = 0.0;
                    root.smoothedWidthRms = 0.0;
                    root.smoothedVad = 0.0;
                    root.appearVal = 0.0;
                    root.visible = true;
                    appearAnim.from = 0.0;
                    appearAnim.restart();
                } else if (wasDismissing) {
                    root.smoothedRms = 0.0;
                    root.smoothedWidthRms = 0.0;
                    root.smoothedVad = 0.0;
                    root.appearVal = 0.35;
                    appearAnim.from = 0.35;
                    appearAnim.restart();
                } else if (root.appearVal < 0.99 && !appearAnim.running) {
                    appearAnim.from = root.appearVal;
                    appearAnim.restart();
                }
            }
        }

        function onDismissRequested(animation, chars) {
            appearAnim.stop();
            if (animation === "drop") {
                fadeAnim.stop();
                root.fadeVal = 0.0;
                dropAnim.restart();
            } else {
                dropAnim.stop();
                root.dropVal = 0.0;
                fadeAnim.restart();
            }
        }

        function onErrorPulseRequested(code, message) {
            if (!root.visible) {
                root.appearVal = 1.0;
                root.visible = true;
            }
            errorAnim.restart();
        }
    }

    ShaderEffect {
        anchors.fill: parent
        vertexShader: "qrc:/shaders/pill.vert.qsb"
        fragmentShader: "qrc:/shaders/pill.frag.qsb"

        property real uTime: root.elapsed
        property real uRms: root.smoothedRms
        property real uVad: root.smoothedVad
        property real uState: root.stateIndex()
        property real uAppear: root.appearVal
        property real uDrop: root.dropVal
        property real uFade: root.fadeVal
        property real uErrorPulse: root.errorVal
        property real uWidth: width
        property real uHeight: height
        property real uWidthRms: root.smoothedWidthRms
    }
}

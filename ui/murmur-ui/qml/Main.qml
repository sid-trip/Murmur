import QtQuick
import QtQuick.Window
import org.kde.layershell 1.0 as LayerShellQt

Window {
    id: root
    width: 580
    height: 180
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
    property real smoothedHasDraft: 0.0
    property real smoothedSubHalfW: 112.0
    property real smoothedSubHalfH: 16.0

    readonly property string displayPreview: {
        const s = murmur.previewText;
        if (s.length <= 165)
            return s;
        return "… " + s.slice(s.length - 160).replace(/^\S*\s+/, "");
    }
    readonly property real targetSubTextW: Math.min(492, Math.max(172, metricsText.implicitWidth))
    readonly property real targetSubHalfW: targetSubTextW * 0.5 + 22.0
    readonly property real targetSubHalfH: Math.min(36.0, Math.max(16.0, previewLabel.contentHeight * 0.5 + 9.0))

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
            const draftTarget = (murmur.previewText.length > 0 && murmur.state !== "finalizing" && murmur.state !== "idle") ? 1.0 : 0.0;
            const kDraft = draftTarget > root.smoothedHasDraft ? Math.min(1.0, frameTime * 12.0) : Math.min(1.0, frameTime * 7.0);
            const kSize = Math.min(1.0, frameTime * 11.0);
            root.smoothedRms += (murmur.rms - root.smoothedRms) * kRms;
            root.smoothedWidthRms += (murmur.rms - root.smoothedWidthRms) * kWidth;
            root.smoothedVad += (vadTarget - root.smoothedVad) * kVad;
            root.smoothedHasDraft += (draftTarget - root.smoothedHasDraft) * kDraft;
            root.smoothedSubHalfW += (root.targetSubHalfW - root.smoothedSubHalfW) * kSize;
            root.smoothedSubHalfH += (root.targetSubHalfH - root.smoothedSubHalfH) * kSize;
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
                root.smoothedHasDraft = 0.0;
                root.smoothedSubHalfW = 112.0;
                root.smoothedSubHalfH = 16.0;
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
                root.smoothedHasDraft = 0.0;
                root.smoothedSubHalfW = 112.0;
                root.smoothedSubHalfH = 16.0;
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
                    root.smoothedHasDraft = 0.0;
                    root.smoothedSubHalfW = 112.0;
                    root.smoothedSubHalfH = 16.0;
                    root.appearVal = 0.0;
                    root.visible = true;
                    appearAnim.from = 0.0;
                    appearAnim.restart();
                } else if (wasDismissing) {
                    root.smoothedRms = 0.0;
                    root.smoothedWidthRms = 0.0;
                    root.smoothedVad = 0.0;
                    root.smoothedHasDraft = 0.0;
                    root.smoothedSubHalfW = 112.0;
                    root.smoothedSubHalfH = 16.0;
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
        property real uHasDraft: root.smoothedHasDraft
        property real uSubHalfW: root.smoothedSubHalfW
        property real uSubHalfH: root.smoothedSubHalfH
    }

    Text {
        id: metricsText
        visible: false
        text: root.displayPreview
        font: previewLabel.font
    }

    Text {
        id: previewLabel
        anchors.horizontalCenter: parent.horizontalCenter
        y: (64.0 + root.smoothedSubHalfH) - 14.0 * (1.0 - root.smoothedHasDraft) - height * 0.5 - 8.0 * root.fadeVal
        width: root.targetSubTextW
        text: root.displayPreview
        wrapMode: Text.Wrap
        maximumLineCount: 3
        elide: Text.ElideRight
        horizontalAlignment: Text.AlignHCenter
        color: "#E3EEF9"
        font.pixelSize: 12
        font.weight: Font.Medium
        style: Text.Outline
        styleColor: Qt.rgba(0.04, 0.07, 0.13, 0.50)
        opacity: root.smoothedHasDraft * 0.90 * root.appearVal * (1.0 - root.fadeVal) * Math.max(0.0, 1.0 - root.dropVal * 4.0)
        visible: opacity > 0.01
    }
}

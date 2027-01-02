#include "MurmurBridge.h"

#include <QJsonDocument>
#include <QJsonObject>
#include <QtMath>
#include <algorithm>

namespace {
constexpr int kMaxBufferBytes = 65536;
constexpr int kMinBackoffMs = 200;
constexpr int kMaxBackoffMs = 2000;
} // namespace

MurmurBridge::MurmurBridge(const QString &socketPath, bool demoMode, QObject *parent)
    : QObject(parent)
    , m_socketPath(socketPath)
    , m_demoMode(demoMode)
{
    if (m_socketPath.isEmpty()) {
        const QString runtimeDir = qEnvironmentVariable("XDG_RUNTIME_DIR");
        m_socketPath = (runtimeDir.isEmpty() ? QStringLiteral("/tmp") : runtimeDir)
                       + QStringLiteral("/murmur.sock");
    }

    m_reconnectTimer.setSingleShot(true);
    connect(&m_reconnectTimer, &QTimer::timeout, this, &MurmurBridge::connectToDaemon);

    connect(&m_socket, &QLocalSocket::connected, this, &MurmurBridge::onConnected);
    connect(&m_socket, &QLocalSocket::disconnected, this, &MurmurBridge::onDisconnected);
    connect(&m_socket, &QLocalSocket::errorOccurred, this, &MurmurBridge::onSocketError);
    connect(&m_socket, &QLocalSocket::readyRead, this, &MurmurBridge::onReadyRead);

    m_demoTimer.setInterval(16);
    connect(&m_demoTimer, &QTimer::timeout, this, &MurmurBridge::onDemoTick);
}

void MurmurBridge::start()
{
    if (m_demoMode) {
        m_demoStepMs = 0;
        setState(QStringLiteral("listening"), QStringLiteral("hotkey"));
        m_demoTimer.start();
        return;
    }
    connectToDaemon();
}

void MurmurBridge::connectToDaemon()
{
    if (m_socket.state() != QLocalSocket::UnconnectedState)
        return;
    m_socket.connectToServer(m_socketPath, QIODevice::ReadOnly);
}

void MurmurBridge::onConnected()
{
    m_backoffMs = kMinBackoffMs;
    m_readBuffer.clear();
    if (!m_connected) {
        m_connected = true;
        Q_EMIT connectedChanged();
    }
}

void MurmurBridge::onDisconnected()
{
    if (m_connected) {
        m_connected = false;
        Q_EMIT connectedChanged();
    }
    if (m_state != QLatin1String("idle")) {
        setState(QStringLiteral("idle"), QStringLiteral("error"));
        Q_EMIT dismissRequested(QStringLiteral("fade"), 0);
    }
    scheduleReconnect();
}

void MurmurBridge::onSocketError(QLocalSocket::LocalSocketError)
{
    if (m_connected) {
        m_connected = false;
        Q_EMIT connectedChanged();
    }
    scheduleReconnect();
}

void MurmurBridge::scheduleReconnect()
{
    if (m_demoMode || m_reconnectTimer.isActive())
        return;
    m_reconnectTimer.start(m_backoffMs);
    m_backoffMs = std::min(m_backoffMs * 2, kMaxBackoffMs);
}

void MurmurBridge::onReadyRead()
{
    m_readBuffer.append(m_socket.readAll());
    if (m_readBuffer.size() > kMaxBufferBytes) {
        m_readBuffer.clear();
        return;
    }

    int nl = -1;
    while ((nl = m_readBuffer.indexOf('\n')) != -1) {
        const QByteArray line = m_readBuffer.left(nl).trimmed();
        m_readBuffer.remove(0, nl + 1);
        if (!line.isEmpty())
            handleLine(line);
    }
}

void MurmurBridge::handleLine(const QByteArray &line)
{
    QJsonParseError err{};
    const QJsonDocument doc = QJsonDocument::fromJson(line, &err);
    if (err.error != QJsonParseError::NoError || !doc.isObject())
        return;

    const QJsonObject obj = doc.object();
    const QString ev = obj.value(QStringLiteral("event")).toString();

    if (ev == QLatin1String("state")) {
        const QString nextState = obj.value(QStringLiteral("state")).toString(QStringLiteral("idle"));
        const QString nextReason = obj.value(QStringLiteral("reason")).toString();
        setState(nextState, nextReason);
    } else if (ev == QLatin1String("level")) {
        const qreal nextRms = std::clamp(obj.value(QStringLiteral("rms")).toDouble(0.0), 0.0, 1.0);
        const bool nextVad = obj.value(QStringLiteral("vad")).toBool(false);
        if (!qFuzzyCompare(1.0 + m_rms, 1.0 + nextRms)) {
            m_rms = nextRms;
            Q_EMIT rmsChanged();
        }
        if (m_vad != nextVad) {
            m_vad = nextVad;
            Q_EMIT vadChanged();
        }
    } else if (ev == QLatin1String("preview")) {
        setPreviewText(obj.value(QStringLiteral("text")).toString());
    } else if (ev == QLatin1String("dismiss")) {
        const QString anim = obj.value(QStringLiteral("animation")).toString(QStringLiteral("fade"));
        const int chars = obj.value(QStringLiteral("chars")).toInt(0);
        setPreviewText(QString());
        setState(QStringLiteral("idle"), m_reason);
        Q_EMIT dismissRequested(anim, chars);
    } else if (ev == QLatin1String("error")) {
        m_errorCode = obj.value(QStringLiteral("code")).toString();
        m_errorMessage = obj.value(QStringLiteral("message")).toString();
        Q_EMIT errorChanged();
        Q_EMIT errorPulseRequested(m_errorCode, m_errorMessage);
    }
}

void MurmurBridge::setPreviewText(const QString &text)
{
    if (m_previewText != text) {
        m_previewText = text;
        Q_EMIT previewTextChanged();
    }
}

void MurmurBridge::setState(const QString &state, const QString &reason)
{
    if (m_state != state) {
        m_state = state;
        Q_EMIT stateChanged();
    }
    if (m_reason != reason) {
        m_reason = reason;
        Q_EMIT reasonChanged();
    }
    if (state == QLatin1String("idle") || state == QLatin1String("finalizing")) {
        setPreviewText(QString());
    }
    if (state == QLatin1String("idle")) {
        if (!qFuzzyIsNull(m_rms)) {
            m_rms = 0.0;
            Q_EMIT rmsChanged();
        }
        if (m_vad) {
            m_vad = false;
            Q_EMIT vadChanged();
        }
    }
}

void MurmurBridge::onDemoTick()
{
    m_demoStepMs = (m_demoStepMs + 16) % 6200;
    const qreal t = m_demoStepMs / 1000.0;

    if (m_demoStepMs < 950) {
        setPreviewText(QString());
        setState(QStringLiteral("listening"), QStringLiteral("hotkey"));
        m_rms = 0.04 + 0.03 * qSin(t * 4.5);
        m_vad = false;
        Q_EMIT rmsChanged();
        Q_EMIT vadChanged();
    } else if (m_demoStepMs < 3800) {
        setState(QStringLiteral("speaking"), QStringLiteral("speech"));
        setPreviewText(m_demoStepMs > 1400 ? QStringLiteral("testing pill draft") : QString());
        const qreal env = 0.48 + 0.34 * qSin(t * 6.2) * qCos(t * 2.7) + 0.14 * qSin(t * 14.0);
        m_rms = std::clamp(env, 0.10, 0.92);
        m_vad = true;
        Q_EMIT rmsChanged();
        Q_EMIT vadChanged();
    } else if (m_demoStepMs < 4350) {
        setState(QStringLiteral("finalizing"), QStringLiteral("done"));
        m_rms = 0.06;
        m_vad = false;
        Q_EMIT rmsChanged();
        Q_EMIT vadChanged();
    } else if (m_demoStepMs >= 4350 && m_demoStepMs < 4366) {
        setPreviewText(QString());
        setState(QStringLiteral("idle"), QStringLiteral("done"));
        Q_EMIT dismissRequested(QStringLiteral("drop"), 42);
    }
}

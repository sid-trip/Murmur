#pragma once

#include <QLocalSocket>
#include <QObject>
#include <QTimer>

class MurmurBridge : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QString state READ state NOTIFY stateChanged)
    Q_PROPERTY(QString reason READ reason NOTIFY reasonChanged)
    Q_PROPERTY(qreal rms READ rms NOTIFY rmsChanged)
    Q_PROPERTY(bool vad READ vad NOTIFY vadChanged)
    Q_PROPERTY(QString errorCode READ errorCode NOTIFY errorChanged)
    Q_PROPERTY(QString errorMessage READ errorMessage NOTIFY errorChanged)
    Q_PROPERTY(bool connected READ connected NOTIFY connectedChanged)
    Q_PROPERTY(QString previewText READ previewText NOTIFY previewTextChanged)

public:
    explicit MurmurBridge(const QString &socketPath = QString(),
                          bool demoMode = false,
                          QObject *parent = nullptr);

    QString state() const { return m_state; }
    QString reason() const { return m_reason; }
    qreal rms() const { return m_rms; }
    bool vad() const { return m_vad; }
    QString errorCode() const { return m_errorCode; }
    QString errorMessage() const { return m_errorMessage; }
    bool connected() const { return m_connected; }
    QString previewText() const { return m_previewText; }

    void start();

Q_SIGNALS:
    void stateChanged();
    void reasonChanged();
    void rmsChanged();
    void vadChanged();
    void errorChanged();
    void connectedChanged();
    void previewTextChanged();
    void dismissRequested(const QString &animation, int chars);
    void errorPulseRequested(const QString &code, const QString &message);

private Q_SLOTS:
    void connectToDaemon();
    void onConnected();
    void onDisconnected();
    void onSocketError(QLocalSocket::LocalSocketError err);
    void onReadyRead();
    void onDemoTick();

private:
    void handleLine(const QByteArray &line);
    void setState(const QString &state, const QString &reason);
    void setPreviewText(const QString &text);
    void scheduleReconnect();

    QString m_socketPath;
    bool m_demoMode = false;
    QLocalSocket m_socket;
    QByteArray m_readBuffer;
    QTimer m_reconnectTimer;
    QTimer m_demoTimer;
    int m_backoffMs = 200;
    qint64 m_demoStepMs = 0;

    QString m_state = QStringLiteral("idle");
    QString m_reason;
    qreal m_rms = 0.0;
    bool m_vad = false;
    QString m_errorCode;
    QString m_errorMessage;
    bool m_connected = false;
    QString m_previewText;
};

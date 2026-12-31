#include "MurmurBridge.h"

#include <QCommandLineParser>
#include <QGuiApplication>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickWindow>
#include <QRegion>

int main(int argc, char *argv[])
{
    qputenv("QT_WAYLAND_SHELL_INTEGRATION", "layer-shell");

    QGuiApplication app(argc, argv);
    app.setApplicationName(QStringLiteral("murmur-ui"));
    app.setOrganizationDomain(QStringLiteral("murmur.dev"));
    app.setDesktopFileName(QStringLiteral("dev.murmur.Murmur"));

    QCommandLineParser parser;
    parser.addHelpOption();
    QCommandLineOption demoOpt(QStringLiteral("demo"), QStringLiteral("Cycle states locally without daemon"));
    QCommandLineOption sockOpt(QStringLiteral("socket"), QStringLiteral("Override Unix socket path"), QStringLiteral("path"));
    parser.addOption(demoOpt);
    parser.addOption(sockOpt);
    parser.process(app);

    MurmurBridge bridge(parser.value(sockOpt), parser.isSet(demoOpt));

    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty(QStringLiteral("murmur"), &bridge);
    engine.load(QUrl(QStringLiteral("qrc:/qml/Main.qml")));
    if (engine.rootObjects().isEmpty())
        return 1;

    if (auto *win = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst())) {
        // Non-empty off-surface 1x1 region makes Wayland set an empty clipped input region (full click-through).
        win->setMask(QRegion(-1, -1, 1, 1));
    }

    bridge.start();
    return app.exec();
}

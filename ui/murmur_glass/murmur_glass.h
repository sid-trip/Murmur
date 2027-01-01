#pragma once

#include <effect/effect.h>

#include <QSet>
#include <QSize>
#include <memory>

namespace KWin
{

class GLFramebuffer;
class GLShader;
class GLTexture;
class LayerSurfaceV1Interface;
class SurfaceInterface;

class MurmurGlassEffect : public Effect
{
    Q_OBJECT

public:
    MurmurGlassEffect();
    ~MurmurGlassEffect() override;

    static bool supported();

    void prePaintScreen(ScreenPrePaintData &data) override;
    void prePaintWindow(RenderView *view, EffectWindow *w, WindowPrePaintData &data) override;
    bool drawWindow(const RenderTarget &renderTarget,
                    const RenderViewport &viewport,
                    EffectWindow *w,
                    int mask,
                    const Region &deviceRegion,
                    WindowPaintData &data) override;

private:
    void trackLayerSurface(LayerSurfaceV1Interface *layerSurface);
    bool isMurmurPill(EffectWindow *w) const;
    bool ensureShader();
    bool ensureTargets(const QSize &pixelSize);

    QSet<SurfaceInterface *> m_pillSurfaces;
    std::unique_ptr<GLShader> m_shader;
    std::unique_ptr<GLTexture> m_bgTex;
    std::unique_ptr<GLFramebuffer> m_bgFbo;
    std::unique_ptr<GLTexture> m_fgTex;
    std::unique_ptr<GLFramebuffer> m_fgFbo;
    QSize m_targetSize;
};

} // namespace KWin

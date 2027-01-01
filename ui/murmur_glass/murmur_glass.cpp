#include "murmur_glass.h"

#include <core/rendertarget.h>
#include <core/renderviewport.h>
#include <effect/effecthandler.h>
#include <effect/effectwindow.h>
#include <opengl/glframebuffer.h>
#include <opengl/glshader.h>
#include <opengl/glshadermanager.h>
#include <opengl/gltexture.h>
#include <opengl/glvertexbuffer.h>
#include <wayland/display.h>
#include <wayland/layershell_v1.h>

#include <array>
#include <cmath>

namespace KWin
{

namespace
{

constexpr const char *kVertexShader = R"glsl(#version 320 es
precision highp float;

layout(location = 0) in vec2 position;
layout(location = 1) in vec2 texcoord;

uniform mat4 uMvp;

out vec2 vUv;

void main() {
    vUv = texcoord;
    gl_Position = uMvp * vec4(position, 0.0, 1.0);
}
)glsl";

constexpr const char *kFragmentShader = R"glsl(#version 320 es
precision highp float;

uniform sampler2D uBgTex;
uniform sampler2D uFgTex;
uniform mat4 uBgMatrix;
uniform mat4 uFgMatrix;
uniform vec2 uTexSize;
uniform float uOpacity;

in vec2 vUv;

out vec4 fragColor;

vec2 fgUv(vec2 uv) {
    return (uFgMatrix * vec4(uv, 0.0, 1.0)).xy;
}

vec2 bgUv(vec2 uv) {
    return (uBgMatrix * vec4(uv, 0.0, 1.0)).xy;
}

float glassMask(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return 0.0;
    }
    float a = texture(uFgTex, fgUv(uv)).a;
    return clamp((a - 0.002) / 0.025, 0.0, 1.0);
}

vec2 maskGrad(vec2 uv, vec2 stepUv) {
    float l = glassMask(uv - vec2(stepUv.x, 0.0));
    float r = glassMask(uv + vec2(stepUv.x, 0.0));
    float u = glassMask(uv - vec2(0.0, stepUv.y));
    float d = glassMask(uv + vec2(0.0, stepUv.y));
    return vec2(l - r, u - d);
}

void main() {
    vec4 fg = texture(uFgTex, fgUv(vUv));
    if (fg.a < 0.001) {
        discard;
    }

    vec2 px = 1.0 / max(uTexSize, vec2(1.0));

    // Multi-ring silhouette gradient in screen-top-down UV space:
    // crisp 2px meniscus + smooth 6/11/16px inward dome curvature, zero wave/rim boiling.
    vec2 g2  = maskGrad(vUv, px * 2.0);
    vec2 g6  = maskGrad(vUv, px * 6.0);
    vec2 g11 = maskGrad(vUv, px * 11.0);
    vec2 g16 = maskGrad(vUv, px * 16.0);

    vec2 xyNormal = clamp(g2 * 0.50 + g6 * 0.28 + g11 * 0.18 + g16 * 0.12, vec2(-0.88), vec2(0.88));
    vec3 N = normalize(vec3(xyNormal, 1.0));
    vec3 I = vec3(0.0, 0.0, -1.0);

    // Snell's-law refraction with subtle RGB chromatic dispersion (n ~ 1.46 crown glass).
    vec3 refrR = refract(I, N, 1.0 / 1.435);
    vec3 refrG = refract(I, N, 1.0 / 1.460);
    vec3 refrB = refract(I, N, 1.0 / 1.490);

    float refractStrength = clamp(fg.a / 0.06, 0.0, 1.0);
    vec2 refractScale = vec2(15.0) * px * refractStrength;

    vec2 uvR = clamp(bgUv(vUv + refrR.xy * refractScale), vec2(0.001), vec2(0.999));
    vec2 uvG = clamp(bgUv(vUv + refrG.xy * refractScale), vec2(0.001), vec2(0.999));
    vec2 uvB = clamp(bgUv(vUv + refrB.xy * refractScale), vec2(0.001), vec2(0.999));

    vec3 bgRefracted = vec3(
        texture(uBgTex, uvR).r,
        texture(uBgTex, uvG).g,
        texture(uBgTex, uvB).b
    );

    float edgeCoverage = smoothstep(0.001, 0.025, fg.a);
    vec3 composited = bgRefracted * (1.0 - fg.a) + fg.rgb;
    fragColor = vec4(composited * edgeCoverage, edgeCoverage) * uOpacity;
}
)glsl";

} // namespace

KWIN_EFFECT_FACTORY_SUPPORTED(MurmurGlassEffect,
                              "metadata.json",
                              return MurmurGlassEffect::supported();)

MurmurGlassEffect::MurmurGlassEffect()
{
    if (Display *dpy = effects->waylandDisplay()) {
        if (auto *layerShell = dpy->findChild<LayerShellV1Interface *>()) {
            connect(layerShell, &LayerShellV1Interface::surfaceCreated,
                    this, &MurmurGlassEffect::trackLayerSurface);
        }
    }
}

MurmurGlassEffect::~MurmurGlassEffect()
{
    if (!effects->isOpenGLCompositing()) {
        m_shader.reset();
        m_bgFbo.reset();
        m_bgTex.reset();
        m_fgFbo.reset();
        m_fgTex.reset();
        return;
    }
    effects->makeOpenGLContextCurrent();
    m_shader.reset();
    m_bgFbo.reset();
    m_bgTex.reset();
    m_fgFbo.reset();
    m_fgTex.reset();
}

bool MurmurGlassEffect::supported()
{
    return effects->isOpenGLCompositing();
}

void MurmurGlassEffect::trackLayerSurface(LayerSurfaceV1Interface *layerSurface)
{
    if (!layerSurface || layerSurface->scope() != QLatin1String("murmur-pill")) {
        return;
    }
    SurfaceInterface *surf = layerSurface->surface();
    if (!surf) {
        return;
    }
    m_pillSurfaces.insert(surf);
    connect(layerSurface, &LayerSurfaceV1Interface::aboutToBeDestroyed, this, [this, surf]() {
        m_pillSurfaces.remove(surf);
    });
}

bool MurmurGlassEffect::isMurmurPill(EffectWindow *w) const
{
    if (!w || !w->isWaylandClient()) {
        return false;
    }
    if (SurfaceInterface *surf = w->surface()) {
        if (m_pillSurfaces.contains(surf)) {
            return true;
        }
    }
    return w->windowClass().contains(QLatin1String("murmur-ui"));
}

bool MurmurGlassEffect::ensureShader()
{
    if (m_shader) {
        return true;
    }
    m_shader = ShaderManager::instance()->loadShaderFromCode(kVertexShader, kFragmentShader);
    return m_shader != nullptr;
}

bool MurmurGlassEffect::ensureTargets(const QSize &pixelSize)
{
    if (pixelSize.isEmpty()) {
        return false;
    }
    if (m_targetSize == pixelSize && m_bgFbo && m_fgFbo) {
        return true;
    }

    m_bgFbo.reset();
    m_bgTex.reset();
    m_fgFbo.reset();
    m_fgTex.reset();

    m_bgTex = GLTexture::allocate(GL_RGBA8, pixelSize);
    m_fgTex = GLTexture::allocate(GL_RGBA8, pixelSize);
    if (!m_bgTex || !m_fgTex) {
        return false;
    }
    m_bgTex->setFilter(GL_LINEAR);
    m_bgTex->setWrapMode(GL_CLAMP_TO_EDGE);
    m_fgTex->setFilter(GL_LINEAR);
    m_fgTex->setWrapMode(GL_CLAMP_TO_EDGE);

    m_bgFbo = std::make_unique<GLFramebuffer>(m_bgTex.get());
    m_fgFbo = std::make_unique<GLFramebuffer>(m_fgTex.get());
    if (!m_bgFbo->valid() || !m_fgFbo->valid()) {
        m_bgFbo.reset();
        m_bgTex.reset();
        m_fgFbo.reset();
        m_fgTex.reset();
        return false;
    }

    m_targetSize = pixelSize;
    return true;
}

void MurmurGlassEffect::prePaintScreen(ScreenPrePaintData &data)
{
    for (EffectWindow *w : effects->stackingOrder()) {
        if (isMurmurPill(w) && w->isVisible()) {
            const Rect geo = w->frameGeometry().toRect();
            if (data.paint.intersects(geo)) {
                data.paint |= geo;
            }
        }
    }
    effects->prePaintScreen(data);
}

void MurmurGlassEffect::prePaintWindow(RenderView *view, EffectWindow *w, WindowPrePaintData &data)
{
    if (isMurmurPill(w)) {
        data.setTranslucent();
    }
    effects->prePaintWindow(view, w, data);
}

bool MurmurGlassEffect::drawWindow(const RenderTarget &renderTarget,
                                   const RenderViewport &viewport,
                                   EffectWindow *w,
                                   int mask,
                                   const Region &deviceRegion,
                                   WindowPaintData &data)
{
    if (!isMurmurPill(w) || !effects->isOpenGLCompositing() || !ensureShader()) {
        return effects->drawWindow(renderTarget, viewport, w, mask, deviceRegion, data);
    }

    const Rect logicalRect = w->frameGeometry().toRect();
    const QSize pixelSize = viewport.mapToDeviceCoordinatesAligned(logicalRect).size();
    if (!ensureTargets(pixelSize)) {
        return effects->drawWindow(renderTarget, viewport, w, mask, deviceRegion, data);
    }

    const Rect texRect(QPoint(0, 0), pixelSize);
    if (!m_bgFbo->blitFromRenderTarget(renderTarget, viewport, logicalRect, texRect)) {
        return effects->drawWindow(renderTarget, viewport, w, mask, deviceRegion, data);
    }

    RenderTarget fgTarget(m_fgFbo.get(), renderTarget.colorDescription());
    RenderViewport fgViewport(w->frameGeometry(), viewport.scale(), fgTarget, QPoint(0, 0));
    GLFramebuffer::pushFramebuffer(m_fgFbo.get());
    glClearColor(0.0f, 0.0f, 0.0f, 0.0f);
    glClear(GL_COLOR_BUFFER_BIT);
    WindowPaintData offscreenData;
    const bool drawn = effects->drawWindow(fgTarget, fgViewport, w, mask, Region::infinite(), offscreenData);
    GLFramebuffer::popFramebuffer();
    if (!drawn) {
        return false;
    }

    glActiveTexture(GL_TEXTURE1);
    m_fgTex->bind();
    glActiveTexture(GL_TEXTURE0);
    m_bgTex->bind();

    const qreal scale = viewport.scale();
    ShaderManager::instance()->pushShader(m_shader.get());
    m_shader->setUniform("uMvp", viewport.projectionMatrix() * data.toMatrix(scale));
    m_shader->setUniform("uBgMatrix", m_bgTex->matrix(NormalizedCoordinates));
    m_shader->setUniform("uFgMatrix", m_fgTex->matrix(NormalizedCoordinates));
    m_shader->setUniform("uBgTex", 0);
    m_shader->setUniform("uFgTex", 1);
    m_shader->setUniform("uTexSize", QVector2D(pixelSize.width(), pixelSize.height()));
    m_shader->setUniform("uOpacity", static_cast<float>(data.opacity()));

    glEnable(GL_BLEND);
    glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);

    // projectionMatrix() expects global device coordinates (matching OffscreenEffect), not mapToRenderTarget().
    const RectF dest(std::round(w->x() * scale),
                     std::round(w->y() * scale),
                     pixelSize.width(),
                     pixelSize.height());
    const std::array<GLVertex2D, 6> quad = {{
        {QVector2D(dest.left(), dest.top()), QVector2D(0.0f, 0.0f)},
        {QVector2D(dest.right(), dest.top()), QVector2D(1.0f, 0.0f)},
        {QVector2D(dest.right(), dest.bottom()), QVector2D(1.0f, 1.0f)},
        {QVector2D(dest.left(), dest.top()), QVector2D(0.0f, 0.0f)},
        {QVector2D(dest.right(), dest.bottom()), QVector2D(1.0f, 1.0f)},
        {QVector2D(dest.left(), dest.bottom()), QVector2D(0.0f, 1.0f)},
    }};

    const bool hardwareClipping = (deviceRegion != Region::infinite());
    const GLboolean scissorWasEnabled = glIsEnabled(GL_SCISSOR_TEST);
    const Region clipRegion = hardwareClipping
        ? viewport.transform().map(deviceRegion, viewport.deviceSize())
        : deviceRegion;
    if (hardwareClipping) {
        glEnable(GL_SCISSOR_TEST);
    }

    GLVertexBuffer *vbo = GLVertexBuffer::streamingBuffer();
    vbo->reset();
    vbo->setVertices(quad);
    vbo->render(clipRegion, GL_TRIANGLES, hardwareClipping);

    if (hardwareClipping && !scissorWasEnabled) {
        glDisable(GL_SCISSOR_TEST);
    }

    glDisable(GL_BLEND);
    ShaderManager::instance()->popShader();

    glActiveTexture(GL_TEXTURE1);
    m_fgTex->unbind();
    glActiveTexture(GL_TEXTURE0);
    m_bgTex->unbind();

    return true;
}

} // namespace KWin

#include "murmur_glass.moc"

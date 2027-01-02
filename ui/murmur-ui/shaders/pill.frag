#version 440

layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    float uTime;
    float uRms;
    float uVad;
    float uState;
    float uAppear;
    float uDrop;
    float uFade;
    float uErrorPulse;
    float uWidth;
    float uHeight;
    float uWidthRms;
    float uHasDraft;
    float uSubHalfW;
    float uSubHalfH;
};

float smin(float a, float b, float k) {
    if (k <= 0.001) return min(a, b);
    float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
}

float sdCapsule(vec2 p, float halfW, float halfH) {
    float r = max(halfH, 0.0);
    float w = max(halfW - r, 0.0);
    vec2 q = vec2(max(abs(p.x) - w, 0.0), p.y);
    return length(q) - r;
}

float evalTopPillSdf(vec2 p) {
    float centerX = uWidth * 0.5;
    float baseY = 32.0 - 8.0 * uFade;

    float vadBoost = uVad * 5.0 + uWidthRms * 9.0;
    float targetHalfW = 104.0 + vadBoost;
    if (uState > 2.5) {
        targetHalfW = 90.0; // compact slightly during finalizing
    }

    float appearScale = mix(0.45, 1.0, uAppear);
    float fadeScale = 1.0 - 0.18 * uFade;
    float halfW = targetHalfW * appearScale * fadeScale;
    float halfH = 22.0 * mix(0.70, 1.0, uAppear) * fadeScale;

    if (uDrop <= 0.001) {
        return sdCapsule(p - vec2(centerX, baseY), halfW, halfH);
    }

    // Water-drop exit physics: contract horizontally -> sag -> neck pinch -> gravity drop
    float t = clamp(uDrop, 0.0, 1.0);
    float gather = smoothstep(0.0, 0.42, t);
    float drain = smoothstep(0.36, 0.64, t);

    float pillW = mix(halfW, 14.0, gather) * (1.0 - drain);
    float pillH = mix(halfH, 11.0, gather) * (1.0 - drain);
    float dPill = sdCapsule(p - vec2(centerX, baseY - 3.0 * gather), pillW, pillH)
                + 2.0 * smoothstep(0.85, 1.0, drain);

    // Falling droplet
    float fallPhase = max(0.0, t - 0.28) / 0.72;
    float dropY = baseY + 18.0 * smoothstep(0.0, 0.42, t) + 64.0 * pow(fallPhase, 2.05);
    float rDrop = mix(11.0, 16.5, smoothstep(0.0, 0.35, t)) * (1.0 - 0.35 * smoothstep(0.68, 1.0, t));

    vec2 dp = p - vec2(centerX, dropY);
    float stretchY = 1.0 + 0.32 * smoothstep(0.25, 0.85, t);
    dp.y /= stretchY;
    // Subtle teardrop taper at top
    dp.x *= mix(1.0, 1.18, clamp(-dp.y / max(rDrop, 1.0), 0.0, 1.0) * smoothstep(0.2, 0.7, t));
    float dDrop = (length(dp) - rDrop) * 0.85;

    float neckK = 16.0 * smoothstep(0.0, 0.22, t) * (1.0 - smoothstep(0.34, 0.56, t));
    return smin(dPill, dDrop, neckK);
}

float evalSubPillSdf(vec2 p) {
    float centerX = uWidth * 0.5;
    float fadeScale = 1.0 - 0.14 * uFade;
    float halfW = mix(92.0, uSubHalfW, uHasDraft) * fadeScale;
    float halfH = mix(12.0, uSubHalfH, uHasDraft) * fadeScale;
    float subY = (64.0 + halfH) - 14.0 * (1.0 - uHasDraft) - 8.0 * uFade;
    return sdCapsule(p - vec2(centerX, subY), halfW, halfH) + 48.0 * smoothstep(0.0, 0.25, uDrop);
}

void main() {
    vec2 p = qt_TexCoord0 * vec2(uWidth, uHeight);
    float dTop = evalTopPillSdf(p);
    float d = dTop;
    if (uHasDraft > 0.005 && uDrop < 0.25) {
        d = min(dTop, evalSubPillSdf(p));
    }

    // Smooth AA boundary
    float shapeMask = 1.0 - smoothstep(-0.85, 0.85, d);
    float globalFade = (1.0 - uFade) * (1.0 - smoothstep(0.74, 1.0, uDrop)) * smoothstep(0.0, 0.25, uAppear);
    float mask = shapeMask * globalFade;

    if (mask < 0.002) {
        fragColor = vec4(0.0);
        return;
    }

    // SDF surface normal via central difference
    const float eps = 0.85;
    float dx = min(evalTopPillSdf(p + vec2(eps, 0.0)), uHasDraft > 0.005 && uDrop < 0.25 ? evalSubPillSdf(p + vec2(eps, 0.0)) : 1e4)
             - min(evalTopPillSdf(p - vec2(eps, 0.0)), uHasDraft > 0.005 && uDrop < 0.25 ? evalSubPillSdf(p - vec2(eps, 0.0)) : 1e4);
    float dy = min(evalTopPillSdf(p + vec2(0.0, eps)), uHasDraft > 0.005 && uDrop < 0.25 ? evalSubPillSdf(p + vec2(0.0, eps)) : 1e4)
             - min(evalTopPillSdf(p - vec2(0.0, eps)), uHasDraft > 0.005 && uDrop < 0.25 ? evalSubPillSdf(p - vec2(0.0, eps)) : 1e4);
    vec2 n = normalize(vec2(dx, dy) + vec2(1e-5));

    float depth = max(0.0, -d);
    float rim = exp(-depth * 0.44);
    float thinEdge = exp(-depth * 1.15);

    // Top-left key light & bottom-right bounce caustic
    vec2 keyDir = normalize(vec2(-0.30, -0.95));
    float keySpec = pow(clamp(dot(n, keyDir), 0.0, 1.0), 2.2);
    float bounceSpec = pow(clamp(dot(n, -keyDir), 0.0, 1.0), 3.0);

    // Subtle chromatic dispersion along the glass rim
    float rimR = exp(-max(0.0, -(d - 0.55)) * 0.46);
    float rimB = exp(-max(0.0, -(d + 0.55)) * 0.46);
    vec3 rimChroma = vec3(rimR * 0.96, rim * 0.98, rimB * 1.04);

    // Clear liquid-glass base (intentionally low alpha so KWin refraction shines through)
    vec3 glassTint = mix(vec3(0.84, 0.93, 1.0), vec3(0.90, 0.95, 1.0), keySpec);
    vec3 rimColor = rimChroma * (0.42 + 0.65 * keySpec + 0.28 * bounceSpec);

    // Confine top sheen and organic audio wave strictly to the top pill
    float inTop = smoothstep(2.0, -2.0, dTop);
    vec2 rel = p - vec2(uWidth * 0.5, 32.0 - 8.0 * uFade);
    float topSheen = exp(-pow((rel.y + 13.5) * 0.28, 2.0)) * smoothstep(95.0, 15.0, abs(rel.x)) * (1.0 - smoothstep(0.0, 0.35, uDrop)) * inTop;

    // Audio-reactive organic liquid wave inside the top pill (pure, never dimmed)
    float waveVis = (1.0 - smoothstep(0.0, 0.35, uDrop)) * smoothstep(0.2, 0.8, uAppear) * inTop;
    float normX = rel.x / 92.0;
    float env = exp(-normX * normX * 2.1);

    float energy = clamp(uRms * 1.35 + uVad * 0.16, 0.02, 1.0);
    float w1 = sin(rel.x * 0.060 - uTime * 3.8) * cos(rel.x * 0.024 + uTime * 1.7);
    float w2 = sin(rel.x * 0.105 + uTime * 5.6) * 0.45;
    float waveY = (w1 + w2) * mix(1.2, 9.5, energy) * env;

    float distToWave = abs(rel.y - waveY);
    float waveRibbon = exp(-distToWave * 0.72) * env;
    float waveGlow = exp(-distToWave * 0.22) * env * 0.42;

    // Color shifts smoothly across states: listening (cool aqua) -> speaking (luminous cyan-pearl) -> finalizing (traveling sweep)
    vec3 listeningCol = vec3(0.45, 0.84, 1.0);
    vec3 speakingCol  = vec3(0.58, 0.94, 0.98);
    vec3 finalCol     = vec3(0.85, 0.95, 1.0);

    vec3 waveCol = mix(listeningCol, speakingCol, uVad);
    if (uState > 2.5) {
        float sweep = exp(-pow((rel.x - sin(uTime * 6.0) * 58.0) * 0.055, 2.0));
        waveCol = mix(waveCol, finalCol, 0.65);
        waveRibbon = max(waveRibbon, sweep * 0.75 * smoothstep(20.0, 4.0, abs(rel.y)));
    }

    // Error pulse tint
    vec3 errCol = vec3(1.0, 0.36, 0.32);
    vec3 finalRim = mix(rimColor, errCol * (0.65 + 0.6 * rim), uErrorPulse);

    // Combine optical glass + wave
    vec3 rgb = glassTint * 0.35
             + finalRim
             + vec3(0.95, 0.98, 1.0) * topSheen * 0.24
             + waveCol * (waveRibbon * (0.45 + 0.55 * energy) + waveGlow) * waveVis;

    // Clear glass alpha: ultra-clear interior (~0.085), crisp specular rim (~0.62), luminous wave (~0.55)
    float interiorAlpha = 0.085 + 0.04 * (1.0 - smoothstep(0.0, 14.0, depth));
    float alpha = interiorAlpha
                + rim * 0.40
                + thinEdge * 0.26
                + topSheen * 0.14
                + (waveRibbon * 0.42 + waveGlow * 0.18) * waveVis
                + uErrorPulse * rim * 0.25;

    alpha = clamp(alpha, 0.0, 0.95) * mask;
    fragColor = vec4(rgb * alpha, alpha) * qt_Opacity;
}

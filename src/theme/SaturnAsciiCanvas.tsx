import React, { useEffect, useRef } from "react";
import { STRATA_RAMP, computeStarCount, fnv1a32, mulberry32 } from "./strata";

export type BackdropMode = "vivid" | "subtle" | "off";

interface SaturnAsciiCanvasProps {
  mode: BackdropMode;
  inChat?: boolean;
  streaming?: boolean;
  conversationId?: string | null;
  turnCount?: number;
  artifactCount?: number;
}

interface StarCandidate {
  u: number; // normalized [0, 1)
  v: number; // normalized [0, 1)
  glyph: string;
  tier: "dust" | "star" | "bright" | "beacon";
  hue: "cobalt" | "ice" | "cyan" | "violet" | "mint";
  alpha: number;
  phase: number;
}

/**
 * Generates a deterministic, append-only ranked starfield for a conversation.
 * Adding turns only reveals higher-ranked stars — existing stars never move.
 */
function buildStarCandidates(seedKey: string, maxStars: number): StarCandidate[] {
  const seed = fnv1a32(`apsis-sky-v2:${seedKey}`);
  const rng = mulberry32(seed);
  const uOffset = rng();
  const vOffset = rng();
  const out: StarCandidate[] = [];

  // R2 low-discrepancy blue-noise sequence for natural, non-clumping sky distribution
  const g1 = 0.7548776662466927;
  const g2 = 0.5698402909980532;

  for (let i = 0; i < maxStars; i++) {
    const u = (uOffset + (i + 1) * g1 + (rng() - 0.5) * 0.025 + 1) % 1;
    const v = (vOffset + (i + 1) * g2 + (rng() - 0.5) * 0.025 + 1) % 1;
    const roll = rng();
    const phase = rng() * Math.PI * 2;

    if (i > 18 && i % 29 === 0) {
      // Rare prismatic milestone beacon
      const hRoll = rng();
      out.push({
        u,
        v,
        glyph: "✦",
        tier: "beacon",
        hue: hRoll < 0.34 ? "cyan" : hRoll < 0.67 ? "violet" : "mint",
        alpha: 0.78 + rng() * 0.18,
        phase,
      });
    } else if (roll < 0.62) {
      out.push({
        u,
        v,
        glyph: ".",
        tier: "dust",
        hue: "cobalt",
        alpha: 0.24 + rng() * 0.2,
        phase,
      });
    } else if (roll < 0.89) {
      out.push({
        u,
        v,
        glyph: roll < 0.78 ? "·" : "+",
        tier: "star",
        hue: "cobalt",
        alpha: 0.38 + rng() * 0.22,
        phase,
      });
    } else {
      out.push({
        u,
        v,
        glyph: "*",
        tier: "bright",
        hue: "ice",
        alpha: 0.55 + rng() * 0.22,
        phase,
      });
    }
  }
  return out;
}

/**
 * Star counts are quantized into buckets of 20 so ordinary turn/artifact
 * increments rarely cross a bucket boundary. Only a bucket change (or a
 * conversation change) rebuilds the starfield, and it does so through a ref
 * without tearing down the canvas, observers, rAF loop, or Saturn grid.
 */
function quantizeStarCountBucket(rawCount: number): number {
  const bucket = Math.floor(rawCount / 20);
  return Math.max(20, (bucket + 1) * 20);
}

const FONT = '500 11px "JetBrains Mono", "Cascadia Mono", Consolas, monospace';

function starFill(hue: StarCandidate["hue"], a: number): string {
  if (hue === "violet") return `rgba(185, 130, 246, ${a})`;
  if (hue === "mint") return `rgba(92, 229, 168, ${a})`;
  if (hue === "cyan") return `rgba(103, 213, 247, ${a})`;
  if (hue === "ice") return `rgba(202, 228, 255, ${a})`;
  return `rgba(92, 138, 232, ${a})`;
}

/**
 * Unified Apsis Cosmos Canvas:
 * 1. Deterministic Progressive Accretion Starfield (more stars appear as chat grows).
 * 2. Real-time 3D-projected ASCII Saturn & sleek tilted diagonal ring
 *    (upper-left -> lower-right +24 deg roll, crisp Cassini Division, zero notch).
 *
 * High-impact performance upgrades (visual output unchanged):
 * (a) Static star layer is cached to an offscreen canvas, redrawn only on
 *     resize or a starfield refresh. This effect only re-runs on
 *     mode / inChat (layout setup); conversationId / turnCount /
 *     artifactCount are consumed through refs (quantized starCount bucket)
 *     so they never tear down the canvas, ResizeObserver, rAF loop, or the
 *     precomputed Saturn Float64Array grid. Per frame we only `drawImage`
 *     it plus the handful of twinkling stars.
 * (b) Saturn's per-cell 3D geometry is precomputed on resize into flat typed
 *     arrays of *active* cells only (sphere + ring band, ~a few thousand
 *     instead of every cell in the viewport). The rAF loop then only runs
 *     time-varying shading (rotation / shimmer / glint pulse) over that list.
 * (c) rAF drawing pauses while scrolling ('wheel' / 'scroll' on window, 250ms
 *     debounce after the last event) so scrolling chats stay at 60fps.
 * (d) The rAF loop fully stops (0% CPU) while a modal is open
 *     (`<html data-modal-open="true">`) and resumes via MutationObserver.
 * (e) DPR capped at 1, 10fps idle / 20fps streaming, redundant fillStyle
 *     writes skipped. `streaming` is read via a ref so toggling it never
 *     rebuilds the starfield / geometry.
 *
 * Single rAF loop, pauses when hidden or prefers-reduced-motion is active.
 */
export const SaturnAsciiCanvas: React.FC<SaturnAsciiCanvasProps> = ({
  mode,
  inChat = false,
  streaming = false,
  conversationId = null,
  turnCount = 0,
  artifactCount = 0,
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const pointerRef = useRef({ x: 0.5, y: 0.5 });
  // Streaming only changes animation speed/frame cap, so it is read through a
  // ref instead of re-running the whole effect on every response start/end.
  const streamingRef = useRef(streaming);
  streamingRef.current = streaming;
  // Starfield inputs live in refs: changing them must not re-run the layout
  // effect (which would tear down the canvas/observers/rAF and reallocate
  // the Saturn grid). The quantized bucket only changes every 20 stars.
  const conversationIdRef = useRef<string | null>(conversationId);
  const starCountRef = useRef(
    quantizeStarCountBucket(computeStarCount(turnCount, artifactCount)),
  );
  const prevConversationIdRef = useRef<string | null>(conversationId);
  const refreshStarsRef = useRef<(() => void) | null>(null);

  // Keep the starfield in sync without touching the layout effect above.
  useEffect(() => {
    const conversationChanged =
      prevConversationIdRef.current !== conversationId;
    prevConversationIdRef.current = conversationId;
    conversationIdRef.current = conversationId;
    const starCountBucket = quantizeStarCountBucket(
      computeStarCount(turnCount, artifactCount),
    );
    if (starCountBucket !== starCountRef.current || conversationChanged) {
      starCountRef.current = starCountBucket;
      refreshStarsRef.current?.();
    }
  }, [conversationId, turnCount, artifactCount]);

  useEffect(() => {
    if (mode === "off") return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d", { alpha: true });
    if (!ctx) return;

    const reducedMotion =
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;

    // Starfield generation is deferred to the idle init below so it never
    // lands inside the cold-launch / mount long task. Turn/artifact counts
    // arrive via starCountRef (quantized bucket), never via effect deps.
    let stars: StarCandidate[] = [];

    // Twinkle subset (same predicate as before: i % 19 === 0 && tier !== "dust").
    // These are excluded from the static cache and drawn per-frame so their
    // twinkle animation is preserved. ~1/19 of stars, i.e. <= ~14.
    const twinkleStars: StarCandidate[] = [];

    const saturnOpacity =
      mode === "vivid" ? (inChat ? 0.3 : 0.86) : inChat ? 0.16 : 0.42;
    const starOpacityScale = mode === "vivid" ? 1 : 0.55;

    // POSITIVE roll (+24 deg) tilts the ring cleanly from UPPER-LEFT to LOWER-RIGHT
    const tiltZ = 0.42;
    const cosZ = Math.cos(tiltZ);
    const sinZ = Math.sin(tiltZ);
    const pitchSin = 0.27; // sleek wide ring ellipse matching wallpaper
    const pitchCos = Math.sqrt(1 - pitchSin * pitchSin);

    // Directional solar light from front-left with subtle lower-right rim glow
    const lx = -0.32;
    const ly = -0.22;
    const lz = 0.92;

    const R = 0.46;
    const R2 = R * R;
    const ringInner = 0.64;
    const ringOuter = 1.18;
    const cassiniInner = 0.91;
    const cassiniOuter = 0.965;

    let rafId = 0;
    let lastDraw = 0;
    let width = 0;
    let height = 0;
    let cols = 0;
    let rows = 0;
    let dpr = 1;
    const cellW = 7.5;
    const cellH = 12.5;

    // --- (a) Offscreen static star-layer cache ---
    const starCanvas = document.createElement("canvas");
    const starCtx = starCanvas.getContext("2d", { alpha: true });

    // --- (b) Flat active-cell geometry (SoA typed arrays, rebuilt on resize) ---
    let activeCount = 0;
    let aPx = new Float64Array(0);
    let aPy = new Float64Array(0);
    let aNz = new Float64Array(0);
    // Per-cell invariants hoisted at build time (bit-exact vs per-frame math):
    // aLatBand = 0.52 + 0.28*sin(lat*22+0.5) (the phase-independent part of
    // `band`), aLat44 = lat*44, aAngle2 = angle*2, aAngle5 = angle*5,
    // aFracPhase = frac*6.28. drawFrame then only evaluates time-varying terms.
    let aLatBand = new Float64Array(0);
    let aLat44 = new Float64Array(0);
    let aLonBase = new Float64Array(0);
    let aNdotl = new Float64Array(0);
    let aLimb = new Float64Array(0);
    let aEqShadow = new Float64Array(0);
    let aAngle2 = new Float64Array(0);
    let aAngle5 = new Float64Array(0);
    let aFracPhase = new Float64Array(0);
    let aFracRing = new Float64Array(0);
    let aFracSphere = new Float64Array(0);
    let aRimVal = new Float64Array(0);
    let aHit = new Uint8Array(0);
    let aRing = new Uint8Array(0);

    const baseCenter = () => ({
      scale: Math.min(width, height) * (inChat ? 0.36 : 0.43),
      cx: width * (inChat ? 0.76 : 0.64),
      cy: height * (inChat ? 0.56 : 0.54),
    });

    // Rebuilds only the starfield (candidates + static cache). Deliberately
    // does NOT rebuild the active-cell Float64Array grid, ResizeObserver,
    // or rAF loop -- those are layout concerns owned by this effect.
    const rebuildStars = () => {
      stars = buildStarCandidates(
        conversationIdRef.current ?? "apsis-home",
        starCountRef.current,
      );
      twinkleStars.length = 0;
      for (let i = 0; i < stars.length; i++) {
        if (i % 19 === 0 && stars[i].tier !== "dust") twinkleStars.push(stars[i]);
      }
      renderStarCache();
    };

    const renderStarCache = () => {
      if (!starCtx || width <= 0 || height <= 0) return;
      starCanvas.width = canvas.width;
      starCanvas.height = canvas.height;
      starCtx.setTransform(dpr, 0, 0, dpr, 0, 0);
      starCtx.clearRect(0, 0, width, height);
      starCtx.font = FONT;
      starCtx.textBaseline = "top";

      // Occlusion hole is baked at the base (pointer-centred) Saturn position;
      // pointer parallax moves Saturn by at most 5px/3px (< 1 cell) per frame.
      const { scale, cx, cy } = baseCenter();
      const readingHalfW = inChat ? Math.min(width * 0.38, 370) : 0;
      const midX = width * 0.5;
      const occlusionR2 = R2 * 1.06;
      let lastStarFill = "";

      for (let i = 0; i < stars.length; i++) {
        // Twinkling stars are drawn live each frame, never baked.
        if (i % 19 === 0 && stars[i].tier !== "dust") continue;
        const s = stars[i];
        const sx = s.u * width;
        const sy = s.v * height;
        if (inChat && Math.abs(sx - midX) < readingHalfW) continue;
        const dx = (sx - cx) / scale;
        const dy = (sy - cy) / scale;
        if (dx * dx + dy * dy < occlusionR2) continue;
        const a = Math.min(0.92, s.alpha * starOpacityScale);
        const fill = starFill(s.hue, a);
        if (fill !== lastStarFill) {
          starCtx.fillStyle = fill;
          lastStarFill = fill;
        }
        starCtx.fillText(s.glyph, sx, sy);
      }
    };

    const rebuildActiveCells = () => {
      if (width <= 0 || height <= 0 || cols <= 0 || rows <= 0) {
        activeCount = 0;
        return;
      }
      const { scale, cx, cy } = baseCenter();

      const pxArr: number[] = [];
      const pyArr: number[] = [];
      const nzArr: number[] = [];
      const latBandArr: number[] = [];
      const lat44Arr: number[] = [];
      const lonBaseArr: number[] = [];
      const ndotlArr: number[] = [];
      const limbArr: number[] = [];
      const eqShadowArr: number[] = [];
      const angle2Arr: number[] = [];
      const angle5Arr: number[] = [];
      const fracPhaseArr: number[] = [];
      const fracRingArr: number[] = [];
      const fracSphereArr: number[] = [];
      const rimValArr: number[] = [];
      const hitArr: number[] = [];
      const ringArr: number[] = [];

      for (let r = 0; r < rows; r++) {
        const py = r * cellH;
        const nyScreen = (py + cellH * 0.5 - cy) / scale;
        if (Math.abs(nyScreen) > 1.35) continue;

        for (let c = 0; c < cols; c++) {
          const px = c * cellW;
          const nxScreen = (px + cellW * 0.5 - cx) / scale;
          if (Math.abs(nxScreen) > 1.45) continue;

          // Rotate into Saturn's equatorial frame (+tiltZ => upper-left to lower-right)
          const rx = nxScreen * cosZ + nyScreen * sinZ;
          const ry = -nxScreen * sinZ + nyScreen * cosZ;

          // Sphere hit
          const r2Sphere = rx * rx + ry * ry;
          const hitSphere = r2Sphere <= R2;
          const sz = hitSphere ? Math.sqrt(R2 - r2Sphere) : -999;

          // Tilted ring plane hit (front half has ry > 0 => rz > 0)
          const ringY = ry / pitchSin;
          const rz = ry * (pitchCos / pitchSin);
          const ringDist = Math.sqrt(rx * rx + ringY * ringY);
          const inRingBand = ringDist >= ringInner && ringDist <= ringOuter;
          const inCassini = ringDist >= cassiniInner && ringDist <= cassiniOuter;
          const ringFrontOfSphere = !hitSphere || rz > sz;

          // Planet shadow cast onto back-right portion of ring
          const inPlanetShadow = rz < 0 && rx > 0.08 && rx < 0.85 && Math.abs(ry) < 0.2;

          const canRing = inRingBand && !inCassini && ringFrontOfSphere && !inPlanetShadow;
          // Cells that can never produce a glyph are dropped entirely.
          if (!hitSphere && !canRing) continue;

          let nz = 0;
          let lat = 0;
          let lonBase = 0;
          let ndotl = 0;
          let limb = 0;
          let eqShadow = 1;
          let fracSphere = 0;
          if (hitSphere) {
            const nx = rx / R;
            const ny = ry / R;
            nz = sz / R;
            ndotl = Math.max(0, nx * lx + ny * ly + nz * lz);
            lat = Math.asin(Math.max(-1, Math.min(1, ny)));
            lonBase = Math.atan2(nx, nz);
            eqShadow = Math.abs(ny + 0.08) < 0.065 ? 0.58 : 1;
            limb = Math.pow(1 - nz, 2.5) * 0.36;
            const hashS = Math.sin(c * 19.13 + r * 47.71) * 19384.21;
            fracSphere = hashS - Math.floor(hashS);
          }

          let angle = 0;
          let rimVal = 0;
          let fracRing = 0;
          if (canRing) {
            angle = Math.atan2(ringY, rx);
            const outerRim = Math.abs(ringDist - ringOuter) < 0.048;
            const innerRim = Math.abs(ringDist - ringInner) < 0.036;
            const midRinglet = Math.abs(ringDist - 0.84) < 0.03;
            if (outerRim) rimVal = 0.58;
            else if (innerRim || midRinglet) rimVal = 0.42;
            const hash = Math.sin(c * 12.9898 + r * 78.233) * 43758.5453;
            fracRing = hash - Math.floor(hash);
          }

          // Dead-cell elimination (bit-exact): a cell is dropped only when it
          // provably yields glyphIdx 0 at every rotation/shimmer phase.
          // Ring draws iff rimVal>0 or (ring-only && frac>0.78). Sphere shade
          // is bounded above by band<=0.96 (sin in [-1,1]), so when the ring
          // never draws and the shade upper bound is <0.16, shade<0.16 always.
          const ringDraws =
            canRing && (rimVal > 0 || (!hitSphere && fracRing > 0.78));
          if (!ringDraws) {
            if (!hitSphere) continue;
            const maxShade =
              (ndotl * (0.62 + 0.96 * 0.38) + limb) * eqShadow + 1e-12;
            if (maxShade < 0.16) continue;
          }

          pxArr.push(px);
          pyArr.push(py);
          nzArr.push(nz);
          latBandArr.push(0.52 + 0.28 * Math.sin(lat * 22 + 0.5));
          lat44Arr.push(lat * 44);
          lonBaseArr.push(lonBase);
          ndotlArr.push(ndotl);
          limbArr.push(limb);
          eqShadowArr.push(eqShadow);
          angle2Arr.push(angle * 2);
          angle5Arr.push(angle * 5);
          fracPhaseArr.push(fracRing * 6.28);
          fracRingArr.push(fracRing);
          fracSphereArr.push(fracSphere);
          rimValArr.push(rimVal);
          hitArr.push(hitSphere ? 1 : 0);
          ringArr.push(canRing ? 1 : 0);
        }
      }

      aPx = Float64Array.from(pxArr);
      aPy = Float64Array.from(pyArr);
      aNz = Float64Array.from(nzArr);
      aLatBand = Float64Array.from(latBandArr);
      aLat44 = Float64Array.from(lat44Arr);
      aLonBase = Float64Array.from(lonBaseArr);
      aNdotl = Float64Array.from(ndotlArr);
      aLimb = Float64Array.from(limbArr);
      aEqShadow = Float64Array.from(eqShadowArr);
      aAngle2 = Float64Array.from(angle2Arr);
      aAngle5 = Float64Array.from(angle5Arr);
      aFracPhase = Float64Array.from(fracPhaseArr);
      aFracRing = Float64Array.from(fracRingArr);
      aFracSphere = Float64Array.from(fracSphereArr);
      aRimVal = Float64Array.from(rimValArr);
      aHit = Uint8Array.from(hitArr);
      aRing = Uint8Array.from(ringArr);
      activeCount = pxArr.length;
    };

    const resize = () => {
      const parent = canvas.parentElement;
      if (!parent) return;
      // DPR capped at 1: small monospace ASCII glyphs; 1.5x DPR would cost
      // 2.25x the pixels on every frame.
      const nextDpr = 1;
      const nextW = parent.clientWidth;
      const nextH = parent.clientHeight;
      // ResizeObserver fires once on observe() and on unrelated layout passes;
      // skip the expensive geometry + star-cache rebuild when nothing changed.
      if (nextW === width && nextH === height && nextDpr === dpr && activeCount > 0) return;
      dpr = nextDpr;
      width = nextW;
      height = nextH;
      canvas.width = Math.max(1, Math.floor(width * dpr));
      canvas.height = Math.max(1, Math.floor(height * dpr));
      canvas.style.width = `${width}px`;
      canvas.style.height = `${height}px`;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      cols = Math.ceil(width / cellW);
      rows = Math.ceil(height / cellH);
      // Geometry + star layer depend on viewport size: rebuild both.
      rebuildActiveCells();
      renderStarCache();
    };

    let ro: ResizeObserver | null = null;
    let resizeRaf = 0;
    const scheduleResize = () => {
      if (resizeRaf) return;
      resizeRaf = requestAnimationFrame(() => {
        resizeRaf = 0;
        resize();
      });
    };

    const onMove = (e: MouseEvent) => {
      if (width <= 0 || height <= 0) return;
      pointerRef.current = { x: e.clientX / width, y: e.clientY / height };
    };
    window.addEventListener("mousemove", onMove, { passive: true });

    // --- (c) Pause rAF drawing during active scroll (250ms debounce) ---
    let isScrolling = false;
    let scrollTimer: ReturnType<typeof setTimeout> | undefined;
    const onScroll = () => {
      isScrolling = true;
      if (scrollTimer !== undefined) clearTimeout(scrollTimer);
      scrollTimer = setTimeout(() => {
        isScrolling = false;
        scrollTimer = undefined;
      }, 250);
    };
    window.addEventListener("wheel", onScroll, { passive: true });
    // capture: true so scrolls inside nested chat containers also pause us.
    window.addEventListener("scroll", onScroll, { passive: true, capture: true });

    // Precomputed per-effect palettes: saturnOpacity is constant for the
    // lifetime of this effect, so building these styles once here avoids
    // allocating fresh arrays + template strings on every animation frame.
    const saturnColors = [
      "",
      `rgba(58, 102, 214, ${saturnOpacity * 0.84})`,
      `rgba(58, 102, 214, ${saturnOpacity * 0.84})`,
      `rgba(74, 130, 242, ${saturnOpacity * 0.96})`,
      `rgba(92, 158, 250, ${Math.min(1, saturnOpacity * 1.04)})`,
      `rgba(108, 198, 252, ${Math.min(1, saturnOpacity * 1.08)})`,
      `rgba(202, 232, 255, ${Math.min(1, saturnOpacity * 1.12)})`,
      `rgba(202, 232, 255, ${Math.min(1, saturnOpacity * 1.12)})`,
      `rgba(202, 232, 255, ${Math.min(1, saturnOpacity * 1.12)})`,
      `rgba(202, 232, 255, ${Math.min(1, saturnOpacity * 1.12)})`,
    ];
    const glintColors = [
      `rgba(116, 222, 255, ${Math.min(1, saturnOpacity * 1.15)})`,
      `rgba(185, 130, 246, ${Math.min(1, saturnOpacity * 1.1)})`,
      `rgba(92, 229, 168, ${Math.min(1, saturnOpacity * 1.08)})`,
    ];

    const drawFrame = (timeMs: number) => {
      if (width === 0 || height === 0) return;
      ctx.clearRect(0, 0, width, height);
      const streaming = streamingRef.current;
      // Reset per frame so the first fillStyle write always lands.
      let lastFill = "";

      const t = reducedMotion ? 0 : timeMs * 0.001;
      const rotPhase = t * (streaming ? 0.4 : 0.1);
      const shimmerPhase = t * (streaming ? 2.4 : 0.65);

      // Inlined baseCenter() (no per-frame object allocation).
      const scale = Math.min(width, height) * (inChat ? 0.36 : 0.43);
      const cxBase = width * (inChat ? 0.76 : 0.64);
      const cyBase = height * (inChat ? 0.56 : 0.54);
      const cx = cxBase + (pointerRef.current.x - 0.5) * 10;
      const cy = cyBase + (pointerRef.current.y - 0.5) * 6;
      const pointerDX = cx - cxBase;
      const pointerDY = cy - cyBase;

      ctx.font = FONT;
      ctx.textBaseline = "top";

      // --- LAYER 1: Cached static starfield (single blit) ---
      if (starCtx) ctx.drawImage(starCanvas, 0, 0, width, height);

      // Live twinkling stars (excluded from cache), still under Saturn.
      if (twinkleStars.length > 0) {
        const readingHalfW = inChat ? Math.min(width * 0.38, 370) : 0;
        const midX = width * 0.5;
        const occlusionR2 = R2 * 1.06;
        for (let i = 0; i < twinkleStars.length; i++) {
          const s = twinkleStars[i];
          const sx = s.u * width;
          const sy = s.v * height;
          if (inChat && Math.abs(sx - midX) < readingHalfW) continue;
          const dx = (sx - cx) / scale;
          const dy = (sy - cy) / scale;
          if (dx * dx + dy * dy < occlusionR2) continue;
          const twinkle =
            !reducedMotion
              ? 0.78 + 0.22 * Math.sin(t * 1.4 + s.phase)
              : 1;
          const a = Math.min(0.92, s.alpha * starOpacityScale * twinkle);
          const fill = starFill(s.hue, a);
          if (fill !== lastFill) {
            ctx.fillStyle = fill;
            lastFill = fill;
          }
          ctx.fillText(s.glyph, sx, sy);
        }
      }

      // --- LAYER 2: 3D-Projected ASCII Saturn & Tilted Ring (active cells only) ---
      // Uses the per-effect saturnColors/glintColors above (no per-frame allocs).

      for (let i = 0; i < activeCount; i++) {
        const hitSphere = aHit[i] === 1;
        let glyphIdx = 0;
        let isGlint = false;
        let glintHue = 0;
        let drewRing = false;

        if (aRing[i] === 1) {
          const rimVal = aRimVal[i];
          const frac = aFracRing[i];
          if (rimVal > 0) {
            const rimMod = 0.5 + 0.5 * Math.sin(aAngle2[i] - rotPhase);
            const val = rimVal + rimMod * 0.3;
            glyphIdx = Math.min(9, Math.max(2, Math.floor(val * 9)));
            drewRing = true;

            const pulse = 0.5 + 0.5 * Math.sin(aAngle5[i] - shimmerPhase + aFracPhase[i]);
            if (frac > 0.76 && pulse > (streaming ? 0.52 : 0.72)) {
              isGlint = true;
              glintHue = frac > 0.91 ? 1 : frac > 0.84 ? 2 : 0;
            }
          } else if (!hitSphere && frac > 0.78) {
            // Delicate sparse translucent ring body outside sphere silhouette
            glyphIdx = frac > 0.93 ? 3 : frac > 0.85 ? 2 : 1;
            drewRing = true;
          }
        }

        if (!drewRing && hitSphere) {
          // Horizontal atmospheric strata (-, =, +) inspired by the wallpaper.
          // aLatBand/aLat44 are the build-time invariants (same FP ops as
          // before, hoisted): only the rotating cos/sin terms remain per frame.
          const band =
            aLatBand[i] +
            0.16 * Math.sin(aLat44[i] + Math.cos(aLonBase[i] + rotPhase) * 0.6);

          const shade = (aNdotl[i] * (0.62 + band * 0.38) + aLimb[i]) * aEqShadow[i];

          if (shade < 0.16) continue;
          if (shade < 0.25) glyphIdx = 1; // .
          else if (shade < 0.34) glyphIdx = 2; // :
          else if (shade < 0.5) glyphIdx = 3; // -
          else if (shade < 0.68) glyphIdx = 4; // =
          else if (shade < 0.82) glyphIdx = 5; // +
          else if (shade < 0.92) glyphIdx = 6; // *
          else glyphIdx = 7; // #

          // Sparse prismatic glints along the bright crescent limb
          if (aNz[i] < 0.34 && shade > 0.56) {
            const frac = aFracSphere[i];
            if (frac > 0.91) {
              isGlint = true;
              glintHue = frac > 0.97 ? 1 : 0;
            }
          }
        }

        if (glyphIdx <= 0) continue;
        const fill = isGlint ? glintColors[glintHue] : saturnColors[glyphIdx];
        if (fill !== lastFill) {
          ctx.fillStyle = fill;
          lastFill = fill;
        }
        ctx.fillText(STRATA_RAMP[glyphIdx], aPx[i] + pointerDX, aPy[i] + pointerDY);
      }
    };

    // --- 10fps idle / 20fps streaming cap + pause when hidden or blurred ---
    const IDLE_FRAME_INTERVAL = 100; // 100ms => max ~10fps
    const STREAMING_FRAME_INTERVAL = 50; // 50ms => max ~20fps
    let isWindowBlurred = false;
    const onBlur = () => {
      isWindowBlurred = true;
    };
    const onFocus = () => {
      isWindowBlurred = false;
    };
    window.addEventListener("blur", onBlur);
    window.addEventListener("focus", onFocus);

    // --- Deferred heavy init: starfield + active-cell geometry + first frame ---
    // Runs after first paint (idle, with a short timeout) so mounting the
    // canvas never contributes a long task to cold launch or theme switches.
    let disposed = false;
    const isModalOpen = () => document.documentElement.dataset.modalOpen === "true";
    let modalObserver: MutationObserver | null = null;
    let onVisibilityChange: (() => void) | null = null;
    const init = () => {
      if (disposed) return;
      // Register the starfield refresh before resize so the latest ref
      // values (conversationId / quantized bucket) are what we paint.
      refreshStarsRef.current = rebuildStars;
      rebuildStars();
      resize();
      ro = new ResizeObserver(scheduleResize);
      if (canvas.parentElement) ro.observe(canvas.parentElement);

      if (reducedMotion) {
        drawFrame(0);
      } else {
        const loop = (now: number) => {
          // Modal open or tab hidden: stop scheduling entirely (0% CPU).
          // The MutationObserver / visibilitychange below restarts the
          // loop once it closes / the tab becomes visible again.
          if (isModalOpen() || document.hidden) {
            rafId = 0;
            return;
          }
          rafId = requestAnimationFrame(loop);
          if (isWindowBlurred) return;
          // Paused during scroll: keep rAF alive but skip all drawing work.
          if (isScrolling) return;
          const interval = streamingRef.current ? STREAMING_FRAME_INTERVAL : IDLE_FRAME_INTERVAL;
          if (now - lastDraw < interval) return;
          lastDraw = now;
          drawFrame(now);
        };
        const startLoop = () => {
          if (disposed || rafId || isModalOpen() || document.hidden) return;
          rafId = requestAnimationFrame(loop);
        };
        startLoop();
        onVisibilityChange = () => {
          if (!document.hidden) startLoop();
        };
        document.addEventListener("visibilitychange", onVisibilityChange);
        modalObserver = new MutationObserver(startLoop);
        modalObserver.observe(document.documentElement, {
          attributes: true,
          attributeFilter: ["data-modal-open"],
        });
      }
    };
    type IdleWin = {
      requestIdleCallback?: (cb: () => void, o?: { timeout: number }) => number;
      cancelIdleCallback?: (h: number) => void;
    };
    const idleWin = window as unknown as IdleWin;
    let idleHandle = 0;
    let timeoutHandle: ReturnType<typeof setTimeout> | undefined;
    if (idleWin.requestIdleCallback) {
      idleHandle = idleWin.requestIdleCallback(init, { timeout: 250 });
    } else {
      timeoutHandle = setTimeout(init, 16);
    }

    return () => {
      disposed = true;
      if (idleHandle && idleWin.cancelIdleCallback) idleWin.cancelIdleCallback(idleHandle);
      if (timeoutHandle !== undefined) clearTimeout(timeoutHandle);
      cancelAnimationFrame(rafId);
      if (resizeRaf) cancelAnimationFrame(resizeRaf);
      ro?.disconnect();
      modalObserver?.disconnect();
      if (onVisibilityChange) document.removeEventListener("visibilitychange", onVisibilityChange);
      refreshStarsRef.current = null;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("wheel", onScroll);
      window.removeEventListener("scroll", onScroll, { capture: true } as AddEventListenerOptions);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("focus", onFocus);
      if (scrollTimer !== undefined) clearTimeout(scrollTimer);
    };
    // Layout setup only: mode / inChat. Starfield inputs are ref-driven
    // (see the effect above) so they never tear this effect down.
  }, [mode, inChat]);

  if (mode === "off") return null;

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      data-testid="saturn-ascii-canvas"
      className="pointer-events-none absolute inset-0 z-0 select-none"
    />
  );
};

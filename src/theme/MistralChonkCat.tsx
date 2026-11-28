import React, { useEffect, useState } from "react";

export type ChonkCatMood = "idle" | "typing" | "streaming" | "working" | "error";

interface MistralChonkCatProps {
  mood: ChonkCatMood;
  statusLabel?: string;
}

/**
 * Animated Mistral-inspired Pixel Chonk Cat mascot (Le Chat).
 * Perches snugly on top of the composer card without shifting layout and
 * reacts in real time to typing, streaming, studio/browser agent work,
 * and clicks.
 *
 * A cozy, round chonk LOAF (not a boxy rectangle): one soft domed body
 * with the face tucked into the front, rendered at 78x52 (36x24 viewBox,
 * crisp pixels). Warm Mistral orange (#FA500F / #FF8205) with golden
 * tabby back stripes (#CC3A05), warm cream belly/muzzle/paws (#FFF8E0),
 * crisp dark espresso outline (#2A1E17), triangular ears with soft pink
 * inner ears (#FF9EB5), big dark eyes with 1px white sparkle catchlights,
 * rosy cheeks (#FFAF99), a plump curled tail hugging the left side, and
 * two tiny chubby cream paws tucked onto the composer rim. The speech
 * bubble floats to the left of the head (never above) so it can't clip.
 */
export const MistralChonkCat: React.FC<MistralChonkCatProps> = ({
  mood,
  statusLabel,
}) => {
  const [blinking, setBlinking] = useState(false);
  const [purring, setPurring] = useState(false);

  // Gentle periodic blink while idle or typing (never while startled).
  useEffect(() => {
    if (mood === "error") return;
    const id = window.setInterval(() => {
      setBlinking(true);
      window.setTimeout(() => setBlinking(false), 160);
    }, 4200);
    return () => window.clearInterval(id);
  }, [mood]);

  const handlePet = () => {
    setPurring(true);
    window.setTimeout(() => setPurring(false), 1650);
  };

  const isActive = mood === "streaming" || mood === "working";
  const showBubble = purring || Boolean(statusLabel && mood === "working") || mood === "error";
  const bubbleText = purring
    ? "ronron ♪"
    : mood === "error"
      ? "miaou?!"
      : statusLabel || "working…";

  // Eyes: expressive per mood. Purr / blink → happy closed ^_^.
  // Typing → looking down at the composer. Streaming → wide delighted.
  // Working → focused with pixel glasses. Error → startled O_O.
  // Open eyes are big/dark with a 1px white sparkle catchlight.
  const eyesClosed = purring || blinking;
  const isTyping = mood === "typing" && !eyesClosed;
  const isStreaming = mood === "streaming" && !eyesClosed;
  const isWorking = mood === "working" && !eyesClosed;
  const isError = mood === "error" && !eyesClosed;

  return (
    <div
      data-testid="mistral-chonk-cat"
      data-mood={mood}
      className="pointer-events-auto absolute right-[16px] bottom-[calc(100%-3px)] z-30 flex items-end gap-[8px] select-none"
    >
      {/* Contextual pixel speech bubble — floats to the LEFT of the head
          (aligned with head height), never above, so it never clips. */}
      {showBubble && (
        <div
          className="font-mono-code relative mb-[28px] rounded-[3px] px-[7px] py-[3px] text-[10px] leading-[14px] font-medium whitespace-nowrap"
          style={{
            backgroundColor: mood === "error" ? "var(--danger-bg)" : "var(--surface-solid)",
            color: mood === "error" ? "var(--danger)" : "var(--ink)",
            border: `1px solid ${mood === "error" ? "var(--danger)" : "var(--border-strong)"}`,
            boxShadow: "var(--shadow-sheet)",
          }}
        >
          {bubbleText}
          {/* Pixel pointer toward the cat's head */}
          <span
            aria-hidden="true"
            className="absolute top-1/2 right-[-7px] block h-[6px] w-[6px] -translate-y-1/2 rotate-45"
            style={{
              backgroundColor: mood === "error" ? "var(--danger-bg)" : "var(--surface-solid)",
              borderTop: `1px solid ${mood === "error" ? "var(--danger)" : "var(--border-strong)"}`,
              borderRight: `1px solid ${mood === "error" ? "var(--danger)" : "var(--border-strong)"}`,
            }}
          />
        </div>
      )}

      {/* Clickable chonk cat sprite */}
      <button
        type="button"
        onClick={handlePet}
        aria-label={`Le Chat companion (${mood}). Click to pet.`}
        title="Le Chat — click to pet"
        className={`group relative flex items-end focus-visible:outline-2 focus-visible:outline-offset-2 ${
          isActive ? "mistral-cat-bounce" : ""
        }`}
        style={{ background: "none", padding: 0, cursor: "pointer" }}
      >
        {/* Floating pixel sparkles when streaming / purring */}
        {(mood === "streaming" || purring) && (
          <svg
            width="16"
            height="14"
            viewBox="0 0 8 7"
            shapeRendering="crispEdges"
            aria-hidden="true"
            className="mistral-cat-sparkle pointer-events-none absolute -top-[11px] right-[4px]"
          >
            {purring ? (
              <>
                {/* Tiny pixel heart */}
                <rect x="1" y="1" width="2" height="2" fill="#FA500F" />
                <rect x="4" y="1" width="2" height="2" fill="#FA500F" />
                <rect x="1" y="2" width="5" height="2" fill="#FA500F" />
                <rect x="2" y="4" width="3" height="1" fill="#FA500F" />
                <rect x="3" y="5" width="1" height="1" fill="#FA500F" />
              </>
            ) : (
              <>
                {/* Mistral sunset pixel sparkle */}
                <rect x="3" y="0" width="1" height="5" fill="#FFD800" />
                <rect x="1" y="2" width="5" height="1" fill="#FA500F" />
                <rect x="3" y="2" width="1" height="1" fill="#FFF8E0" />
              </>
            )}
          </svg>
        )}

        {/* 36x24 crisp pixel-art chonk loaf cat (rendered 78x52) */}
        <svg
          width="78"
          height="52"
          viewBox="0 0 36 24"
          fill="none"
          shapeRendering="crispEdges"
          xmlns="http://www.w3.org/2000/svg"
          aria-hidden="true"
        >
          {/* ---------- Plump curled tail hugging the left side ---------- */}
          <g
            className={isActive ? "mistral-tail-fast" : "mistral-tail-swish"}
            style={{ transformOrigin: "4px 16px" }}
          >
            {/* Espresso outline: rises beside the loaf, curls along the base */}
            <rect x="3" y="11" width="3" height="1" fill="#2A1E17" />
            <rect x="2" y="12" width="4" height="8" fill="#2A1E17" />
            <rect x="2" y="19" width="8" height="3" fill="#2A1E17" />
            <rect x="4" y="21" width="7" height="1" fill="#2A1E17" />
            {/* Orange fur (plump vertical band + bottom curl) */}
            <rect x="3" y="12" width="2" height="7" fill="#FF8205" />
            <rect x="3" y="20" width="6" height="1" fill="#FF8205" />
            {/* Golden tabby stripes */}
            <rect x="2" y="14" width="4" height="1" fill="#CC3A05" />
            <rect x="2" y="17" width="4" height="1" fill="#CC3A05" />
            <rect x="4" y="20" width="2" height="1" fill="#CC3A05" />
            {/* Cream tail tip at the curl */}
            <rect x="7" y="20" width="2" height="1" fill="#FFF8E0" />
          </g>

          {/* ---------- Triangular ears (pink inner ears) ---------- */}
          <g>
            {/* Left ear: crisp outline, orange, soft pink inner */}
            <rect x="9" y="1" width="3" height="1" fill="#2A1E17" />
            <rect x="8" y="2" width="5" height="4" fill="#2A1E17" />
            <rect x="9" y="2" width="3" height="3" fill="#FF8205" />
            <rect x="9" y="3" width="2" height="2" fill="#FF9EB5" />
            {/* Right ear: crisp outline, orange, soft pink inner */}
            <rect x="24" y="1" width="3" height="1" fill="#2A1E17" />
            <rect x="23" y="2" width="5" height="4" fill="#2A1E17" />
            <rect x="24" y="2" width="3" height="3" fill="#FF8205" />
            <rect x="24" y="3" width="2" height="2" fill="#FF9EB5" />
          </g>

          {/* ---------- Round domed loaf body (single plump loaf) ---------- */}
          <g>
            {/* Espresso outline silhouette (stepped dome corners) */}
            <rect x="9" y="5" width="18" height="1" fill="#2A1E17" />
            <rect x="7" y="6" width="22" height="1" fill="#2A1E17" />
            <rect x="6" y="7" width="24" height="2" fill="#2A1E17" />
            <rect x="5" y="9" width="26" height="11" fill="#2A1E17" />
            <rect x="6" y="20" width="24" height="1" fill="#2A1E17" />
            <rect x="7" y="21" width="22" height="1" fill="#2A1E17" />
            {/* Warm Mistral orange: deep #FA500F dome → #FF8205 body */}
            <rect x="8" y="6" width="20" height="1" fill="#FA500F" />
            <rect x="7" y="7" width="22" height="1" fill="#FA500F" />
            <rect x="7" y="8" width="22" height="1" fill="#FF8205" />
            <rect x="6" y="9" width="24" height="11" fill="#FF8205" />
            {/* Golden tabby back stripes (#CC3A05) on the dome */}
            <rect x="12" y="6" width="1" height="2" fill="#CC3A05" />
            <rect x="17" y="6" width="1" height="2" fill="#CC3A05" />
            <rect x="22" y="6" width="1" height="2" fill="#CC3A05" />
            {/* Warm cream belly (plump, stepped) */}
            <rect x="14" y="17" width="8" height="1" fill="#FFF8E0" />
            <rect x="12" y="18" width="12" height="1" fill="#FFF8E0" />
            <rect x="11" y="19" width="14" height="2" fill="#FFF8E0" />
          </g>

          {/* ---------- Face tucked into the loaf ---------- */}
          <g className={mood === "typing" ? "mistral-head-look" : ""}>
            {/* Warm cream muzzle */}
            <rect x="14" y="12" width="8" height="2" fill="#FFF8E0" />
            <rect x="13" y="14" width="10" height="2" fill="#FFF8E0" />
            <rect x="14" y="16" width="8" height="1" fill="#FFF8E0" />
            {/* Rosy cheeks (#FFAF99) */}
            <rect x="10" y="13" width="2" height="1" fill="#FFAF99" />
            <rect x="11" y="14" width="1" height="1" fill="#FFAF99" />
            <rect x="24" y="13" width="2" height="1" fill="#FFAF99" />
            <rect x="24" y="14" width="1" height="1" fill="#FFAF99" />
            {/* Tiny cute pink nose + little w mouth */}
            <rect x="17" y="12" width="2" height="1" fill="#FF9EB5" />
            <rect x="18" y="13" width="1" height="1" fill="#2A1E17" />
            <rect x="17" y="14" width="1" height="1" fill="#2A1E17" />
            <rect x="19" y="14" width="1" height="1" fill="#2A1E17" />
            {/* Eyes — react to mood (big & dark, 1px white sparkle) */}
            {eyesClosed ? (
              <>
                {/* Happy closed ^_^ eyes */}
                <rect x="12" y="10" width="3" height="1" fill="#2A1E17" />
                <rect x="12" y="9" width="1" height="1" fill="#2A1E17" />
                <rect x="14" y="9" width="1" height="1" fill="#2A1E17" />
                <rect x="21" y="10" width="3" height="1" fill="#2A1E17" />
                <rect x="21" y="9" width="1" height="1" fill="#2A1E17" />
                <rect x="23" y="9" width="1" height="1" fill="#2A1E17" />
              </>
            ) : isError ? (
              <>
                {/* Startled wide O_O eyes */}
                <rect x="12" y="9" width="3" height="3" fill="#FFFFFF" />
                <rect x="13" y="10" width="1" height="1" fill="#2A1E17" />
                <rect x="21" y="9" width="3" height="3" fill="#FFFFFF" />
                <rect x="22" y="10" width="1" height="1" fill="#2A1E17" />
                {/* Raised brows */}
                <rect x="12" y="8" width="3" height="1" fill="#2A1E17" />
                <rect x="21" y="8" width="3" height="1" fill="#2A1E17" />
              </>
            ) : isTyping ? (
              <>
                {/* Looking down toward the composer text */}
                <rect x="12" y="10" width="3" height="2" fill="#2A1E17" />
                <rect x="12" y="10" width="1" height="1" fill="#FFFFFF" />
                <rect x="21" y="10" width="3" height="2" fill="#2A1E17" />
                <rect x="21" y="10" width="1" height="1" fill="#FFFFFF" />
              </>
            ) : isStreaming ? (
              <>
                {/* Wide delighted eyes with white sparkles */}
                <rect x="12" y="8" width="3" height="4" fill="#2A1E17" />
                <rect x="12" y="8" width="1" height="1" fill="#FFFFFF" />
                <rect x="21" y="8" width="3" height="4" fill="#2A1E17" />
                <rect x="21" y="8" width="1" height="1" fill="#FFFFFF" />
              </>
            ) : isWorking ? (
              <>
                {/* Focused narrowed eyes with white sparkles */}
                <rect x="12" y="9" width="3" height="2" fill="#2A1E17" />
                <rect x="12" y="9" width="1" height="1" fill="#FFFFFF" />
                <rect x="21" y="9" width="3" height="2" fill="#2A1E17" />
                <rect x="21" y="9" width="1" height="1" fill="#FFFFFF" />
                {/* Tiny pixel glasses when working on a Studio / Browser */}
                <rect x="11" y="8" width="5" height="1" fill="#2A1E17" />
                <rect x="20" y="8" width="5" height="1" fill="#2A1E17" />
                <rect x="16" y="9" width="4" height="1" fill="#2A1E17" />
                <rect x="11" y="11" width="5" height="1" fill="#2A1E17" />
                <rect x="20" y="11" width="5" height="1" fill="#2A1E17" />
              </>
            ) : (
              <>
                {/* Friendly idle big eyes with 1px white sparkles */}
                <rect x="12" y="9" width="3" height="3" fill="#2A1E17" />
                <rect x="12" y="9" width="1" height="1" fill="#FFFFFF" />
                <rect x="21" y="9" width="3" height="3" fill="#2A1E17" />
                <rect x="21" y="9" width="1" height="1" fill="#FFFFFF" />
              </>
            )}
          </g>

          {/* ---------- Two tiny chubby cream paws on the composer rim ---------- */}
          <g className={isActive ? "mistral-paw-left" : ""}>
            <rect x="12" y="20" width="6" height="4" fill="#2A1E17" />
            <rect x="13" y="21" width="4" height="2" fill="#FFF8E0" />
            <rect x="14" y="22" width="1" height="1" fill="#FF9EB5" />
            <rect x="15" y="22" width="1" height="1" fill="#FF9EB5" />
          </g>
          <g className={isActive ? "mistral-paw-right" : ""}>
            <rect x="19" y="20" width="6" height="4" fill="#2A1E17" />
            <rect x="20" y="21" width="4" height="2" fill="#FFF8E0" />
            <rect x="21" y="22" width="1" height="1" fill="#FF9EB5" />
            <rect x="22" y="22" width="1" height="1" fill="#FF9EB5" />
          </g>
        </svg>
      </button>
    </div>
  );
};

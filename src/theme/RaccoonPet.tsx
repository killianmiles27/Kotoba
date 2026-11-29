import React, { useEffect, useState } from "react";
import type { ChonkCatMood } from "./MistralChonkCat";

interface RaccoonPetProps {
  mood: ChonkCatMood;
  statusLabel?: string;
}

/**
 * Animated Pixel Raccoon companion for the Pinewood Bandit theme.
 * Perches snugly on the composer rim without shifting layout and reacts
 * in real time to typing, streaming, agent work, errors, and petting.
 *
 * Original non-branded palette: silver-slate fur (#8C98A4 / #636F7B),
 * charcoal bandit mask (#1F262E), crisp birch muzzle & ear tips (#F4F7F5),
 * warm copper-amber lantern sparkle (#E8A054), forest-emerald glasses
 * when working (#4CC9A0), and a plump ringed tail hugging the left side.
 */
export const RaccoonPet: React.FC<RaccoonPetProps> = ({
  mood,
  statusLabel,
}) => {
  const [blinking, setBlinking] = useState(false);
  const [happy, setHappy] = useState(false);

  useEffect(() => {
    if (mood === "error") return;
    const id = window.setInterval(() => {
      setBlinking(true);
      window.setTimeout(() => setBlinking(false), 160);
    }, 4400);
    return () => window.clearInterval(id);
  }, [mood]);

  const handlePet = () => {
    setHappy(true);
    window.setTimeout(() => setHappy(false), 1700);
  };

  const isActive = mood === "streaming" || mood === "working";
  const showBubble =
    happy || Boolean(statusLabel && mood === "working") || mood === "error";
  const bubbleText = happy
    ? "*chitter* ♪"
    : mood === "error"
      ? "uh-oh?!"
      : statusLabel || "foraging…";

  const eyesClosed = happy || blinking;
  const isTyping = mood === "typing" && !eyesClosed;
  const isStreaming = mood === "streaming" && !eyesClosed;
  const isWorking = mood === "working" && !eyesClosed;
  const isError = mood === "error" && !eyesClosed;

  return (
    <div
      data-testid="raccoon-pet"
      data-mood={mood}
      className="pointer-events-auto absolute right-[16px] bottom-[calc(100%-3px)] z-30 flex items-end gap-[8px] select-none"
    >
      {showBubble && (
        <div
          className="font-mono-code relative mb-[28px] rounded-[4px] px-[8px] py-[3px] text-[10px] leading-[14px] font-medium whitespace-nowrap"
          style={{
            backgroundColor:
              mood === "error" ? "var(--danger-bg)" : "var(--surface-solid)",
            color: mood === "error" ? "var(--danger)" : "var(--ink)",
            border: `1px solid ${
              mood === "error" ? "var(--danger)" : "var(--border-strong)"
            }`,
            boxShadow: "var(--shadow-sheet)",
          }}
        >
          {bubbleText}
          <span
            aria-hidden="true"
            className="absolute top-1/2 right-[-5px] block h-[6px] w-[6px] -translate-y-1/2 rotate-45"
            style={{
              backgroundColor:
                mood === "error" ? "var(--danger-bg)" : "var(--surface-solid)",
              borderTop: `1px solid ${
                mood === "error" ? "var(--danger)" : "var(--border-strong)"
              }`,
              borderRight: `1px solid ${
                mood === "error" ? "var(--danger)" : "var(--border-strong)"
              }`,
            }}
          />
        </div>
      )}

      <button
        type="button"
        onClick={handlePet}
        aria-label={`Bandit the Raccoon companion (${mood}). Click to pet.`}
        title="Bandit — click to pet"
        className={`group relative flex items-end focus-visible:outline-2 focus-visible:outline-offset-2 ${
          isActive ? "mistral-cat-bounce" : ""
        }`}
        style={{ background: "none", padding: 0, cursor: "pointer" }}
      >
        {/* Floating lantern-amber sparkles when streaming or petted */}
        {(mood === "streaming" || happy) && (
          <svg
            width="16"
            height="14"
            viewBox="0 0 8 7"
            shapeRendering="crispEdges"
            aria-hidden="true"
            className="mistral-cat-sparkle pointer-events-none absolute -top-[11px] right-[4px]"
          >
            {happy ? (
              <>
                {/* Pixel heart in warm copper-amber */}
                <rect x="1" y="1" width="2" height="1" fill="#E8A054" />
                <rect x="5" y="1" width="2" height="1" fill="#E8A054" />
                <rect x="0" y="2" width="8" height="2" fill="#E8A054" />
                <rect x="1" y="4" width="6" height="1" fill="#D47D3A" />
                <rect x="2" y="5" width="4" height="1" fill="#D47D3A" />
                <rect x="3" y="6" width="2" height="1" fill="#B86228" />
              </>
            ) : (
              <>
                {/* Forest-mint & lantern-gold pixel sparkle */}
                <rect x="3" y="0" width="2" height="1" fill="#4CC9A0" />
                <rect x="2" y="1" width="4" height="1" fill="#E8A054" />
                <rect x="1" y="2" width="6" height="1" fill="#F6D08A" />
                <rect x="2" y="3" width="4" height="1" fill="#E8A054" />
                <rect x="3" y="4" width="2" height="1" fill="#4CC9A0" />
              </>
            )}
          </svg>
        )}

        {/* 36x24 pixel art raccoon loaf rendered crisply at 78x52 */}
        <svg
          width="78"
          height="52"
          viewBox="0 0 36 24"
          shapeRendering="crispEdges"
          aria-hidden="true"
          className="transition-transform duration-150 group-hover:-translate-y-[1px]"
        >
          {/* Plump ringed raccoon tail curled on the left */}
          <g className={isActive ? "mistral-cat-tail" : ""}>
            <rect x="2" y="14" width="6" height="7" fill="#1F262E" />
            <rect x="3" y="13" width="5" height="2" fill="#8C98A4" />
            <rect x="3" y="15" width="4" height="2" fill="#2A323C" />
            <rect x="3" y="17" width="5" height="2" fill="#A7B3BE" />
            <rect x="4" y="19" width="4" height="2" fill="#2A323C" />
            <rect x="2" y="16" width="1" height="4" fill="#1F262E" />
          </g>

          {/* Outer dark outline of domed raccoon body */}
          <rect x="8" y="8" width="21" height="14" fill="#1F262E" />
          <rect x="7" y="10" width="23" height="11" fill="#1F262E" />
          <rect x="10" y="6" width="17" height="3" fill="#1F262E" />

          {/* Rounded ears with white tips */}
          <rect x="10" y="3" width="5" height="4" fill="#1F262E" />
          <rect x="22" y="3" width="5" height="4" fill="#1F262E" />
          <rect x="11" y="4" width="3" height="2" fill="#F4F7F5" />
          <rect x="23" y="4" width="3" height="2" fill="#F4F7F5" />
          <rect x="12" y="5" width="2" height="2" fill="#636F7B" />
          <rect x="23" y="5" width="2" height="2" fill="#636F7B" />

          {/* Main silver-slate body fill */}
          <rect x="9" y="9" width="19" height="12" fill="#8C98A4" />
          <rect x="8" y="11" width="21" height="9" fill="#8C98A4" />
          <rect x="11" y="7" width="15" height="3" fill="#8C98A4" />

          {/* Soft darker slate back shading & forehead stripe */}
          <rect x="9" y="10" width="4" height="8" fill="#636F7B" />
          <rect x="17" y="7" width="3" height="3" fill="#46515C" />
          <rect x="10" y="17" width="17" height="3" fill="#73808C" />

          {/* White cheek fluff & light muzzle */}
          <rect x="12" y="14" width="13" height="5" fill="#EDF2F0" />
          <rect x="14" y="13" width="9" height="6" fill="#F4F7F5" />
          <rect x="17" y="10" width="3" height="4" fill="#EDF2F0" />

          {/* Iconic dark bandit eye mask */}
          <rect x="11" y="10" width="6" height="4" fill="#1F262E" />
          <rect x="20" y="10" width="6" height="4" fill="#1F262E" />
          <rect x="12" y="14" width="4" height="1" fill="#2D3640" />
          <rect x="21" y="14" width="4" height="1" fill="#2D3640" />

          {/* Eyes per mood */}
          {eyesClosed ? (
            <>
              {/* Happy curved ^_^ eyes */}
              <rect x="13" y="12" width="3" height="1" fill="#F4F7F5" />
              <rect x="21" y="12" width="3" height="1" fill="#F4F7F5" />
              <rect x="14" y="11" width="1" height="1" fill="#F4F7F5" />
              <rect x="22" y="11" width="1" height="1" fill="#F4F7F5" />
            </>
          ) : isError ? (
            <>
              {/* Startled wide O_O eyes */}
              <rect x="13" y="11" width="3" height="3" fill="#FFFFFF" />
              <rect x="21" y="11" width="3" height="3" fill="#FFFFFF" />
              <rect x="14" y="12" width="1" height="1" fill="#1F262E" />
              <rect x="22" y="12" width="1" height="1" fill="#1F262E" />
            </>
          ) : isWorking ? (
            <>
              {/* Focused eyes with forest-mint pixel glasses */}
              <rect x="12" y="10" width="5" height="4" fill="#4CC9A0" />
              <rect x="20" y="10" width="5" height="4" fill="#4CC9A0" />
              <rect x="17" y="11" width="3" height="1" fill="#4CC9A0" />
              <rect x="13" y="11" width="3" height="2" fill="#14231F" />
              <rect x="21" y="11" width="3" height="2" fill="#14231F" />
              <rect x="13" y="11" width="1" height="1" fill="#FFFFFF" />
              <rect x="21" y="11" width="1" height="1" fill="#FFFFFF" />
            </>
          ) : isTyping ? (
            <>
              {/* Looking down attentively at the composer */}
              <rect x="13" y="12" width="2" height="2" fill="#0B0E11" />
              <rect x="22" y="12" width="2" height="2" fill="#0B0E11" />
              <rect x="13" y="12" width="1" height="1" fill="#FFFFFF" />
              <rect x="22" y="12" width="1" height="1" fill="#FFFFFF" />
            </>
          ) : (
            <>
              {/* Bright curious eyes with sparkle catchlights */}
              <rect x="13" y="11" width="2" height="2" fill="#0B0E11" />
              <rect x="22" y="11" width="2" height="2" fill="#0B0E11" />
              <rect x="13" y="11" width="1" height="1" fill="#FFFFFF" />
              <rect x="22" y="11" width="1" height="1" fill="#FFFFFF" />
              {isStreaming && (
                <>
                  <rect x="14" y="12" width="1" height="1" fill="#E8A054" />
                  <rect x="23" y="12" width="1" height="1" fill="#E8A054" />
                </>
              )}
            </>
          )}

          {/* Tiny dark button nose & warm blush */}
          <rect x="17" y="15" width="3" height="2" fill="#1F262E" />
          <rect x="18" y="15" width="1" height="1" fill="#46515C" />
          {happy && (
            <>
              <rect x="11" y="15" width="2" height="1" fill="#E898A4" />
              <rect x="24" y="15" width="2" height="1" fill="#E898A4" />
            </>
          )}

          {/* Two cute charcoal raccoon paws perched on the composer rim */}
          <rect x="12" y="20" width="4" height="3" fill="#1F262E" />
          <rect x="21" y="20" width="4" height="3" fill="#1F262E" />
          <rect x="13" y="21" width="2" height="1" fill="#636F7B" />
          <rect x="22" y="21" width="2" height="1" fill="#636F7B" />
        </svg>
      </button>
    </div>
  );
};

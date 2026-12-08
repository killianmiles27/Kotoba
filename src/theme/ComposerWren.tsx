import { memo, useEffect, useRef, useState } from "react";

interface ComposerWrenProps {
  typing: boolean;
  streaming: boolean;
  working: boolean;
  hasError: boolean;
}

export const ComposerWren = memo(function ComposerWren({
  typing,
  streaming,
  working,
  hasError,
}: ComposerWrenProps) {
  const [petted, setPetted] = useState(false);
  const petTimeout = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(petTimeout.current), []);

  const pet = () => {
    window.clearTimeout(petTimeout.current);
    setPetted(true);
    petTimeout.current = window.setTimeout(() => setPetted(false), 1100);
  };

  const mood = hasError ? "startled" : working ? "working" : streaming ? "replying" : typing ? "typing" : "idle";

  return (
    <div
      className="kt-composer-wren absolute end-[14px] bottom-full select-none"
      data-testid="composer-wren"
      data-mood={mood}
    >
      <button
        type="button"
        aria-label="Pet the wren"
        title="Pet the wren"
        data-petted={petted}
        onClick={pet}
        className="relative block h-[34px] w-[51px] rounded-[5px]"
      >
        <svg viewBox="0 0 54 36" className="h-full w-full overflow-visible" aria-hidden="true">
          <path
            d="M25 29.5 24 35h-4m11-5-1 5h4"
            fill="none"
            stroke="var(--ink)"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <g transform="translate(0 -2)" stroke="#382a26" strokeWidth="1.6" strokeLinejoin="round">
            <g className="kt-wren-tail">
              <path d="M36 21c4-5 8-11 13-15 2-1 3 0 2 2l-4 14c-1 3-4 5-9 5z" fill="#98623f" />
              <path d="m43 15 5 2m-8 2 6 2" fill="none" stroke="#5d392c" />
            </g>
            <path d="M11 20c4-9 11-11 17-8 4 2 8 4 13 6 4 3 3 8-1 11-6 5-17 5-24 2-5-2-7-6-5-11Z" fill="#b8794b" />
            <path d="M12 23c4-3 9-3 13-1s6 7 11 8c-6 2-14 3-20 0-3-1-5-4-4-7Z" fill="#eacc9c" stroke="none" />
            <g className="kt-wren-wing">
              <path d="M23 18c5-3 13-2 17 2-1 6-7 9-13 6-4-1-6-5-4-8Z" fill="#966041" />
              <path d="M27 21c2 1 4 2 7 2m-4-4 6 2" fill="none" stroke="#e4b17f" strokeWidth="1.2" strokeLinecap="round" />
            </g>
            <g className="kt-wren-head">
              <path d="m12 13-9 3 9 2" fill="#ca984e" />
              <path d="M12 11c3-4 10-5 14-1 4 4 3 8 0 11-3 2-9 3-13 1-4-2-4-7-1-11Z" fill="#b8794b" />
              <path d="M13 14c3-2 6-3 10-2" fill="none" stroke="#f0d4aa" strokeWidth="2" strokeLinecap="round" />
              {petted ? (
                <path d="M14.5 17.5q2.3-2 4.6-.2" fill="none" stroke="#382a26" strokeWidth="1.5" strokeLinecap="round" />
              ) : (
                <circle cx="16.8" cy="17" r={hasError ? 2 : 1.65} fill="#30241e" stroke="none" />
              )}
            </g>
          </g>
          {petted && (
            <path
              d="M7 9 3.8 5.8C1.5 3.3 5.1 1 7 3.4c1.9-2.4 5.5-.1 3.2 2.4Z"
              fill="var(--danger)"
              className="kt-wren-heart"
            />
          )}
        </svg>
      </button>
    </div>
  );
});

import React from "react";

/** Semantic status colors shared by the work-harness panels. */
export type Tone = "success" | "warning" | "danger";

export interface ToneStyleOptions {
  /** Color mixed into the 14% tone wash. Defaults to `transparent`. */
  background?: string;
  /** Use the `border` shorthand instead of `borderColor` when a pill has no base border. */
  border?: "color" | "shorthand";
}

const TONE_COLORS: Record<Tone, string> = {
  success: "var(--success)",
  warning: "var(--warning)",
  danger: "var(--danger)",
};

export function toneColor(tone: Tone): string {
  return TONE_COLORS[tone];
}

export function toneStyles(tone: Tone, options: ToneStyleOptions = {}): React.CSSProperties {
  const color = toneColor(tone);
  const style: React.CSSProperties = {
    color,
    backgroundColor: `color-mix(in srgb, ${color} 14%, ${options.background ?? "transparent"})`,
  };
  if (options.border === "shorthand") {
    style.border = `1px solid ${color}`;
  } else {
    style.borderColor = color;
  }
  return style;
}

interface HarnessDataProps {
  "data-testid"?: string;
  "data-status"?: string;
}

export interface StatusPillProps extends React.HTMLAttributes<HTMLSpanElement>, HarnessDataProps {
  /** Emitted as `data-status`; retained for the diff viewer's gate pills. */
  status?: string;
  tone?: Tone;
  toneBackground?: string;
  toneBorder?: "color" | "shorthand";
  children?: React.ReactNode;
}

/** Small status chip. Tone styles are applied over any caller-supplied base style. */
export const StatusPill: React.FC<StatusPillProps> = ({
  status,
  tone,
  toneBackground,
  toneBorder = "color",
  style,
  children,
  ...rest
}) => (
  <span
    {...rest}
    data-status={status}
    style={{
      ...style,
      ...(tone ? toneStyles(tone, { background: toneBackground, border: toneBorder }) : {}),
    }}
  >
    {children}
  </span>
);

type SectionHeaderTag = "h2" | "h3" | "h4" | "div" | "span";

export interface SectionHeaderProps extends React.HTMLAttributes<HTMLElement>, HarnessDataProps {
  as?: SectionHeaderTag;
  icon?: React.ReactNode;
  children?: React.ReactNode;
}

/**
 * Heading/overline shell that preserves the caller's exact element, classes and
 * styles while centralizing the icon-plus-title shape used across panels.
 */
export const SectionHeader: React.FC<SectionHeaderProps> = ({
  as = "h3",
  icon,
  children,
  ...rest
}) => {
  const Element: React.ElementType = as;
  return <Element {...rest}>{icon}{children}</Element>;
};

export interface TruncateHashOptions {
  head?: number;
  tail?: number;
  fallback?: string;
  /** Longest hash rendered verbatim. Defaults to `head + tail + 1`. */
  maxExactLength?: number;
}

export function truncateHash(hash: string | null | undefined, options: TruncateHashOptions = {}): string {
  const head = options.head ?? 8;
  const tail = options.tail ?? 6;
  const fallback = options.fallback ?? "—";
  const exactLimit = options.maxExactLength ?? head + tail + 1;
  if (!hash) return fallback;
  if (hash.length <= exactLimit) return hash;
  const suffix = tail > 0 ? hash.slice(-tail) : "";
  return `${hash.slice(0, head)}…${suffix}`;
}

type HashChipTag = "code" | "span" | "div";

export interface HashChipProps extends React.HTMLAttributes<HTMLElement>, HarnessDataProps {
  as?: HashChipTag;
  hash: string | null | undefined;
  /** Overrides the derived hash text. */
  display?: React.ReactNode;
  label?: React.ReactNode;
  icon?: React.ReactNode;
  /** Pass `false` to render the complete hash. */
  truncate?: TruncateHashOptions | false;
  children?: React.ReactNode;
}

/** Hash text chip with the panel's existing element and styling supplied by the caller. */
export const HashChip: React.FC<HashChipProps> = ({
  as = "code",
  hash,
  display,
  label,
  icon,
  truncate,
  children,
  ...rest
}) => {
  const Element: React.ElementType = as;
  const value = display ?? (truncate === false ? hash ?? "" : truncateHash(hash, truncate));
  return <Element {...rest}>{icon}{label}{value}{children}</Element>;
};

/** Canonical short UTC rendering for audit timestamps. */
export function formatShortIso(value: string | null | undefined): string {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toISOString().replace("T", " ").replace(/\.\d{3}Z$/, " UTC");
}

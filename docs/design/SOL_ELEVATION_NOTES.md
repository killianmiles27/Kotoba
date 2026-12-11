> **Historical design document.** Retained for design history; the current visual system is described in [`DESIGN.md`](../../DESIGN.md) at the repository root.

# Kotoba visual elevation

The dark and light Home captures show the same shallow hierarchy from greeting to composer to cards. In split Docs, the dark page and its surround nearly merge. Borrow the Saturn reference’s interrupted orbit and short parallel traces. Concentrate them at the mark and preview edges, and use opaque tonal steps where one working surface meets another.

Six changes below extend `SOL_THEMING_SPEC.md`. Apply the CSS deltas in `src/index.css`. Use static linework, square instrument details and the existing control radii. Exclude `rounded-full`, `backdrop-blur`, glass, glowing orbs, sparkles and rainbow gradients.

## 1. Give the greeting mark an interrupted orbit

In `src/app/HomeView.tsx`, wrap only the greeting’s `KotobaLogo` in the following span. The two open strokes continue the mark’s diagonal on opposite sides. Use the same wrapper in compact Home and keep the existing greeting type, gap and margins.

```tsx
<span className="kt-home-mark" aria-hidden="true">
  <svg viewBox="0 0 44 34" fill="none" aria-hidden="true" focusable="false">
    <path d="M3 21C-2 17 3 9 13 6M41 13C46 17 41 25 31 28"
          stroke="var(--texture-dot)" strokeWidth="1" />
  </svg>
  <KotobaLogo size={compact ? 24 : 28} />
</span>
```

```css
.kt-home-mark { position: relative; display: grid; place-items: center; flex: none; width: 44px; height: 34px; }
.kt-home-mark > svg:first-child { position: absolute; inset: 0; width: 44px; height: 34px; pointer-events: none; }
```

## 2. Give the composer controls their own plane

In `HomeView.tsx`, move the outer `composerBlock` bottom-padding utilities to the existing 40px tool lane via the classes below. Add `kt-composer-tools` to the lane and add `kt-composer-tools--thread` when `showThread` is true. Keep the existing flex classes and 10px inline padding. A 1px inset seam defines the tool lane without reducing the writing area or moving the controls. The card keeps its border, focus outline and visible overflow for menus.

```css
:root { --composer-tools: #1b1f2d; --doc-stage: #11131d; }
[data-color-mode="light"] { --composer-tools: #edf0f7; --doc-stage: #ecf0f7; }
.kt-composer-tools {
  position: relative;
  box-sizing: content-box;
  padding-block-end: 12px;
  border-radius: 0 0 7px 7px;
  background-color: var(--composer-tools);
}
.kt-composer-tools--thread { padding-block-end: 6px; }
.kt-composer-tools::before {
  content: "";
  position: absolute;
  inset-block-start: 0;
  inset-inline: 10px;
  border-block-start: 1px solid var(--border);
  pointer-events: none;
}
```

## 3. Put the preview traces at two corners

In `src/features/home/ArtifactPreviewCard.tsx`, add `kt-preview-frame` to the 96px `aria-hidden` frame. Remove the trace layer, its opaque masking strip and both dots. Replace the `.kt-preview-traces` rule and its forced-colors override in `src/index.css` with these two marks. Their edges fit within the existing 10px frame, leaving the paper and its five type motifs clear.

```css
.kt-preview-frame::before, .kt-preview-frame::after {
  content: "";
  position: absolute;
  pointer-events: none;
  border: 0 solid var(--texture-dot);
}
.kt-preview-frame::before {
  inset-block-start: 2px; inset-inline-start: 10px;
  width: 24px; height: 5px; border-block-width: 1px;
}
.kt-preview-frame::after {
  inset-block-end: 2px; inset-inline-end: 4px;
  width: 12px; height: 5px; border-block-end-width: 1px; border-inline-end-width: 1px;
}
```

## 4. Give each artifact title the width it needs

In `ArtifactPreviewCard.tsx`, replace the footer’s `flex items-center gap-[6px]` with `grid grid-cols-[14px_minmax(0,1fr)] grid-rows-[18px_14px] content-center items-center gap-x-[6px]`. Keep its 41px height, width, 10px inline padding, shrink behavior and top divider. Add `col-start-1 row-start-1` to the glyph wrapper. On the title replace `flex-1` with `col-start-2 row-start-1`, retaining its ellipsis. On the timestamp replace `ml-[2px] shrink-0 leading-[16px]` with `col-start-2 row-start-2 min-w-0 truncate leading-[14px]`. Keep the existing full accessible name, tooltip and type color. Both Home and the Artifacts view pick up the change.

## 5. Make the split grip readable at rest

In `src/app/SplitPane.tsx`, add `kt-split-divider` and `data-dragging={dragging}` to the separator. Replace the visual span with the two hidden-from-AT spans below. The 18px grip interrupts the existing rule along the same axis. Keep the 8px drag target, current focus outline, ARIA range and input handlers.

```tsx
<span className="kt-split-rule" aria-hidden="true" />
<span className="kt-split-grip" aria-hidden="true"><i /><i /><i /></span>
```

```css
.kt-split-divider { color: var(--border-strong); }
.kt-split-divider:is(:hover, :focus-visible, [data-dragging="true"]) { color: var(--accent); }
.kt-split-rule, .kt-split-grip { position: absolute; pointer-events: none; }
.kt-split-rule { inset-block: 0; inset-inline-start: 3px; width: 1px; background-color: currentColor; }
.kt-split-grip {
  inset-inline-start: 1px; width: 5px; height: 18px;
  display: grid; align-content: center; gap: 3px; background-color: var(--bg);
}
.kt-split-grip > i { display: block; height: 1px; background-color: currentColor; }
```

## 6. Set the Docs page against a distinct stage

In `src/features/studios/docs/DocsStudio.tsx`, change the inline `backgroundColor` on the page’s `overflow-y-auto` scroll owner from `var(--bg-elevated)` to `var(--doc-stage)`. Use `var(--border)` for the existing square 1px page frame around the `var(--surface)` page. The darker surround in Dark and cooler surround in Light give the paper edge depth through a solid tonal step. Keep the header, page padding, editor text, document markup and export path as they are.

## Contrast and verification

Add these forced-color rules to `src/index.css` alongside the existing global focus rules. Keep the default color adjustment on the composer, page and controls.

```css
@media (forced-colors: active) {
  .kt-home-mark > svg:first-child, .kt-preview-frame::before, .kt-preview-frame::after,
  .kt-composer-tools::before, .kt-split-grip { display: none; }
  .kt-split-rule { forced-color-adjust: none; background-color: CanvasText; }
}
```

| Text/fill check, minimum across listed pairs | Dark | Light |
| --- | ---: | ---: |
| `ink`, `ink-secondary`, `muted` on `composer-tools` | 7.35 | 5.81 |
| `ink`, `ink-secondary`, `muted`, `accent` on `doc-stage` | 8.30 | 5.80 |
| `ink` and `muted` on artifact footer `surface`, `surface-hover`, `surface-2` | 6.41 | 5.39 |

Ratios use the repository tokens and linear sRGB. Existing filled action states retain their paired ink and fill. The grip and split rule contrast against `bg` at 4.78:1 Dark and 3.76:1 Light at rest, with accent raising both ratios in active states. Keep all app-owned text at 4.5:1 or higher and at full opacity. Use the existing focus treatment.

Recapture Home and split Docs in both modes at 1280×860 and 960×640. Verify the orbit stays clear of the K, the popovers open above the composer seam, long titles get the full title row, and the grip remains visible through keyboard focus and dragging. At 125% and 150% scaling check for broken 1px marks. Verify computed text/fill pairs for default, hover, press, selected, disabled and error states, and check system focus and the separator in forced colors.

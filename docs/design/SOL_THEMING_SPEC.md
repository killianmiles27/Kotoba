> **Historical design document.** Retained for design history; the current visual system is described in [`DESIGN.md`](../../DESIGN.md) at the repository root.

# Kotoba UI theming specification

## Art direction

The Saturn reference uses a near-black field, close horizontal traces that describe the globe, and glacial points where its tilted ring meets the silhouette. Give Kotoba the same hierarchy through continuous fields, exact horizontal alignment, and a small number of bright state cues. Dark uses obsidian and steel-periwinkle. Light translates that direction into cool instrument paper, blue-gray rules and deep indigo ink. Both modes share all geometry.

The 1280 × 860 Sumi-Indigo screenshot has a coherent order from rail to greeting, composer, and artifacts. Keep the order and exchange the gold cast, vignette, bevel, and prominent rounding for flat fields, cooler ink and shorter radii. Reserve the strongest color for send, focus and selection. A glacial inset on the mark recalls the sparse prismatic points. Keep the field calm during long sessions. Use opaque planes and tight control rows. Exclude action pills, glowing orbs, gradient borders, blur, glass, icon badges, sparkles, and developer-status LEDs.

## Color tokens

Set the dark values on `:root` and the light overrides on `[data-color-mode="light"]`. Set matching `color-scheme`. Keep the persisted `colorMode` setting and the root attribute set by `App.tsx`. Bind Tailwind v4 utilities and CSS to the same semantics. Move interactive colors out of inline React styles when they would override hover, press or selection.

| Token | Dark | Light |
| --- | --- | --- |
| `--bg` | `#0D0D14` | `#F5F6FA` |
| `--bg-rail` | `#10111A` | `#EEF0F6` |
| `--bg-elevated` | `#171925` | `#FFFFFF` |
| `--surface` | `#171A26` | `#FFFFFF` |
| `--surface-2` | `#1D2232` | `#E8EBF3` |
| `--surface-hover` | `#242A3B` | `#E3E8F2` |
| `--accent-soft` | `#222940` | `#DEE6F8` |
| `--preview-paper` | `#141827` | `#FBFCFF` |
| `--preview-doc` | `#202536` | `#E6EBF7` |
| `--preview-slides` | `#232439` | `#EDE9F5` |
| `--preview-sheet` | `#1A2931` | `#E2EEF0` |
| `--preview-design` | `#251F32` | `#EFE8F3` |
| `--preview-whiteboard` | `#192637` | `#E3EEF7` |
| `--border` | `#30364A` | `#CDD3E1` |
| `--border-strong` | `#747E99` | `#757E94` |
| `--ink` | `#EEF1FA` | `#161D2D` |
| `--ink-secondary` | `#BFC8DE` | `#3E4B65` |
| `--muted` | `#A2AEC7` | `#505D76` |
| `--accent` | `#B3C6FF` | `#354D88` |
| `--accent-hover` | `#D0DDFF` | `#243C75` |
| `--accent-btn` | `#B8CAFF` | `#374D85` |
| `--accent-btn-hover` | `#CCDAFF` | `#283F77` |
| `--accent-btn-active` | `#A6BAF6` | `#223662` |
| `--accent-btn-ink` | `#11192B` | `#FFFFFF` |
| `--focus-ring` | `#9DCFF2` | `#315EA4` |
| `--studio-doc` | `#B5C5EE` | `#384E7D` |
| `--studio-slides` | `#C9BDE8` | `#554673` |
| `--studio-sheet` | `#A6C7C6` | `#345C60` |
| `--studio-design` | `#CFBCD6` | `#62466A` |
| `--studio-whiteboard` | `#AACCE6` | `#30577A` |
| `--danger` | `#F4A7AD` | `#8F2C3D` |
| `--danger-bg` | `#30202A` | `#F8E2E6` |
| `--success` | `#ACCFBC` | `#315846` |
| `--warning` | `#E9C394` | `#6D4B24` |
| `--code-bg` | `#141827` | `#F0F3FA` |
| `--caption-close` | `#A72C3D` | `#A72C3D` |
| `--caption-close-active` | `#922637` | `#922637` |
| `--caption-close-ink` | `#FFFFFF` | `#FFFFFF` |
| `--texture-line` | `#1B2135` | `#DFE5F2` |
| `--texture-dot` | `#3E5179` | `#B6C5E3` |
| `--brand-glint` | `#B0E0F4` | `#315B82` |
| `--canvas-grid` | `#30384D` | `#D4DAE8` |

- `bg` is the main field, `bg-rail` the sidebar, `bg-elevated` editing stages, `surface` composers and dialogs, and `surface-2` inset regions and pressed neutral controls. `surface-hover` is the opaque hover state. `accent-soft` backs selection and highlights.
- Use `border` for decorative divisions and `border-strong` where a field outline or grid boundary conveys information. Mark selected controls with a line, check or explicit label plus the selected fill.
- Use `ink` for content, `ink-secondary` for navigation and quiet actions, and `muted` for metadata, disabled text and placeholders. Keep text at full opacity. Accent is for links, the mark and essential cues. Pair studio accent with a name or meaningful glyph. Pair status colors with explicit text. App-authored charts use contrast-rated marks and labels, with canvas-grid reserved for incidental guides.
- Use only the matching CTA or caption ink on dedicated fills. For focus use a 2px outline with 2px offset, or a 2px inset outline where clipping requires it. Place a neutral surface between focus and a same-hue fill. In forced colors use system Highlight and ButtonText and allow native controls to follow system colors.

### Contrast verification

Here are the minimum contrast ratios across 15 approved general fills per mode: bg, bg-rail, bg-elevated, surface, surface-2, surface-hover, accent-soft, preview-paper, the five preview frames, code-bg and danger-bg. The lowest values occur on surface-hover in dark and accent-soft in light. All app text, including placeholders, metadata and disabled labels, uses a 4.5:1 minimum. Focus and necessary boundaries use a 3:1 minimum. Ratios use linear sRGB relative luminance, tested before rounding. [WCAG minimum text contrast](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) · [WCAG non-text contrast](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html)

| Foreground | Dark minimum | Light minimum |
| --- | ---: | ---: |
| `--ink` | 12.66 | 13.45 |
| `--ink-secondary` | 8.53 | 6.99 |
| `--muted` | 6.41 | 5.30 |
| `--accent` | 8.47 | 6.53 |
| `--accent-hover` | 10.53 | 8.48 |
| `--studio-doc` | 8.29 | 6.57 |
| `--studio-slides` | 8.12 | 6.69 |
| `--studio-sheet` | 7.90 | 5.90 |
| `--studio-design` | 8.04 | 6.45 |
| `--studio-whiteboard` | 8.50 | 6.06 |
| `--danger` | 7.47 | 6.46 |
| `--success` | 8.44 | 6.42 |
| `--warning` | 8.64 | 6.26 |
| `--border-strong` | 3.53 | 3.25 |
| `--focus-ring` | 8.60 | 5.14 |

| Dedicated fill matched with its ink | Dark | Light |
| --- | ---: | ---: |
| CTA default | 10.80 | 8.19 |
| CTA hover | 12.56 | 10.16 |
| CTA pressed | 9.16 | 11.85 |
| Caption close hover | 6.84 | 6.84 |
| Caption close pressed | 8.22 | 8.22 |

Use decorative preview traces and glints without text overlaid. Any visible preview text sits on solid preview-paper in an approved foreground. Preserve existing authored document, slide, design, whiteboard and external page colors. New built-in examples and blank artifact templates use approved pairs, baked into the template so exported content and saved intent remain stable during a theme switch.

## Geometry and materials

Dimensions throughout are CSS pixels. Use integer layout offsets, 1px rules, and a spacing scale of 2, 4, 6, 8, 12, 16, 20, 24, 32, 40, 48 and 64. Rectangular chrome and dividers have 0px radius. Ordinary controls use 4px, menus and compact panels 6px, cards and composer 8px, and dialogs 12px. One rule per shared edge. Use 16px icons at 1.75px stroke for actions, 14px for dense metadata, and 18px in studio headers. Icon-only actions have a name and tooltip, with hit areas at least 28px square.

Persistent surfaces are shadowless. Floating surfaces use `0 12px 28px -12px rgb(0 0 0 / 0.60)` dark and `0 12px 28px -12px rgb(26 34 54 / 0.25)` light. Modal scrim is `#090A10A6` dark and `#18223859` light. Use local popovers at z40, modal scrim at z60, and dialog at z61, with nested popovers above their parent. Preserve native browser webview obscuring while a modal is open.

On the 10px frame around each artifact preview, draw 1px horizontal traces at 5px pitch using texture-line, with a centered 24px break. Add two 1px dots at the upper right using texture-dot, 4px apart. Clip this static decoration to the perimeter outside the paper. Design and whiteboard may use 1px guide dots at 16px pitch on the stage. Remove decorative patterns in forced colors or if fractional DPI introduces moiré. Solid fill is the fallback.

## Typography

| Role | Face | Size / line | Weight | Tracking |
| --- | --- | --- | ---: | --- |
| Greeting | Editorial | 34 / 42px | 500 | −0.025em |
| Compact greeting | Editorial | 26 / 34px | 500 | −0.020em |
| Workspace heading | Editorial | 30 / 38px | 500 | −0.020em |
| Dialog heading | Editorial | 24 / 30px | 500 | −0.015em |
| Wordmark | UI | 14 / 20px | 600 | −0.015em |
| Studio and panel title | UI | 14 / 20px | 600 | 0 |
| Reading text and composer | UI | 15 / 24px | 400 | 0 |
| Controls and navigation | UI | 13 / 18px | 500 | 0 |
| Secondary labels | UI | 12 / 16px | 500 | 0 |
| Metadata | UI | 11 / 16px | 500 | +0.01em |
| Code and formula | Mono | 13 / 20px | 400 | 0 |
| Key hints and coordinates | Mono | 11 / 16px | 400 | 0 |

Use Inter, Segoe UI Variable Text, Segoe UI, Noto Sans JP, sans-serif for UI. Use Source Serif 4, Georgia, Yu Mincho, serif for editorial with optical sizing auto. Use JetBrains Mono, Cascadia Mono, Consolas, monospace for code. Use tabular numerals for timestamps, coordinates and sheet values. Local licensed WOFF2 with `font-display: swap` replaces the remote index.html fonts once bundled. The stated fallbacks cover offline use in the interim. Keep Windows WebView2 default font rendering on opaque surfaces and honor Windows scale and browser zoom. Avoid subpixel transformed UI text and prefer actual font weights.

## Brand mark

Use this filled 24 × 24 cut K with a descending trace crossing behind it. Set `currentColor` to accent. The right inset uses brand-glint at 24px and up. Below 24px it uses currentColor so the edge reads as one continuous segment. Use 16px in chat/footer, 20px in the rail, 24px in compact home and 28px in standard home. Preserve `size`, `className` and the existing `thinking` prop for callers. Generation is communicated by text instead of logo animation. The adjacent label or heading provides context.

```svg
<svg viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg"
     aria-hidden="true" focusable="false">
  <path fill="currentColor"
        d="M5 4h3v16H5z
           M15 4h4l-6 8 3 4h-3.8l-3-4z
           M16.75 17h-3.8l2.25 3H19z
           M2 7h2v1.6H3.2L2 7z
           M17 14.4h1.7l3.3 2.1v1.7z"/>
  <path fill="var(--brand-glint)"
        d="M20.5 15.55l1.5.95v1.7l-1.5-1.14z"/>
</svg>
```

## Shared controls and interaction

| Component | Structure and states |
| --- | --- |
| Primary action | 34px height, 12px inline padding, 4px radius, CTA tokens per state. Send is a 32px square. Reserve the filled treatment for the principal action in each group. |
| Secondary action | 32px height, 10px inline padding, 4px radius, ink-secondary on transparent or surface. Use border-strong if a visible button boundary is needed. Hover uses surface-hover and ink, press uses surface-2. |
| Icon action | 32px square, 4px radius. Dense headers may use 28px. Enabled toggles use accent-soft, ink and aria-pressed. |
| Field | 36px height, 10px inline padding, 4px radius, surface and border-strong. Invalid border and inline status use danger. Retain the focus ring. |
| Menu | Surface, 1px border, 6px radius, 4px inset, 32px rows with 8px inline padding. Group rules have 4px block margins. Arrow keys, Enter, Escape and restore focus. |
| Tooltip | Surface, 1px border, 6px radius, 11/16px ink and 6px × 8px padding. Open on focus and after 450ms pointer rest. Dismiss on blur or Escape. |
| Toggle and selection | Checkbox is 16px square with 3px radius in a full-row target. Checked uses CTA ink/fill. Tabs use a 2px underline and selected text. Keep key hints in plain mono. |
| Scrollbar | 8px track and 2px radius thumb in border-strong, hover uses muted. Use system appearance in forced colors. |

Disabled controls use surface-2 and muted at full opacity with no hover. Links are underlined. Animate only color and background over 100ms ease-out, with instant focus and instant reduced-motion state changes. Keep native IME, text selection and clipboard operations available. Show loading with text and a cancellation action where available.

## Shell and window chrome

- Keep the rail full height and the work column a min-width zero flex child. Use a flat bg main field, including the top drag strip. Keep a 44px title strip with 12px left inset, no bottom rule, no fill distinct from the canvas. The rail’s heading aligns to that same 44px band. Apply Tauri drag regions to empty space and inert labels. Exclude controls from drag regions, and preserve top strip double-click maximize/restore. Use the configured 960 × 640 minimum client size.
- Only Windows caption controls occupy the right end. Use 46 × 32px hits in a 32px row flush to the upper-right corner, 10px system-style glyphs and square corners. Minimize and maximize/restore use ink-secondary and surface-hover. Close hover/press switches both fill and glyph to the caption tokens. Existing frameless Tauri uses React buttons backed by window APIs. Wire maximize state to the live window, show restore glyph and label when appropriate, and keep proper Windows resize and drag behavior. Where true Windows 11 caption Snap flyout/OS hit testing is required, route through supported native nonclient handling and verify on Windows. The existing DOM button alone does not supply that OS affordance.
- With rail hidden, place 32px Expand sidebar and New chat buttons at left with a 4px gap. Follow with a single-line 13px conversation title at max 320px. For an assigned project, use a 1px × 12px vertical separator and 12px project name. At available work-column widths below 640px omit the project label visually. During studio fullscreen retain the title strip and captions while keeping the rail and home-only controls out of the way.

## Sidebar

- Width 232px including 1px right divider, bg-rail. Header uses 12px inset, brand mark and wordmark separated by 8px. Search and collapse are 28px square with 2px gap. Search opens the existing command palette. Preserve Ctrl+K and Ctrl+N.
- Primary navigation starts 8px below header, with 8px rail gutters and 2px between 34px-high rows. Row radius 4px, inner inset 10px, and gap 8px after a 16px icon. New chat is a quiet utility with ink and accent glyph, using surface-2 only when home is active and no conversation is open. Projects and Artifacts use ink-secondary at rest. Active routes and selected recents use accent-soft plus a 2 × 16px accent bar inside the left edge and medium ink text. The New chat shortcut appears on hover and focus when space allows.
- Scroll only the conversations area. It begins 20px below nav with 8px rail gutters and 16px between Pinned and Recents. Section labels are 11/16px muted, inset 10px and followed by 4px. Rows are 30px with 2px vertical gaps, 4px radius and 10px inline inset. Use the Pin glyph at 12px for pinned entries. Ellipsize long titles and expose the full entry on focus/hover; preserve values and ordering.
- Footer is pinned below scrolling lists, 56px high inside 8px side gutters with one top rule. At x=16 use a bare 16px mark, then workspace name at 13/18 and provider summary at 11/16 below. Settings is a 32px square. With no provider connected show the existing “Connect a model” action. Connected metadata uses the provider name/count, with mock/developer status confined to surfaces where it aids choosing or debugging a provider. Use a plain textual empty message only where an action or outcome is unclear.

## Home and composer

Use the same 656px maximum content width for the home composer and artifact row. Center them in the work column and maintain a 24px minimum gutter, 16px in split. Use a scrollable home region inside the title strip. Greeting consists of a 28px mark, 12px gap, then a 34/42px time-of-day greeting. The greeting block is followed by 24px to the composer. Compact mode uses 24px mark, 8px gap, 26/34px greeting and 20px before composer. Keep the prompt viewport free of supplemental marketing copy.

At normal height, vertically center the main content group at 47% of the post-title-strip canvas when artifacts are visible and 43% when there are zero. For a code-ready rule, the top spacer takes `max(48px, fraction × innerHeight − groupHeight / 2)`. Use a minimum 32px end spacer and allow scrolling for short heights. In split use a 32px minimum top spacer and the 43% target. At 1280 × 860 with the rail and three cards, the baseline group is approximately x=428, width=656, top=221 and its composer begins near y=327. This is a visual check at 100% with collapsed input and no alerts.

- Composer shell uses surface, border-strong and 8px radius. Resting home height is 108px including border, 54px text lane, 40px tool lane, and 12px bottom inset. Text area starts 14px from each side and 12px from the top, uses 15/24px, and expands by its measured content height until textarea height reaches 180px, where it scrolls. Keep placeholder muted. The text area uses the parent focus indication and retains sufficient inline inset. Clip no controls or popovers.
- Tool lane has 10px inline insets. Left group starts with a 32px Plus and Project selector, 4px gap. Right group is model, voice and send, with 4px gaps. Vertically center each 32px control in the lane. Model max width 180px at normal size and 124px in compact. Ellipsize model/project labels, preserving full names via tooltip or accessible label. Below 360px of composer width, Project becomes its 32px icon trigger; at 320px or under cap the model trigger at 96px. Both groups shrink safely and reserve action space first.
- Plus opens a 224px menu aligned to the leading edge. Show the existing creation entries, Attach file and Browser, using the availability guidance below. Render studio items as bare glyph plus type label. Send uses a 16px arrow on CTA colors when sendable, with muted/surface-2 when disabled. In flight the slot becomes Stop with a square icon, danger ink on danger-bg, and accessible label. Put dictation on a stable accent-soft selected surface and expose the recording/stop label. Use Enter to send, Shift+Enter for newline, and suppress submit during IME composition. Preserve BYOK model and project selection, error/retry feedback and setup entry.
- Model popover is 320px wide, 8px above its trigger, with viewport clamping and 8px min edge clearance. Surface, 6px radius, 12px inset and a 240px max scroll list. Effort uses 28px text controls with one 2px underline on active. Search is 36px. Provider group labels are 11/16; model rows are 32px with a trailing check for the selected model. A footer action opens provider settings. Distinguish “No models connected” from a search with zero matches.
- In a regular empty workspace show nothing beneath the composer. Remove the four shortcut pills and their demo shortcut wiring. Artifact creation and Browser remain in Plus and in the relevant workspace navigation. When one or more artifacts exist show up to three with the section below. In compact split home omit that section regardless of count and keep access via the sidebar.
- Thread composer uses the same shell and controls in a non-scrolling dock with 20px bottom padding (12px split), 8px top and the same horizontal gutters as chat. Give the one-line thread composer a 96px resting height by reducing the text lane to 48px and bottom inset to 6px. The scroll region ends at the top of the dock. Allow tall drafts to scroll internally and preserve the dock height constraint.

## Recent artifacts

At 24px below the composer place a 28px section header with “Recent artifacts” at 13/18px medium left. Right align 28px “New” (Plus glyph) and “View all” controls with an 8px gap. The first opens the same five artifact types and the second enters Artifacts. Cards begin after 8px. Use a 12px gap and columns based on actual row width: three at 576px and up, two from 384px to 575px, one below. Keep empty slots empty rather than stretching a solitary card across the row.

Each card is 140px tall with an 8px radius and 1px border. Preview is 96px high, followed by one divider and a 41px footer. Inset preview-paper 10px with a 1px decorative border and 4px radius, and use the corresponding preview frame on the exposed perimeter. Footer is surface with 10px inline inset. Show a 14px type icon, 6px gap, ellipsized title at 13/18px medium, 8px gap and right-aligned tabular relative time at 11/16px. The full title, type and absolute date are accessible. Give the full card one activation target; hover changes the footer to surface-hover and draws border-strong, focus uses shared ring, and pressed footer uses surface-2. Avoid movement.

| Kind | Preview inside the paper |
| --- | --- |
| Docs | A 22 × 2px accent heading rule, followed by four 1px lines at 8px pitch with widths 100%, 86%, 94% and 58% of the inset area. |
| Slides | A single 16:9 miniature within the inset, with a 24 × 2px accent rule toward its upper left and two rectangular lower content blocks. |
| Sheets | 3-column, 3-row grid at 1px, alternating surface and surface-2, with a 2px accent on the top edge of one cell. |
| Design | One 2-column artboard with 6px gutter, paired 1px layout guides and a 24 × 2px accent edge on the main rectangle. |
| Whiteboard | Two 18 × 12px outlined nodes linked by 1px orthogonal rules and a third 12px square. Use the stage dot grid faintly at 8px pitch behind the nodes. |

Use 8px internal padding and 1px line ends. Render these motifs as decorative markup with no tiny imitation text. Reuse this card in the full Artifacts view, with the same width breakpoints and deterministic cropping. Operate on existing kind values doc, slides, sheet, design and whiteboard. Use the Docs motif and neutral foreground for unknown kinds.

## Chat thread

- Center a 656px transcript with 24px inline gutters, or 16px in split, and 24px top inset. Use 24px between message blocks and 32px between turns. The scrollable transcript owns its vertical scrolling. Keep autoscroll when following the tail and preserve reading position once the reader scrolls up. Maintain selection in rendered markdown and tool outputs. Show a quiet 32px “Jump to latest” control only while new content arrives offscreen.
- User message aligns end, max 84% width or 560px, with surface-2, 1px decorative border, 8px radius and 12px × 14px padding. In split it can fill 94%. Use ink at 15/24 with explicit newline handling and wrap long URLs.
- Assistant message aligns start, with a 16px brand mark in a 20px column and 10px gap to reading content. Mark aligns with the first text line or the first disclosure row. Use transparent main-field background, ink at 15/24, 12px paragraph gap, and a reading measure near 68 characters. At transcript widths below 340px put the mark in a 20px line above content to retain reading width. Keep message action targets in a stable 28px row with Copy and existing actions using ink-secondary. Show copy confirmation in-place with a check and accessible status. Any hover-revealed actions also show on focus-within and remain available for touch.
- Markdown headings use UI 20/28, 17/24, and 15/22 at weight 600 with 16px above and 6px below. Lists indent 20px. Quote uses 2px accent on the inline start, 12px inner padding and secondary ink. Links use accent underlines. Tables scroll horizontally within the transcript and use 32px min rows, surface-2 headers and contrast-rated borders where column structure is meaningful.
- Inline code uses code-bg, 4px radius, 1px × 4px pad, mono 13/20 and ink. A code block has 6px radius and 1px border, a 32px header with language and Copy, and a 12px body inset on code-bg. Preformatted text scrolls horizontally; copy returns original text. Use studio-doc for keywords, studio-sheet for strings, studio-slides for numbers, and muted for comments if syntax highlighting is already supplied. Wrapped prose and code never grow the pane.
- Thinking and tool use are separate disclosure rows in a shared visual grammar. Each closed row is 32px with 8px inline inset and 4px corners. Leading 14px chevron, then 12/16px “Thinking”, “Reasoning” or tool-count text, with optional active “Working…” text. Open uses surface-2, 1px rule and a 12px-inset body at 13/20. Tool labels and timings stay in a 28px row; payload/result is selectable mono with max 240px scroll area. Retain disclosure state and expanded controls during streaming. Announce state transitions once rather than announcing each token. Keep React markdown sanitation and artifact actions in place.
- Errors use danger on danger-bg, a 2px leading danger rule and 12px inset, with a descriptive message and any existing recovery action. Use the same treatment for a workspace load error. No persistent pseudo-system indicators while idle.

## Onboarding and provider settings

### Shared dialog chassis

Use surface with 1px border and 12px radius. Hard opaque sections are divided by 1px rules. Dialog fits the viewport minus 48px in both axes. Header has 20px inline padding, at least 64px height, title in editorial 24/30, and a trailing Close at 32px square. Body has 20px inset and is the scroll owner. Footer pins below it, 56px minimum with 20px inline padding and 8px gap between actions. Trap focus in the top modal, restore focus to its opener, and make background inert. Escape closes the top eligible modal. For nested provider onboarding, preserve the selected provider view and maintain only one active focus trap. Errors, progress, destructive actions and unsaved states retain their semantics.

### OnboardingModal.tsx

Use width 640px and max-height min(660px, viewport − 48px). Keep Pick, Configure and Models flows. Use the step’s action title and one line of context if it helps choose. Use back at the leading edge where applicable. A small 11/16px step position may sit on the title line only if it conveys progress during configure/model selection. Keep First Run skip/close and all existing discovery actions.

- Provider picking is a list of 48px rows, 10px inline padding, with one opening and one closing divider. A 16px monochrome provider glyph, 13/18px name, 12/16px descriptor, end chevron or native selection mark leave the full row clickable. Use 6px row radius only for hover/selection. Two equal columns are allowed for short provider lists at body width ≥560px, with a 12px gutter. Preserve grouping of supported cloud, local and custom options. Provider capability uses plain secondary text.
- Configure displays 12/16px labels 6px above 36px fields, with 16px between groups. The API key is masked by default with the trailing 28px show/hide control inside its field. Give endpoint help and errors 12/18px, 6px below target. Place the applicable Continue/Connect as the sole filled CTA. Loading changes the label and reserves its width. Keep the form values and validation visible on failure.
- Models uses a 36px search, 8px gap and 38px result rows with 16px square checks, display name 13/18, model ID 11/16 mono, and a rule under each row. Use plain Recommended, All and None controls only where they already apply. Keep selection count in footer if it aids the Finish decision. Distinguish zero fetched models, zero matches, and discovery failure.

### ProviderSettingsModal.tsx

Width 800px, preferred height 560px. Header contains “Providers and models”, the persisted theme selector and Close. Theme uses adjacent 28px Light/Dark buttons with 2px selected underline, keyboard operation and associated visible label. Both dialog columns share body height. The left provider list is 208px wide including its right rule, bg-elevated and 12px inset. Add provider is a 34px filled action at its top. Provider rows are at least 44px, with 8px inset, 13/18 name and 11/16 enabled count. Selected uses accent-soft and 2px leading line.

The right column has 20px inset, provider title and endpoint stack, plus quiet Sync and a plainly labeled destructive remove action or equivalent accessible tooltip. Keep endpoint details readable without widening the dialog. Search and existing bulk actions occupy a 36px bar that can wrap. Model list owns overflow, with 40px rows, a divider and trailing checkbox. Provider changes, load progress and sync errors use text at the affected surface. At available dialog width below 640px use a full-width provider select and Add row above the detail column. Preserve the same selected provider and settings state through resize.

## Studios and split view

### SplitPane.tsx

Keep the default ratio 38% for left and clamp the live width by both minimum widths and ratio. With content width `W = splitContainerClientWidth − 8px`, left width is `clamp(max(290px, round(0.26 × W)), round(requestedRatio × W), min(round(0.65 × W), W − 380px))`. Right consumes the remainder. Apply only when `W ≥ 670px`. Below that, show the current right pane in a single-pane view with its Close or Return to conversation action, and restore the previous split when space returns. At the native minimum and a 232px rail, normal split fits. Keep both panes min-width zero inside their assigned tracks.

Use an 8px hit strip with a centered 1px border-strong rule, bg on either side, and accent rule on hover or drag. It is the sole separator, so remove individual studio left borders. Make the separator keyboard-focusable with Arrow Left/Right steps of 16px, Shift+Arrow steps of 48px, Home/End to clamp edges, and announced width range/value. Use pointer capture and end state on pointer cancellation. Each pane owns its scroll regions. Fullscreen hides split, chat and rail while retaining title strip, with previous split ratio restored upon exit. Ensure palette/onboarding/settings sit above work panes and keep existing native browser overlay safeguards.

### Shared studio chassis

All studios use a 44px surface header, 1px bottom divider, 12px inset and 8px gap. Bare 18px type icon on the left uses the studio accent. Use title management already present, with 14/20px title and one-line ellipsis. Existing named editor actions appear right of flexible space. Fullscreen and Close are trailing 28px icons, separated from editor actions by a 1 × 16px rule. At studio widths below 520px fold nonessential actions into a 28px “More actions” menu while keeping active tool mode, fullscreen and close visible. Exports use quiet buttons or menu items. Allow one primary action in a transient prompt or confirm footer.

Docked formatting/tool strips use 36px height, 8px inline padding, 28px square controls, 2px gaps, 4px corners and 1 × 16px group separators. Floating strips use an opaque surface, 1px border, 6px radius, 4px inset, 28px targets and 2px gaps. They anchor 8px from relevant selection or 16px above the stage bottom as appropriate. Keep them in bounds and return focus on dismissal. Tab states use accent-soft plus underline or visible check. Toasts within a studio use 6px radius, 1px rule, 8px × 12px pad, status text at 12/18 and a 16px stage offset. Keep transient status out of the artifact render tree.

### Docs Studio

Use bg-elevated around a centered surface page with a 1px border, square page corners, max width 760px and 32px outer margin (12px below 520px). Page padding is 48px inline and 40px block (20px and 24px respectively below 520px). Body is 15/25px ink, h1 30/38 editorial, h2 22/30 editorial, and h3 16/24 UI semibold. Space paragraphs by 14px; retain existing TipTap block and selection behavior. Apply contrast-rated link, code, quote and highlight roles from chat. Keep selection controls as an opaque grouped strip, with Bold, Italic, headings, list, quote, comment and Ask assistant using 28px targets or a 32px labeled action. Preserve document menu actions and export. Comments and versions use a 272px surface drawer at wide studio widths ≥700px, otherwise an opaque inset overlay with 8px edges and 40px header. Use 36px rows, one divider, and 12px body inset. The assistant prompt uses a 36px field and one CTA. Retain focus and selection across toolbar and drawers.

### Slides Studio

Use a 128px thumbnail rail at stage width ≥520px and 88px below, with 8px inset and 8px gaps, bg-rail and a single right rule. Each row shows an 11px slide index and a 16:9 thumbnail with 4px radius. Current slide uses a 2px outline and selected index text. Use the native 1280 × 720 slide coordinate space, fit centered to available width and height using a minimum 12px stage inset and 64px bottom clearance when transport is visible. Use one border on the slide frame. Present uses distraction-free slide area with keyboard navigation and accessible Exit. Use a compact opaque 6px rectangular transport strip for prev/next, current position and existing insert/duplicate/delete actions. Keep export diagnostics in text at 11/16px, reflowing to an overflow menu/status at narrow widths. Preserve actual slide content and capture dimensions.

### Sheets Studio

Place a 36px formula bar below header with a 48px cell reference field, a 1px divider, 12px `fx`, and flexible mono input at 13/20. Grid uses square cells, 32px row height, 112px default minimum data columns and a 40px row-header column. Keep coordinates and column headings sticky on scroll. Use ink and border-strong where lines convey data alignment; default row/column header fill is surface-2. Numeric cells align end with 8px inset. Selected cell uses 2px inset focus-ring with accent-soft and active row/column coordinate feedback. Editing preserves the border and visible caret. Formula errors use a visible error string in danger, with focus or hover details. Bottom 36px sheet tab bar uses a top divider, 28px labeled tabs, 2px selected underline and 28px add button. Sheet tabs scroll independently. Keep CSV/Excel, cell editing and evaluated values unchanged except for presentation.

### Design Studio

Use bg-elevated stage, optional 16px guide grid and 24px outer inset (12px split). Keep the authored artboard centered at its existing working size/fit calculation. Surround with one 1px border, square corners, and no ornament. Source toggle and HTML export follow shared header. Existing source area uses code-bg, 12px inset, mono 13/20, a 36px tab/action row where available, and its own scrolling. At narrow widths switch preview/source as distinct visible modes so both have usable width. Use a 6px opaque bottom zoom strip with 28px minus/plus and a 44px tabular value, respecting the app’s range. Keep authored iframe/document styling, export dimensions and security restrictions.

### Whiteboard Studio

Apply the same header, with the whiteboard glyph using studio-whiteboard. Scope theme changes to the embedded Excalidraw root. Pass the existing dark/light theme and map supported Excalidraw CSS variables from the installed package to surface, ink, border, accent-soft and focus. Use authoring app-state background the user saved when applicable, with bg-elevated for new blank boards. Reduce third-party toolbar and menus to 4px control radii and 6px panel radii wherever the supported selectors/variables permit. Keep its built-in toolbar, zoom and drawing functionality with contrast-rated labels and readable focus. Use one pattern only if enabled in the canvas, at 16px pitch, and preserve all authored marks, saved strokes and exports.

## Remaining first-party surfaces

| Surface | Apply the system |
| --- | --- |
| Projects and Artifacts | Center a max 960px column with 24px gutters, 32px top padding and a 30/38 editorial heading. Align 34px creation action with the title. Project rows use 48px height, one bottom rule and a 4 × 16px decorative project swatch. Use studio-toned choices with a visible check and accessible label for new project color selection. Keep existing saved project colors as decoration. The Artifacts grid uses the recent card anatomy. Empty lists use one useful sentence and an existing action when needed. |
| Command palette | 544px surface overlay with 8px radius, 1px border and standard scrim. Place at 80px from viewport top, clamped to 24px. Search row 48px with 12px inset, list max 320px, 32px commands and 44px two-line results. Section labels use 11/16 sentence case such as “Message matches”. Use standard keyboard controls and preserve existing actions and search behavior. |
| Browser pane | Use the shared studio chassis. Tab strip and address/control strip are 36px high. Tabs are 28px high with 4px radius, selected underline and truncated names. Address uses the field roles. Put AI control and browsing status in the browser chrome as 12/16 plain text with pause/resume, using static contrast-rated states text and no floating badge. Keep live webviews and scrolling separate from first-party chrome. |
| Generated widgets | Use 1px borders, compact 6px surfaces, visible labels and 32px table rows, with right-aligned tabular values where appropriate. Replace app fallback chart colors with studio tokens, assign a visible label or differentiated data mark beyond hue, and preserve authored palettes and Mermaid/SVG content. Theme chart axes, legends and rendered app UI. |

## Implementation sequence and acceptance

1. Set the tokens and typography in `src/index.css`, add shared control roles, remove the old canvas-wash, inset composer shadows and logo blink, and update the root color mode startup treatment in `App.tsx`. Build the logo with its existing prop API. Use offline fonts if the licensed assets are bundled.
2. Apply the common geometry in `Titlebar.tsx`, `Sidebar.tsx`, `HomeView.tsx`, `ArtifactPreviewCard.tsx`, `ModelPickerPopover.tsx` and `ChatThread.tsx`. Replace the no-artifacts shortcut row and retain the real workflows through existing launch points. Apply the dialog pattern to both provider modals, then apply it to the command palette and browser obscuring behavior.
3. Apply shared editor chrome and split sizing across the five studios, then finish workspace, browser and widget surfaces. Audit first-party occurrences of `rounded-full`, `backdrop-blur`, warm hardcoded HEX/RGBA, sparkle icons, repeated shared edges and disabled text opacity. Third-party or authored content may contain unrelated styling.
4. Verify theme persistence through restart and a toggle while a workspace is open. Capture both themes at 1280 × 860 and 960 × 640 with 0, 1 and 3+ artifacts, expanded/collapsed sidebar, long English and CJK titles, and 100%, 125% and 150% Windows scaling. Compare tone, shared baselines, 1px rule edges, glyph recognition at 16/20/24/32px, and split composer widths.
5. Exercise chat ready/streaming/failed and reading position, every provider dialog step, model effort and search, each studio narrow/wide/fullscreen, browser with an overlay, and actual caption dragging, maximize/restore/minimize/close in Tauri. Verify keyboard-only including modal return focus, split resize, basic studio actions, IME composition and keyboard shortcuts. Check reduced motion and forced colors manually. Verify computed foreground/fill pairs from real controls under default, hover, pressed, selected, disabled and error states, and ensure accented icon-only actions retain visible focus. Confirm actual authored and exported content retains its original colors.

### Current-code dependencies

- The existing Attach file menu row only dismisses its menu. Render it as unavailable until an attachment handler exists, with the same contrast as other disabled items. Browser retains its existing opener. Keep project assignment in the new-conversation workflow and use a 224px project list with “No project” first, 32px rows and current selection indicated. Existing-thread project metadata is read-only unless the app already supplies a reassignment action.
- Frameless desktop caption APIs and native Windows hit testing are distinct. If enabling the native Windows 11 Snap hover affordance, handle the maximize/restore hit target as `HTMAXBUTTON` in `WM_NCHITTEST` or use system-rendered caption buttons. The existing 960px minimum window width limits which Snap zones fit on smaller displays. Retain the minimum unless the app deliberately adds a narrower layout. [Microsoft guidance on Snap layouts](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/ui/apply-snap-layout-menu)

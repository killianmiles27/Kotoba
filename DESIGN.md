# Wren Design System — Editorial Ink on Archival Paper

## Visual Identity
Kotoba adopts the **Wren** aesthetic: calm, high-contrast editorial ink on warm archival paper, inspired by cobalt-blue woodblock and architectural engraving illustrations.

- **Light (Default):** Warm ivory archival paper (`#FDF9F0`), subtle folio sidebar (`#F8F2E4`), deep cobalt-indigo ink (`#1B3B82`), muted slate-cobalt secondary ink (`#3E5588` / `#5C6F99`), and crisp `1px` cobalt-tinted hairlines (`rgba(27, 59, 130, 0.14)`).
- **Dark (Nocturnal Indigo):** Deep Prussian indigo paper (`#0D1426`), dark indigo rail (`#0A1020`), warm ivory ink (`#F5EFE2`), and cobalt accent (`#6B96F0`).
- **Zero visual clutter:** No animated ASCII backdrops, no novelty mascots, no neon glows, no `backdrop-filter` blur layers, and zero remote Google Fonts requests (100% airgap-safe).

## Typography
- **Editorial Headings & Docs Prose (`--font-serif`):** `Literata`, `Newsreader`, `Iowan Old Style`, `Georgia`, serif.
- **UI Controls (`--font-ui`):** `Golos Text`, `Segoe UI Variable Text`, system sans-serif.
- **Code, Formulas & Telemetry (`--font-mono`):** `JetBrains Mono`, `Cascadia Mono`, `Consolas`, monospace.

## Interaction Craft
- **Hitstop & Impact Frames:** Primary actions use `.kt-press` (`90ms` tactile press) and `.kt-impact` (`180ms` 2-frame cobalt ink flash) so sends, saves, and approvals feel decisive.
- **Coyote Time:** Menus and destructive row actions include pointer grace windows and click-origin scrim checks so minor pointer slips never lose work.
- **Progressive Disclosure:** Enterprise Work Harness controls stay tucked away on the `standard` profile, keeping the everyday workspace serene and focused.

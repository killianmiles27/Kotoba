# Wren Design System — Editorial Ink on Archival Paper

## Visual Identity
Kotoba’s **Wren** theme pairs paper-like work surfaces with restrained blue accents and a small woodcut-inspired bird mark.

- **Light (Soft Alabaster)** uses low-glare warm paper (`#F5F4EF`), a quieter stone folio rail (`#ECEAE3`), elevated paper sheets (`#FAF9F5`), warm carbon text (`#23221F`), and muted stone secondary text (`#4A4843` / `#636059`).
- **Dark (Warm Graphite)** uses neutral charcoal (`#1B1B19`), a quieter recessed rail (`#161614`), soft lifted surfaces (`#232320`), soft parchment text (`#DDDAD2`), and a calm mineral-blue accent (`#84ACD6`) — engineered for multi-hour reading without blue-light glare or halation.
- **Composer wren** is off by default. When enabled in General settings, it perches above the input, changes pose with chat activity, and gives a brief visual response when petted. It has no idle animation or sound.
- **App icon** uses the hand-authored [wren SVG](public/kotoba-icon.svg). Tauri renders the platform-specific bundle icons from that source.

## Typography
- **Editorial Headings & Docs Prose (`--font-serif`):** `Literata`, `Newsreader`, `Iowan Old Style`, `Georgia`, serif.
- **UI Controls (`--font-ui`):** `Golos Text`, `Segoe UI Variable Text`, system sans-serif.
- **Code, Formulas & Telemetry (`--font-mono`):** `JetBrains Mono`, `Cascadia Mono`, `Consolas`, monospace.

## Interaction Craft
- **Hitstop & Impact Frames:** Primary actions use `.kt-press` (`90ms` tactile press) and `.kt-impact` (`180ms` 2-frame cobalt ink flash) so sends, saves, and approvals feel decisive.
- **Coyote Time:** Menus and destructive row actions include pointer grace windows and click-origin scrim checks so minor pointer slips never lose work.
- **Progressive Disclosure:** Enterprise Work Harness controls stay tucked away on the `standard` profile, keeping the everyday workspace serene and focused.

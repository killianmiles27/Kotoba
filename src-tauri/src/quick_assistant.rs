//! Quick assistant (B01) + continue-in-workspace handoff (B03) backend.
//!
//! Owns the persisted quick-assistant configuration, global-shortcut
//! parsing/validation (with reserved/system collision detection),
//! multi-monitor-safe placement clamping, atomic JSON persistence, and the
//! lightweight `quick-assistant` window lifecycle (show / hide / quit) plus
//! the `continue_in_main_workspace` handoff that carries an in-progress
//! draft into the full workspace without discarding work.
//!
//! Wiring (orchestrator, `src-tauri/src/lib.rs` — this module deliberately
//! does not edit `lib.rs`):
//!
//! ```ignore
//! pub mod quick_assistant;
//! ```
//!
//! and in `tauri::generate_handler![...]`:
//!
//! ```ignore
//! commands::quick_assistant::get_quick_assistant_config, // if re-exported, else
//! quick_assistant::get_quick_assistant_config,
//! quick_assistant::save_quick_assistant_config,
//! quick_assistant::open_quick_assistant,
//! quick_assistant::hide_quick_assistant,
//! quick_assistant::quit_quick_assistant,
//! quick_assistant::continue_in_main_workspace,
//! ```
//!
//! The global keypress itself is *not* registered here: the crate has no
//! global-shortcut plugin dependency and this wave adds none (`--locked`
//! stays green). `QuickAssistantConfig::{enabled, shortcut}` is the
//! validated source of truth; the frontend/plugin layer registers the
//! accelerator with the OS and calls [`open_quick_assistant`] /
//! [`hide_quick_assistant`] when it fires.
//!
//! Placement model: `x`/`y` are **physical** pixels (Tauri
//! `outer_position`), `width`/`height` are **logical** pixels (inner size),
//! and `display_scale` is the scale factor in effect when the placement
//! was recorded. [`clamp_to_monitors`] re-projects the remembered
//! rectangle onto the currently attached monitors (rescaling when the
//! scale changed) so a remembered window can never spawn off-screen after
//! a monitor is unplugged or DPI changes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tauri::Manager;

/// Label of the lightweight companion window. Exactly one instance may
/// exist; [`open_quick_assistant`] focuses it instead of creating another.
pub const QUICK_WINDOW_LABEL: &str = "quick-assistant";

/// Label of the full workspace window from `tauri.conf.json`.
pub const MAIN_WINDOW_LABEL: &str = "main";

/// Event emitted to the `main` window by [`continue_in_main_workspace`].
pub const QUICK_HANDOFF_EVENT: &str = "kotoba:quick-handoff";

/// File name (inside `app_data_dir`) holding the persisted config.
const CONFIG_FILE_NAME: &str = "quick-assistant.json";

/// Smallest remembered window size (logical px).
pub const MIN_WIDTH: u32 = 320;
pub const MIN_HEIGHT: u32 = 240;
/// Largest remembered window size (logical px).
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1200;

/// Physical pixels of the window that must remain inside a monitor's work
/// area horizontally / vertically for a remembered placement to count as
/// visible (title-bar grabbable even when mostly off-screen).
const MIN_VISIBLE_WIDTH_PX: i64 = 120;
const MIN_VISIBLE_HEIGHT_PX: i64 = 40;

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

/// Persisted quick-assistant preferences. See the module docs for the
/// physical/logical coordinate model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuickAssistantConfig {
    pub enabled: bool,
    pub shortcut: String,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub display_scale: Option<f64>,
}

impl Default for QuickAssistantConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            // Ctrl+Shift+Space: distinct from editing chords
            // (Ctrl+C/V/X/Z/A/S), OS chords (Alt+Tab, Win+L, ...) and the
            // Windows system-menu chord Alt+Space.
            shortcut: "Ctrl+Shift+Space".to_string(),
            x: None,
            y: None,
            width: 640,
            height: 480,
            display_scale: None,
        }
    }
}

impl QuickAssistantConfig {
    /// Clamp `width`/`height` into the supported range (0 → default).
    pub fn sanitize_size(&mut self) {
        if self.width == 0 {
            self.width = Self::default().width;
        }
        if self.height == 0 {
            self.height = Self::default().height;
        }
        self.width = self.width.clamp(MIN_WIDTH, MAX_WIDTH);
        self.height = self.height.clamp(MIN_HEIGHT, MAX_HEIGHT);
        if let Some(scale) = self.display_scale {
            if !scale.is_finite() || scale <= 0.0 {
                self.display_scale = None;
            }
        }
    }

    /// Validate the configured shortcut (format + collisions) and return
    /// it in canonical form. Does not mutate.
    pub fn validate_shortcut(&self) -> Result<Shortcut, String> {
        validate_shortcut_str(&self.shortcut)
    }
}

// ---------------------------------------------------------------------------
// Shortcut parsing & collision detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModifierSet(pub u8);

impl ModifierSet {
    pub const CTRL: u8 = 1 << 0;
    pub const ALT: u8 = 1 << 1;
    pub const SHIFT: u8 = 1 << 2;
    pub const META: u8 = 1 << 3;

    pub fn contains(&self, flag: u8) -> bool {
        self.0 & flag != 0
    }
    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }
    /// Modifiers *other than* the given flag set.
    fn without(&self, flags: u8) -> u8 {
        self.0 & !flags
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ShortcutKey {
    Letter(char),
    Digit(char),
    Function(u8),
    Punct(char),
    /// Canonical display name: "Space", "Tab", "Enter", "Escape",
    /// "Backspace", "Delete", "Insert", "Home", "End", "PageUp",
    /// "PageDown", "Up", "Down", "Left", "Right", "Plus".
    Named(&'static str),
}

impl ShortcutKey {
    fn is_named(&self, name: &str) -> bool {
        matches!(self, ShortcutKey::Named(n) if *n == name)
    }
    fn is_function(&self, n: u8) -> bool {
        matches!(self, ShortcutKey::Function(x) if *x == n)
    }
    /// OS/browser editing chord families key on plain letters.
    fn as_letter(&self) -> Option<char> {
        match self {
            ShortcutKey::Letter(c) => Some(*c),
            _ => None,
        }
    }
}

impl std::fmt::Display for ShortcutKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShortcutKey::Letter(c) | ShortcutKey::Digit(c) | ShortcutKey::Punct(c) => {
                write!(f, "{c}")
            }
            ShortcutKey::Function(n) => write!(f, "F{n}"),
            ShortcutKey::Named(name) => write!(f, "{name}"),
        }
    }
}

/// A parsed keyboard shortcut, e.g. `Ctrl+Shift+Space`.
#[derive(Debug, Clone, PartialEq)]
pub struct Shortcut {
    pub modifiers: ModifierSet,
    pub key: ShortcutKey,
}

impl std::fmt::Display for Shortcut {
    /// Canonical form: modifiers in Ctrl, Alt, Shift, Meta order.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        if self.modifiers.contains(ModifierSet::CTRL) {
            parts.push("Ctrl".into());
        }
        if self.modifiers.contains(ModifierSet::ALT) {
            parts.push("Alt".into());
        }
        if self.modifiers.contains(ModifierSet::SHIFT) {
            parts.push("Shift".into());
        }
        if self.modifiers.contains(ModifierSet::META) {
            parts.push("Meta".into());
        }
        parts.push(self.key.to_string());
        write!(f, "{}", parts.join("+"))
    }
}

fn modifier_flag(token: &str) -> Option<u8> {
    match token.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(ModifierSet::CTRL),
        "alt" | "option" | "opt" => Some(ModifierSet::ALT),
        "shift" => Some(ModifierSet::SHIFT),
        "meta" | "win" | "windows" | "super" | "cmd" | "command" | "os" => Some(ModifierSet::META),
        _ => None,
    }
}

fn key_from_token(token: &str) -> Option<ShortcutKey> {
    let lower = token.to_ascii_lowercase();
    let named: Option<ShortcutKey> = match lower.as_str() {
        "space" | "spacebar" => Some(ShortcutKey::Named("Space")),
        "tab" => Some(ShortcutKey::Named("Tab")),
        "enter" | "return" => Some(ShortcutKey::Named("Enter")),
        "esc" | "escape" => Some(ShortcutKey::Named("Escape")),
        "backspace" | "bksp" => Some(ShortcutKey::Named("Backspace")),
        "delete" | "del" => Some(ShortcutKey::Named("Delete")),
        "insert" | "ins" => Some(ShortcutKey::Named("Insert")),
        "home" => Some(ShortcutKey::Named("Home")),
        "end" => Some(ShortcutKey::Named("End")),
        "pageup" | "pgup" => Some(ShortcutKey::Named("PageUp")),
        "pagedown" | "pgdn" => Some(ShortcutKey::Named("PageDown")),
        "up" | "arrowup" => Some(ShortcutKey::Named("Up")),
        "down" | "arrowdown" => Some(ShortcutKey::Named("Down")),
        "left" | "arrowleft" => Some(ShortcutKey::Named("Left")),
        "right" | "arrowright" => Some(ShortcutKey::Named("Right")),
        "plus" | "+" => Some(ShortcutKey::Named("Plus")),
        "minus" | "-" => Some(ShortcutKey::Punct('-')),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if lower.len() >= 2 && lower.starts_with('f') {
        if let Ok(n) = lower[1..].parse::<u8>() {
            if (1..=24).contains(&n) {
                return Some(ShortcutKey::Function(n));
            }
            return None;
        }
    }
    let mut chars = token.chars();
    let (first, second) = (chars.next()?, chars.next());
    if second.is_some() {
        return None;
    }
    match first {
        c if c.is_ascii_alphabetic() => Some(ShortcutKey::Letter(c.to_ascii_uppercase())),
        c if c.is_ascii_digit() => Some(ShortcutKey::Digit(c)),
        c if ",./;\\[]'=`".contains(c) => Some(ShortcutKey::Punct(c)),
        _ => None,
    }
}

/// Parse a shortcut string such as `"ctrl + shift + space"`.
///
/// Accepts aliases (`Control`, `Option`, `Win`/`Cmd`/`Super`, `Esc`,
/// `Return`, `Del`, arrow names, F1–F24, single letters/digits/
/// punctuation, and a trailing `+` for the `Plus` key). Errors are
/// user-facing and say how to fix the input. A chord with no modifier
/// parses successfully here; [`validate_shortcut_str`] rejects it,
/// because a global hotkey must not hijack bare keys.
pub fn parse_shortcut(input: &str) -> Result<Shortcut, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(
            "Shortcut is empty — enter a modifier plus a key, e.g. Ctrl+Shift+Space.".to_string(),
        );
    }
    // A trailing '+' is the Plus key itself ("Ctrl++", "Ctrl+Shift+"):
    // strip it before splitting and append a synthetic "Plus" token.
    let trailing_plus = trimmed.len() > 1 && trimmed.ends_with('+');
    let body = if trailing_plus {
        &trimmed[..trimmed.len() - 1]
    } else {
        trimmed
    };
    let mut tokens: Vec<&str> = body.split('+').collect();
    if trailing_plus {
        if tokens.last().is_some_and(|t| t.trim().is_empty()) {
            tokens.pop();
        }
        tokens.push("Plus");
    }

    let mut modifiers = ModifierSet(0);
    let mut key: Option<ShortcutKey> = None;
    for raw in tokens {
        let token = raw.trim();
        if token.is_empty() {
            return Err(format!(
                "Could not parse shortcut '{input}': empty part between '+' signs."
            ));
        }
        if let Some(flag) = modifier_flag(token) {
            if modifiers.contains(flag) {
                return Err(format!(
                    "Could not parse shortcut '{input}': modifier '{token}' is repeated."
                ));
            }
            modifiers.0 |= flag;
            continue;
        }
        match key_from_token(token) {
            Some(parsed) => {
                if key.is_some() {
                    return Err(format!(
                        "Could not parse shortcut '{input}': '{token}' looks like a second key — a shortcut is modifiers plus exactly one key, e.g. Ctrl+Shift+Space."
                    ));
                }
                key = Some(parsed);
            }
            None => {
                return Err(format!(
                    "Could not parse shortcut '{input}': unknown key or modifier '{token}'. Use modifiers Ctrl/Alt/Shift/Meta and one key (letter, digit, F1–F24, Space, Tab, Enter, arrows, …), e.g. Ctrl+Shift+Space."
                ));
            }
        }
    }

    match key {
        Some(key) => Ok(Shortcut { modifiers, key }),
        None => Err(format!(
            "Could not parse shortcut '{input}': no key after the modifiers — add one key, e.g. Ctrl+Shift+Space."
        )),
    }
}

/// Reserved chords that must never be registered as a global hotkey:
/// `(canonical chord for display, why)`. Detection itself is rule-based
/// in [`collision_reason`]; this list mirrors the documented cases for
/// UI copy and tests.
pub const RESERVED_SHORTCUTS: &[&str] = &[
    "Alt+Tab",
    "Alt+Shift+Tab",
    "Alt+Esc",
    "Alt+F4",
    "Alt+Space",
    "Ctrl+Esc",
    "Ctrl+Shift+Esc",
    "Ctrl+Alt+Delete",
    "Ctrl+C",
    "Ctrl+V",
    "Ctrl+X",
    "Ctrl+Z",
    "Ctrl+A",
    "Ctrl+S",
    "Ctrl+Tab",
    "Ctrl+Shift+Tab",
    "Win+L",
    "Win+D",
    "Win+R",
    "Win+E",
    "Win+I",
    "Win+Tab",
];

/// Return an actionable conflict message when `shortcut` collides with an
/// OS-reserved or ubiquitous editing chord, else `None`.
pub fn collision_reason(shortcut: &Shortcut) -> Option<String> {
    let m = shortcut.modifiers;
    let key = &shortcut.key;
    let ctrl = m.contains(ModifierSet::CTRL);
    let alt = m.contains(ModifierSet::ALT);
    let shift = m.contains(ModifierSet::SHIFT);
    let meta = m.contains(ModifierSet::META);
    let only = |flags: u8| m.without(flags) == 0;

    // Secure Attention Sequence: the OS intercepts it before any app can.
    if ctrl && alt && key.is_named("Delete") {
        return Some(
            "Ctrl+Alt+Delete is the Windows secure attention sequence and cannot be registered by any app — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    // Task Manager / Start menu.
    if ctrl && shift && !alt && !meta && key.is_named("Escape") {
        return Some(
            "Ctrl+Shift+Esc opens Task Manager in Windows and is reserved by the OS — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    if ctrl && only(ModifierSet::CTRL) && key.is_named("Escape") {
        return Some(
            "Ctrl+Esc opens the Start menu in Windows and is reserved by the OS — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    // Window-manager chords.
    if alt && !ctrl && !meta && key.is_named("Tab") {
        return Some(
            "Alt+Tab is the Windows task switcher and is reserved by the OS — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    if alt && !ctrl && !meta && key.is_named("Escape") {
        return Some(
            "Alt+Esc switches windows in Windows and is reserved by the OS — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    if alt && !ctrl && !meta && key.is_function(4) {
        return Some(
            "Alt+F4 closes the active window in Windows and is reserved by the OS — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    if alt && !ctrl && !meta && key.is_named("Space") {
        return Some(
            "Alt+Space opens the active window's system menu in Windows and is reserved by the OS — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    // Browser / shell tab navigation.
    if ctrl && !alt && !meta && key.is_named("Tab") {
        return Some(
            "Ctrl+Tab switches tabs in most apps and is reserved by the foreground app — pick a different shortcut, e.g. Ctrl+Shift+Space."
                .to_string(),
        );
    }
    // Win/Meta chords are owned by the OS shell (Win+L lock, Win+D show
    // desktop, Win+R run, Win+E Explorer, Win+Tab task view, ...).
    if meta {
        let shown = match key {
            ShortcutKey::Letter(_) | ShortcutKey::Digit(_) => {
                "Win+<key> shortcuts belong to the Windows shell (e.g. Win+L lock, Win+D desktop, Win+R run)"
            }
            ShortcutKey::Named("Tab") => "Win+Tab opens Task View",
            ShortcutKey::Named("Space") => "Win+Space switches the input language",
            ShortcutKey::Named("Escape") => "Win+Esc is reserved by the OS shell",
            _ => "Win/Meta chords belong to the OS shell",
        };
        return Some(format!(
            "{shown} — this shortcut would conflict with Windows. Pick a non-Win shortcut, e.g. Ctrl+Shift+Space."
        ));
    }
    // Bare Ctrl+<editing letter> would steal clipboard/text editing from
    // every app (Ctrl+C/V/X/Z/A/S and friends).
    if ctrl && !alt && !shift && !meta {
        if let Some(c) = key.as_letter() {
            const EDITING: &[char] = &['A', 'C', 'N', 'P', 'S', 'V', 'X', 'Y', 'Z'];
            if EDITING.contains(&c) {
                return Some(format!(
                    "Ctrl+{c} is a standard editing shortcut (copy/cut/paste/undo/select-all/save family) — a global Ctrl+{c} would break text editing in other apps. Add Shift or Alt, e.g. Ctrl+Shift+Space."
                ));
            }
        }
    }
    // Ctrl+Shift+<letter> browser chords that are near-universal.
    if ctrl && shift && !alt && !meta {
        if let Some(c) = key.as_letter() {
            const BROWSER: &[char] = &['N', 'P', 'T', 'W'];
            if BROWSER.contains(&c) {
                return Some(format!(
                    "Ctrl+Shift+{c} is a standard browser shortcut (new window / private window / reopen tab / close window family) — pick a different shortcut, e.g. Ctrl+Shift+Space."
                ));
            }
        }
    }
    None
}

/// Parse *and* validate: format, at-least-one-modifier, and collisions.
pub fn validate_shortcut_str(input: &str) -> Result<Shortcut, String> {
    let parsed = parse_shortcut(input)?;
    if parsed.modifiers.is_empty() {
        return Err(format!(
            "Shortcut '{input}' needs at least one modifier (Ctrl, Alt, Shift or Meta) — a bare key would hijack typing in every app. E.g. Ctrl+Shift+Space."
        ));
    }
    if let Some(reason) = collision_reason(&parsed) {
        return Err(reason);
    }
    Ok(parsed)
}

// ---------------------------------------------------------------------------
// Placement clamping
// ---------------------------------------------------------------------------

/// A monitor's work area in physical pixels, plus its scale factor.
/// `monitors[0]` passed to [`clamp_to_monitors`] is treated as primary.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
}

impl MonitorRect {
    fn contains_point(&self, px: i64, py: i64) -> bool {
        let (x, y, w, h) = (
            i64::from(self.x),
            i64::from(self.y),
            i64::from(self.width),
            i64::from(self.height),
        );
        px >= x && px < x + w && py >= y && py < y + h
    }

    /// Overlap area (physical px²) with the rectangle at (`rx`,`ry`,`rw`,`rh`).
    fn overlap(&self, rx: i64, ry: i64, rw: i64, rh: i64) -> i64 {
        let (x, y, w, h) = (
            i64::from(self.x),
            i64::from(self.y),
            i64::from(self.width),
            i64::from(self.height),
        );
        let ox = (x + w).min(rx + rw) - x.max(rx);
        let oy = (y + h).min(ry + rh) - y.max(ry);
        if ox <= 0 || oy <= 0 {
            0
        } else {
            ox * oy
        }
    }
}

/// Re-project a remembered placement onto the currently attached
/// monitors. Pure and unit-testable without a Tauri runtime.
///
/// - Size is sanitized, then shrunk to fit the target monitor if needed.
/// - Physical coordinates recorded under a different scale are rescaled
///   (logical position preserved) onto the target monitor's scale.
/// - The monitor containing the top-left point wins; otherwise the
///   monitor with the greatest overlap; otherwise `monitors[0]` (primary).
/// - The result always keeps at least [`MIN_VISIBLE_WIDTH_PX`] ×
///   [`MIN_VISIBLE_HEIGHT_PX`] physical pixels inside the work area, and
///   never above its top edge.
/// - With no monitors, the unverifiable position is dropped (`None`).
pub fn clamp_to_monitors(
    config: &QuickAssistantConfig,
    monitors: &[MonitorRect],
) -> QuickAssistantConfig {
    let mut out = config.clone();
    out.sanitize_size();

    let (Some(raw_x), Some(raw_y)) = (out.x, out.y) else {
        // No remembered position: the window manager centers the window.
        // Still record the primary scale so the next save is coherent.
        if let Some(primary) = monitors.first() {
            out.display_scale = Some(primary.scale_factor);
        }
        return out;
    };

    let Some(primary) = monitors.first() else {
        out.x = None;
        out.y = None;
        out.display_scale = None;
        return out;
    };

    let saved_scale = out
        .display_scale
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(primary.scale_factor);

    // Candidate geometry in physical px under the *saved* scale, used for
    // monitor selection (where the user last saw the window).
    let cand_w = (f64::from(out.width) * saved_scale).round().max(1.0) as i64;
    let cand_h = (f64::from(out.height) * saved_scale).round().max(1.0) as i64;
    let target = monitors
        .iter()
        .find(|m| m.contains_point(i64::from(raw_x), i64::from(raw_y)))
        .or_else(|| {
            monitors
                .iter()
                .max_by_key(|m| m.overlap(i64::from(raw_x), i64::from(raw_y), cand_w, cand_h))
                .filter(|m| m.overlap(i64::from(raw_x), i64::from(raw_y), cand_w, cand_h) > 0)
        })
        .unwrap_or(primary);
    let scale = if target.scale_factor.is_finite() && target.scale_factor > 0.0 {
        target.scale_factor
    } else {
        1.0
    };

    // Re-project: physical(saved scale) → logical → physical(new scale).
    let mut px = (f64::from(raw_x) / saved_scale * scale).round() as i64;
    let mut py = (f64::from(raw_y) / saved_scale * scale).round() as i64;
    let mut width_px = (f64::from(out.width) * scale).round() as i64;
    let mut height_px = (f64::from(out.height) * scale).round() as i64;

    let work_w = i64::from(target.width);
    let work_h = i64::from(target.height);
    if width_px > work_w {
        width_px = work_w.max(1);
        out.width = ((width_px as f64 / scale).round() as u32).clamp(MIN_WIDTH, MAX_WIDTH);
        // If the work area is narrower than MIN_WIDTH logical px, the
        // physical fit wins; sanitize_size on the next load re-clamps.
        if work_w > 0 && (out.width as f64 * scale).round() as i64 > work_w {
            out.width = (work_w as f64 / scale).round().max(1.0) as u32;
        }
    }
    if height_px > work_h {
        height_px = work_h.max(1);
        out.height = ((height_px as f64 / scale).round() as u32).clamp(MIN_HEIGHT, MAX_HEIGHT);
        if work_h > 0 && (out.height as f64 * scale).round() as i64 > work_h {
            out.height = (work_h as f64 / scale).round().max(1.0) as u32;
        }
    }

    let min_x = i64::from(target.x) - width_px + MIN_VISIBLE_WIDTH_PX.min(width_px);
    let max_x = i64::from(target.x) + work_w - MIN_VISIBLE_WIDTH_PX.min(work_w);
    px = if min_x <= max_x {
        px.clamp(min_x, max_x)
    } else {
        i64::from(target.x)
    };
    let max_y = i64::from(target.y) + work_h - MIN_VISIBLE_HEIGHT_PX.min(work_h);
    py = if i64::from(target.y) <= max_y {
        py.clamp(i64::from(target.y), max_y)
    } else {
        i64::from(target.y)
    };

    out.x = Some(px as i32);
    out.y = Some(py as i32);
    out.display_scale = Some(scale);
    out
}

// ---------------------------------------------------------------------------
// Atomic persistence
// ---------------------------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// `app_data_dir/quick-assistant.json` for an app data directory.
pub fn config_path_in(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(CONFIG_FILE_NAME)
}

fn temp_sibling_path(path: &Path) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "quick-assistant.json".into());
    path.with_file_name(format!(".{file}.tmp-{}-{seq}-{nanos}", std::process::id()))
}

/// Load the config at `path`. Missing file → defaults. Corrupt JSON →
/// defaults (a warning is logged; the file is left untouched until the
/// next save) so a damaged preference file can never brick startup.
pub fn load_config_from(path: &Path) -> QuickAssistantConfig {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<QuickAssistantConfig>(&text) {
            Ok(mut cfg) => {
                cfg.sanitize_size();
                cfg
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "quick-assistant config is corrupt; using defaults");
                QuickAssistantConfig::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => QuickAssistantConfig::default(),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "could not read quick-assistant config; using defaults");
            QuickAssistantConfig::default()
        }
    }
}

/// Write `config` to `path` atomically: serialize to a temp file in the
/// same directory, flush + sync, then rename over the target. A crash
/// mid-write leaves either the old or the new file — never a torn one.
pub fn write_config_atomic(path: &Path, config: &QuickAssistantConfig) -> Result<(), String> {
    let dir = path.parent().ok_or_else(|| {
        format!(
            "quick-assistant config path '{}' has no parent directory",
            path.display()
        )
    })?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("failed to create config directory {}: {e}", dir.display()))?;
    let body = serde_json::to_string_pretty(config)
        .map_err(|e| format!("failed to serialize quick-assistant config: {e}"))?;

    let tmp = temp_sibling_path(path);
    let write_result = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("failed to create temp config {}: {e}", tmp.display()))?;
        use std::io::Write;
        file.write_all(body.as_bytes())
            .and_then(|()| file.flush())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("failed to write temp config {}: {e}", tmp.display()))?;
        drop(file);
        std::fs::rename(&tmp, path).map_err(|e| {
            format!(
                "failed to replace config {} with {}: {e}",
                path.display(),
                tmp.display()
            )
        })
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_result
}

/// Validate + canonicalize + atomically persist. Returns the effective
/// config (canonical shortcut, sanitized size) that was written.
/// Invalid or colliding shortcuts are rejected and nothing is written.
pub fn save_config_to(
    path: &Path,
    config: &QuickAssistantConfig,
) -> Result<QuickAssistantConfig, String> {
    let parsed = validate_shortcut_str(&config.shortcut)?;
    let mut effective = config.clone();
    effective.shortcut = parsed.to_string();
    effective.sanitize_size();
    write_config_atomic(path, &effective)?;
    Ok(effective)
}

// ---------------------------------------------------------------------------
// Handoff payload (B03)
// ---------------------------------------------------------------------------

/// Exact payload of the `kotoba:quick-handoff` event and of the
/// [`continue_in_main_workspace`] command argument. Carries the exact
/// thread, draft, selection, project, model and attachments from the
/// companion into the full workspace; nothing is discarded on handoff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuickHandoff {
    #[serde(default, alias = "conversationId")]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub draft: String,
    #[serde(default, alias = "selectionStart")]
    pub selection_start: Option<u32>,
    #[serde(default, alias = "selectionEnd")]
    pub selection_end: Option<u32>,
    #[serde(default, alias = "projectId")]
    pub project_id: Option<String>,
    #[serde(default, alias = "modelId")]
    pub model_id: Option<String>,
    #[serde(default, alias = "attachmentIds")]
    pub attachment_ids: Vec<String>,
}

impl Default for QuickHandoff {
    fn default() -> Self {
        Self {
            conversation_id: None,
            draft: String::new(),
            selection_start: None,
            selection_end: None,
            project_id: None,
            model_id: None,
            attachment_ids: Vec::new(),
        }
    }
}

impl QuickHandoff {
    pub fn validate(&self) -> Result<(), String> {
        if let (Some(start), Some(end)) = (self.selection_start, self.selection_end) {
            if end < start {
                return Err(format!(
                    "Invalid handoff selection: selection_end ({end}) is before selection_start ({start})."
                ));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tauri glue
// ---------------------------------------------------------------------------

fn app_config_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("failed to resolve app data directory: {e}"))?;
    Ok(config_path_in(&dir))
}

/// Current monitors as work-area rects, primary first (the convention
/// [`clamp_to_monitors`] expects).
fn current_monitors(app: &tauri::AppHandle) -> Vec<MonitorRect> {
    let to_rect = |m: &tauri::Monitor| {
        let area = m.work_area();
        let (x, y, w, h) = if area.size.width > 0 && area.size.height > 0 {
            (
                area.position.x,
                area.position.y,
                area.size.width,
                area.size.height,
            )
        } else {
            (
                m.position().x,
                m.position().y,
                m.size().width,
                m.size().height,
            )
        };
        MonitorRect {
            x,
            y,
            width: w,
            height: h,
            scale_factor: m.scale_factor(),
        }
    };
    let mut rects: Vec<MonitorRect> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(to_rect)
        .collect();
    if let Ok(Some(primary)) = app.primary_monitor() {
        let p = to_rect(&primary);
        if !rects.contains(&p) {
            rects.insert(0, p);
        } else if let Some(pos) = rects.iter().position(|r| r == &p) {
            if pos != 0 {
                let p = rects.remove(pos);
                rects.insert(0, p);
            }
        }
    }
    rects
}

/// Best-effort: fold the live window geometry back into the persisted
/// config (physical position, logical size, current scale).
fn persist_window_placement(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    let path = match app_config_path(app) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "quick-assistant: cannot persist placement");
            return;
        }
    };
    let mut cfg = load_config_from(&path);
    if let Ok(pos) = window.outer_position() {
        cfg.x = Some(pos.x);
        cfg.y = Some(pos.y);
    }
    if let Ok(scale) = window.scale_factor() {
        if scale.is_finite() && scale > 0.0 {
            cfg.display_scale = Some(scale);
            if let Ok(size) = window.inner_size() {
                let w = (f64::from(size.width) / scale).round();
                let h = (f64::from(size.height) / scale).round();
                if w > 0.0 && w <= f64::from(u32::MAX) {
                    cfg.width = w as u32;
                }
                if h > 0.0 && h <= f64::from(u32::MAX) {
                    cfg.height = h as u32;
                }
            }
        }
    }
    cfg.sanitize_size();
    if let Err(e) = write_config_atomic(&path, &cfg) {
        tracing::warn!(error = %e, "quick-assistant: failed to persist placement");
    }
}

/// Load the persisted quick-assistant config (defaults when absent).
#[tauri::command]
pub async fn get_quick_assistant_config(
    app: tauri::AppHandle,
) -> Result<QuickAssistantConfig, String> {
    let path = app_config_path(&app)?;
    Ok(load_config_from(&path))
}

/// Validate, placement-clamp against the currently attached monitors,
/// and atomically persist `config`. Returns the effective config.
/// Reserved/colliding shortcuts are rejected with an actionable message
/// and nothing is written.
#[tauri::command]
pub async fn save_quick_assistant_config(
    app: tauri::AppHandle,
    config: QuickAssistantConfig,
) -> Result<QuickAssistantConfig, String> {
    let path = app_config_path(&app)?;
    let parsed = validate_shortcut_str(&config.shortcut)?;
    let mut candidate = config;
    candidate.shortcut = parsed.to_string();
    let effective = clamp_to_monitors(&candidate, &current_monitors(&app));
    save_config_to(&path, &effective)
}

/// Show the lightweight `quick-assistant` window, creating it if missing
/// and focusing it if it already exists — never a second full instance.
/// The window loads the same app URL with `?mode=quick`.
/// Returns the window label.
#[tauri::command]
pub async fn open_quick_assistant(app: tauri::AppHandle) -> Result<String, String> {
    let path = app_config_path(&app)?;
    let stored = load_config_from(&path);
    if !stored.enabled {
        return Err(
            "The quick assistant is disabled — enable it in Settings (quick assistant shortcut) before opening it."
                .to_string(),
        );
    }
    let cfg = clamp_to_monitors(&stored, &current_monitors(&app));

    if let Some(existing) = app.get_webview_window(QUICK_WINDOW_LABEL) {
        // Re-apply the (possibly re-clamped) remembered placement so a
        // monitor/DPI change since the window was created cannot leave
        // the reopened companion off-screen.
        if let (Some(x), Some(y)) = (cfg.x, cfg.y) {
            let scale = cfg.display_scale.filter(|s| *s > 0.0).unwrap_or(1.0);
            let _ = existing.set_position(tauri::LogicalPosition::new(
                f64::from(x) / scale,
                f64::from(y) / scale,
            ));
            let _ = existing.set_size(tauri::LogicalSize::new(
                f64::from(cfg.width),
                f64::from(cfg.height),
            ));
        }
        existing.show().map_err(|e| e.to_string())?;
        existing.unminimize().map_err(|e| e.to_string())?;
        existing.set_focus().map_err(|e| e.to_string())?;
        return Ok(QUICK_WINDOW_LABEL.to_string());
    }

    let mut builder = tauri::WebviewWindowBuilder::new(
        &app,
        QUICK_WINDOW_LABEL,
        tauri::WebviewUrl::App("index.html?mode=quick".into()),
    )
    .title("Kotoba Quick Assistant")
    .inner_size(f64::from(cfg.width), f64::from(cfg.height))
    .min_inner_size(f64::from(MIN_WIDTH), f64::from(MIN_HEIGHT))
    .decorations(false)
    .focused(true)
    .visible(true);

    match (cfg.x, cfg.y) {
        (Some(x), Some(y)) => {
            let scale = cfg.display_scale.filter(|s| *s > 0.0).unwrap_or(1.0);
            builder = builder.position(f64::from(x) / scale, f64::from(y) / scale);
        }
        _ => builder = builder.center(),
    }

    builder
        .build()
        .map_err(|e| format!("failed to create the quick assistant window: {e}"))?;
    Ok(QUICK_WINDOW_LABEL.to_string())
}

/// Hide the companion without closing it (state and webview survive;
/// placement is persisted first). Idempotent when already hidden/absent.
#[tauri::command]
pub async fn hide_quick_assistant(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(QUICK_WINDOW_LABEL) {
        persist_window_placement(&app, &window);
        window.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Explicitly quit the companion: persist placement, then close the
/// window. The app keeps running while the `main` window exists; the
/// next [`open_quick_assistant`] recreates the lightweight window at the
/// remembered placement. In-progress handoff state lives in the payload
/// the frontend sends via [`continue_in_main_workspace`], not here.
#[tauri::command]
pub async fn quit_quick_assistant(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(QUICK_WINDOW_LABEL) {
        persist_window_placement(&app, &window);
        window.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// B03 handoff: show/focus the full `main` workspace, emit
/// `kotoba:quick-handoff` with the exact payload to it, and hide (do NOT
/// close) the companion so ongoing work is not discarded. The companion
/// can be reopened later without duplicating a turn — the main window
/// owns the conversation from this point.
#[tauri::command]
pub async fn continue_in_main_workspace(
    app: tauri::AppHandle,
    handoff: QuickHandoff,
) -> Result<(), String> {
    handoff.validate()?;
    let main = app.get_webview_window(MAIN_WINDOW_LABEL).ok_or_else(|| {
        "Cannot continue in the full workspace: the main window ('main') is not available. Open the main Kotoba window first, then retry."
            .to_string()
    })?;

    use tauri::Emitter;
    app.emit_to(
        tauri::EventTarget::webview_window(MAIN_WINDOW_LABEL),
        QUICK_HANDOFF_EVENT,
        handoff,
    )
    .map_err(|e| format!("failed to hand off to the main workspace: {e}"))?;

    main.show().map_err(|e| e.to_string())?;
    main.unminimize().map_err(|e| e.to_string())?;
    main.set_focus().map_err(|e| e.to_string())?;

    if let Some(quick) = app.get_webview_window(QUICK_WINDOW_LABEL) {
        persist_window_placement(&app, &quick);
        quick.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as TestOrdering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, TestOrdering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "kotoba-quick-assistant-test-{tag}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn monitor(x: i32, y: i32, w: u32, h: u32, scale: f64) -> MonitorRect {
        MonitorRect {
            x,
            y,
            width: w,
            height: h,
            scale_factor: scale,
        }
    }

    // -- defaults ---------------------------------------------------------

    #[test]
    fn default_shortcut_is_non_conflicting() {
        let cfg = QuickAssistantConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.shortcut, "Ctrl+Shift+Space");
        assert!(cfg.validate_shortcut().is_ok(), "default must validate");
        assert_eq!(cfg.x, None);
    }

    // -- parsing ----------------------------------------------------------

    #[test]
    fn parse_canonical_and_aliases() {
        assert_eq!(
            parse_shortcut("Ctrl+Shift+Space").unwrap().to_string(),
            "Ctrl+Shift+Space"
        );
        assert_eq!(
            parse_shortcut("ctrl + shift + space").unwrap().to_string(),
            "Ctrl+Shift+Space"
        );
        assert_eq!(
            parse_shortcut("Control+Alt+K").unwrap().to_string(),
            "Ctrl+Alt+K"
        );
        assert_eq!(
            parse_shortcut("Option+Shift+F5").unwrap().to_string(),
            "Alt+Shift+F5"
        );
        assert_eq!(parse_shortcut("Win+L").unwrap().to_string(), "Meta+L");
        assert_eq!(
            parse_shortcut("cmd+shift+p").unwrap().to_string(),
            "Shift+Meta+P"
        );
        assert_eq!(
            parse_shortcut("Ctrl+Return").unwrap().to_string(),
            "Ctrl+Enter"
        );
        assert_eq!(
            parse_shortcut("Ctrl+Esc").unwrap().to_string(),
            "Ctrl+Escape"
        );
        assert_eq!(
            parse_shortcut("Ctrl+Shift+PgDn").unwrap().to_string(),
            "Ctrl+Shift+PageDown"
        );
        assert_eq!(parse_shortcut("Alt+ArrowUp").unwrap().to_string(), "Alt+Up");
        assert_eq!(parse_shortcut("Ctrl+1").unwrap().to_string(), "Ctrl+1");
        assert_eq!(parse_shortcut("Ctrl+,").unwrap().to_string(), "Ctrl+,");
        assert_eq!(parse_shortcut("Ctrl++").unwrap().to_string(), "Ctrl+Plus");
        // Modifier order is canonical regardless of input order.
        assert_eq!(
            parse_shortcut("Shift+Ctrl+Space").unwrap().to_string(),
            "Ctrl+Shift+Space"
        );
    }

    #[test]
    fn parse_rejects_malformed_input() {
        for bad in ["", "   ", "Ctrl+Shift", "Ctrl++Space"] {
            assert!(
                parse_shortcut(bad).is_err(),
                "expected parse error for {bad:?}"
            );
        }
        let e = parse_shortcut("Ctrl+Banana").unwrap_err();
        assert!(e.contains("Banana"), "error should name the bad token: {e}");
        assert!(parse_shortcut("Ctrl+Ctrl+A")
            .unwrap_err()
            .contains("repeated"));
        assert!(parse_shortcut("Ctrl+A+B")
            .unwrap_err()
            .contains("second key"));
        assert!(parse_shortcut("Ctrl+F25").is_err(), "F25 is out of range");
        assert!(
            parse_shortcut("Ctrl+Shift+").is_ok(),
            "trailing + is the Plus key"
        );
    }

    #[test]
    fn validate_requires_a_modifier() {
        assert!(parse_shortcut("Space").is_ok());
        let e = validate_shortcut_str("Space").unwrap_err();
        assert!(e.contains("needs at least one modifier"), "{e}");
        assert!(validate_shortcut_str("A").is_err());
    }

    // -- collisions -------------------------------------------------------

    #[test]
    fn reserved_shortcuts_are_rejected_with_actionable_messages() {
        let cases: &[(&str, &str)] = &[
            ("Alt+Tab", "task switcher"),
            ("Alt+Shift+Tab", "task switcher"),
            ("Alt+Esc", "Alt+Esc"),
            ("Alt+F4", "Alt+F4"),
            ("Alt+Space", "system menu"),
            ("Ctrl+Esc", "Start menu"),
            ("Ctrl+Shift+Esc", "Task Manager"),
            ("Ctrl+Alt+Delete", "secure attention"),
            ("Ctrl+C", "editing"),
            ("Ctrl+V", "editing"),
            ("Ctrl+X", "editing"),
            ("Ctrl+Z", "editing"),
            ("Ctrl+A", "editing"),
            ("Ctrl+S", "editing"),
            ("Ctrl+Tab", "tabs"),
            ("Ctrl+Shift+Tab", "tabs"),
            ("Win+L", "Windows"),
            ("Win+D", "Windows"),
            ("Win+R", "Windows"),
            ("Win+E", "Windows"),
            ("Win+Tab", "Task View"),
        ];
        for (shortcut, needle) in cases {
            let msg = match validate_shortcut_str(shortcut) {
                Ok(parsed) => {
                    panic!("{shortcut}: reserved shortcut must be rejected, parsed as {parsed}")
                }
                Err(msg) => msg,
            };
            assert!(
                msg.contains(needle),
                "{shortcut}: message {msg:?} should mention {needle:?}"
            );
            assert!(
                msg.contains("Ctrl+Shift+Space"),
                "{shortcut}: message should suggest an alternative: {msg:?}"
            );
            assert!(
                RESERVED_SHORTCUTS.contains(&shortcut),
                "{shortcut} must be listed in RESERVED_SHORTCUTS"
            );
        }
    }

    #[test]
    fn non_conflicting_shortcuts_are_accepted() {
        for ok in [
            "Ctrl+Shift+Space",
            "Ctrl+Alt+K",
            "Alt+Shift+Q",
            "Ctrl+Shift+J",
            "Shift+F9",
            "Ctrl+Alt+Space",
        ] {
            let parsed =
                validate_shortcut_str(ok).unwrap_or_else(|e| panic!("{ok} should validate: {e}"));
            assert_eq!(parsed.to_string(), ok);
            assert!(collision_reason(&parsed).is_none(), "{ok}");
        }
    }

    // -- placement clamping ----------------------------------------------

    #[test]
    fn clamp_preserves_on_screen_position() {
        let cfg = QuickAssistantConfig {
            x: Some(100),
            y: Some(80),
            width: 640,
            height: 480,
            display_scale: Some(1.0),
            ..Default::default()
        };
        let out = clamp_to_monitors(&cfg, &[monitor(0, 0, 1920, 1080, 1.0)]);
        assert_eq!(out.x, Some(100));
        assert_eq!(out.y, Some(80));
        assert_eq!(out.display_scale, Some(1.0));
    }

    #[test]
    fn clamp_pulls_back_after_monitor_unplugged() {
        // Remembered on a second monitor at x=2400; only the primary
        // 1920-wide monitor remains.
        let cfg = QuickAssistantConfig {
            x: Some(2400),
            y: Some(100),
            width: 640,
            height: 480,
            display_scale: Some(1.0),
            ..Default::default()
        };
        let out = clamp_to_monitors(&cfg, &[monitor(0, 0, 1920, 1040, 1.0)]);
        let x = out.x.unwrap();
        assert!(
            x < 1920,
            "window must be back on the remaining monitor: {x}"
        );
        assert!(x + 640 <= 1920 || x >= 1920 - MIN_VISIBLE_WIDTH_PX as i32);
        assert_eq!(out.y, Some(100));
    }

    #[test]
    fn clamp_handles_partially_offscreen_and_negative_coords() {
        let monitors = [
            monitor(-1920, 0, 1920, 1080, 1.0),
            monitor(0, 0, 1920, 1080, 1.0),
        ];
        // Mostly off the left edge of the left monitor; top above work area.
        let cfg = QuickAssistantConfig {
            x: Some(-2500),
            y: Some(-200),
            width: 640,
            height: 480,
            display_scale: Some(1.0),
            ..Default::default()
        };
        let out = clamp_to_monitors(&cfg, &monitors);
        let (x, y) = (out.x.unwrap(), out.y.unwrap());
        assert!(y >= 0, "top must not be above the work area: {y}");
        // At least MIN_VISIBLE_WIDTH_PX of the window stays within some monitor.
        let visible = monitors.iter().any(|m| {
            x < m.x + m.width as i32
                && x + 640 > m.x
                && (m.x + m.width as i32 - x).min(x + 640 - m.x) >= MIN_VISIBLE_WIDTH_PX as i32
        });
        assert!(visible, "x={x} leaves less than the minimum visible strip");
    }

    #[test]
    fn clamp_rescales_when_display_scale_changes() {
        // Recorded at 100% (logical 200,150 -> physical 200,150), now on a
        // 150% monitor: logical position is preserved, physical doubles-ish.
        let cfg = QuickAssistantConfig {
            x: Some(200),
            y: Some(150),
            width: 640,
            height: 480,
            display_scale: Some(1.0),
            ..Default::default()
        };
        let out = clamp_to_monitors(&cfg, &[monitor(0, 0, 2880, 1620, 1.5)]);
        assert_eq!(out.x, Some(300));
        assert_eq!(out.y, Some(225));
        assert_eq!(out.display_scale, Some(1.5));
    }

    #[test]
    fn clamp_shrinks_window_larger_than_monitor() {
        let cfg = QuickAssistantConfig {
            x: Some(50),
            y: Some(40),
            width: 1200,
            height: 900,
            display_scale: Some(1.0),
            ..Default::default()
        };
        let out = clamp_to_monitors(&cfg, &[monitor(0, 0, 800, 600, 1.0)]);
        assert!(
            out.width <= 800,
            "width {} must fit 800px work area",
            out.width
        );
        assert!(
            out.height <= 600,
            "height {} must fit 600px work area",
            out.height
        );
        assert_eq!(out.x, Some(50));
    }

    #[test]
    fn clamp_without_monitors_or_position_is_safe() {
        let cfg = QuickAssistantConfig {
            x: Some(5000),
            y: Some(5000),
            width: 640,
            height: 480,
            display_scale: Some(1.0),
            ..Default::default()
        };
        let out = clamp_to_monitors(&cfg, &[]);
        assert_eq!((out.x, out.y, out.display_scale), (None, None, None));

        let cfg = QuickAssistantConfig::default();
        let out = clamp_to_monitors(&cfg, &[monitor(0, 0, 1920, 1080, 1.25)]);
        assert_eq!((out.x, out.y), (None, None));
        assert_eq!(out.display_scale, Some(1.25));
    }

    #[test]
    fn clamp_keeps_valid_second_monitor_placement() {
        let monitors = [
            monitor(0, 0, 1920, 1080, 1.0),
            monitor(1920, 0, 1920, 1080, 1.0),
        ];
        let cfg = QuickAssistantConfig {
            x: Some(2500),
            y: Some(200),
            width: 640,
            height: 480,
            display_scale: Some(1.0),
            ..Default::default()
        };
        let out = clamp_to_monitors(&cfg, &monitors);
        assert_eq!(out.x, Some(2500));
        assert_eq!(out.y, Some(200));
    }

    // -- atomic persistence ----------------------------------------------

    #[test]
    fn atomic_round_trip_and_overwrite() {
        let dir = unique_temp_dir("roundtrip");
        let path = config_path_in(&dir);
        let cfg = QuickAssistantConfig {
            enabled: true,
            shortcut: "ctrl+shift+space".into(),
            x: Some(-320),
            y: Some(240),
            width: 800,
            height: 600,
            display_scale: Some(1.5),
        };
        let saved = save_config_to(&path, &cfg).expect("save");
        assert_eq!(saved.shortcut, "Ctrl+Shift+Space", "shortcut canonicalized");
        let loaded = load_config_from(&path);
        assert_eq!(loaded, saved);

        // Second save replaces the first atomically.
        let cfg2 = QuickAssistantConfig {
            width: 700,
            ..saved.clone()
        };
        save_config_to(&path, &cfg2).expect("overwrite");
        assert_eq!(load_config_from(&path).width, 700);

        // No temp files left behind.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temp files leaked: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_rejects_colliding_shortcut_and_writes_nothing() {
        let dir = unique_temp_dir("reject");
        let path = config_path_in(&dir);
        let bad = QuickAssistantConfig {
            shortcut: "Alt+Tab".into(),
            ..Default::default()
        };
        let err = save_config_to(&path, &bad).unwrap_err();
        assert!(err.contains("task switcher"), "{err}");
        assert!(!path.exists(), "rejected config must not be persisted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_missing_or_corrupt_falls_back_to_defaults() {
        let dir = unique_temp_dir("corrupt");
        let path = config_path_in(&dir);
        assert_eq!(load_config_from(&path), QuickAssistantConfig::default());
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(load_config_from(&path), QuickAssistantConfig::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_json_shape_matches_spec_fields() {
        let cfg = QuickAssistantConfig::default();
        let value = serde_json::to_value(&cfg).unwrap();
        for field in [
            "enabled",
            "shortcut",
            "x",
            "y",
            "width",
            "height",
            "display_scale",
        ] {
            assert!(
                value.get(field).is_some(),
                "missing field {field} in {value}"
            );
        }
        let back: QuickAssistantConfig = serde_json::from_value(value).unwrap();
        assert_eq!(back, cfg);
    }

    // -- handoff payload ---------------------------------------------------

    #[test]
    fn handoff_payload_round_trips_exact_fields() {
        let handoff = QuickHandoff {
            conversation_id: Some("conv-1".into()),
            draft: "hello".into(),
            selection_start: Some(2),
            selection_end: Some(5),
            project_id: Some("proj-1".into()),
            model_id: Some("model-1".into()),
            attachment_ids: vec!["a1".into(), "a2".into()],
        };
        let value = serde_json::to_value(&handoff).unwrap();
        assert_eq!(value["conversation_id"], "conv-1");
        assert_eq!(value["draft"], "hello");
        assert_eq!(value["selection_start"], 2);
        assert_eq!(value["selection_end"], 5);
        assert_eq!(value["project_id"], "proj-1");
        assert_eq!(value["model_id"], "model-1");
        assert_eq!(value["attachment_ids"], serde_json::json!(["a1", "a2"]));
        let back: QuickHandoff = serde_json::from_value(value).unwrap();
        assert_eq!(back, handoff);
        // Frontend camelCase aliases are accepted too.
        let camel: QuickHandoff = serde_json::from_str(
            r#"{"conversationId":"c","selectionStart":1,"selectionEnd":1,"projectId":"p","modelId":"m","attachmentIds":[]}"#,
        )
        .unwrap();
        assert_eq!(camel.conversation_id.as_deref(), Some("c"));
    }

    #[test]
    fn handoff_rejects_inverted_selection() {
        let bad = QuickHandoff {
            selection_start: Some(9),
            selection_end: Some(3),
            ..QuickHandoff::default()
        };
        assert!(bad.validate().is_err());
    }
}

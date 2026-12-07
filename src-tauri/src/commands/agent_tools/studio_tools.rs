//! Docs, Slides, Sheets, Design, Whiteboard and export helpers.

use super::{parse_field, required_string, ToolResult};
use crate::{
    browser,
    kernel::quality_tools::{render_slide_archetype, SlideArchetype},
    office, storage::Database,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::AppHandle;

#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
pub(crate) struct Slide {
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) kicker: String,
    pub(super) stat: String,
    pub(super) stat_label: String,
    pub(super) bullets: Vec<String>,
    pub(super) notes: String,
    pub(super) html: String,
}

#[derive(Deserialize)]
pub(super) struct Sheet {
    pub(super) name: String,
    pub(super) rows: Vec<Vec<Value>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct WhiteboardNode {
    id: String,
    label: String,
    x: Option<f64>,
    y: Option<f64>,
    color: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct WhiteboardEdge {
    from: String,
    to: String,
    #[serde(default)]
    label: Option<String>,
}

fn optional_title(args: &Value) -> Option<String> {
    args
        .get("title")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn owned_artifact(
    db: &Database,
    conversation_id: &str,
    artifact_id: &str,
    expected_kind: &str,
) -> Result<crate::storage::Artifact, String> {
    let artifact = db
        .get_artifact(artifact_id)
        .map_err(|e| e.to_string())?
        .filter(|a| a.conversation_id.as_deref() == Some(conversation_id))
        .ok_or_else(|| "Artifact not found in this conversation".to_string())?;
    if artifact.kind != expected_kind {
        return Err(format!(
            "update requires a {} artifact, got {}",
            expected_kind, artifact.kind
        ));
    }
    Ok(artifact)
}

pub(super) fn update_doc_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
    app: Option<&AppHandle>,
    emit: impl Fn(Value),
) -> Result<ToolResult, String> {
    let artifact_id = required_string(args, "artifact_id")?;
    let existing = owned_artifact(db, conversation_id, artifact_id, "doc")?;
    let title_opt = optional_title(args);
    let html_text = |source: &str, artwork: bool| match app {
        Some(app) => resolve_captures_in_html(app, &sanitize_html(source, artwork)),
        None => sanitize_html(source, artwork),
    };
    let new_html = if let Some(source) = args
        .get("html")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        html_text(source, false)
    } else if let (Some(find), Some(replace)) = (
        args.get("find").and_then(Value::as_str),
        args.get("replace").and_then(Value::as_str),
    ) {
        if find.is_empty() {
            return Err("find must not be empty".into());
        }
        let current_html = serde_json::from_str::<Value>(&existing.content_json)
            .ok()
            .and_then(|v| v.get("html").and_then(Value::as_str).map(|s| s.to_string()));
        let Some(current_html) = current_html else {
            return Err("update_doc find/replace requires a document with HTML content".into());
        };
        let replaced = current_html.replace(find, replace);
        html_text(&replaced, false)
    } else {
        return Err("update_doc requires html or find/replace".into());
    };
    if office::document_word_count(&new_html) == 0 {
        return Err("Document HTML has no text".into());
    }
    let word_count = plain_text_word_count(&new_html);
    let content = json!({"html": new_html});
    let updated = db
        .update_artifact(artifact_id, title_opt, Some(content.to_string()), true)
        .map_err(|e| e.to_string())?;
    emit(json!({"type": "artifacts_updated"}));
    emit(json!({"type": "open_artifact", "artifact_id": updated.id}));
    let title_out = updated.title.clone();
    Ok(ToolResult {
        summary: format!("Updated document '{title_out}' ({word_count} words)"),
        output: json!({"ok": true, "artifact_id": updated.id, "title": title_out, "kind": "doc", "word_count": word_count}),
    })
}

pub(super) fn update_slides_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
    app: Option<&AppHandle>,
    emit: impl Fn(Value),
) -> Result<ToolResult, String> {
    let artifact_id = required_string(args, "artifact_id")?;
    let existing = owned_artifact(db, conversation_id, artifact_id, "slides")?;
    let title_opt = optional_title(args);
    let html_text = |source: &str, artwork: bool| match app {
        Some(app) => resolve_captures_in_html(app, &sanitize_html(source, artwork)),
        None => sanitize_html(source, artwork),
    };
    let slides: Vec<Slide> = parse_field(args, "slides")?;
    if slides.is_empty() || slides.iter().any(|slide| slide.title.trim().is_empty()) {
        return Err("Supply at least one slide and a title for every slide".into());
    }
    let theme = serde_json::from_str::<Value>(&existing.content_json)
        .ok()
        .and_then(|v| v.get("theme").and_then(Value::as_str).map(|s| s.to_string()))
        .unwrap_or_else(|| "saturn".to_string());
    let slides: Vec<Value> = slides
        .iter()
        .enumerate()
        .map(|(index, slide)| {
            let custom = html_text(&slide.html, true);
            let generated_html = office::document_word_count(&custom) < 4;
            let html = if generated_html {
                slide_html(slide, index)
            } else {
                format!(r#"<div style="width:1280px;height:720px;box-sizing:border-box;overflow:hidden;position:relative">{custom}</div>"#)
            };
            json!({
                "id": format!("slide-{}", index + 1), "title": slide.title, "subtitle": slide.subtitle,
                "kicker": slide.kicker, "stat": slide.stat, "stat_label": slide.stat_label,
                "bullets": slide.bullets, "notes": slide.notes, "html": html,
                "generated_html": generated_html
            })
        })
        .collect();
    let content = json!({"theme": theme, "slides": slides});
    let updated = db
        .update_artifact(artifact_id, title_opt, Some(content.to_string()), true)
        .map_err(|e| e.to_string())?;
    emit(json!({"type": "artifacts_updated"}));
    emit(json!({"type": "open_artifact", "artifact_id": updated.id}));
    let title_out = updated.title.clone();
    Ok(ToolResult {
        summary: format!("Updated deck '{title_out}'"),
        output: json!({"ok": true, "artifact_id": updated.id, "title": title_out, "kind": "slides"}),
    })
}

pub(super) fn update_sheet_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
    _app: Option<&AppHandle>,
    emit: impl Fn(Value),
) -> Result<ToolResult, String> {
    let artifact_id = required_string(args, "artifact_id")?;
    let _existing = owned_artifact(db, conversation_id, artifact_id, "sheet")?;
    let title_opt = optional_title(args);
    let mut sheets: Vec<Sheet> = parse_field(args, "sheets")?;
    if sheets.is_empty()
        || sheets.iter().any(|sheet| sheet.name.trim().is_empty() || sheet.rows.is_empty())
    {
        return Err("Supply at least one named sheet with rows".into());
    }
    let mut names = std::collections::HashSet::new();
    for sheet in &mut sheets {
        sheet.name = sheet.name.trim().to_string();
        if sheet.name.chars().count() > 31
            || sheet.name.contains(['[', ']', ':', '*', '?', '/', '\\'])
            || !names.insert(sheet.name.to_lowercase())
        {
            return Err(
                "Sheet names must be unique valid Excel names of at most 31 characters".into(),
            );
        }
        if sheet.rows.iter().flatten().any(|cell| cell.is_object() || cell.is_array()) {
            return Err("Sheet cells must be text, numbers, booleans or null".into());
        }
    }
    let sheets: Vec<Value> = sheets
        .into_iter()
        .enumerate()
        .map(|(index, sheet)| {
            let rows: Vec<Vec<String>> = sheet
                .rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|cell| match cell {
                            Value::Null => String::new(),
                            Value::String(text) => text,
                            value => value.to_string(),
                        })
                        .collect()
                })
                .collect();
            json!({"id": format!("sheet-{}", index + 1), "name": sheet.name, "rows": rows})
        })
        .collect();
    let content = json!({"sheets": sheets});
    let updated = db
        .update_artifact(artifact_id, title_opt, Some(content.to_string()), true)
        .map_err(|e| e.to_string())?;
    emit(json!({"type": "artifacts_updated"}));
    emit(json!({"type": "open_artifact", "artifact_id": updated.id}));
    let title_out = updated.title.clone();
    Ok(ToolResult {
        summary: format!("Updated workbook '{title_out}'"),
        output: json!({"ok": true, "artifact_id": updated.id, "title": title_out, "kind": "sheet"}),
    })
}

pub(super) fn update_design_tool(
    db: &Database,
    conversation_id: &str,
    args: &Value,
    app: Option<&AppHandle>,
    emit: impl Fn(Value),
) -> Result<ToolResult, String> {
    let artifact_id = required_string(args, "artifact_id")?;
    let existing = owned_artifact(db, conversation_id, artifact_id, "design")?;
    let title_opt = optional_title(args);
    let source = required_string(args, "html")?;
    let sanitized = sanitize_html(source, true);
    let resolved = match app {
        Some(app) => resolve_captures_in_html(app, &sanitized),
        None => sanitized,
    };
    if office::document_word_count(&resolved) == 0 {
        return Err("Design HTML has no text".into());
    }
    let existing_value = serde_json::from_str::<Value>(&existing.content_json).ok();
    let dimension = |key: &str, default: u64| -> u64 {
        if let Some(value) = args.get(key).and_then(Value::as_u64) {
            return value.clamp(100, 4096);
        }
        if let Some(value) = existing_value
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_u64)
        {
            return value.clamp(100, 4096);
        }
        default
    };
    let (width, height) = (dimension("width", 800), dimension("height", 1120));
    let effective_title = title_opt.clone().unwrap_or_else(|| existing.title.clone());
    let html = format!(
        r#"<div style="width:{width}px;height:{height}px;overflow:hidden;position:relative">{resolved}</div>"#
    );
    let content = json!({"title": effective_title, "width": width, "height": height, "html": html});
    let updated = db
        .update_artifact(artifact_id, title_opt, Some(content.to_string()), true)
        .map_err(|e| e.to_string())?;
    emit(json!({"type": "artifacts_updated"}));
    emit(json!({"type": "open_artifact", "artifact_id": updated.id}));
    let title_out = updated.title.clone();
    Ok(ToolResult {
        summary: format!("Updated design '{title_out}'"),
        output: json!({"ok": true, "artifact_id": updated.id, "title": title_out, "kind": "design"}),
    })
}

fn sanitize_board_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "node".to_string()
    } else {
        trimmed
    }
}

pub(super) fn build_whiteboard_elements(
    nodes: &[WhiteboardNode],
    edges: &[WhiteboardEdge],
) -> Result<Vec<Value>, String> {
    if nodes.is_empty() {
        return Err("Supply at least one node".into());
    }
    let palette = ["#E06C4A", "#E5A93C", "#4EB89B", "#9B7BF7", "#5B9BD5", "#E58FD0", "#7FD1B9", "#F2A37A"];
    let mut elements: Vec<Value> = Vec::new();
    let mut positions: std::collections::HashMap<String, (f64, f64)> = std::collections::HashMap::new();
    let mut rect_ids: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut used_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (index, node) in nodes.iter().enumerate() {
        let node_id = node.id.trim().to_string();
        let label = node.label.trim().to_string();
        if node_id.is_empty() || label.is_empty() {
            return Err("Every node requires an id and a label".into());
        }
        if positions.contains_key(&node_id) {
            return Err(format!("Duplicate node id: {node_id}"));
        }
        let base_id = format!("wb-{}", sanitize_board_id(&node_id));
        let mut rect_id = base_id.clone();
        let mut suffix = 0u32;
        while !used_ids.insert(rect_id.clone()) {
            suffix += 1;
            rect_id = format!("{base_id}-{suffix}");
        }
        let text_id = format!("{rect_id}-text");
        used_ids.insert(text_id.clone());
        let x = node.x.unwrap_or_else(|| {
            let col = (index % 3) as f64;
            80.0 + col * 320.0
        });
        let y = node.y.unwrap_or_else(|| {
            let row = (index / 3) as f64;
            80.0 + row * 180.0
        });
        let stroke = node
            .color
            .as_ref()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| palette[index % palette.len()].to_string());
        let seed = 1000 + (index as i64 + 1) * 100;
        elements.push(json!({
            "id": rect_id,
            "type": "rectangle",
            "x": x,
            "y": y,
            "width": 220,
            "height": 90,
            "angle": 0,
            "strokeColor": stroke,
            "backgroundColor": "#1C1A17",
            "fillStyle": "solid",
            "strokeWidth": 2,
            "strokeStyle": "solid",
            "roughness": 1,
            "opacity": 100,
            "groupIds": [],
            "frameId": null,
            "roundness": {"type": 3},
            "seed": seed,
            "version": 1,
            "versionNonce": seed + 1,
            "isDeleted": false,
            "boundElements": [{"id": text_id, "type": "text"}],
            "updated": 1,
            "link": null,
            "locked": false,
            "text": label
        }));
        elements.push(json!({
            "id": text_id,
            "type": "text",
            "x": x + 20.0,
            "y": y + 28.0,
            "width": 180,
            "height": 34,
            "angle": 0,
            "strokeColor": "#F2EDE4",
            "backgroundColor": "transparent",
            "fillStyle": "solid",
            "strokeWidth": 1,
            "strokeStyle": "solid",
            "roughness": 1,
            "opacity": 100,
            "groupIds": [],
            "frameId": null,
            "roundness": null,
            "seed": seed + 1,
            "version": 1,
            "versionNonce": seed + 2,
            "isDeleted": false,
            "boundElements": [],
            "updated": 1,
            "link": null,
            "locked": false,
            "fontSize": 20,
            "fontFamily": 1,
            "text": label,
            "textAlign": "left",
            "verticalAlign": "top",
            "containerId": rect_id,
            "originX": "left",
            "originY": "top",
            "baseline": 18,
            "lineHeight": 1.25
        }));
        positions.insert(node_id.clone(), (x, y));
        rect_ids.insert(node_id, rect_id);
    }
    for (index, edge) in edges.iter().enumerate() {
        let from_key = edge.from.trim();
        let to_key = edge.to.trim();
        let (from_pos, to_pos) = match (positions.get(from_key), positions.get(to_key)) {
            (Some(a), Some(b)) => (*a, *b),
            _ => return Err(format!("Edge references unknown node: {} -> {}", edge.from, edge.to)),
        };
        let from_rect = rect_ids.get(from_key).cloned().unwrap_or_else(|| format!("wb-{}", sanitize_board_id(from_key)));
        let to_rect = rect_ids.get(to_key).cloned().unwrap_or_else(|| format!("wb-{}", sanitize_board_id(to_key)));
        let from_cx = from_pos.0 + 110.0;
        let from_cy = from_pos.1 + 45.0;
        let to_cx = to_pos.0 + 110.0;
        let to_cy = to_pos.1 + 45.0;
        let dx = to_cx - from_cx;
        let dy = to_cy - from_cy;
        let arrow_id = format!("wb-arrow-{}-{}-{}", index + 1, sanitize_board_id(from_key), sanitize_board_id(to_key));
        let seed = 5000 + (index as i64 + 1) * 10;
        elements.push(json!({
            "id": arrow_id,
            "type": "arrow",
            "x": from_cx,
            "y": from_cy,
            "width": dx,
            "height": dy,
            "angle": 0,
            "strokeColor": "#9A9286",
            "backgroundColor": "transparent",
            "fillStyle": "solid",
            "strokeWidth": 1.5,
            "strokeStyle": "solid",
            "roughness": 1,
            "opacity": 100,
            "groupIds": [],
            "frameId": null,
            "roundness": {"type": 2},
            "seed": seed,
            "version": 1,
            "versionNonce": seed + 1,
            "isDeleted": false,
            "boundElements": [],
            "updated": 1,
            "link": null,
            "locked": false,
            "points": [[0, 0], [dx, dy]],
            "lastCommittedPoint": null,
            "startBinding": {"elementId": from_rect, "focus": 0, "gap": 4},
            "endBinding": {"elementId": to_rect, "focus": 0, "gap": 4},
            "startArrowhead": null,
            "endArrowhead": "arrow",
            "text": ""
        }));
        if let Some(label) = edge.label.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let mid_x = from_cx + dx / 2.0;
            let mid_y = from_cy + dy / 2.0;
            elements.push(json!({
                "id": format!("{arrow_id}-label"),
                "type": "text",
                "x": mid_x,
                "y": mid_y,
                "width": 180,
                "height": 28,
                "angle": 0,
                "strokeColor": "#9A9286",
                "backgroundColor": "transparent",
                "fillStyle": "solid",
                "strokeWidth": 1,
                "strokeStyle": "solid",
                "roughness": 1,
                "opacity": 100,
                "groupIds": [],
                "frameId": null,
                "roundness": null,
                "seed": seed + 5,
                "version": 1,
                "versionNonce": seed + 6,
                "isDeleted": false,
                "boundElements": [],
                "updated": 1,
                "link": null,
                "locked": false,
                "fontSize": 14,
                "fontFamily": 1,
                "text": label,
                "textAlign": "left",
                "verticalAlign": "top",
                "containerId": null,
                "originX": "left",
                "originY": "top",
                "baseline": 12,
                "lineHeight": 1.25
            }));
        }
    }
    Ok(elements)
}


pub(crate) fn slide_html(slide: &Slide, index: usize) -> String {
    let archetype = SlideArchetype::ALL[index % SlideArchetype::ALL.len()];
    let subtitle = slide.subtitle.trim();
    let stat = slide.stat.trim();
    let stat_label = slide.stat_label.trim();
    let kicker = slide.kicker.trim();
    let bullets: Vec<&str> = slide
        .bullets
        .iter()
        .map(|bullet| bullet.trim())
        .filter(|bullet| !bullet.is_empty())
        .collect();
    let body = match archetype {
        SlideArchetype::HeroClaim => {
            let mut lines = Vec::new();
            if !kicker.is_empty() {
                lines.push(kicker.to_string());
            }
            if !subtitle.is_empty() {
                lines.push(subtitle.to_string());
            }
            if !stat.is_empty() {
                lines.push(format!("{stat} {stat_label}"));
            }
            lines.extend(bullets.iter().map(|bullet| (*bullet).to_string()));
            lines.join("\n")
        }
        SlideArchetype::TwoColumnContrast => {
            let midpoint = (bullets.len() + 1) / 2;
            let mut left = Vec::new();
            let mut right = Vec::new();
            if !subtitle.is_empty() {
                left.push(subtitle.to_string());
            }
            for (offset, bullet) in bullets.iter().enumerate() {
                if offset < midpoint {
                    left.push((*bullet).to_string());
                } else {
                    right.push((*bullet).to_string());
                }
            }
            format!("{}\n||\n{}", left.join("\n"), right.join("\n"))
        }
        SlideArchetype::DataMetric => {
            let mut lines = vec![if stat.is_empty() { "—".to_string() } else { stat.to_string() }];
            if !stat_label.is_empty() {
                lines.push(stat_label.to_string());
            }
            if !subtitle.is_empty() {
                lines.push(subtitle.to_string());
            }
            lines.extend(bullets.iter().map(|bullet| (*bullet).to_string()));
            lines.join("\n")
        }
        SlideArchetype::ComparisonTable => {
            let mut lines = vec!["Metric | Detail".to_string()];
            if !stat.is_empty() {
                lines.push(format!("{} | {}", stat_label, stat));
            }
            for bullet in bullets {
                if bullet.contains('|') {
                    lines.push(bullet.to_string());
                } else {
                    lines.push(format!("Detail | {bullet}"));
                }
            }
            lines.join("\n")
        }
        SlideArchetype::QuoteCallout => {
            let quote = bullets
                .first()
                .copied()
                .or_else(|| (!subtitle.is_empty()).then_some(subtitle))
                .unwrap_or("—");
            let attribution = if !stat_label.is_empty() {
                stat_label
            } else if !kicker.is_empty() {
                kicker
            } else {
                "Source"
            };
            format!("{quote}\n{attribution}")
        }
        SlideArchetype::TimelineSteps => {
            let mut lines = Vec::new();
            if !subtitle.is_empty() {
                lines.push(subtitle.to_string());
            }
            lines.extend(bullets.iter().map(|bullet| (*bullet).to_string()));
            lines.join("\n")
        }
    };
    render_slide_archetype(archetype, &slide.title, &body)
}

// These studios insert HTML into the application DOM. Rebuild approved tags
// and inline styles without event handlers, resource loads or global styles.
// Images are allowed only when they carry an in-app capture or an inline data

pub(crate) fn sanitize_html(html: &str, artwork: bool) -> String {
    const TEXT_TAGS: &[&str] = &[
        "h1",
        "h2",
        "h3",
        "h4",
        "p",
        "ul",
        "ol",
        "li",
        "blockquote",
        "em",
        "i",
        "b",
        "strong",
        "span",
        "br",
        "sup",
        "sub",
        "a",
        "table",
        "thead",
        "tbody",
        "tr",
        "th",
        "td",
        "figure",
        "figcaption",
    ];
    const ART_TAGS: &[&str] = &[
        "div", "main", "section", "article", "header", "footer", "aside", "small", "hr", "figure", "figcaption", "img",
    ];
    let mut output = String::new();
    let mut rest = html;
    while let Some((text, tail)) = rest.split_once('<') {
        output.push_str(text);
        let Some((tag, tail)) = tail.split_once('>') else {
            output.push_str("&lt;");
            rest = tail;
            break;
        };
        rest = tail;
        let tag = tag.trim();
        let (closing, tag) = tag
            .strip_prefix('/')
            .map_or((false, tag), |tag| (true, tag.trim()));
        let name_end = tag
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(tag.len());
        let name = tag[..name_end].to_ascii_lowercase();
        if !closing && matches!(name.as_str(), "script" | "style" | "iframe" | "object") {
            let close = format!("</{name}>");
            if let Some(end) = rest.to_ascii_lowercase().find(&close) {
                rest = &rest[end + close.len()..];
            }
            continue;
        }
        if !closing && name == "img" {
            // `<img>` is a void element: emit it only when it has an approved
            // source, and never copy arbitrary attributes. Both prose documents
            // and inline artwork may show a capture; every other attribute
            // (event handlers, sizes, remote sources) is dropped.
            let attrs = tag[name_end..].trim();
            let source = quoted_attribute(attrs, "src")
                .map(str::trim)
                .filter(|source| {
                    (source.starts_with("capture://")
                        || source.starts_with("data:image/png;base64,")
                        || source.starts_with("data:image/jpeg;base64,"))
                        && source.chars().all(|c| {
                            c.is_ascii_alphanumeric() || "+/-_:;,=" .contains(c)
                        })
                });
            if let Some(source) = source {
                output.push_str(&format!(r#"<img src="{source}""#));
                if let Some(alt) = quoted_attribute(attrs, "alt") {
                    output.push_str(&format!(r#" alt="{}""#, escape_attribute(alt)));
                }
                output.push('>');
            }
            continue;
        }
        if !TEXT_TAGS.contains(&name.as_str()) && !(artwork && ART_TAGS.contains(&name.as_str())) {
            continue;
        }
        if closing {
            output.push_str(&format!("</{name}>"));
            continue;
        }
        let attrs = tag[name_end..].trim();
        output.push_str(&format!("<{name}"));
        if artwork {
            if let Some(style) = quoted_attribute(attrs, "style") {
                let style = safe_style(style);
                if !style.is_empty() {
                    output.push_str(&format!(r#" style="{style}""#));
                }
            }
        } else if name == "a" {
            if let Some(url) =
                quoted_attribute(attrs, "href").and_then(|url| url::Url::parse(url).ok())
            {
                if matches!(url.scheme(), "https" | "http") {
                    output.push_str(&format!(
                        r#" href="{}" rel="noopener noreferrer""#,
                        crate::commands::escape_doc_html(url.as_str())
                    ));
                }
            }
        }
        output.push('>');
    }
    output.push_str(rest);
    output
}

/// Read one quoted attribute from a tag's attribute string. Scans every
/// attribute (with a name boundary) so `alt` is found after `src`, and ignores
/// attributes that merely start with the requested name (e.g. `srcset`).
pub(crate) fn quoted_attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attributes;
    loop {
        let at = rest.find(name)?;
        let before = rest[..at].chars().next_back();
        let after = &rest[at + name.len()..];
        if before.map_or(true, |c| c.is_ascii_whitespace()) {
            let value = after.trim_start();
            if let Some(value) = value.strip_prefix('=') {
                let value = value.trim_start();
                let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
                return value[1..].split_once(quote).map(|(value, _)| value);
            }
        }
        rest = after;
    }
}

/// Normalize and HTML-escape a raw attribute value. Entities in the source are
/// decoded first, then only the four quote-breaking characters are escaped, so
/// `&quot;` does not survive as a literal `&amp;quot;` in the rendered alt text.
pub(super) fn escape_attribute(text: &str) -> String {
    let decoded = text
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let mut out = String::with_capacity(decoded.len());
    for c in decoded.chars() {
        match c {
            '"' => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Replace every `src="capture://<id>"` with the captured image as an inline
/// `data:<mime>;base64,` URL (PNG, JPEG, WebP, GIF) so the artifact is self-contained wherever it
/// renders (Docs, Slides, Design and the native .docx writer). A capture that
/// cannot be read is replaced by its alt text so no broken image is persisted.
pub(super) fn resolve_captures_in_html(app: &AppHandle, html: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    const PREFIX: &str = "src=\"capture://";
    let mut output = String::with_capacity(html.len());
    let mut cursor = 0;
    while let Some(found) = html[cursor..].find(PREFIX) {
        let start = cursor + found;
        let Some(tag_start) = html[..start].rfind("<img") else {
            break;
        };
        if html[tag_start..start].contains('>') {
            break;
        }
        let Some(tag_end) = html[start..].find('>').map(|at| start + at) else {
            break;
        };
        let after = &html[start + PREFIX.len()..];
        let Some(end) = after.find('"') else {
            break;
        };
        let capture_id = &after[..end];
        let tag = &html[tag_start..tag_end + 1];
        output.push_str(&html[cursor..tag_start]);
        match browser::load_capture_image(app, capture_id) {
            Ok((bytes, mime_type)) => {
                // Keep any other approved attribute (e.g. `alt`) by rebuilding
                // the tag around its new source.
                output.push_str(&format!(r#"<img src="data:{};base64,{}""#, mime_type, STANDARD.encode(bytes)));
                if let Some(alt) = quoted_attribute(tag, "alt") {
                    output.push_str(&format!(r#" alt="{alt}""#));
                }
                output.push('>');
            }
            Err(_) => {
                let alt = quoted_attribute(tag, "alt").map(str::trim).filter(|alt| !alt.is_empty());
                if let Some(alt) = alt {
                    output.push_str(&format!("<p>{alt}</p>"));
                }
            }
        }
        cursor = tag_end + 1;
    }
    output.push_str(&html[cursor..]);
    output
}

fn safe_style(css: &str) -> String {
    const PROPERTIES: &[&str] = &[
        "width",
        "min-width",
        "max-width",
        "height",
        "min-height",
        "max-height",
        "box-sizing",
        "background",
        "background-color",
        "color",
        "opacity",
        "display",
        "overflow",
        "overflow-wrap",
        "padding",
        "padding-top",
        "padding-bottom",
        "padding-left",
        "padding-right",
        "margin",
        "margin-top",
        "margin-bottom",
        "margin-left",
        "margin-right",
        "gap",
        "row-gap",
        "column-gap",
        "flex",
        "flex-direction",
        "flex-wrap",
        "flex-grow",
        "flex-shrink",
        "justify-content",
        "align-items",
        "align-self",
        "grid-template-columns",
        "grid-template-rows",
        "border",
        "border-radius",
        "border-top",
        "border-left",
        "border-bottom",
        "border-right",
        "box-shadow",
        "font-family",
        "font-weight",
        "font-size",
        "font-style",
        "line-height",
        "letter-spacing",
        "text-align",
        "text-transform",
        "text-decoration",
        "white-space",
    ];
    css.split(';')
        .filter_map(|rule| {
            let (property, value) = rule.split_once(':')?;
            let property = property.trim().to_ascii_lowercase();
            let value = value.trim();
            let lower = value.to_ascii_lowercase();
            if !PROPERTIES.contains(&property.as_str())
                || ["url", "image", "attr", "expression", "var("]
                    .iter()
                    .any(|token| lower.contains(token))
                || !value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " #%.,+-()/_'".contains(c))
                || value.contains("/*")
            {
                return None;
            }
            Some(format!("{property}:{value}"))
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Approximate plain-text word count for a document: drop `<script>`/`<style>`
/// bodies and every HTML tag, replace a handful of entities with spaces, then
/// split on whitespace. Deliberately not a full HTML parser — it only needs to
/// be close enough to steer the model's pacing.
pub(crate) fn plain_text_word_count(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    let mut text = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(open) = lower[cursor..].find('<').map(|at| cursor + at) {
        text.push_str(&html[cursor..open]);
        // A tag separates words: `<h1>Title</h1><p>Body</p>` must count as two
        // words, not the run-together `TitleBody`.
        text.push(' ');
        let Some(close) = lower[open..].find('>').map(|at| open + at) else {
            // Unterminated `<`: keep the rest verbatim instead of duplicating it.
            cursor = open;
            break;
        };
        let tag_end = close + 1;
        let raw_tag = lower[open + 1..close].trim_start();
        let is_closing = raw_tag.starts_with('/');
        let tag_name = raw_tag
            .trim_start_matches('/')
            .split(|c: char| c.is_ascii_whitespace())
            .next()
            .unwrap_or_default();
        // Drop `<script>`/`<style>` bodies so CSS and JS never count as prose.
        let skip_to = if !is_closing && matches!(tag_name, "script" | "style") {
            let closing = if tag_name == "script" { "</script" } else { "</style" };
            lower[tag_end..]
                .find(closing)
                .and_then(|at| {
                    let body_end = tag_end + at;
                    lower[body_end..].find('>').map(|gt| body_end + gt + 1)
                })
                .unwrap_or(lower.len())
        } else {
            tag_end
        };
        cursor = skip_to.max(tag_end);
    }
    text.push_str(&html[cursor.min(html.len())..]);
    let text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    text.split_whitespace().count()
}


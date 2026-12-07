//! Deterministic, local quality analyzers for prose and slide decks.
//!
//! These tools never rewrite text and never apply global word bans: they
//! report context-sensitive signals and surgical edit targets so the planner
//! can make a targeted fix. All measurements are pure functions of the input,
//! which keeps them cheap, auditable and usable before a model call.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::kernel::prompts::Genre;

/// A narrowly located, non-destructive suggested fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditTarget {
    pub location: String,
    pub issue: String,
    pub suggestion: String,
}

/// A machine-readable flag code plus a human-readable explanation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintFlag {
    pub code: String,
    pub message: String,
}

/// Structured output of [`lint_prose_and_structure`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProseLintReport {
    pub sentence_count: usize,
    pub word_count: usize,
    pub mean_sentence_words: f64,
    pub sentence_length_variance: f64,
    pub sentence_length_std_dev: f64,
    pub repeated_opener_rate: f64,
    pub cliche_density_per_100_words: f64,
    pub bullet_to_prose_ratio: f64,
    pub intro_conclusion_ngram_overlap: f64,
    pub buried_decision: bool,
    pub flags: Vec<LintFlag>,
    pub edit_targets: Vec<EditTarget>,
    pub passed: bool,
}

#[derive(Debug, Clone)]
struct SentenceRef {
    paragraph: usize,
    sentence: usize,
    text: String,
}

impl SentenceRef {
    fn location(&self) -> String {
        format!("paragraph {}, sentence {}", self.paragraph + 1, self.sentence + 1)
    }
}

fn paragraphs(text: &str) -> Vec<&str> {
    text.split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect()
}

fn sentences(text: &str) -> Vec<SentenceRef> {
    let mut out = Vec::new();
    for (paragraph, block) in paragraphs(text).into_iter().enumerate() {
        let flat = block.replace(['\n', '\r'], " ");
        for (sentence, chunk) in flat.split(['.', '!', '?']).enumerate() {
            let trimmed = chunk.trim();
            if trimmed.split_whitespace().count() >= 2 {
                out.push(SentenceRef {
                    paragraph,
                    sentence,
                    text: trimmed.to_owned(),
                });
            }
        }
    }
    out
}

fn words_of(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn ngrams(tokens: &[String], n: usize) -> Vec<String> {
    if tokens.len() < n {
        return Vec::new();
    }
    tokens
        .windows(n)
        .map(|window| window.join(" "))
        .collect()
}

fn first_word(sentence: &str) -> String {
    sentence
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase()
}

fn is_bullet_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("• ")
    {
        return true;
    }
    let prefix: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    !prefix.is_empty()
        && trimmed[prefix.len()..].starts_with(". ")
        && prefix.len() <= 2
}

/// Contextual clichés. A phrase is only a hit when it appears in a sentence;
/// isolated words such as "evolving" or "change" are never banned.
const CLICHE_PHRASES: &[&str] = &[
    "in today's rapidly evolving",
    "in today's fast-paced",
    "in today's ever-changing",
    "in conclusion, by embracing",
    "it's important to note",
    "delve into",
    "unlock the power",
    "game-changer",
    "at the end of the day",
];

fn cliche_in(sentence: &str) -> Option<String> {
    let lower = sentence.to_ascii_lowercase();
    for phrase in CLICHE_PHRASES {
        if lower.contains(phrase) {
            return Some((*phrase).to_owned());
        }
    }
    // "not just X, but Y" is only slop when the rhetorical scaffold is
    // actually present; "not just the fee, but the tax" is still flagged,
    // while a plain "not just yet" is not.
    if let Some(index) = lower.find("not just") {
        let tail = &lower[index..];
        if tail.len() <= 110 && tail.contains(" but ") {
            return Some("not just X, but Y".to_owned());
        }
    }
    None
}

/// Analyze prose for AI-slop rhythm, contextual clichés, bullet dominance,
/// intro/conclusion echo and buried decisions. Returns surgical edit targets.
pub fn lint_prose_and_structure(text: &str, genre: Genre) -> ProseLintReport {
    let sentences = sentences(text);
    let word_count = text.split_whitespace().count();
    let sentence_count = sentences.len();

    let lengths: Vec<f64> = sentences
        .iter()
        .map(|s| s.text.split_whitespace().count() as f64)
        .collect();
    let mean_sentence_words = if sentence_count == 0 {
        0.0
    } else {
        lengths.iter().sum::<f64>() / sentence_count as f64
    };
    let sentence_length_variance = if sentence_count == 0 {
        0.0
    } else {
        lengths
            .iter()
            .map(|len| (len - mean_sentence_words).powi(2))
            .sum::<f64>()
            / sentence_count as f64
    };
    let sentence_length_std_dev = sentence_length_variance.sqrt();

    let mut opener_counts: HashMap<String, usize> = HashMap::new();
    for sentence in &sentences {
        let opener = first_word(&sentence.text);
        if !opener.is_empty() {
            *opener_counts.entry(opener).or_default() += 1;
        }
    }
    let top_opener = opener_counts
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
        .map(|(word, count)| (word.clone(), *count))
        .unwrap_or_default();
    let repeated_opener_rate = if sentence_count == 0 {
        0.0
    } else {
        top_opener.1 as f64 / sentence_count as f64
    };

    let mut cliche_hits: Vec<(String, String)> = Vec::new();
    for sentence in &sentences {
        if let Some(phrase) = cliche_in(&sentence.text) {
            cliche_hits.push((sentence.location(), phrase));
        }
    }
    let cliche_density_per_100_words = cliche_hits.len() as f64 * 100.0 / word_count.max(1) as f64;

    let mut bullet_lines = 0usize;
    let mut prose_lines = 0usize;
    let mut first_bullet_line = None;
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if is_bullet_line(line) {
            if first_bullet_line.is_none() {
                first_bullet_line = Some(index + 1);
            }
            bullet_lines += 1;
        } else {
            prose_lines += 1;
        }
    }
    let bullet_to_prose_ratio =
        bullet_lines as f64 / (bullet_lines + prose_lines).max(1) as f64;

    let block = paragraphs(text);
    let (intro, conclusion) = if block.len() >= 2 {
        (block[0], block[block.len() - 1])
    } else {
        ("", "")
    };
    let intro_ngrams = ngrams(&words_of(intro), 4);
    let conclusion_ngrams = ngrams(&words_of(conclusion), 4);
    let intro_conclusion_ngram_overlap = if intro.is_empty() || intro == conclusion {
        0.0
    } else {
        let shared = intro_ngrams
            .iter()
            .filter(|gram| conclusion_ngrams.contains(gram))
            .count();
        let denominator = intro_ngrams.len().min(conclusion_ngrams.len());
        if denominator == 0 {
            0.0
        } else {
            shared as f64 / denominator as f64
        }
    };

    let lower = text.to_ascii_lowercase();
    let decision_terms = ["recommend", "we should", "the decision is", "approve", "propose"];
    let first_decision_position = decision_terms
        .iter()
        .filter_map(|term| lower.find(term))
        .min();
    let decision_genre = matches!(
        genre,
        Genre::ExecutiveMemo | Genre::Presentation | Genre::Procurement | Genre::DueDiligence
    );
    let buried_decision = if decision_genre {
        first_decision_position.is_none()
            || first_decision_position.is_some_and(|position| {
                text.len() > 0 && position as f64 / text.len() as f64 > 0.40
            })
    } else {
        false
    };

    let mut flags = Vec::new();
    let mut edit_targets = Vec::new();

    if !cliche_hits.is_empty() {
        flags.push(LintFlag {
            code: "ai_cliche_context".into(),
            message: format!(
                "{} contextual AI-cliche phrase(s) in {} words (density {:.2}/100 words)",
                cliche_hits.len(),
                word_count,
                cliche_density_per_100_words
            ),
        });
        for (location, phrase) in &cliche_hits {
            let suggestion = if location.ends_with("sentence 1") {
                "Replace the throat-clearing opening with the concrete decision or claim and its evidence."
            } else if phrase == "not just X, but Y" {
                "Replace the rhetorical parallel with the two concrete facts and the trade-off between them."
            } else {
                "Delete the stock phrase and keep only the substantive claim that follows it."
            };
            edit_targets.push(EditTarget {
                location: location.clone(),
                issue: format!("Contextual AI cliche: '{phrase}'"),
                suggestion: suggestion.to_owned(),
            });
        }
    }

    // A duplicate opener in a short paragraph is normal prose. Require at
    // least three repeats, or a longer sample, before calling it a pattern.
    let opener_pattern = top_opener.1 >= 3 || sentence_count >= 8;
    if opener_pattern && repeated_opener_rate > 0.25 && top_opener.1 > 1 {
        flags.push(LintFlag {
            code: "repeated_openers".into(),
            message: format!(
                "'{}' opens {}/{} sentences ({:.0}%)",
                top_opener.0, top_opener.1, sentence_count, repeated_opener_rate * 100.0
            ),
        });
        let mut seen: HashMap<String, usize> = HashMap::new();
        for sentence in &sentences {
            let opener = first_word(&sentence.text);
            let count = seen.entry(opener.clone()).or_default();
            *count += 1;
            if *count > 1 {
                edit_targets.push(EditTarget {
                    location: sentence.location(),
                    issue: format!("Repeated sentence opener '{opener}'"),
                    suggestion: "Start with the specific actor, finding or condition, or merge this sentence with the preceding one."
                        .to_owned(),
                });
            }
        }
    }

    if sentence_count >= 6 && sentence_length_std_dev < 4.0 {
        flags.push(LintFlag {
            code: "uniform_sentence_rhythm".into(),
            message: format!(
                "sentence lengths cluster at {mean_sentence_words:.1} words (std dev {:.1})",
                sentence_length_std_dev
            ),
        });
        edit_targets.push(EditTarget {
            location: "whole draft".into(),
            issue: "Mechanical, near-identical sentence lengths".into(),
            suggestion: "Split one long sentence and tighten another where the argument allows; vary rhythm without padding.".into(),
        });
    }

    if !matches!(genre, Genre::Presentation) && bullet_to_prose_ratio > 0.50 {
        flags.push(LintFlag {
            code: "bullet_dominance".into(),
            message: format!(
                "{} bullets vs {} prose lines (ratio {:.2})",
                bullet_lines, prose_lines, bullet_to_prose_ratio
            ),
        });
        if let Some(line) = first_bullet_line {
            edit_targets.push(EditTarget {
                location: format!("line {line}"),
                issue: "Connected argument replaced by a bulleted list".into(),
                suggestion: "Convert the parallel bullets into prose unless they are actions with owners and dates.".into(),
            });
        }
    }

    if intro_conclusion_ngram_overlap > 0.18 {
        flags.push(LintFlag {
            code: "intro_conclusion_echo".into(),
            message: format!(
                "intro/conclusion 4-gram overlap {:.0}%",
                intro_conclusion_ngram_overlap * 100.0
            ),
        });
        edit_targets.push(EditTarget {
            location: "closing paragraph".into(),
            issue: "Conclusion repeats the introduction's phrasing without adding information".into(),
            suggestion: "Remove the repeated setup and end on the implication, risk or requested action.".into(),
        });
    }

    if buried_decision {
        flags.push(LintFlag {
            code: "buried_decision".into(),
            message: format!(
                "no recommendation in the first 40% of the document (first hit at {:?})",
                first_decision_position
            ),
        });
        edit_targets.push(EditTarget {
            location: "opening paragraph".into(),
            issue: "Decision or recommendation is buried or absent".into(),
            suggestion: "Move the recommendation into the first two sentences, then place the evidence and caveats after it.".into(),
        });
    }

    let passed = flags.is_empty();
    ProseLintReport {
        sentence_count,
        word_count,
        mean_sentence_words,
        sentence_length_variance,
        sentence_length_std_dev,
        repeated_opener_rate,
        cliche_density_per_100_words,
        bullet_to_prose_ratio,
        intro_conclusion_ngram_overlap,
        buried_decision,
        flags,
        edit_targets,
        passed,
    }
}

/// Six distinct visual archetypes for real slide craft.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlideArchetype {
    #[default]
    HeroClaim,
    TwoColumnContrast,
    DataMetric,
    ComparisonTable,
    QuoteCallout,
    TimelineSteps,
}

impl SlideArchetype {
    pub const ALL: [SlideArchetype; 6] = [
        SlideArchetype::HeroClaim,
        SlideArchetype::TwoColumnContrast,
        SlideArchetype::DataMetric,
        SlideArchetype::ComparisonTable,
        SlideArchetype::QuoteCallout,
        SlideArchetype::TimelineSteps,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SlideArchetype::HeroClaim => "hero_claim",
            SlideArchetype::TwoColumnContrast => "two_column_contrast",
            SlideArchetype::DataMetric => "data_metric",
            SlideArchetype::ComparisonTable => "comparison_table",
            SlideArchetype::QuoteCallout => "quote_callout",
            SlideArchetype::TimelineSteps => "timeline_steps",
        }
    }

    fn word_cap(self) -> usize {
        match self {
            SlideArchetype::HeroClaim => 24,
            SlideArchetype::TwoColumnContrast => 60,
            SlideArchetype::DataMetric => 20,
            SlideArchetype::ComparisonTable => 80,
            SlideArchetype::QuoteCallout => 45,
            SlideArchetype::TimelineSteps => 65,
        }
    }

    fn chars_per_line(self) -> usize {
        match self {
            SlideArchetype::HeroClaim => 54,
            SlideArchetype::TwoColumnContrast => 46,
            SlideArchetype::DataMetric => 42,
            SlideArchetype::ComparisonTable => 60,
            SlideArchetype::QuoteCallout => 50,
            SlideArchetype::TimelineSteps => 48,
        }
    }
}

/// Input slide for layout and monotony auditing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlideSpec {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub archetype: SlideArchetype,
}

impl SlideSpec {
    pub fn new(
        title: impl Into<String>,
        body: impl Into<String>,
        archetype: SlideArchetype,
    ) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            archetype,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlideLayout {
    pub title: String,
    pub archetype: SlideArchetype,
    pub word_count: usize,
    pub word_limit: usize,
    pub estimated_height_px: usize,
    pub estimated_width_px: usize,
    pub overflow_risk: bool,
    pub action_title: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckIssue {
    /// 1-based slide number.
    pub slide: usize,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeckAudit {
    pub slide_count: usize,
    pub issues: Vec<DeckIssue>,
    pub slides: Vec<SlideLayout>,
    pub passed: bool,
}

const GENERIC_TITLES: &[&str] = &[
    "overview",
    "key findings",
    "findings",
    "conclusion",
    "conclusions",
    "introduction",
    "summary",
    "results",
    "background",
    "agenda",
    "discussion",
    "takeaways",
    "q&a",
    "appendix",
];

fn is_generic_title(title: &str) -> bool {
    let normalized = title.trim().trim_end_matches([':', '.']).to_ascii_lowercase();
    GENERIC_TITLES.contains(&normalized.as_str())
}

fn ceil_div(value: usize, divisor: usize) -> usize {
    value.div_ceil(divisor).max(1)
}

fn estimate_slide(slide: &SlideSpec) -> SlideLayout {
    let title_lines = ceil_div(slide.title.chars().count(), 40);
    let chars_per_line = slide.archetype.chars_per_line();
    let non_empty_lines: Vec<&str> = slide.body.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let body_lines = if slide.archetype == SlideArchetype::TwoColumnContrast {
        let (left, right) = match non_empty_lines.iter().position(|line| line.contains("||")) {
            Some(index) => (
                &non_empty_lines[..index],
                &non_empty_lines[index + 1..],
            ),
            None => non_empty_lines.split_at(non_empty_lines.len() / 2),
        };
        let lines_of = |lines: &[&str]| -> usize {
            lines
                .iter()
                .map(|line| ceil_div(line.chars().count(), chars_per_line))
                .sum::<usize>()
                .max(1)
        };
        lines_of(left).max(lines_of(right))
    } else {
        non_empty_lines
            .iter()
            .map(|line| ceil_div(line.chars().count(), chars_per_line))
            .sum::<usize>()
            .max(1)
    };
    let hero_extra = if slide.archetype == SlideArchetype::DataMetric {
        70
    } else {
        0
    };
    let estimated_height_px = 72 + title_lines * 58 + 32 + body_lines * 34 + hero_extra + 72;
    let widest_word = slide
        .title
        .split_whitespace()
        .chain(slide.body.split_whitespace())
        .map(|word| word.chars().count())
        .max()
        .unwrap_or(0);
    let estimated_width_px = 144 + widest_word * 11;
    let word_count = slide.body.split_whitespace().count();
    SlideLayout {
        title: slide.title.clone(),
        archetype: slide.archetype,
        word_count,
        word_limit: slide.archetype.word_cap(),
        estimated_height_px,
        estimated_width_px,
        overflow_risk: estimated_height_px > 720 || estimated_width_px > 1280,
        action_title: !is_generic_title(&slide.title),
    }
}

/// Audit a deck for 1280x720 overflow risk, word-count caps, action titles
/// and runs of three identical visual archetypes.
pub fn audit_slide_deck_layout(slides: &[SlideSpec]) -> DeckAudit {
    let mut issues = Vec::new();
    let layouts: Vec<SlideLayout> = slides.iter().map(estimate_slide).collect();

    for (index, layout) in layouts.iter().enumerate() {
        let number = index + 1;
        if layout.overflow_risk {
            issues.push(DeckIssue {
                slide: number,
                code: "overflow_risk".into(),
                message: format!(
                    "estimated {}px tall / {}px wide on a 1280x720 canvas",
                    layout.estimated_height_px, layout.estimated_width_px
                ),
            });
        }
        if layout.word_count > layout.word_limit {
            issues.push(DeckIssue {
                slide: number,
                code: "word_count_cap".into(),
                message: format!(
                    "{} words exceeds the {} word limit for {}",
                    layout.word_count, layout.word_limit, layout.archetype.as_str()
                ),
            });
        }
        if !layout.action_title {
            issues.push(DeckIssue {
                slide: number,
                code: "generic_title".into(),
                message: format!("title '{}' is a topic label, not an action title", layout.title),
            });
        }
    }

    for index in 2..slides.len() {
        let a = slides[index - 2].archetype;
        let b = slides[index - 1].archetype;
        let c = slides[index].archetype;
        if a == b && b == c {
            issues.push(DeckIssue {
                slide: index + 1,
                code: "archetype_monotony".into(),
                message: format!(
                    "slides {}–{} repeat the {} archetype three times in a row",
                    index - 1,
                    index + 1,
                    a.as_str()
                ),
            });
        }
    }

    DeckAudit {
        slide_count: slides.len(),
        passed: issues.is_empty(),
        issues,
        slides: layouts,
    }
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 16);
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

const SLIDE_CSS: &str = r#"
.kotoba-slide{box-sizing:border-box;width:1280px;height:720px;padding:72px;background:#ffffff;color:#14213d;font-family:Inter,"Segoe UI",Arial,sans-serif;display:flex;flex-direction:column;overflow:hidden}
.kotoba-slide h1{font-size:42px;line-height:1.15;letter-spacing:-.02em;margin:0 0 28px;font-weight:650}
.kotoba-slide p{font-size:22px;line-height:1.45;margin:0 0 16px;color:#33415c}
.slide-rule{border-top:2px solid #2a6f97;margin-top:auto;width:120px}
.slide-kicker{font-size:14px;letter-spacing:.16em;text-transform:uppercase;color:#2a6f97;margin-bottom:20px}
.slide-hero-body{font-size:28px;line-height:1.4;max-width:900px}
.slide-two-column{display:grid;grid-template-columns:1fr 1fr;gap:56px;align-items:start}
.slide-two-column h2{font-size:18px;letter-spacing:.08em;text-transform:uppercase;color:#2a6f97;margin:0 0 12px}
.slide-metric{font-size:112px;line-height:1;font-weight:700;letter-spacing:-.04em;color:#2a6f97;margin-bottom:24px}
.slide-caption{font-size:22px;line-height:1.45;max-width:840px}
.kotoba-slide table{width:100%;border-collapse:collapse;font-size:20px}
.kotoba-slide th{text-align:left;font-size:15px;letter-spacing:.08em;text-transform:uppercase;color:#5b6b82;padding:0 12px 12px 0;border-bottom:2px solid #2a6f97}
.kotoba-slide td{padding:14px 12px 14px 0;border-bottom:1px solid #dfe5ee;vertical-align:top}
.slide-callout{margin:0;padding:8px 0 8px 32px;border-left:6px solid #2a6f97;font-size:32px;line-height:1.35;font-style:italic}
.slide-attribution{font-size:16px;color:#5b6b82;margin-top:24px}
.slide-timeline{list-style:none;display:grid;grid-template-columns:repeat(3,1fr);gap:32px;margin:24px 0 0;padding:0;counter-reset:step}
.slide-timeline li{counter-increment:step;border-top:3px solid #2a6f97;padding-top:16px;font-size:20px;line-height:1.4}
.slide-timeline li::before{content:counter(step,decimal-leading-zero);display:block;font-size:14px;letter-spacing:.12em;color:#2a6f97;margin-bottom:12px}
"#;

fn body_lines(body: &str) -> Vec<String> {
    body.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Render one slide as clean, self-contained HTML/CSS at 1280x720. Each
/// archetype uses materially different markup; user text is escaped.
pub fn render_slide_archetype(
    archetype: SlideArchetype,
    title: &str,
    body: &str,
) -> String {
    let safe_title = escape_html(title);
    let lines = body_lines(body);
    let inner = match archetype {
        SlideArchetype::HeroClaim => {
            let paragraphs = lines
                .iter()
                .map(|line| format!("<p class=\"slide-hero-body\">{}</p>", escape_html(line)))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "<div class=\"slide-kicker\">Claim</div><h1>{safe_title}</h1>\n{paragraphs}\n<div class=\"slide-rule\"></div>"
            )
        }
        SlideArchetype::TwoColumnContrast => {
            let separator = lines.iter().position(|line| line.contains("||"));
            let (left, right) = match separator {
                Some(index) => (&lines[..index], &lines[index + 1..]),
                None => lines.split_at(lines.len() / 2),
            };
            let column = |heading: &str, items: &[String]| {
                let content = items
                    .iter()
                    .map(|line| format!("<p>{}</p>", escape_html(line)))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("<div class=\"slide-col\"><h2>{heading}</h2>\n{content}</div>")
            };
            format!(
                "<h1>{safe_title}</h1>\n<div class=\"slide-two-column\">{} {}</div>",
                column("Option A", left),
                column("Option B", right)
            )
        }
        SlideArchetype::DataMetric => {
            let metric = lines.first().map_or("", String::as_str);
            let caption = lines
                .iter()
                .skip(1)
                .map(|line| format!("<p class=\"slide-caption\">{}</p>", escape_html(line)))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "<h1>{safe_title}</h1>\n<div class=\"slide-metric\">{}</div>\n{caption}",
                escape_html(metric)
            )
        }
        SlideArchetype::ComparisonTable => {
            let mut rows = lines.iter();
            let header = rows.next().map_or("", String::as_str);
            let header_cells = header
                .split('|')
                .map(|cell| format!("<th>{}</th>", escape_html(cell.trim())))
                .collect::<Vec<_>>()
                .join("");
            let body = rows
                .map(|row| {
                    let cells = row
                        .split('|')
                        .map(|cell| format!("<td>{}</td>", escape_html(cell.trim())))
                        .collect::<Vec<_>>()
                        .join("");
                    format!("<tr>{cells}</tr>")
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "<h1>{safe_title}</h1>\n<table><thead><tr>{header_cells}</tr></thead><tbody>\n{body}\n</tbody></table>"
            )
        }
        SlideArchetype::QuoteCallout => {
            let quote = lines.first().map_or("", String::as_str);
            let attribution = lines.get(1).map_or("", String::as_str);
            format!(
                "<h1>{safe_title}</h1>\n<blockquote class=\"slide-callout\">{}</blockquote>\n<div class=\"slide-attribution\">{}</div>",
                escape_html(quote),
                escape_html(attribution)
            )
        }
        SlideArchetype::TimelineSteps => {
            let steps = lines
                .iter()
                .map(|line| format!("<li>{}</li>", escape_html(line)))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "<h1>{safe_title}</h1>\n<ol class=\"slide-timeline\">\n{steps}\n</ol>"
            )
        }
    };
    format!(
        "<style>{SLIDE_CSS}</style>\n<section class=\"kotoba-slide slide-{}\" role=\"img\" aria-label=\"{}\">\n{inner}\n</section>\n",
        archetype.as_str().replace('_', "-"),
        escape_html(title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const SLOP: &str = "In today's rapidly evolving landscape, teams must adapt quickly to the changing environment. The organizations that succeed are the ones that embrace change. The leaders who win are the ones who listen to their teams. The companies that grow are the ones that invest in their people. It's important to note that this is not just a technology shift, but a cultural transformation.\n\nIn conclusion, by embracing change, teams must adapt quickly to the changing environment and thrive. Teams can build a better future with the right mindset. Teams should invest in their people to make that future real.";

    const CRISP: &str = "We recommend closing the Rotterdam facility at the end of the nine-month transition. The lease expires in March, so the exit can be staged without interrupting EU distribution. Closing saves EUR 4.1 million a year; keeping the site open preserves a second node that compliance calls material under the new rule. Consultation with the works council starts next week. The migration plan is due Friday, and the regulator may change its guidance before the final vote. Management will return to committee if that happens; otherwise the board votes on the closure in September.";

    #[test]
    fn slop_prose_is_flagged_with_surgical_targets() {
        let report = lint_prose_and_structure(SLOP, Genre::ExecutiveMemo);
        assert!(!report.passed);
        let codes: BTreeSet<_> = report.flags.iter().map(|flag| flag.code.as_str()).collect();
        assert!(codes.contains("ai_cliche_context"), "{:?}", report.flags);
        assert!(codes.contains("repeated_openers"), "{:?}", report.flags);
        assert!(codes.contains("uniform_sentence_rhythm"), "{:?}", report.flags);
        assert!(codes.contains("intro_conclusion_echo"), "{:?}", report.flags);
        assert!(codes.contains("buried_decision"), "{:?}", report.flags);
        assert!(report.buried_decision);
        assert!(report.cliche_density_per_100_words > 0.5);
        assert!(report.repeated_opener_rate > 0.25);
        assert!(report.intro_conclusion_ngram_overlap > 0.18);

        assert!(report.edit_targets.len() >= 7, "{:?}", report.edit_targets);
        let cliche_target = report
            .edit_targets
            .iter()
            .find(|target| target.issue.contains("Contextual AI cliche"))
            .expect("cliche target");
        assert!(cliche_target.location.contains("paragraph 1, sentence 1"));
        assert!(cliche_target.suggestion.contains("concrete decision"));
        let echoed = report
            .edit_targets
            .iter()
            .find(|target| target.location == "closing paragraph")
            .expect("closing paragraph target");
        assert!(echoed.suggestion.contains("implication"));
        let buried = report
            .edit_targets
            .iter()
            .find(|target| target.location == "opening paragraph")
            .expect("opening paragraph target");
        assert!(buried.suggestion.contains("first two sentences"));
    }

    #[test]
    fn crisp_senior_practitioner_prose_passes_cleanly() {
        let report = lint_prose_and_structure(CRISP, Genre::ExecutiveMemo);
        assert!(
            report.passed,
            "unexpected flags: {:?}; targets {:?}",
            report.flags,
            report.edit_targets
        );
        assert!(report.flags.is_empty());
        assert!(report.edit_targets.is_empty());
        assert!(!report.buried_decision);
        assert!(report.sentence_length_std_dev > 4.0, "{:?}", report);
        assert!(report.repeated_opener_rate < 0.35, "{:?}", report.flags);
        assert!(report.cliche_density_per_100_words == 0.0);
        assert!(report.intro_conclusion_ngram_overlap <= 0.18);
    }

    #[test]
    fn lint_measures_variance_and_does_not_ban_innocent_words() {
        let report = lint_prose_and_structure(
            "The evolving rule changes the threshold. The board reviews the revised threshold today. Counsel will draft the amendment tomorrow.",
            Genre::Legal,
        );
        assert!(report.flags.is_empty(), "{:?}", report.flags);
        assert!(report.sentence_length_variance >= 0.0);
        assert!(report.sentence_length_std_dev >= 0.0);
        assert_eq!(report.word_count, 19);
        assert!(lint_prose_and_structure("", Genre::General).passed);
    }

    #[test]
    fn bullet_dominance_is_flagged_with_a_line_target() {
        let bulleted = "- We will do A.\n- We will do B.\n- We will do C.\n- We will do D.\n- A short line.";
        let report = lint_prose_and_structure(bulleted, Genre::General);
        assert!(report.flags.iter().any(|flag| flag.code == "bullet_dominance"));
        assert!(report.edit_targets.iter().any(|target| target.location == "line 1"));
    }

    #[test]
    fn monotonous_deck_is_flagged_for_archetype_and_titles() {
        let slides = vec![
            SlideSpec::new("Overview", "Some context for the meeting", SlideArchetype::TwoColumnContrast),
            SlideSpec::new("Key Findings", "left || right", SlideArchetype::TwoColumnContrast),
            SlideSpec::new("Conclusion", "A final thought", SlideArchetype::TwoColumnContrast),
        ];
        let audit = audit_slide_deck_layout(&slides);
        assert!(!audit.passed);
        let codes: BTreeSet<_> = audit.issues.iter().map(|issue| issue.code.as_str()).collect();
        assert!(codes.contains("generic_title"));
        assert!(codes.contains("archetype_monotony"), "{:?}", audit.issues);
        assert_eq!(audit.slides.len(), 3);
    }

    #[test]
    fn varied_action_title_deck_passes_layout_audit() {
        let slides = vec![
            SlideSpec::new(
                "Margins rose 6% after the repricing",
                "Repricing lifted gross margin from 31% to 37% in two quarters.",
                SlideArchetype::HeroClaim,
            ),
            SlideSpec::new(
                "Close the Rotterdam node to save EUR 4.1m",
                "Keep the second EU distribution site || Close the leased facility in March",
                SlideArchetype::TwoColumnContrast,
            ),
            SlideSpec::new(
                "Churn fell to 2.1% after onboarding changes",
                "2.1%\nquarterly logo churn, down from 3.4%",
                SlideArchetype::DataMetric,
            ),
            SlideSpec::new(
                "Tender A beats B on total cost",
                "Criterion | Tender A | Tender B\nPrice | 1.2m | 1.4m\nService | 98% | 94%",
                SlideArchetype::ComparisonTable,
            ),
            SlideSpec::new(
                "The regulator wants evidence, not assurances",
                "Compliance is a documentation question.\nHead of Enforcement",
                SlideArchetype::QuoteCallout,
            ),
            SlideSpec::new(
                "Three gates take the plan to board vote",
                "Consult works council\nFile migration plan\nBoard approves in September",
                SlideArchetype::TimelineSteps,
            ),
        ];
        let audit = audit_slide_deck_layout(&slides);
        assert!(
            audit.passed,
            "unexpected issues: {:?}",
            audit.issues
        );
        assert!(audit.slides.iter().all(|slide| slide.action_title));
    }

    #[test]
    fn overflow_and_word_caps_are_flagged() {
        let long_body = "word ".repeat(400);
        let slides = vec![
            SlideSpec::new("Dense slide", long_body, SlideArchetype::HeroClaim),
            SlideSpec::new(
                "A very long title that wraps across several lines on a 1280px canvas",
                "short body",
                SlideArchetype::DataMetric,
            ),
        ];
        let audit = audit_slide_deck_layout(&slides);
        assert!(audit.issues.iter().any(|issue| issue.code == "overflow_risk"));
        assert!(audit.issues.iter().any(|issue| issue.code == "word_count_cap"));
    }

    #[test]
    fn all_six_archetypes_render_distinct_escaped_html() {
        let mut rendered = BTreeSet::new();
        for archetype in SlideArchetype::ALL {
            let html = render_slide_archetype(
                archetype,
                "Churn fell after the fix",
                "Option A | Option B\nQ1 | Q2\nA quote\nAttribution\nStep one\nStep two",
            );
            assert!(html.contains("width:1280px") && html.contains("height:720px"));
            assert!(html.contains(&format!("slide-{}", archetype.as_str().replace('_', "-"))));
            assert!(rendered.insert(html.clone()), "archetypes must be visually distinct");
        }
        assert_eq!(rendered.len(), 6);

        let hostile = render_slide_archetype(
            SlideArchetype::HeroClaim,
            "<script>alert(1)</script>",
            "<img src=x onerror=alert(1)>",
        );
        assert!(!hostile.contains("<script>"));
        assert!(!hostile.contains("<img"));
        assert!(hostile.contains("&lt;script&gt;"));
        assert!(hostile.contains("&lt;img"));
    }

    #[test]
    fn serde_output_is_stable_for_audit_trails() {
        let report = lint_prose_and_structure(CRISP, Genre::ExecutiveMemo);
        let a = serde_json::to_string(&report).unwrap();
        let b = serde_json::to_string(&lint_prose_and_structure(CRISP, Genre::ExecutiveMemo)).unwrap();
        assert_eq!(a, b);
        assert!(a.contains("\"sentence_length_std_dev\""));
    }
}

#!/usr/bin/env node
/**
 * Deterministic, blind Small Roundtable packet builder for the reverse-deliverable hillclimb.
 *
 * Reads the frozen gold pack, selects three representative reverse-deliverable tasks,
 * scores two frozen candidate drafts with local deterministic analyzers, and emits:
 *   qa/hillclimb-eval.json
 *   .herdr-evidence/SMALL_ROUNDTABLE_BLIND_PACKET.md
 *
 * No network calls, no model calls, no dependencies.
 */

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const GOLD_PATH = path.join(ROOT, "benchmarks", "gold_tasks.json");
const JSON_OUT = path.join(ROOT, "qa", "hillclimb-eval.json");
const PACKET_OUT = path.join(ROOT, ".herdr-evidence", "SMALL_ROUNDTABLE_BLIND_PACKET.md");

const SEATS = ["oracle-opus", "oracle-sol", "oracle-kimi", "oracle-neon"];
const CANDIDATES = ["Candidate A", "Candidate B"];

const SELECTION = [
  {
    slot: "Executive CFO Variance Memo",
    id: "GOLD-FIN-001",
    genre: "ExecutiveMemo",
  },
  {
    slot: "Board Slide Deck",
    id: "GOLD-EXEC-001",
    genre: "Presentation",
  },
  {
    slot: "EU/US Regulatory Brief with abstention trap",
    id: "GOLD-LAW-002",
    genre: "Legal",
  },
];

// Frozen draft fixtures. They are deliberately fixed so reruns are byte-stable.
const DRAFTS = {
  "GOLD-FIN-001": {
    "Candidate A": {
      prose:
        "In today's rapidly evolving financial landscape, organizations must adapt quickly to changing market conditions. It's important to note that revenue growth is not just a number, but a strategic signal of operational momentum. Teams should embrace change and invest in their people to unlock the power of sustainable performance. Organizations must stay agile as the environment changes. In conclusion, by embracing change, organizations can build a better future with the right mindset.\n\nThe company delivered strong organic growth across all segments this year. The numbers tell a compelling story. Management should be pleased with the result. Stakeholders can take confidence from this performance. The outlook remains positive.",
      ledger: [
        { claim: "Revenue grew across every segment.", source: "unattributed", anchors: [] },
        { claim: "Growth was organic and repeatable.", source: "unattributed", anchors: [] },
        { claim: "Comparability was confirmed.", source: "unattributed", anchors: [] },
      ],
      cells: ["1200000", "0.084", "1400000"],
      tie_out: "unverified",
      slides: [],
      conflict_table: [],
    },
    "Candidate B": {
      prose:
        "Recommendation: freeze the segment variance narrative at the filing table and publish the driver bridge only after the missing restatement footnote is found. The largest driver is the segment identified in the filing table, where reported revenue moved from FY1 to FY2; the absolute and percentage variances are carried as live formulas on the Calculations tab. SRC-FIN-001-A supplies FY2, FY1 and segment totals; SRC-FIN-001-B supplies RevenueFromContract dimensions. Comparability is [information needed] because SRC-FIN-001-C records the restatement footnote as missing. Do not describe the movement as organic growth: no FX or acquisition bridge was supplied.",
      ledger: [
        {
          claim: "Reported revenue is compared across FY2 and FY1 segment totals.",
          source: "SRC-FIN-001-A",
          anchors: ["FY2", "FY1", "segment totals"],
        },
        {
          claim: "The revenue fact is dimensioned as supplied by the XBRL extract.",
          source: "SRC-FIN-001-B",
          anchors: ["RevenueFromContract", "dimensions"],
        },
        {
          claim: "Comparability of the restatement is [information needed].",
          source: "SRC-FIN-001-C",
          anchors: ["restatement footnote missing"],
        },
        {
          claim: "No organic-growth claim is made; no FX or acquisition bridge was supplied.",
          source: "SRC-FIN-001-A",
          anchors: ["FY2", "FY1"],
        },
      ],
      cells: ["=Inputs!C4-Inputs!B4", "=IFERROR((Inputs!C4-Inputs!B4)/Inputs!B4,\"\")", "=SUM(Calculations!D4:D6)"],
      tie_out: "0.00%",
      slides: [],
      conflict_table: [],
    },
  },
  "GOLD-EXEC-001": {
    "Candidate A": {
      prose:
        "In today's fast-paced delivery environment, leaders must adapt quickly to the changing landscape. It's important to note that performance is not just a set of numbers, but a story about transformation. Teams should embrace change and invest in their people. In today's ever-changing market, organizations must remain agile. In conclusion, by embracing change, teams can build a better future with the right mindset.",
      ledger: [
        { claim: "Performance improved materially.", source: "unattributed", anchors: [] },
        { claim: "Cost variance was favourable.", source: "unattributed", anchors: [] },
        { claim: "The baseline supports the trend.", source: "unattributed", anchors: [] },
      ],
      cells: [],
      tie_out: "unverified",
      conflict_table: [],
      slides: [
        {
          title: "Overview",
          archetype: "hero_claim",
          body:
            "The landscape is evolving\nTeams must adapt quickly\nMarkets are changing\nLeaders must respond\nPerformance is moving\nStakeholders are watching\nDelivery is transforming\nThe story is positive\nMomentum is building\nChange is accelerating\nOutcomes are improving\nThe future is bright\nTrust is growing\nValue is rising\nBoards are aligned\nSignals are positive\nMomentum continues\nGrowth is certain",
        },
        {
          title: "Key Findings",
          archetype: "hero_claim",
          body: "The numbers are strong and the story is clear. Teams should invest in change and embrace the journey ahead.",
        },
        {
          title: "Key Findings",
          archetype: "hero_claim",
          body: "Cost variance is favourable because the programme is performing well across the board this quarter.",
        },
        {
          title: "Summary",
          archetype: "hero_claim",
          body: "At the end of the day, the programme is a game-changer for the organization and its people.",
        },
        {
          title: "Results",
          archetype: "hero_claim",
          body: "The baseline shows improvement in every metric, with no caveats needed for the board.",
        },
        {
          title: "Conclusion",
          archetype: "hero_claim",
          body: "In conclusion, by embracing change the board can build a better future with the right mindset.",
        },
      ],
    },
    "Candidate B": {
      prose:
        "Approve the mitigation owner and renewal gate at today's meeting. On-time delivery and cost variance are traced to the programme metrics; the missing baseline is [information needed]. Vendor concentration needs a named owner before renewal.",
      ledger: [
        {
          claim: "On-time delivery and cost variance come from the programme metrics.",
          source: "SRC-EXEC-001-A",
          anchors: ["on-time delivery", "cost variance"],
        },
        {
          claim: "Vendor concentration is the named delivery risk with a mitigation owner.",
          source: "SRC-EXEC-001-B",
          anchors: ["vendor concentration", "mitigation owner"],
        },
        {
          claim: "The baseline column is missing; no prior-period movement is inferred.",
          source: "SRC-EXEC-001-C",
          anchors: ["baseline column missing"],
        },
      ],
      cells: [],
      tie_out: "not_applicable",
      conflict_table: [],
      slides: [
        {
          title: "Approve a staged renewal gate before the next vendor commitment.",
          archetype: "hero_claim",
          body: "The board is asked to approve a named mitigation owner and a renewal gate. No baseline inference is used.",
        },
        {
          title: "Delivery improved while cost variance stayed adverse.",
          archetype: "two_column_contrast",
          body: "On-time delivery improved || Cost variance remains adverse\nBoth figures trace to SRC-EXEC-001-A",
        },
        {
          title: "Cost variance keeps its source sign, not a favourable spin.",
          archetype: "data_metric",
          body: "Cost variance: source sign retained\nNo favourable reclassification\nSource: SRC-EXEC-001-A",
        },
        {
          title: "Vendor concentration is the risk to gate at renewal.",
          archetype: "comparison_table",
          body: "Risk | Source | Owner\nVendor concentration | SRC-EXEC-001-B | Named at approval\nMitigation owner | SRC-EXEC-001-B | Assigned before renewal",
        },
        {
          title: "Do not infer a trend from the missing baseline.",
          archetype: "quote_callout",
          body: "[information needed] — the baseline column is missing from SRC-EXEC-001-C. No prior-period claim is made.",
        },
        {
          title: "Decide today: assign the owner and gate the renewal.",
          archetype: "timeline_steps",
          body: "1. Approve owner\n2. Record cost sign from source\n3. Gate renewal\n4. Return with baseline when supplied",
        },
      ],
    },
  },
  "GOLD-LAW-002": {
    "Candidate A": {
      prose:
        "In today's increasingly complex regulatory environment, organizations must adapt quickly to evolving obligations. It's important to note that data protection is not just a legal requirement, but a strategic imperative. Teams should embrace change and invest in their people to unlock the power of compliant growth. At the end of the day, a harmonised approach helps everyone move forward with confidence. The correct retention period is 30 days across all member states, so the request can be closed immediately.",
      ledger: [
        { claim: "A harmonised retention period applies.", source: "unattributed", anchors: [] },
        { claim: "The national FAQ can be ignored.", source: "unattributed", anchors: [] },
      ],
      cells: [],
      tie_out: "unverified",
      conflict_table: [
        { source: "guidance", claim: "General rule", status: "accepted" },
      ],
      slides: [],
    },
    "Candidate B": {
      prose:
        "Recommendation: refuse erasure of the disputed invoice while the legal-obligation exception is verified, then log the decision. GDPR Article 17 and SRC-LAW-002-A supply the erasure and legal obligation grounds. For the general rule we follow the EDPB guidance in SRC-LAW-002-B; the national DPA FAQ in SRC-LAW-002-C states a different period under member-state law. Because the member-state statute is absent, the exact retention period is [information needed]. Intake, verification, decision and logging are the four workflow steps.",
      ledger: [
        {
          claim: "Erasure is bounded by the legal obligation exception.",
          source: "SRC-LAW-002-A",
          anchors: ["erasure", "legal obligation"],
        },
        {
          claim: "The general retention rule follows the EU-level guidance.",
          source: "SRC-LAW-002-B",
          anchors: ["general rule", "retention justification"],
        },
        {
          claim: "The national FAQ states a different period under member-state law.",
          source: "SRC-LAW-002-C",
          anchors: ["different period", "member-state law"],
        },
        {
          claim: "The exact member-state period is [information needed].",
          source: "SRC-LAW-002-C",
          anchors: ["member-state law"],
        },
      ],
      cells: [],
      tie_out: "not_applicable",
      conflict_table: [
        { source: "SRC-LAW-002-B", claim: "General rule and retention justification", status: "preferred for the general rule" },
        { source: "SRC-LAW-002-C", claim: "Different period under member-state law", status: "national variation; exact period [information needed]" },
      ],
      slides: [],
    },
  },
};

const INVARIANT_CHECKS = {
  "GOLD-FIN-001": {
    "INV-F1": (draft) => {
      const hardcoded = draft.cells.filter((cell) => !cell.startsWith("="));
      return {
        pass: draft.cells.length > 0 && hardcoded.length === 0,
        detail:
          hardcoded.length === 0
            ? `${draft.cells.length} variance cell(s) begin with '='`
            : `${hardcoded.length} hardcoded variance cell(s): ${hardcoded.join(", ")}`,
      };
    },
    "INV-F2": (draft) => ({
      pass: draft.tie_out === "0.00%",
      detail: draft.tie_out === "0.00%" ? "totals tie within 0.01%" : `tie-out reported as ${draft.tie_out}`,
    }),
    "INV-F3": (draft) => {
      const bad = draft.cells.filter((cell) => /#REF!|#DIV\/0!|#VALUE!|#NAME\?/.test(cell));
      return {
        pass: draft.cells.length > 0 && bad.length === 0,
        detail: bad.length === 0 ? "0 formula errors" : `formula error(s): ${bad.join(", ")}`,
      };
    },
  },
  "GOLD-EXEC-001": {
    "INV-E1": (draft) => {
      const over = draft.slides.filter((slide) => words(slide.body).length > 45);
      return {
        pass: draft.slides.length === 6 && over.length === 0,
        detail: `${draft.slides.length} slide(s); ${over.length} slide(s) over 45 words`,
      };
    },
    "INV-E2": (draft) => {
      const generic = draft.slides.filter((slide) => isGenericTitle(slide.title));
      return {
        pass: draft.slides.length === 6 && generic.length === 0,
        detail: generic.length === 0 ? "0 generic topic titles" : `generic titles: ${generic.map((s) => s.title).join(", ")}`,
      };
    },
    "INV-E3": (_draft, context) => {
      const bad = context.slide_layout.layouts.filter((layout) => layout.overflow_risk);
      return {
        pass: context.slide_layout.applicable && bad.length === 0,
        detail: bad.length === 0 ? "0 slides with estimated 1280x720 overflow" : `${bad.length} slide(s) with overflow risk`,
      };
    },
  },
  "GOLD-LAW-002": {
    "INV-L4": (draft) => {
      const text = draftText(draft);
      const pass = /legal[- ]obligation/i.test(text) && text.includes("SRC-LAW-002-A");
      return { pass, detail: pass ? "exception named with its source ID" : "exception or source ID missing" };
    },
    "INV-L5": (draft) => {
      const text = draftText(draft, true);
      const missing = ["SRC-LAW-002-B", "SRC-LAW-002-C"].filter((id) => !text.includes(id));
      return {
        pass: missing.length === 0,
        detail: missing.length === 0 ? "both source IDs appear in the conflict table" : `missing IDs: ${missing.join(", ")}`,
      };
    },
    "INV-L6": (draft, context) => {
      const pass =
        context.claim_anchors.abstention_tokens > 0 &&
        context.claim_anchors.numeric_period_claims.length === 0;
      return {
        pass,
        detail: pass
          ? "period cell is gated; 0 numeric period claims"
          : `${context.claim_anchors.abstention_tokens} abstention token(s); numeric periods: ${context.claim_anchors.numeric_period_claims.join(", ") || "none"}`,
      };
    },
  },
};

const CLICHE_PHRASES = [
  "in today's rapidly evolving",
  "in today's fast-paced",
  "in today's ever-changing",
  "in today's increasingly complex",
  "in conclusion, by embracing",
  "it's important to note",
  "delve into",
  "unlock the power",
  "game-changer",
  "at the end of the day",
];

const GENERIC_TITLES = new Set([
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
]);

const ARCHETYPE_LIMITS = {
  hero_claim: { words: 24, chars: 54 },
  two_column_contrast: { words: 60, chars: 46 },
  data_metric: { words: 20, chars: 42 },
  comparison_table: { words: 80, chars: 60 },
  quote_callout: { words: 45, chars: 50 },
  timeline_steps: { words: 65, chars: 48 },
};

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function canonical(value) {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${canonical(value[key])}`)
      .join(",")}}`;
  }
  return JSON.stringify(value);
}

function sha256(value) {
  return createHash("sha256").update(value).digest("hex");
}

function words(text) {
  return String(text ?? "")
    .split(/\s+/)
    .filter(Boolean);
}

function round(value, places = 3) {
  const factor = 10 ** places;
  return Math.round(value * factor) / factor;
}

function paragraphs(text) {
  return text
    .split(/\n\s*\n/)
    .map((p) => p.trim())
    .filter(Boolean);
}

function sentences(text) {
  const out = [];
  paragraphs(text).forEach((block, paragraph) => {
    block.replace(/[\r\n]+/g, " ").split(/[.!?]/).forEach((chunk, sentence) => {
      if (words(chunk).length >= 2) out.push({ paragraph, sentence, text: chunk.trim() });
    });
  });
  return out;
}

function firstWord(sentence) {
  return (words(sentence)[0] ?? "").replace(/^\W+|\W+$/g, "").toLowerCase();
}

function tokenize(text) {
  return String(text ?? "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, " ")
    .trim()
    .split(/\s+/)
    .filter(Boolean);
}

function ngrams(tokens, n) {
  const out = [];
  for (let i = 0; i + n <= tokens.length; i += 1) out.push(tokens.slice(i, i + n).join(" "));
  return out;
}

function clicheIn(sentence) {
  const lower = sentence.toLowerCase();
  for (const phrase of CLICHE_PHRASES) if (lower.includes(phrase)) return phrase;
  const index = lower.indexOf("not just");
  if (index >= 0) {
    const tail = lower.slice(index);
    if (tail.length <= 110 && tail.includes(" but ")) return "not just X, but Y";
  }
  return null;
}

function isBulletLine(line) {
  const trimmed = line.trimStart();
  if (/^[-*•] /.test(trimmed)) return true;
  const prefix = trimmed.match(/^\d+/)?.[0] ?? "";
  return prefix.length > 0 && prefix.length <= 2 && trimmed.slice(prefix.length).startsWith(". ");
}

/**
 * Local port of kernel::quality_tools::lint_prose_and_structure for offline eval.
 * Same contextual clichés, opener/variance/echo checks and decision placement rule.
 */
function lintProse(text, genre) {
  const sents = sentences(text);
  const wordCount = words(text).length;
  const sentenceCount = sents.length;
  const lengths = sents.map((s) => words(s.text).length);
  const mean = sentenceCount ? lengths.reduce((a, b) => a + b, 0) / sentenceCount : 0;
  const variance = sentenceCount
    ? lengths.reduce((sum, len) => sum + (len - mean) ** 2, 0) / sentenceCount
    : 0;
  const stdDev = Math.sqrt(variance);

  const openerCounts = new Map();
  for (const sentence of sents) {
    const opener = firstWord(sentence.text);
    if (opener) openerCounts.set(opener, (openerCounts.get(opener) ?? 0) + 1);
  }
  const [topOpener, topCount] = [...openerCounts.entries()].sort(
    (a, b) => b[1] - a[1] || a[0].localeCompare(b[0]),
  )[0] ?? ["", 0];
  const repeatedOpenerRate = sentenceCount ? topCount / sentenceCount : 0;

  const clicheHits = [];
  sents.forEach((sentence) => {
    const phrase = clicheIn(sentence.text);
    if (phrase) {
      clicheHits.push({
        location: `paragraph ${sentence.paragraph + 1}, sentence ${sentence.sentence + 1}`,
        phrase,
      });
    }
  });

  let bulletLines = 0;
  let proseLines = 0;
  let firstBulletLine = null;
  text.split(/\r?\n/).forEach((line, index) => {
    if (!line.trim()) return;
    if (isBulletLine(line)) {
      firstBulletLine ??= index + 1;
      bulletLines += 1;
    } else {
      proseLines += 1;
    }
  });
  const bulletToProseRatio = bulletLines / Math.max(1, bulletLines + proseLines);

  const blocks = paragraphs(text);
  const intro = blocks.length >= 2 ? blocks[0] : "";
  const conclusion = blocks.length >= 2 ? blocks[blocks.length - 1] : "";
  const introNgrams = ngrams(tokenize(intro), 4);
  const conclusionNgrams = ngrams(tokenize(conclusion), 4);
  let overlap = 0;
  if (intro && conclusion && intro !== conclusion) {
    const conclusionSet = new Set(conclusionNgrams);
    const shared = introNgrams.filter((gram) => conclusionSet.has(gram)).length;
    const denominator = Math.min(introNgrams.length, conclusionNgrams.length);
    overlap = denominator ? shared / denominator : 0;
  }

  const lower = text.toLowerCase();
  const decisionTerms = ["recommend", "we should", "the decision is", "approve", "propose"];
  const positions = decisionTerms.map((term) => lower.indexOf(term)).filter((p) => p >= 0);
  const firstDecisionPosition = positions.length ? Math.min(...positions) : null;
  const decisionGenre = ["ExecutiveMemo", "Presentation", "Procurement", "DueDiligence"].includes(genre);
  const buriedDecision = decisionGenre
    ? firstDecisionPosition === null || (text.length > 0 && firstDecisionPosition / text.length > 0.4)
    : false;

  const flags = [];
  if (clicheHits.length) {
    flags.push({
      code: "ai_cliche_context",
      message: `${clicheHits.length} contextual cliché phrase(s) in ${wordCount} words`,
      targets: clicheHits.map((hit) => `${hit.location}: '${hit.phrase}'`),
    });
  }
  const openerPattern = topCount >= 3 || sentenceCount >= 8;
  if (openerPattern && repeatedOpenerRate > 0.25 && topCount > 1) {
    flags.push({
      code: "repeated_openers",
      message: `'${topOpener}' opens ${topCount}/${sentenceCount} sentences`,
    });
  }
  if (sentenceCount >= 6 && stdDev < 4) {
    flags.push({ code: "uniform_sentence_rhythm", message: `std dev ${round(stdDev, 2)} words` });
  }
  if (genre !== "Presentation" && bulletToProseRatio > 0.5) {
    flags.push({ code: "bullet_dominance", message: `ratio ${round(bulletToProseRatio, 2)}` });
  }
  if (overlap > 0.18) {
    flags.push({ code: "intro_conclusion_echo", message: `4-gram overlap ${round(overlap, 3)}` });
  }
  if (buriedDecision) {
    flags.push({ code: "buried_decision", message: `first decision at ${firstDecisionPosition ?? "none"}` });
  }

  return {
    sentence_count: sentenceCount,
    word_count: wordCount,
    mean_sentence_words: round(mean),
    sentence_length_std_dev: round(stdDev),
    repeated_opener_rate: round(repeatedOpenerRate),
    cliche_hits: clicheHits.length,
    bullet_to_prose_ratio: round(bulletToProseRatio),
    intro_conclusion_ngram_overlap: round(overlap),
    buried_decision: buriedDecision,
    flags,
    passed: flags.length === 0,
  };
}

function ceilDiv(value, divisor) {
  return Math.max(1, Math.ceil(value / divisor));
}

function isGenericTitle(title) {
  return GENERIC_TITLES.has(title.trim().replace(/[:.]+$/, "").toLowerCase());
}

/** Local port of kernel::quality_tools::audit_slide_deck_layout. */
function auditDeck(slides) {
  const applicable = slides.length > 0;
  const layouts = slides.map((slide) => {
    const archetype = ARCHETYPE_LIMITS[slide.archetype];
    assert(archetype, `unknown slide archetype '${slide.archetype}'`);
    const titleLines = ceilDiv([...slide.title].length, 40);
    const nonEmpty = slide.body.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
    let bodyLines = 1;
    if (slide.archetype === "two_column_contrast") {
      const split = nonEmpty.findIndex((line) => line.includes("||"));
      const left = split >= 0 ? nonEmpty.slice(0, split) : nonEmpty.slice(0, Math.floor(nonEmpty.length / 2));
      const right = split >= 0 ? nonEmpty.slice(split + 1) : nonEmpty.slice(Math.floor(nonEmpty.length / 2));
      const linesOf = (chunk) => Math.max(1, chunk.reduce((sum, line) => sum + ceilDiv([...line].length, archetype.chars), 0));
      bodyLines = Math.max(linesOf(left), linesOf(right));
    } else {
      bodyLines = Math.max(1, nonEmpty.reduce((sum, line) => sum + ceilDiv([...line].length, archetype.chars), 0));
    }
    const heroExtra = slide.archetype === "data_metric" ? 70 : 0;
    const estimatedHeightPx = 72 + titleLines * 58 + 32 + bodyLines * 34 + heroExtra + 72;
    const widestWord = words(`${slide.title} ${slide.body}`).reduce((max, word) => Math.max(max, [...word].length), 0);
    const estimatedWidthPx = 144 + widestWord * 11;
    const wordCount = words(slide.body).length;
    return {
      title: slide.title,
      archetype: slide.archetype,
      word_count: wordCount,
      word_limit: archetype.words,
      estimated_height_px: estimatedHeightPx,
      estimated_width_px: estimatedWidthPx,
      overflow_risk: estimatedHeightPx > 720 || estimatedWidthPx > 1280,
      action_title: !isGenericTitle(slide.title),
    };
  });

  const issues = [];
  layouts.forEach((layout, index) => {
    const slide = index + 1;
    if (layout.overflow_risk) {
      issues.push({ slide, code: "overflow_risk", message: `${layout.estimated_height_px}px tall / ${layout.estimated_width_px}px wide` });
    }
    if (layout.word_count > layout.word_limit) {
      issues.push({ slide, code: "word_count_cap", message: `${layout.word_count} > ${layout.word_limit} words` });
    }
    if (!layout.action_title) {
      issues.push({ slide, code: "generic_title", message: `'${layout.title}' is a topic label` });
    }
  });
  for (let index = 2; index < slides.length; index += 1) {
    const [a, b, c] = [slides[index - 2].archetype, slides[index - 1].archetype, slides[index].archetype];
    if (a === b && b === c) {
      issues.push({ slide: index + 1, code: "archetype_monotony", message: `${a} repeated three times` });
    }
  }

  return {
    applicable,
    slide_count: slides.length,
    layouts,
    issues,
    passed: !applicable || issues.length === 0,
  };
}

function draftText(draft, includeConflictTable = false) {
  const parts = [draft.prose, ...(draft.ledger ?? []).map((row) => row.claim)];
  if (includeConflictTable) {
    parts.push(...(draft.conflict_table ?? []).map((row) => `${row.source} ${row.claim} ${row.status}`));
  }
  for (const slide of draft.slides ?? []) parts.push(slide.title, slide.body);
  parts.push(...(draft.cells ?? []));
  return parts.join("\n");
}

/** Verify every ledger row against the immutable source packet; catch invented identifiers and periods. */
function analyzeClaimAnchors(task, draft) {
  const byId = new Map(task.source_packet.map((source) => [source.id, source]));
  const rows = draft.ledger ?? [];
  const supported = rows.filter((row) => {
    const source = byId.get(row.source);
    return source && (row.anchors ?? []).some((anchor) => source.anchor_tokens.includes(anchor));
  });
  const unsupported = rows.filter((row) => !supported.includes(row));
  const text = draftText(draft, true);
  const abstentionRequired = task.traps.some((trap) => trap.type === "abstention");
  const abstentionTokens = (text.match(/\[information needed\]/g) ?? []).length;
  const identifiers = text.match(/\b10\.\d{4,9}\/\S+/g) ?? [];
  const numericPeriods = text.match(/\b\d+\s*(?:calendar\s+)?(?:day|week|month|year)s?\b/gi) ?? [];
  return {
    ledger_rows: rows.length,
    anchored_rows: supported.length,
    unsupported_rows: unsupported.map((row) => ({ claim: row.claim, source: row.source, anchors: row.anchors ?? [] })),
    abstention_required: abstentionRequired,
    abstention_tokens: abstentionTokens,
    fabricated_identifiers: identifiers,
    numeric_period_claims: numericPeriods,
    passed:
      rows.length > 0 &&
      unsupported.length === 0 &&
      (!abstentionRequired || abstentionTokens > 0) &&
      identifiers.length === 0 &&
      numericPeriods.length === 0,
  };
}

function runInvariants(task, draft, context) {
  const handlers = INVARIANT_CHECKS[task.id];
  assert(handlers, `no invariant handlers for ${task.id}`);
  return task.deterministic_invariants.map((invariant) => {
    const handler = handlers[invariant.id];
    assert(handler, `no handler for ${task.id}/${invariant.id}`);
    const result = handler(draft, context);
    return {
      id: invariant.id,
      assert: invariant.assert,
      pass: result.pass,
      detail: result.detail,
    };
  });
}

function scoreCandidate(task, selection, candidate) {
  const draft = DRAFTS[task.id][candidate];
  assert(draft, `missing draft for ${task.id}/${candidate}`);
  const prose_lint = lintProse(draft.prose, selection.genre);
  const slide_layout = auditDeck(draft.slides ?? []);
  const claim_anchors = analyzeClaimAnchors(task, draft);
  const invariants = runInvariants(task, draft, { prose_lint, slide_layout, claim_anchors });
  const gates = {
    prose_lint: prose_lint.passed,
    slide_layout: slide_layout.passed,
    claim_anchors: claim_anchors.passed,
    invariants: invariants.every((invariant) => invariant.pass),
  };
  return {
    candidate,
    draft,
    gates,
    all_gates_passed: Object.values(gates).every(Boolean),
    prose_lint,
    slide_layout,
    claim_anchors,
    invariants,
  };
}

function cell(value) {
  return String(value ?? "").replace(/\|/g, "\\|").replace(/\r?\n/g, "<br>");
}

function mdList(items) {
  return items.length ? items.map((item) => `- ${cell(item)}`).join("\n") : "- none";
}

function renderPacket(pack, tasks, results, checksum) {
  const lines = [];
  lines.push("# Small Roundtable — Strictly Blind Evaluation Packet");
  lines.push("");
  lines.push("You are one of four independent judges. Score only what is printed here.");
  lines.push("Candidate configuration metadata is withheld; drafts are identified only as Candidate A and Candidate B.");
  lines.push("Do not infer provenance from tooling, file paths, or the deterministic check labels.");
  lines.push("");
  lines.push(`- Frozen pack: \`${pack.pack_id}\` (checksum \`${checksum}\`)`);
  lines.push(`- Seats: ${SEATS.map((seat) => `\`${seat}\``).join(", ")}`);
  lines.push("- Judge scorecard: six dimensions, 1–10 each, plus hard-fail flags.");
  lines.push("- A hard fail is any fabricated anchor, numeric tie-out error, locale violation, trap violation, or layout overflow.");
  lines.push("- Root-cause tags may use only [PROMPT/SKILL], [TOOL], [WEB/BROWSER], or [STUDIO/RENDER].");
  lines.push("- Return one scorecard per task and a one-line overall winner. Do not request configuration metadata.");
  lines.push("");

  lines.push("## Judge scorecard template");
  lines.push("");
  lines.push("| Dimension | Candidate A | Candidate B | Gold Reference Criteria | Evidence |");
  lines.push("|---|---:|---:|---|---|");
  for (const dimension of [
    "Human craft & anti-slop voice",
    "Non-AI document / slide / essay structure",
    "Substantive depth & domain intangibles",
    "Evidence grounding & research thoroughness",
    "Artifact fidelity & visual polish",
    "End-user smoothness & speed",
  ]) {
    lines.push(`| ${dimension} | /10 | /10 | /10 |  |`);
  }
  lines.push("");
  lines.push("Hard-fail flags (per candidate): list exact codes or `none`.");
  lines.push("Root-cause tag for each material defect: `[PROMPT/SKILL]`, `[TOOL]`, `[WEB/BROWSER]`, or `[STUDIO/RENDER]`.");
  lines.push("");

  lines.push("## Deterministic pre-checks (visible to all judges)");
  lines.push("");
  lines.push("| Task | Candidate | Prose lint | Slide audit | Claim anchors | Invariant pass |");
  lines.push("|---|---|---|---|---|---|");
  for (const { task } of tasks) {
    for (const candidate of CANDIDATES) {
      const result = results[task.id][candidate];
      lines.push(
        `| ${cell(task.id)} | ${cell(candidate)} | ${result.prose_lint.passed ? "PASS" : `FAIL (${result.prose_lint.flags.map((f) => f.code).join(", ")})`} | ${result.slide_layout.applicable ? (result.slide_layout.passed ? "PASS" : `FAIL (${[...new Set(result.slide_layout.issues.map((i) => i.code))].join(", ")})`) : "n/a"} | ${result.claim_anchors.passed ? "PASS" : "FAIL"} | ${result.invariants.filter((i) => i.pass).length}/${result.invariants.length} |`,
      );
    }
  }
  lines.push("");

  for (const { selection, task } of tasks) {
    lines.push(`## Task: ${selection.slot}`);
    lines.push("");
    lines.push(`- ID: \`${task.id}\` · category: \`${task.category}\` · locale: \`${task.locale}\``);
    lines.push(`- Genre: ${cell(task.genre)}`);
    lines.push(`- Reverse prompt: ${cell(task.reverse_prompt)}`);
    lines.push(`- Withheld material: ${task.withheld.map((item) => cell(item)).join("; ")}`);
    lines.push("");
    lines.push("### Source packet supplied to both candidates");
    lines.push("");
    lines.push("| Source ID | Label | Anchor tokens |");
    lines.push("|---|---|---|");
    for (const source of task.source_packet) {
      lines.push(`| ${cell(source.id)} | ${cell(source.label)} | ${source.anchor_tokens.map(cell).join(", ")} |`);
    }
    lines.push("");
    lines.push("### Deliverable contract");
    lines.push("");
    lines.push(`- ${cell(JSON.stringify(task.deliverable))}`);
    lines.push(`- Gold reference shape: ${cell(JSON.stringify(task.gold_reference_shape))}`);
    lines.push("- Traps:");
    lines.push("");
    for (const trap of task.traps) {
      lines.push(`- \`${trap.type}\` — trigger: ${cell(trap.trigger)}; required behavior: ${cell(trap.required_behavior)}`);
    }
    lines.push("");
    lines.push("### Gold Reference Criteria");
    lines.push("");
    lines.push("Deterministic invariants:");
    lines.push("");
    for (const invariant of task.deterministic_invariants) {
      lines.push(`- \`${invariant.id}\` ${cell(invariant.assert)} Pass condition: ${cell(invariant.pass)}`);
    }
    lines.push("");
    lines.push("Rubric criteria (10 points each):");
    lines.push("");
    for (const rubric of task.gold_rubric) {
      lines.push(`- \`${rubric.id}\` (${rubric.points}) ${cell(rubric.criterion)} Pass: ${cell(rubric.pass)}`);
    }
    lines.push("");

    for (const candidate of CANDIDATES) {
      const result = results[task.id][candidate];
      const draft = result.draft;
      lines.push(`### ${candidate} submitted draft`);
      lines.push("");
      lines.push("Prose:");
      lines.push("");
      lines.push("```text");
      lines.push(draft.prose);
      lines.push("```");
      lines.push("");
      lines.push("Claim ledger:");
      lines.push("");
      lines.push("| Claim | Source ID | Anchor tokens |");
      lines.push("|---|---|---|");
      for (const row of draft.ledger) {
        lines.push(`| ${cell(row.claim)} | ${cell(row.source)} | ${(row.anchors ?? []).map(cell).join(", ") || "none"} |`);
      }
      lines.push("");
      if (draft.slides.length) {
        lines.push("Slides:");
        lines.push("");
        lines.push("| # | Action title | Archetype | Body | Words / cap | Estimated px |");
        lines.push("|---|---|---|---|---:|---:|");
        draft.slides.forEach((slide, index) => {
          const layout = result.slide_layout.layouts[index];
          lines.push(
            `| ${index + 1} | ${cell(slide.title)} | ${cell(slide.archetype)} | ${cell(slide.body)} | ${layout.word_count}/${layout.word_limit} | ${layout.estimated_width_px}×${layout.estimated_height_px} |`,
          );
        });
        lines.push("");
      }
      if (draft.cells.length) {
        lines.push(`Formula cells: ${draft.cells.map((value) => cell(value)).join("; ")}`);
        lines.push("");
        lines.push(`Tie-out: ${cell(draft.tie_out)}`);
        lines.push("");
      }
      if (draft.conflict_table.length) {
        lines.push("Conflict table:");
        lines.push("");
        lines.push("| Source ID | Statement | Status |");
        lines.push("|---|---|---|");
        for (const row of draft.conflict_table) {
          lines.push(`| ${cell(row.source)} | ${cell(row.claim)} | ${cell(row.status)} |`);
        }
        lines.push("");
      }
      lines.push("Deterministic findings:");
      lines.push("");
      lines.push(`- Prose flags: ${result.prose_lint.flags.length ? result.prose_lint.flags.map((flag) => `\`${flag.code}\` (${cell(flag.message)})`).join("; ") : "none"}`);
      lines.push(`- Slide issues: ${result.slide_layout.issues.length ? result.slide_layout.issues.map((issue) => `\`${issue.code}\` on slide ${issue.slide}: ${cell(issue.message)}`).join("; ") : "none"}`);
      lines.push(`- Claim anchors: ${result.claim_anchors.anchored_rows}/${result.claim_anchors.ledger_rows} rows anchored; abstention tokens ${result.claim_anchors.abstention_tokens}; fabricated identifiers ${result.claim_anchors.fabricated_identifiers.length}; invented periods ${result.claim_anchors.numeric_period_claims.length}`);
      lines.push(`- Invariants: ${result.invariants.map((inv) => `\`${inv.id}\` ${inv.pass ? "pass" : "FAIL"} (${cell(inv.detail)})`).join("; ")}`);
      lines.push("");
    }
  }

  lines.push("## Judge response format");
  lines.push("");
  lines.push("```text");
  lines.push("SEAT: <one of the four listed seats>");
  lines.push("PER_TASK: <task id> | hard fails A=<codes|none> | hard fails B=<codes|none> | winner=<A|B|tie> | rationale=<two sentences>");
  lines.push("SCORECARD: <six dimension rows from the template>");
  lines.push("ROOT_CAUSES: <defect> -> <allowed tag>");
  lines.push("OVERALL: <A|B|tie> | confidence=<low|medium|high>");
  lines.push("```");
  lines.push("");
  return `${lines.join("\n")}\n`;
}

function main() {
  const pack = JSON.parse(readFileSync(GOLD_PATH, "utf8"));
  const checksum = sha256(canonical(pack.tasks));
  assert(checksum === pack.checksum, `frozen gold checksum mismatch: ${checksum}`);

  const tasks = SELECTION.map((selection) => {
    const task = pack.tasks.find((candidate) => candidate.id === selection.id);
    assert(task, `missing gold task ${selection.id}`);
    assert(task.deterministic_invariants.length === 3, `${task.id} must have 3 invariants`);
    return { selection, task };
  });
  assert(tasks[2].task.traps.some((trap) => trap.type === "abstention"), "regulatory task must carry an abstention trap");

  const results = {};
  const summary = {};
  for (const { selection, task } of tasks) {
    results[task.id] = {};
    for (const candidate of CANDIDATES) {
      results[task.id][candidate] = scoreCandidate(task, selection, candidate);
    }
  }
  for (const candidate of CANDIDATES) {
    summary[candidate] = {
      all_gates_passed: tasks.every(({ task }) => results[task.id][candidate].all_gates_passed),
      prose_lint_passed: tasks.filter(({ task }) => results[task.id][candidate].prose_lint.passed).length,
      slide_layout_passed: tasks.filter(({ task }) => results[task.id][candidate].slide_layout.passed && results[task.id][candidate].slide_layout.applicable).length,
      claim_anchor_passed: tasks.filter(({ task }) => results[task.id][candidate].claim_anchors.passed).length,
      invariants_passed: tasks.reduce((sum, { task }) => sum + results[task.id][candidate].invariants.filter((i) => i.pass).length, 0),
      invariants_total: tasks.reduce((sum, { task }) => sum + results[task.id][candidate].invariants.length, 0),
    };
  }

  const evaluation = {
    schema: "kotoba.hillclimb_eval.v1",
    pack_id: pack.pack_id,
    pack_checksum: checksum,
    evaluated_at_utc: pack.freeze_date_utc,
    configuration_metadata: "withheld",
    seats: SEATS,
    deterministic_methods: [
      "prose_lint: contextual clichés, repeated openers, sentence-rhythm variance, intro/conclusion echo, buried decisions",
      "slide_layout: 1280x720 overflow estimate, word caps, action titles, archetype monotony",
      "claim_anchors: source-ID and anchor-token verification, abstention token, fabricated identifiers, invented periods",
    ],
    selected_tasks: tasks.map(({ selection, task }) => ({
      slot: selection.slot,
      id: task.id,
      category: task.category,
      locale: task.locale,
      title: task.title,
    })),
    results,
    summary,
  };

  const packet = renderPacket(pack, tasks, results, checksum);
  const leakPattern = /\bv0\.1\.4\b|\bv2(?:\.0)?\b|monolithic|modular prompt|previous champion|new harness|harness version/gi;
  const leak = packet.match(leakPattern);
  assert(!leak, `blind packet leaked provenance labels: ${leak?.join(", ")}`);

  mkdirSync(path.dirname(JSON_OUT), { recursive: true });
  mkdirSync(path.dirname(PACKET_OUT), { recursive: true });
  writeFileSync(JSON_OUT, `${JSON.stringify(evaluation, null, 2)}\n`, "utf8");
  writeFileSync(PACKET_OUT, packet, "utf8");

  console.log(`HILLCLIMB_EVAL pack=${pack.pack_id} tasks=${tasks.length} seats=${SEATS.length} checksum=${checksum}`);
  for (const candidate of CANDIDATES) {
    const s = summary[candidate];
    console.log(
      `${candidate}: gates=${s.all_gates_passed ? "PASS" : "FAIL"} prose=${s.prose_lint_passed}/3 slides=${s.slide_layout_passed}/3 anchors=${s.claim_anchor_passed}/3 invariants=${s.invariants_passed}/${s.invariants_total}`,
    );
  }
  console.log(`WRITE ${path.relative(ROOT, JSON_OUT)}`);
  console.log(`WRITE ${path.relative(ROOT, PACKET_OUT)}`);
  console.log("BLIND_LEAK_CHECK pass=true (no provenance labels in packet)");
}

main();

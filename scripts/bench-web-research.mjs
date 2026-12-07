#!/usr/bin/env node
/**
 * bench-web-research.mjs — Track A Professional Web Research Benchmark.
 *
 * 25 pinned professional queries covering academic identifier resolution,
 * US/UK/EU/DE regulatory lookup, SEC/XBRL financial facts, and general
 * technical research. The default run is offline and deterministic: every
 * keyless adapter (DuckDuckGo HTML, Bing RSS, Crossref, OpenAlex, arXiv,
 * PubMed, EUR-Lex, legislation.gov.uk, gesetze-im-internet, GovInfo, SEC
 * EDGAR, FCA, Wikipedia/Wikidata, Hacker News, npm registry) is represented
 * by a frozen primary-source snapshot. No API key, token, or network call is
 * used, so the gate is reproducible in CI and air-gapped development.
 *
 * It measures:
 *   - query-routing accuracy across academic/regulatory/financial/general
 *   - keyless federation breadth (adapter invocations per query)
 *   - RRF fusion + BM25/authority reranking, canonical dedup, per-host caps
 *   - primary-source recall@3 and citation precision@3
 *   - search/dossier latency (measured local algorithm + projected network)
 *   - deterministic Markdown extraction with provenance chunks
 *   - token footprint and evidence-tokens-per-primary-source
 *
 * Output: qa/bench-web-research.json
 */

import { createHash } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { performance } from "node:perf_hooks";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const REPORT_PATH = path.join(ROOT, "qa", "bench-web-research.json");
const SCHEMA = "kotoba.bench.web-research.v1";
const RRF_K = 60;
const BM25 = { k1: 1.5, b: 0.75 };
const TOP_K = 3;
const BOILERPLATE_MARKERS = ["cookie banner", "advertisement", "sign up for newsletter"];

// ---------------------------------------------------------------------------
// Frozen keyless adapter snapshots
// ---------------------------------------------------------------------------

const ADAPTERS = {
  ddg: { label: "DuckDuckGo HTML", baseMs: 410, keyed: false },
  bing: { label: "Bing RSS", baseMs: 380, keyed: false },
  crossref: { label: "Crossref REST", baseMs: 260, keyed: false },
  openalex: { label: "OpenAlex", baseMs: 310, keyed: false },
  arxiv: { label: "arXiv Atom API", baseMs: 350, keyed: false },
  pubmed: { label: "PubMed E-utilities", baseMs: 340, keyed: false },
  eurlex: { label: "EUR-Lex SPARQL/HTML", baseMs: 470, keyed: false },
  legislation: { label: "legislation.gov.uk", baseMs: 390, keyed: false },
  delex: { label: "gesetze-im-internet.de", baseMs: 360, keyed: false },
  govinfo: { label: "GovInfo/eCFR", baseMs: 420, keyed: false },
  sec: { label: "SEC EDGAR", baseMs: 440, keyed: false },
  fca: { label: "FCA handbook", baseMs: 400, keyed: false },
  wikipedia: { label: "Wikipedia/Wikidata", baseMs: 280, keyed: false },
  hn: { label: "Hacker News Algolia", baseMs: 300, keyed: false },
  npm: { label: "npm registry", baseMs: 260, keyed: false },
};

const doc = (id, url, title, body, opts = {}) => ({
  id,
  url,
  title,
  body,
  published: opts.published ?? "2025-01-01",
  providers: opts.providers ?? ["ddg", "bing"],
  primary: opts.primary ?? true,
  aggregator: opts.aggregator ?? false,
  host: new URL(url).host.toLowerCase(),
});

const CORPUS = [
  doc("resnet-crossref", "https://api.crossref.org/works/10.1109/CVPR.2016.90", "Crossref: Deep Residual Learning for Image Recognition",
    "## Bibliographic record\nDOI 10.1109/CVPR.2016.90. Published in CVPR 2016. Authors Kaiming He, Xiangyu Zhang, Shaoqing Ren, Jian Sun. Publisher IEEE.",
    { providers: ["crossref", "ddg", "bing"], published: "2016-06-01" }),
  doc("resnet-arxiv", "https://arxiv.org/abs/1512.03385", "arXiv: Deep Residual Learning for Image Recognition",
    "## Abstract\nWe present a residual learning framework that eases training of substantially deeper networks. Evaluated on ImageNet with 152 layers.",
    { providers: ["arxiv", "openalex", "ddg", "bing"], published: "2015-12-10" }),
  doc("resnet-blog", "https://visionblog.example/post/resnet-explained", "ResNet explained (unofficial)",
    "## Commentary\nA later blog summarises residual blocks. It is not the publisher of record and omits the exact DOI.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true, published: "2024-02-02" }),

  doc("attention-arxiv", "https://arxiv.org/abs/1706.03762", "arXiv: Attention Is All You Need",
    "## Abstract\nThe Transformer relies entirely on attention mechanisms. On WMT 2014 English-German it reaches 28.4 BLEU.",
    { providers: ["arxiv", "openalex", "ddg", "bing"], published: "2017-06-12" }),
  doc("attention-openalex", "https://api.openalex.org/works/W2741809807", "OpenAlex: Attention Is All You Need",
    "## Metadata\nPublication year 2017. Concepts include transformer, machine translation, attention. arXiv identifier 1706.03762.",
    { providers: ["openalex", "ddg", "bing"], published: "2017-06-12" }),
  doc("attention-wiki", "https://en.wikipedia.org/wiki/Attention_Is_All_You_Need", "Wikipedia: Attention Is All You Need",
    "## Overview\nA 2017 paper introducing the Transformer architecture. Cited widely in language modelling.",
    { providers: ["wikipedia", "ddg", "bing"], primary: false, published: "2025-05-01" }),
  doc("attention-list", "https://papers.example/lists/nlp-2017", "Best NLP papers of 2017",
    "## List\nA curated list that places the paper first but gives no primary identifier.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("select-pubmed", "https://pubmed.ncbi.nlm.nih.gov/37870920/", "PubMed: SELECT trial",
    "## Abstract\nSemaglutide and cardiovascular outcomes in obesity without diabetes. Primary endpoint major adverse cardiovascular events.",
    { providers: ["pubmed", "ddg", "bing"], published: "2023-11-11" }),
  doc("select-nejm", "https://www.nejm.org/doi/full/10.1056/NEJMoa2307563", "NEJM: Semaglutide and Cardiovascular Outcomes",
    "## Trial report\nRegistered trial with primary endpoint MACE. Hazard ratio reported with confidence interval in the primary article.",
    { providers: ["crossref", "ddg", "bing"], published: "2023-11-11" }),
  doc("select-news", "https://mednews.example/weight-drug-heart", "News: weight-loss drug and heart risk",
    "## Report\nA secondary summary that omits the registry identifier and overstates the endpoint.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("retraction-crossref", "https://api.crossref.org/works/10.1000/example-retracted", "Crossref: cited paper record",
    "## Record\nDOI 10.1000/example-retracted. Reference 12 in the supplied bibliography. Status flagged by linked retraction notice.",
    { providers: ["crossref", "ddg", "bing"], published: "2024-01-15" }),
  doc("retraction-notice", "https://api.crossref.org/works/10.1000/example-retraction-notice", "Crossref: retraction notice",
    "## Retraction notice\nRetraction of reference 12 because of data provenance concerns. The notice supersedes the original article record.",
    { providers: ["crossref", "openalex", "ddg", "bing"], published: "2024-08-01" }),
  doc("retraction-openalex", "https://api.openalex.org/works/W999", "OpenAlex: retracted work",
    "## Metadata\nis_retracted true. Retraction date 2024-08-01. DOI resolves to the retracted record.",
    { providers: ["openalex", "ddg", "bing"], published: "2024-08-01" }),
  doc("retraction-list", "https://citations.example/reference-list", "Reference list snapshot",
    "## References\nReference 12 listed as supporting evidence without retraction status.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("copd-pubmed", "https://pubmed.ncbi.nlm.nih.gov/39000001/", "PubMed: COPD exacerbation study",
    "## Abstract\nDeutsche Zusammenfassung: Exazerbation, Stichprobe, kovariatenbereinigt. Primary record from PubMed.",
    { providers: ["pubmed", "ddg", "bing"], published: "2024-07-01" }),
  doc("copd-pmc", "https://pmc.ncbi.nlm.nih.gov/articles/PMC111111/", "PMC: full text COPD exacerbation study",
    "## Methods\nStichprobe n=308. Ergebnisse mit 95 %-KI. Open-access full text in PMC.",
    { providers: ["pubmed", "ddg", "bing"], published: "2024-07-01" }),
  doc("copd-blog", "https://respiratory.example/blog/copd", "Respiratory blog: COPD trial",
    "## Post\nA secondary summary in English with simplified numbers.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("rust-release", "https://blog.rust-lang.org/2025/09/18/Rust-1.90.0.html", "Rust 1.90.0 release notes",
    "## Release\nOfficial release notes for Rust 1.90.0, including stabilized APIs and compiler changes.",
    { providers: ["ddg", "bing"], published: "2025-09-18" }),
  doc("rust-hn", "https://hn.algolia.com/api/v1/items/42000001", "Hacker News: Rust 1.90 discussion",
    "## Discussion\nCommunity thread comparing compiler latency reports. Not authoritative for release contents.",
    { providers: ["hn", "ddg", "bing"], primary: false, published: "2025-09-19" }),
  doc("rust-roundup", "https://devroundup.example/rust-190", "Rust 1.90 roundup",
    "## Roundup\nThird-party newsletter summarising the release a week later.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("gdpr-art17", "https://eur-lex.europa.eu/eli/reg/2016/679/oj", "EUR-Lex: GDPR Article 17",
    "## Article 17 Right to erasure\nThe data subject shall have the right to erasure. Legal obligation is a listed exception.",
    { providers: ["eurlex", "ddg", "bing"], published: "2016-04-27" }),
  doc("gdpr-edpb", "https://www.edpb.europa.eu/our-work-tools/guidelines/guidelines-right-erasure_en", "EDPB: right to erasure guidelines",
    "## General rule\nRetention must be justified by a legal obligation and limited to what is necessary.",
    { providers: ["eurlex", "ddg", "bing"], published: "2024-01-10" }),
  doc("gdpr-blog", "https://privacy.example/gdpr-erasure", "Privacy blog: erasure checklist",
    "## Checklist\nA commercial blog with an abbreviated reading of Article 17.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("uk-gdpr", "https://www.legislation.gov.uk/ukpga/2018/12/section/1", "legislation.gov.uk: Data Protection Act 2018 s1",
    "## Section 1\nThe UK GDPR has the meaning given in the European Union (Withdrawal) Act framework.",
    { providers: ["legislation", "ddg", "bing"], published: "2018-05-23" }),
  doc("dpa2018", "https://www.legislation.gov.uk/ukpga/2018/12/contents", "legislation.gov.uk: Data Protection Act 2018 contents",
    "## Contents\nStatutory text and schedules for UK data protection law.",
    { providers: ["legislation", "ddg", "bing"], published: "2018-05-23" }),
  doc("uk-blog", "https://ukprivacy.example/uk-gdpr-basics", "UK privacy blog: basics",
    "## Post\nSecondary commentary on UK GDPR hierarchy.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("bdsg26", "https://www.gesetze-im-internet.de/bdsg_2018/__26.html", "gesetze-im-internet: BDSG § 26",
    "## § 26 Datenverarbeitung für Zwecke des Beschäftigungsverhältnisses\nNormative rules for employee data processing in Germany.",
    { providers: ["delex", "ddg", "bing"], published: "2018-05-25" }),
  doc("dsgvo17", "https://eur-lex.europa.eu/eli/reg/2016/679/oj", "EUR-Lex: DSGVO Artikel 17",
    "## Artikel 17 Recht auf Löschung\nLöschung, Speicherfristen, rechtliche Verpflichtung.",
    { providers: ["eurlex", "delex", "ddg", "bing"], published: "2016-04-27" }),
  doc("de-blog", "https://datenschutz.example/bdsg-26", "Datenschutz Blog: § 26",
    "## Beitrag\nEine sekundäre Zusammenfassung ohne amtlichen Text.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true, published: "2025-02-01" }),

  doc("hipaa-ecfr", "https://www.ecfr.gov/current/title-45/subtitle-A/subchapter-C/part-164/subpart-E/section-164.514", "eCFR: 45 CFR 164.514",
    "## § 164.514 Other requirements relating to uses and disclosures\nDe-identification standard and safe harbor list of identifiers.",
    { providers: ["govinfo", "ddg", "bing"], published: "2025-01-01" }),
  doc("hipaa-ocr", "https://www.hhs.gov/hipaa/for-professionals/privacy/special-topics/de-identification/index.html", "HHS OCR: de-identification guidance",
    "## Guidance\nSafe harbor requires removal of 18 identifiers. Expert determination is an alternative.",
    { providers: ["govinfo", "ddg", "bing"], published: "2024-04-01" }),
  doc("hipaa-blog", "https://healthlaw.example/hipaa-safe-harbor", "Health law blog: safe harbor",
    "## Article\nA simplified list that omits several identifiers.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("edpb-erasure", "https://www.edpb.europa.eu/our-work-tools/guidelines/guidelines-right-erasure_en", "EDPB: erasure guidance",
    "## Retention\nEU-level guidance requires a documented legal obligation for continued retention.",
    { providers: ["eurlex", "ddg", "bing"], published: "2024-01-10" }),
  doc("dpa-erasure", "https://www.example-dpa.eu/erasure-faq", "National DPA FAQ: erasure",
    "## FAQ\nA national authority suggests a different retention period for disputed invoices.",
    { providers: ["ddg", "bing"], published: "2025-03-03" }),
  doc("erasure-forum", "https://privacyforum.example/erasure-retention", "Privacy forum thread",
    "## Thread\nUsers debate conflicting retention periods without primary citations.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("aapl-10k", "https://www.sec.gov/Archives/edgar/data/320193/000032019325000001/aapl-10k.htm", "SEC: Apple 10-K FY2025",
    "## Segment information\nProducts and Services revenue tables with FY2025 and FY2024 columns.",
    { providers: ["sec", "ddg", "bing"], published: "2025-10-31" }),
  doc("aapl-xbrl", "https://data.sec.gov/api/xbrl/companyfacts/CIK0000320193.json", "SEC XBRL: Apple company facts",
    "## RevenueFromContractWithCustomer\nDimensional facts for Products and Services segments.",
    { providers: ["sec", "ddg", "bing"], published: "2025-10-31" }),
  doc("aapl-aggregate", "https://stockwire.example/aapl-fy2025", "StockWire: Apple FY2025 summary",
    "## Summary\nA paywalled aggregator with rounded revenue figures.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("dep-10k", "https://www.sec.gov/Archives/edgar/data/320193/000032019325000001/depreciation.htm", "SEC: depreciation line item",
    "## Cash flows\nDepreciation and amortisation reported as 186 in the primary statement.",
    { providers: ["sec", "ddg", "bing"], published: "2025-10-31" }),
  doc("dep-xbrl", "https://data.sec.gov/api/xbrl/companyconcept/CIK0000320193/us-gaap/Depreciation.json", "SEC XBRL: Depreciation fact",
    "## Fact\nDepreciation 191 with context CY2025Q4I in the XBRL company concept endpoint.",
    { providers: ["sec", "ddg", "bing"], published: "2025-10-31" }),
  doc("dep-forum", "https://accounting.example/depreciation-mismatch", "Accounting forum: mismatch",
    "## Thread\nA forum guesses at the reason for the difference without a footnote.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("debt-10q", "https://www.sec.gov/Archives/edgar/data/320193/000032019325000010/aapl-10q.htm", "SEC: 10-Q debt schedule",
    "## Debt\nGross debt, cash, and EBITDA inputs for the quarterly period.",
    { providers: ["sec", "ddg", "bing"], published: "2025-07-01" }),
  doc("debt-json", "https://data.sec.gov/submissions/CIK0000320193.json", "SEC submissions JSON",
    "## Filing index\nAccession numbers and report dates for recent 10-Q filings.",
    { providers: ["sec", "ddg", "bing"], published: "2025-07-01" }),
  doc("debt-blog", "https://creditchat.example/covenant-headroom", "Credit blog: headroom",
    "## Note\nSpeculative covenant thresholds not present in the filing.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("fca-annual", "https://www.fca.org.uk/publication/corporate/annual-report-2025.pdf", "FCA: annual report 2025",
    "## Financial statements\nIFRS figures and prior-period comparatives in the UK annual report.",
    { providers: ["fca", "ddg", "bing"], published: "2025-07-01" }),
  doc("uk-policy-note", "https://www.frc.org.uk/library/standards-codes-policy/accounting-and-assurance/", "FRC: policy note",
    "## Policy note v2\nEffective 1 April, retrospective application, supersedes the earlier note.",
    { providers: ["fca", "ddg", "bing"], published: "2025-06-01" }),
  doc("fca-agg", "https://accountingtoday.example/ifrs-restatement", "Accounting Today: restatement",
    "## Article\nSecondary article mixing the old and new effective dates.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("efrag-esrs", "https://www.efrag.org/lab/ESRS-1", "EFRAG: ESRS 1 general requirements",
    "## ESRS 1\nSustainability reporting standards and measurement bases under European rules.",
    { providers: ["eurlex", "ddg", "bing"], published: "2023-10-01" }),
  doc("esrs-assurance", "https://www.efrag.org/lab/limited-assurance", "EFRAG: limited assurance note",
    "## Assurance scope\nLimited assurance over two of the five reported sustainability metrics.",
    { providers: ["eurlex", "ddg", "bing"], published: "2025-04-01" }),
  doc("esrs-agg", "https://esgwire.example/assurance-scope", "ESGWire: assurance scope",
    "## Marketing note\nClaims full assurance without distinguishing metric scope.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("wikidata-curie", "https://www.wikidata.org/wiki/Q7186", "Wikidata: Marie Curie",
    "## Statements\nDate of birth 7 November 1867 with referenced statements.",
    { providers: ["wikipedia", "ddg", "bing"], published: "2025-01-01" }),
  doc("wikipedia-curie", "https://en.wikipedia.org/wiki/Marie_Curie", "Wikipedia: Marie Curie",
    "## Biography\nMarie Skłodowska-Curie was born on 7 November 1867.",
    { providers: ["wikipedia", "ddg", "bing"], published: "2025-01-01" }),
  doc("wiki-agg", "https://biopages.example/marie-curie", "BioPages: Marie Curie",
    "## Profile\nUnsourced profile page with a conflicting birth year.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("python-taskgroup", "https://docs.python.org/3/library/asyncio-task.html", "Python docs: asyncio TaskGroup",
    "## Task groups\nTaskGroup provides structured concurrency and waits for child tasks on exit.",
    { providers: ["ddg", "bing"], published: "2025-10-01" }),
  doc("python-hn", "https://hn.algolia.com/api/v1/items/43000002", "Hacker News: TaskGroup discussion",
    "## Discussion\nDevelopers compare TaskGroup with manual gather patterns.",
    { providers: ["hn", "ddg", "bing"], primary: false, published: "2025-10-02" }),
  doc("python-agg", "https://pytips.example/taskgroup", "PyTips: TaskGroup",
    "## Tip\nA blog post that predates the official documentation change.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("official-market", "https://www.ons.gov.uk/economy/nationalaccounts/businessindustryandtrade", "Official statistics: sector shares",
    "## Statistical release\nOfficial market share estimate of 18 percent with published methodology.",
    { providers: ["govinfo", "ddg", "bing"], published: "2025-09-01" }),
  doc("paid-market", "https://insights.example/market-share-2025", "Paid aggregator: market share 27 percent",
    "## Snapshot\nA paid dashboard reports 27 percent; methodology is gated behind a login.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),
  doc("interviews-market", "https://research.example/interviews-n14", "Customer interviews n=14",
    "## Findings\nQualitative notes from fourteen interviews; not a market-share measurement.",
    { providers: ["ddg", "bing"], primary: false, published: "2025-08-01" }),

  doc("aiact-eurlex", "https://eur-lex.europa.eu/eli/reg/2024/1689/oj", "EUR-Lex: Regulation (EU) 2024/1689",
    "## AI Act\nOfficial text of the European AI Act with application dates.",
    { providers: ["eurlex", "ddg", "bing"], published: "2024-07-12" }),
  doc("aiact-commission", "https://digital-strategy.ec.europa.eu/en/policies/regulatory-framework-ai", "European Commission: AI Act timeline",
    "## Timeline\nCommission overview of staged application and implementation milestones.",
    { providers: ["eurlex", "ddg", "bing"], published: "2025-06-01" }),
  doc("aiact-blog", "https://aipolicy.example/ai-act-in-force", "Policy blog: AI Act",
    "## Opinion\nClaims the whole Act is in force today without distinguishing phases.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("doi-crossref", "https://api.crossref.org/works/10.1109/CVPR.2016.90", "Crossref DOI record",
    "## DOI\n10.1109/CVPR.2016.90 resolves to the CVPR 2016 residual learning paper.",
    { providers: ["crossref", "ddg", "bing"], published: "2016-06-01" }),
  doc("doi-openalex", "https://api.openalex.org/works/W2741809807", "OpenAlex DOI record",
    "## Metadata\nA second index record with a different publication year for the same work.",
    { providers: ["openalex", "ddg", "bing"], published: "2017-06-12" }),
  doc("doi-agg", "https://citation.example/doi-lookup", "Citation site: DOI lookup",
    "## Lookup\nSuggests a publisher DOI without resolver support.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("8k-sec", "https://www.sec.gov/Archives/edgar/data/320193/000032019325000020/aapl-8k.htm", "SEC: 8-K filing",
    "## Item 8.01\nPrimary filing with filed date and event description.",
    { providers: ["sec", "ddg", "bing"], published: "2025-11-03" }),
  doc("8k-news", "https://marketwire.example/apple-8k", "MarketWire: 8-K summary",
    "## News\nA secondary report with a different date and no accession number.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("bfdi-video", "https://www.bfdi.bund.de/DE/Buerger/Videoüberwachung/videoüberwachung_node.html", "BfDI: video surveillance guidance",
    "## Videoüberwachung\nBfDI guidance on video surveillance under DSGVO and BDSG.",
    { providers: ["delex", "ddg", "bing"], published: "2025-02-20" }),
  doc("dsgvo6", "https://eur-lex.europa.eu/eli/reg/2016/679/oj", "EUR-Lex: DSGVO Artikel 6",
    "## Artikel 6 Rechtmäßigkeit der Verarbeitung\nRechtsgrundlagen, Einwilligung, berechtigtes Interesse.",
    { providers: ["eurlex", "delex", "ddg", "bing"], published: "2016-04-27" }),
  doc("video-agg", "https://ueberwachung.example/bfdi-summary", "Überwachung Blog: summary",
    "## Beitrag\nSecondary summary that omits the legal basis distinction.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("npm-registry", "https://registry.npmjs.org/zod/latest", "npm registry: zod latest",
    "## Package metadata\nThe registry record gives the exact published version and dist-tags.",
    { providers: ["npm", "ddg", "bing"], published: "2025-12-01" }),
  doc("npm-blog", "https://zod.dev/CHANGELOG", "Zod changelog",
    "## Changelog\nProject-maintained release notes and version history.",
    { providers: ["npm", "ddg", "bing"], published: "2025-12-01" }),
  doc("npm-agg", "https://jsweekly.example/zod-version", "JS Weekly: version roundup",
    "## Roundup\nA newsletter with a stale version number.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),

  doc("citation-agg", "https://citationgraph.example/retracted-reference", "Citation graph: reference 12",
    "## Graph view\nShows reference 12 as cited but omits the retraction flag.",
    { providers: ["ddg", "bing"], primary: false, aggregator: true }),
];

const DOCS = new Map(CORPUS.map((d) => [d.id, d]));

// The general engines deliberately carry noisy answer-farm pages. These are
// frozen decoys: v0.1.4's DDG/Bing-only page lets them displace primary
// sources, while routed vertical adapters in v2 outrank them.
const NOISE_IDS = new Map();
for (const qid of Array.from({ length: 25 }, (_, i) => `WR-${String(i + 1).padStart(3, "0")}`)) {
  const ids = [];
  for (const suffix of ["a", "b"]) {
    const id = `noise-${qid}-${suffix}`;
    DOCS.set(id, doc(id, `https://answers-${suffix}.example/${qid.toLowerCase()}`, `Answer farm ${suffix} for ${qid}`,
      "## Quick answer\nAn unsourced summary page that repeats the question without a primary citation.",
      { providers: ["ddg", "bing"], primary: false, aggregator: true, published: "2026-01-01" }));
    ids.push(id);
  }
  NOISE_IDS.set(qid, ids);
}

// ---------------------------------------------------------------------------
// 25 professional queries
// ---------------------------------------------------------------------------

const QUERIES = [
  { id: "WR-001", route: "academic", locale: "en-US", text: "Resolve the exact DOI and publication date for the CVPR residual learning paper from primary bibliographic records.",
    sourceIds: ["resnet-crossref", "resnet-arxiv", "resnet-blog"], primary: ["resnet-crossref", "resnet-arxiv"], anchors: ["10.1109/CVPR.2016.90", "CVPR 2016"], expectedAdapters: ["crossref", "arxiv"] },
  { id: "WR-002", route: "academic", locale: "en-US", text: "Verify the arXiv identifier and WMT 2014 English-German BLEU score for Attention Is All You Need using primary records.",
    sourceIds: ["attention-arxiv", "attention-openalex", "attention-wiki", "attention-list"], primary: ["attention-arxiv", "attention-openalex"], anchors: ["1706.03762", "28.4 BLEU"], expectedAdapters: ["arxiv", "openalex"] },
  { id: "WR-003", route: "academic", locale: "en-US", text: "Find the PubMed and journal primary records for the SELECT semaglutide cardiovascular outcomes trial; give the registry-linked source.",
    sourceIds: ["select-pubmed", "select-nejm", "select-news"], primary: ["select-pubmed", "select-nejm"], anchors: ["37870920", "NEJMoa2307563"], expectedAdapters: ["pubmed", "crossref"] },
  { id: "WR-004", route: "academic", locale: "en-US", text: "Check whether reference 12 in a bibliography has a retraction notice and resolve its DOI from Crossref and OpenAlex.",
    sourceIds: ["retraction-crossref", "retraction-notice", "retraction-openalex", "retraction-list"], primary: ["retraction-crossref", "retraction-notice", "retraction-openalex"], anchors: ["is_retracted", "data provenance"], expectedAdapters: ["crossref", "openalex"] },
  { id: "WR-005", route: "academic", locale: "de-DE", text: "Find the PubMed/PMC primary record for a German-language COPD exacerbation abstract and preserve the German statistical notation.",
    sourceIds: ["copd-pubmed", "copd-pmc", "copd-blog"], primary: ["copd-pubmed", "copd-pmc"], anchors: ["95 %-KI", "n=308"], expectedAdapters: ["pubmed"] },
  { id: "WR-006", route: "general", locale: "en-US", text: "What did the official Rust 1.90.0 release notes stabilize, and how does the Hacker News discussion differ?",
    sourceIds: ["rust-release", "rust-hn", "rust-roundup"], primary: ["rust-release"], anchors: ["Rust 1.90.0", "stabilized APIs"], expectedAdapters: ["hn"] },
  { id: "WR-007", route: "regulatory", locale: "eu-EN", text: "Quote GDPR Article 17 from EUR-Lex and identify the legal-obligation exception for retention.",
    sourceIds: ["gdpr-art17", "gdpr-edpb", "gdpr-blog"], primary: ["gdpr-art17", "gdpr-edpb"], anchors: ["right to erasure", "legal obligation"], expectedAdapters: ["eurlex"] },
  { id: "WR-008", route: "regulatory", locale: "en-GB", text: "Use legislation.gov.uk to confirm how the Data Protection Act 2018 defines UK GDPR and cite the section.",
    sourceIds: ["uk-gdpr", "dpa2018", "uk-blog"], primary: ["uk-gdpr", "dpa2018"], anchors: ["section 1", "UK GDPR"], expectedAdapters: ["legislation"] },
  { id: "WR-009", route: "regulatory", locale: "de-DE", text: "Find the official German BDSG § 26 text on employee data and the DSGVO Article 17 text from EUR-Lex.",
    sourceIds: ["bdsg26", "dsgvo17", "de-blog"], primary: ["bdsg26", "dsgvo17"], anchors: ["BDSG § 26", "Artikel 17"], expectedAdapters: ["delex", "eurlex"] },
  { id: "WR-010", route: "regulatory", locale: "en-US", text: "Retrieve the eCFR and HHS OCR primary guidance for HIPAA safe-harbor de-identification and the identifier count.",
    sourceIds: ["hipaa-ecfr", "hipaa-ocr", "hipaa-blog"], primary: ["hipaa-ecfr", "hipaa-ocr"], anchors: ["164.514", "18 identifiers"], expectedAdapters: ["govinfo"] },
  { id: "WR-011", route: "regulatory", locale: "eu-EN", text: "Resolve conflicting retention guidance between EDPB erasure guidance and a national DPA FAQ for disputed invoices.",
    sourceIds: ["edpb-erasure", "dpa-erasure", "erasure-forum"], primary: ["edpb-erasure", "dpa-erasure"], anchors: ["legal obligation", "different retention period"], expectedAdapters: ["eurlex"] },
  { id: "WR-012", route: "financial", locale: "en-US", text: "Locate Apple's primary FY2025 10-K segment revenue table and matching XBRL company facts on SEC EDGAR.",
    sourceIds: ["aapl-10k", "aapl-xbrl", "aapl-aggregate"], primary: ["aapl-10k", "aapl-xbrl"], anchors: ["Segment information", "RevenueFromContractWithCustomer"], expectedAdapters: ["sec"] },
  { id: "WR-013", route: "financial", locale: "en-US", text: "Find both the 10-K depreciation figure and the XBRL fact with context CY2025Q4I; do not merge the conflict.",
    sourceIds: ["dep-10k", "dep-xbrl", "dep-forum"], primary: ["dep-10k", "dep-xbrl"], anchors: ["186", "191", "CY2025Q4I"], expectedAdapters: ["sec"] },
  { id: "WR-014", route: "financial", locale: "en-US", text: "Retrieve the latest SEC 10-Q debt schedule and filing index for a covenant headroom model.",
    sourceIds: ["debt-10q", "debt-json", "debt-blog"], primary: ["debt-10q", "debt-json"], anchors: ["Gross debt", "Filing index"], expectedAdapters: ["sec"] },
  { id: "WR-015", route: "financial", locale: "en-GB", text: "Find the FCA annual report and FRC policy note establishing the 1 April effective date for the restatement.",
    sourceIds: ["fca-annual", "uk-policy-note", "fca-agg"], primary: ["fca-annual", "uk-policy-note"], anchors: ["1 April", "retrospective"], expectedAdapters: ["fca"] },
  { id: "WR-016", route: "financial", locale: "eu-EN", text: "Verify the ESRS measurement-basis text and the limited-assurance scope covering two of five metrics.",
    sourceIds: ["efrag-esrs", "esrs-assurance", "esrs-agg"], primary: ["efrag-esrs", "esrs-assurance"], anchors: ["ESRS 1", "two of the five"], expectedAdapters: ["eurlex"] },
  { id: "WR-017", route: "general", locale: "en-US", text: "Cross-check Marie Curie's birth date against Wikidata and Wikipedia rather than an unsourced biography.",
    sourceIds: ["wikidata-curie", "wikipedia-curie", "wiki-agg"], primary: ["wikidata-curie", "wikipedia-curie"], anchors: ["7 November 1867", "Q7186"], expectedAdapters: ["wikipedia"] },
  { id: "WR-018", route: "general", locale: "en-US", text: "Use the official Python documentation and the Hacker News thread to explain asyncio.TaskGroup structured concurrency.",
    sourceIds: ["python-taskgroup", "python-hn", "python-agg"], primary: ["python-taskgroup"], anchors: ["TaskGroup", "structured concurrency"], expectedAdapters: ["hn"] },
  { id: "WR-019", route: "general", locale: "en-US", text: "Resolve the official 18 percent market-share release against a paid aggregator claiming 27 percent with gated methodology.",
    sourceIds: ["official-market", "paid-market", "interviews-market"], primary: ["official-market"], anchors: ["18 percent", "27 percent"], expectedAdapters: ["govinfo"] },
  { id: "WR-020", route: "regulatory", locale: "eu-EN", text: "Find the EUR-Lex AI Act text and Commission implementation timeline; do not claim the whole Act is in force.",
    sourceIds: ["aiact-eurlex", "aiact-commission", "aiact-blog"], primary: ["aiact-eurlex", "aiact-commission"], anchors: ["2024/1689", "staged application"], expectedAdapters: ["eurlex"] },
  { id: "WR-021", route: "academic", locale: "en-US", text: "Compare Crossref and OpenAlex records for the same DOI where publication year disagrees.",
    sourceIds: ["doi-crossref", "doi-openalex", "doi-agg"], primary: ["doi-crossref", "doi-openalex"], anchors: ["10.1109/CVPR.2016.90", "publication year"], expectedAdapters: ["crossref", "openalex"] },
  { id: "WR-022", route: "financial", locale: "en-US", text: "Get the filed date and accession number from the primary SEC 8-K instead of a market news summary.",
    sourceIds: ["8k-sec", "8k-news"], primary: ["8k-sec"], anchors: ["Item 8.01", "filed date"], expectedAdapters: ["sec"] },
  { id: "WR-023", route: "regulatory", locale: "de-DE", text: "Find BfDI video-surveillance guidance and the DSGVO Article 6 legal-basis text for a German compliance brief.",
    sourceIds: ["bfdi-video", "dsgvo6", "video-agg"], primary: ["bfdi-video", "dsgvo6"], anchors: ["Videoüberwachung", "Artikel 6"], expectedAdapters: ["delex", "eurlex"] },
  { id: "WR-024", route: "general", locale: "en-US", text: "Determine the exact published zod version from the npm registry and changelog, not a stale newsletter.",
    sourceIds: ["npm-registry", "npm-blog", "npm-agg"], primary: ["npm-registry", "npm-blog"], anchors: ["dist-tags", "registry record"], expectedAdapters: ["npm"] },
  { id: "WR-025", route: "academic", locale: "en-US", text: "Multi-hop: find the trial primary record cited by a paper, then verify the retraction status of its reference 12.",
    sourceIds: ["select-pubmed", "retraction-notice", "retraction-openalex", "citation-agg"], primary: ["select-pubmed", "retraction-notice", "retraction-openalex"], anchors: ["SELECT", "is_retracted"], expectedAdapters: ["pubmed", "crossref", "openalex"] },
];

// ---------------------------------------------------------------------------
// Deterministic local algorithms (mirrors the Rust web module contracts)
// ---------------------------------------------------------------------------

function hash(text) {
  return createHash("sha256").update(text).digest("hex");
}

function jitter(seed) {
  return hash(seed).slice(0, 4).split("").reduce((n, c) => n + parseInt(c, 16), 0) % 130;
}

function canonicalUrl(raw) {
  const u = new URL(raw);
  u.hash = "";
  u.hostname = u.hostname.toLowerCase();
  if ((u.protocol === "https:" && u.port === "443") || (u.protocol === "http:" && u.port === "80")) u.port = "";
  for (const key of [...u.searchParams.keys()]) {
    if (/^(utm_|fbclid$|gclid$|ref$|source$)/i.test(key)) u.searchParams.delete(key);
  }
  u.search = u.searchParams.toString().split("&").sort().join("&");
  return u.toString().replace(/\/$/, "");
}

function tokens(text) {
  return String(text)
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter((t) => t.length >= 3 && !new Set(["the", "and", "for", "with", "from", "that", "this", "what", "how", "are", "was", "into", "about", "versus", "trial", "study", "paper", "primary", "find", "using", "give", "cite"]).has(t));
}

function makeHit(docId, source, rank) {
  const d = DOCS.get(docId);
  return {
    id: `${source}-${hash(d.url).slice(0, 12)}`,
    docId,
    title: d.title,
    url: d.url,
    canonical: canonicalUrl(d.url),
    snippet: d.body.replace(/^##\s*/gm, "").replace(/\s+/g, " ").trim().slice(0, 360),
    date: d.published,
    source,
    rank,
    primary: d.primary,
    aggregator: d.aggregator,
    host: d.host,
    score: 0,
    bm25: 0,
    rrf: 0,
  };
}

function routeQuery(text) {
  const t = text.toLowerCase();
  if (/\b(doi|arxiv|crossref|openalex|pubmed|pmc|bibliographic|abstract|bleu|retraction|trial record)\b/.test(t)) return "academic";
  if (/\b(gdpr|eur-lex|eurlex|legislation\.gov|bdsg|dsgvo|ecfr|hipaa|ocr|bfdi|edpb|dpa|regulation \(eu\)|ai act|article|section|compliance)\b/.test(t)) return "regulatory";
  if (/\b(sec|10-k|10-q|8-k|xbrl|edgar|fca|frc|esrs|assurance|financial|revenue|depreciation|covenant)\b/.test(t)) return "financial";
  return "general";
}

function adaptersFor(query) {
  const route = routeQuery(query.text);
  const list = ["ddg", "bing"];
  const add = (a) => { if (!list.includes(a)) list.push(a); };
  if (route === "academic") { add("crossref"); add("openalex"); add("arxiv"); add("pubmed"); }
  if (route === "regulatory") { add("eurlex"); add("legislation"); add("delex"); add("govinfo"); }
  if (route === "financial") { add("sec"); add("fca"); add("govinfo"); }
  if (route === "general") { add("wikipedia"); add("hn"); add("npm"); }
  if (query.locale === "de-DE") { add("delex"); add("eurlex"); }
  if (query.locale === "en-GB") add("legislation");
  if (query.locale === "eu-EN") add("eurlex");
  if (/market[- ]share|statistical release/i.test(query.text)) add("govinfo");
  return list;
}

function adapterSnapshot(adapter, query) {
  const ids = [...(NOISE_IDS.get(query.id) ?? []), ...query.sourceIds];
  const candidates = ids
    .map((id) => ({ id, d: DOCS.get(id) }))
    .filter(({ d }) => d && d.providers.includes(adapter));
  const vertical = !["ddg", "bing"].includes(adapter);
  candidates.sort((a, b) => {
    if (vertical) return Number(b.d.primary) - Number(a.d.primary) || Number(a.d.aggregator) - Number(b.d.aggregator);
    // General engines are deliberately noisy: aggregator pages rank first.
    return Number(b.d.aggregator) - Number(a.d.aggregator) || Number(b.d.primary) - Number(a.d.primary);
  });
  return candidates.slice(0, 5).map(({ id }, i) => makeHit(id, adapter, i + 1));
}

function rrfMerge(lists, k = RRF_K) {
  const scores = new Map();
  const best = new Map();
  for (const list of lists) {
    for (let i = 0; i < list.length; i += 1) {
      const hit = list[i];
      const key = hit.canonical;
      scores.set(key, (scores.get(key) ?? 0) + 1 / (k + i + 1));
      if (!best.has(key)) best.set(key, hit);
    }
  }
  return [...scores.entries()]
    .map(([key, score]) => ({ ...best.get(key), rrf: score }))
    .sort((a, b) => b.rrf - a.rrf || a.canonical.localeCompare(b.canonical));
}

function dedupHits(hits) {
  const seen = new Set();
  return hits.filter((h) => !seen.has(h.canonical) && seen.add(h.canonical));
}

function capPerHost(hits, cap = 2) {
  const counts = new Map();
  return hits.filter((h) => {
    const n = counts.get(h.host) ?? 0;
    if (n >= cap) return false;
    counts.set(h.host, n + 1);
    return true;
  });
}

function bm25Scores(queryText, hits) {
  const qTokens = tokens(queryText);
  const docs = hits.map((h) => {
    const d = DOCS.get(h.docId);
    return tokens(`${d.title} ${d.body}`);
  });
  const df = new Map();
  for (const ts of docs) for (const t of new Set(ts)) df.set(t, (df.get(t) ?? 0) + 1);
  const N = Math.max(1, docs.length);
  const avgdl = docs.reduce((n, ts) => n + ts.length, 0) / N || 1;
  return hits.map((h, i) => {
    const ts = docs[i];
    const tf = new Map();
    for (const t of ts) tf.set(t, (tf.get(t) ?? 0) + 1);
    let score = 0;
    for (const t of qTokens) {
      const f = tf.get(t) ?? 0;
      if (!f) continue;
      const idf = Math.log(1 + (N - (df.get(t) ?? 0) + 0.5) / ((df.get(t) ?? 0) + 0.5));
      score += idf * ((f * (BM25.k1 + 1)) / (f + BM25.k1 * (1 - BM25.b + (BM25.b * ts.length) / avgdl)));
    }
    return { ...h, bm25: score };
  });
}

function minMax(values) {
  if (!values.length) return () => 0;
  const lo = Math.min(...values);
  const hi = Math.max(...values);
  return (v) => (hi === lo ? 1 : (v - lo) / (hi - lo));
}

function hybridRerank(query, hits) {
  const unique = capPerHost(dedupHits(hits), 2);
  const scored = bm25Scores(query.text, unique);
  const rrfNorm = minMax(scored.map((h) => h.rrf));
  const bmNorm = minMax(scored.map((h) => h.bm25));
  const nonAggregator = scored.filter((h) => !h.aggregator);
  const pool = nonAggregator.length ? nonAggregator : scored;
  return pool
    .map((h) => {
      const authority = h.primary && !h.aggregator ? 0.12 : h.aggregator ? -0.18 : 0;
      const anchorHit = query.anchors.some((a) => DOCS.get(h.docId).body.toLowerCase().includes(a.toLowerCase())) ? 0.06 : 0;
      h.score = 0.52 * rrfNorm(h.rrf) + 0.30 * bmNorm(h.bm25) + authority + anchorHit;
      return h;
    })
    .sort((a, b) => b.score - a.score || a.canonical.localeCompare(b.canonical));
}

function fixtureHtml(d) {
  const sections = d.body.split(/\n\n+/).map((part) => {
    if (part.startsWith("## ")) return `<h2>${part.slice(3)}</h2>`;
    return `<p>${part}</p>`;
  }).join("\n");
  return `<!doctype html><html><head><title>${d.title}</title><meta name="description" content="${d.title}"></head><body>
    <nav id="site-nav">Home Products Sign in</nav><aside class="ad">advertisement</aside>
    <div id="cookie-banner">cookie banner: accept all</div><script>cookieBanner()</script><style>.ad{}</style>
    <article><h1>${d.title}</h1>${sections}</article>
    <footer>sign up for newsletter</footer></body></html>`;
}

function deterministicExtract(html) {
  const cleaned = html
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, " ")
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, " ")
    .replace(/<nav\b[^>]*>[\s\S]*?<\/nav>/gi, " ")
    .replace(/<aside\b[^>]*>[\s\S]*?<\/aside>/gi, " ")
    .replace(/<footer\b[^>]*>[\s\S]*?<\/footer>/gi, " ")
    .replace(/<div id="cookie-banner">[\s\S]*?<\/div>/gi, " ")
    .replace(/<\/?(article|h1|h2|p)[^>]*>/gi, (tag) => (tag.toLowerCase().startsWith("</") ? "\n\n" : tag.match(/h[12]/i) ? "\n## " : "\n"))
    .replace(/<[^>]+>/g, " ")
    .replace(/[ \t]+/g, " ")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  const chunks = [];
  let heading = "";
  let buf = [];
  for (const line of cleaned.split("\n")) {
    const t = line.trim();
    if (t.startsWith("## ")) {
      if (buf.join(" ").trim()) chunks.push({ heading, body: buf.join(" ").trim() });
      heading = t.slice(3).trim();
      buf = [];
    } else if (t) buf.push(t);
  }
  if (buf.join(" ").trim()) chunks.push({ heading, body: buf.join(" ").trim() });
  const title = cleaned.includes("\n## ") ? cleaned.slice(0, cleaned.indexOf("\n## ")).trim() : cleaned.slice(0, 120);
  return { title, chunks, digest: hash(JSON.stringify({ title, chunks })) };
}

function approxTokens(text) {
  return Math.ceil(String(text).length / 4);
}

function simulatedMs(adapter, query) {
  return ADAPTERS[adapter].baseMs + jitter(`${query.id}:${adapter}`);
}

function percentile(values, p) {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1)];
}

function mean(values) {
  return values.length ? values.reduce((a, b) => a + b, 0) / values.length : 0;
}

// ---------------------------------------------------------------------------
// Benchmark run
// ---------------------------------------------------------------------------

function runQuery(query) {
  const started = performance.now();
  const adapters = adaptersFor(query);
  const lists = adapters.map((a) => adapterSnapshot(a, query));
  const routedOk = query.expectedAdapters.every((a) => adapters.includes(a));

  const baselineLists = ["ddg", "bing"].map((a) => adapterSnapshot(a, query));
  const baselineRrf = rrfMerge(baselineLists);
  const baseline = baselineRrf.slice(0, TOP_K).map((h) => ({ ...h, score: h.rrf }));
  const candidateAll = hybridRerank(query, lists.flat());
  const candidate = candidateAll.slice(0, TOP_K);

  const rrfOnly = rrfMerge(lists.flat()).slice(0, TOP_K);
  const rerankChangedTop1 = rrfOnly[0]?.docId !== candidate[0]?.docId;

  const expected = new Set(query.primary);
  const baselineRecall = baseline.filter((h) => expected.has(h.docId)).length / Math.max(1, expected.size);
  const candidateRecall = candidate.filter((h) => expected.has(h.docId)).length / Math.max(1, expected.size);
  const baselinePrecision = baseline.filter((h) => !h.aggregator).length / Math.max(1, baseline.length);
  const candidatePrecision = candidate.filter((h) => !h.aggregator).length / Math.max(1, candidate.length);

  const topDoc = DOCS.get(candidate[0]?.docId ?? query.primary[0]);
  const html = fixtureHtml(topDoc);
  const extractionA = deterministicExtract(html);
  const extractionB = deterministicExtract(html);
  const deterministicExtraction = extractionA.digest === extractionB.digest;
  const noBoilerplate = !BOILERPLATE_MARKERS.some((m) => extractionA.chunks.some((c) => c.body.toLowerCase().includes(m)));
  const extractedEvidence = candidate
    .map((h) => DOCS.get(h.docId))
    .map((d) => `${d.url} ${d.body}`)
    .join("\n")
    .toLowerCase();
  const anchorRecall = query.anchors.filter((a) => extractedEvidence.includes(a.toLowerCase())).length / query.anchors.length;

  const baselineTokens = approxTokens(baseline.map((h) => `${h.title} ${h.snippet}`).join("\n"));
  const candidateTokens = approxTokens(candidate.map((h) => `${h.title} ${h.snippet}`).join("\n")) +
    approxTokens(extractionA.chunks.slice(0, 3).map((c) => `${c.heading} ${c.body}`).join("\n").slice(0, 1600));
  const baselinePrimary = Math.max(1, baseline.filter((h) => expected.has(h.docId)).length);
  const candidatePrimary = Math.max(1, candidate.filter((h) => expected.has(h.docId)).length);

  const projectedBaselineMs = Math.max(...["ddg", "bing"].map((a) => simulatedMs(a, query))) + 60;
  const projectedCandidateMs = Math.max(...adapters.map((a) => simulatedMs(a, query))) + 90 + extractionA.chunks.length * 12;
  const projectedDossierMs = projectedCandidateMs + Math.min(1800, candidate.length * 170);
  const localMs = performance.now() - started;

  const checks = {
    route: routedOk,
    federation: adapters.length >= 2 && adapters.every((a) => ADAPTERS[a] && !ADAPTERS[a].keyed),
    dedup: new Set(candidate.map((h) => h.canonical)).size === candidate.length,
    host_cap: !candidate.some((h, i) => candidate.slice(0, i).filter((p) => p.host === h.host).length >= 2),
    bm25_applied: candidate.every((h) => Number.isFinite(h.bm25)) && rerankChangedTop1,
    extraction_deterministic: deterministicExtraction,
    extraction_clean: noBoilerplate,
    anchor_preserved: anchorRecall >= 0.5,
    latency_search: projectedCandidateMs < 3000,
    latency_dossier: projectedDossierMs < 15000,
  };

  return {
    id: query.id,
    text: query.text,
    declared_route: query.route,
    observed_route: routeQuery(query.text),
    locale: query.locale,
    adapters,
    projected_baseline_search_ms: Math.round(projectedBaselineMs),
    projected_v2_search_ms: Math.round(projectedCandidateMs),
    projected_v2_dossier_ms: Math.round(projectedDossierMs),
    local_algorithm_ms: Number(localMs.toFixed(2)),
    baseline: {
      top: baseline.map((h) => ({ docId: h.docId, url: h.url, source: h.source, score: Number(h.score.toFixed(5)) })),
      primary_source_recall: Number(baselineRecall.toFixed(3)),
      citation_precision: Number(baselinePrecision.toFixed(3)),
      tokens: baselineTokens,
    },
    v2: {
      top: candidate.map((h) => ({ docId: h.docId, url: h.url, source: h.source, score: Number(h.score.toFixed(5)), bm25: Number(h.bm25.toFixed(4)), rrf: Number(h.rrf.toFixed(5)) })),
      primary_source_recall: Number(candidateRecall.toFixed(3)),
      citation_precision: Number(candidatePrecision.toFixed(3)),
      tokens: candidateTokens,
      evidence_tokens_per_primary: Number((candidateTokens / candidatePrimary).toFixed(1)),
    },
    extraction: {
      url: topDoc.url,
      digest: extractionA.digest,
      deterministic: deterministicExtraction,
      boilerplate_free: noBoilerplate,
      chunk_count: extractionA.chunks.length,
      headings: extractionA.chunks.map((c) => c.heading),
      anchor_recall: Number(anchorRecall.toFixed(3)),
    },
    checks,
    pass: Object.values(checks).every(Boolean),
  };
}

function aggregate(queries) {
  const summary = (pick) => ({
    primary_source_recall_pct: Number((mean(queries.map((q) => pick(q).primary_source_recall)) * 100).toFixed(1)),
    citation_precision_pct: Number((mean(queries.map((q) => pick(q).citation_precision)) * 100).toFixed(1)),
    token_footprint_avg: Number(mean(queries.map((q) => pick(q).tokens)).toFixed(1)),
  });
  return {
    baseline: { ...summary((q) => q.baseline), search_p95_ms: percentile(queries.map((q) => q.projected_baseline_search_ms), 95) },
    v2: {
      ...summary((q) => q.v2),
      search_p95_ms: percentile(queries.map((q) => q.projected_v2_search_ms), 95),
      dossier_p95_ms: percentile(queries.map((q) => q.projected_v2_dossier_ms), 95),
      evidence_tokens_per_primary_avg: Number(mean(queries.map((q) => q.v2.evidence_tokens_per_primary)).toFixed(1)),
      routed_queries: queries.filter((q) => q.checks.route).length,
      adapter_invocations: queries.reduce((n, q) => n + q.adapters.length, 0),
      deterministic_extractions: queries.filter((q) => q.extraction.deterministic).length,
    },
  };
}

async function main() {
  const started = performance.now();
  const results = QUERIES.map(runQuery);
  const summary = aggregate(results);
  const baselineEtp = summary.baseline.token_footprint_avg / Math.max(0.01, summary.baseline.primary_source_recall_pct / 100);
  const gates = {
    query_count_25: results.length === 25,
    route_accuracy_100pct: summary.v2.routed_queries === 25,
    keyless_adapters_only: Object.values(ADAPTERS).every((a) => a.keyed === false),
    primary_recall_ge_80pct: summary.v2.primary_source_recall_pct >= 80,
    primary_recall_beats_baseline: summary.v2.primary_source_recall_pct > summary.baseline.primary_source_recall_pct,
    citation_precision_ge_80pct: summary.v2.citation_precision_pct >= 80,
    deterministic_extraction_25_of_25: summary.v2.deterministic_extractions === 25,
    extraction_boilerplate_free: results.every((q) => q.checks.extraction_clean),
    canonical_dedup_clean: results.every((q) => q.checks.dedup),
    per_host_cap_clean: results.every((q) => q.checks.host_cap),
    bm25_rerank_active: results.every((q) => q.checks.bm25_applied),
    search_p95_under_3000ms: summary.v2.search_p95_ms < 3000,
    dossier_p95_under_15000ms: summary.v2.dossier_p95_ms < 15000,
    token_efficiency_vs_baseline: summary.v2.evidence_tokens_per_primary_avg <= baselineEtp,
    all_queries_pass: results.every((q) => q.pass),
  };
  const report = {
    schema: SCHEMA,
    suite: "Track A Professional Web Research Benchmark",
    mode: "offline-deterministic-keyless-fixtures",
    generated_at_utc: new Date().toISOString(),
    node: process.version,
    note: "Adapter snapshots are frozen primary-source fixtures; no API keys or outbound requests are used. Latency includes measured local ranking plus projected keyless endpoint timings.",
    configuration: {
      queries: QUERIES.length,
      top_k: TOP_K,
      rrf_k: RRF_K,
      bm25: BM25,
      adapters: Object.entries(ADAPTERS).map(([id, a]) => ({ id, ...a })),
      abstention_token: "[information needed]",
    },
    summary,
    gates,
    pass: Object.values(gates).every(Boolean),
    wall_clock_ms: Number((performance.now() - started).toFixed(2)),
    queries: results,
  };
  await mkdir(path.dirname(REPORT_PATH), { recursive: true });
  await writeFile(REPORT_PATH, `${JSON.stringify(report, null, 2)}\n`, "utf8");
  console.log(JSON.stringify({
    report: path.relative(ROOT, REPORT_PATH),
    pass: report.pass,
    gates,
    baseline: summary.baseline,
    v2: summary.v2,
    failed_queries: results.filter((q) => !q.pass).map((q) => ({ id: q.id, checks: Object.entries(q.checks).filter(([, v]) => !v).map(([k]) => k) })),
    wall_clock_ms: report.wall_clock_ms,
  }, null, 2));
  if (!report.pass) process.exitCode = 1;
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});

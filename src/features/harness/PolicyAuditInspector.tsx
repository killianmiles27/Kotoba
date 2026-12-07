import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Building2,
  CheckCircle2,
  Database,
  Download,
  FileText,
  Fingerprint,
  Globe2,
  Hash,
  KeyRound,
  Lock,
  RefreshCw,
  Scale,
  ScrollText,
  Search,
  Server,
  Shield,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import type {
  AuditChainStatus,
  AuditEvent,
  BundleSummary,
  DeploymentProfile,
  DlpScanResult,
  LegalHold,
  McpPinView,
  SignedCheckpoint,
  SignedSkillView,
} from "../../lib/harnessTypes";
import {
  createAuditCheckpoint,
  exportAuditSiemBundle,
  getAuditChainStatus,
  getDeploymentProfile,
  listAuditEvents,
  listLegalHolds,
  listPinnedMcpServers,
  listSignedSkills,
  scanDlpText,
  setDeploymentProfile,
} from "../../lib/harnessIpc";
import {
  formatShortIso,
  HashChip,
  SectionHeader,
  StatusPill,
  toneColor,
  truncateHash,
  type Tone,
} from "./harnessUi";

type TabId = "profiles" | "audit" | "dlp" | "trust";

interface Notice {
  tone: Tone;
  text: string;
}

interface ProfileMeta {
  id: DeploymentProfile;
  label: string;
  shortLabel: string;
  icon: LucideIcon;
  tagline: string;
  egress: string;
  localAi: string;
  dlp: string;
  audit: string;
  useCase: string;
  tone: "mint" | "accent" | "warning" | "presence";
}

const PROFILES: ProfileMeta[] = [
  {
    id: "standard",
    label: "Standard",
    shortLabel: "Standard",
    icon: Shield,
    tagline: "Individual & SMB office work",
    egress: "Allowed — BYOK + web search",
    localAi: "Optional Strata / Ollama",
    dlp: "OS keychain secrets; optional DLP warnings",
    audit: "Local audit log; standard write approvals",
    useCase: "Personal and small-team productivity",
    tone: "accent",
  },
  {
    id: "enterprise",
    label: "Enterprise",
    shortLabel: "Enterprise",
    icon: Building2,
    tagline: "Finance, legal, consulting, EU GDPR",
    egress: "Allowlisted endpoints only; telemetry off",
    localAi: "Local or approved enterprise gateway",
    dlp: "SQLCipher DB; DLP warning/block on egress",
    audit: "Hash-chained log; SIEM export; signed skills/MCP",
    useCase: "Policy-governed team deployments",
    tone: "mint",
  },
  {
    id: "healthcare_hipaa",
    label: "Healthcare / HIPAA",
    shortLabel: "HIPAA",
    icon: FileText,
    tagline: "Hospitals, clinics, pharma admin",
    egress: "Deny-by-default; BAA-allowlisted only; zero telemetry",
    localAi: "Local-only preferred",
    dlp: "Mandatory SQLCipher + matter isolation; PHI egress gate",
    audit: "Signed hash-chain; clinical sign-off; legal hold",
    useCase: "PHI workflows with explicit human sign-off",
    tone: "warning",
  },
  {
    id: "defense_airgap",
    label: "Defense / Air-Gap",
    shortLabel: "Air-Gap",
    icon: Lock,
    tagline: "Defense contractors, CUI, air-gapped networks",
    egress: "Hard zero-egress — cloud, web, DNS, fonts disabled",
    localAi: "Local-only verified offline bundles",
    dlp: "Mandatory encryption; CUI tags; zero external temp leaks",
    audit: "Signed hash-chain; WORM export; two-person review",
    useCase: "NIST SP 800-171 / CUI offline operations",
    tone: "presence",
  },
];

const TABS: Array<{ id: TabId; label: string; icon: LucideIcon }> = [
  { id: "profiles", label: "Profiles & Policy", icon: Shield },
  { id: "audit", label: "Audit Chain", icon: Activity },
  { id: "dlp", label: "DLP Scanner", icon: Search },
  { id: "trust", label: "Skills, MCP & Holds", icon: Database },
];

const FINDING_META: Record<string, { label: string; family: "PII" | "PHI" | "CUI" | "SECRET" }> = {
  ssn: { label: "Social Security number", family: "PII" },
  mrn: { label: "Medical record number", family: "PHI" },
  dob: { label: "Date of birth", family: "PHI" },
  patient_name: { label: "Patient name", family: "PHI" },
  credit_card: { label: "Payment card number", family: "PII" },
  api_key_or_secret: { label: "API key or secret", family: "SECRET" },
  cui_marking: { label: "CUI marking", family: "CUI" },
  email: { label: "Email address", family: "PII" },
  phone: { label: "Phone number", family: "PII" },
};

const S: Record<string, React.CSSProperties> = {
  root: {
    width: "100%",
    maxWidth: "100%",
    boxSizing: "border-box",
    color: "var(--ink)",
    fontFamily: "var(--font-ui)",
  },
  header: {
    display: "flex",
    alignItems: "flex-start",
    justifyContent: "space-between",
    gap: 12,
    flexWrap: "wrap",
    marginBottom: 14,
  },
  eyebrow: {
    fontSize: 11,
    fontWeight: 700,
    letterSpacing: "0.14em",
    textTransform: "uppercase",
    color: "var(--ink-secondary)",
    marginBottom: 4,
  },
  title: { margin: 0, fontSize: 20, lineHeight: 1.2, fontWeight: 700 },
  subtitle: { margin: "6px 0 0", fontSize: 12, color: "var(--ink-secondary)", lineHeight: 1.5 },
  tabList: {
    display: "flex",
    gap: 4,
    padding: 4,
    borderRadius: 10,
    backgroundColor: "var(--surface-2)",
    border: "1px solid var(--border)",
    overflowX: "auto",
    scrollbarWidth: "thin",
    marginBottom: 16,
  },
  tab: {
    display: "inline-flex",
    alignItems: "center",
    gap: 7,
    flex: "0 0 auto",
    padding: "8px 12px",
    borderRadius: 7,
    border: "1px solid transparent",
    backgroundColor: "transparent",
    color: "var(--ink-secondary)",
    fontSize: 12,
    fontWeight: 600,
    whiteSpace: "nowrap",
  },
  tabActive: {
    backgroundColor: "var(--surface-solid)",
    borderColor: "var(--border-strong)",
    color: "var(--ink)",
    boxShadow: "var(--shadow-sheet)",
  },
  panel: {
    minWidth: 0,
    padding: 0,
    boxSizing: "border-box",
  },
  sectionTitle: {
    display: "flex",
    alignItems: "center",
    gap: 8,
    margin: "0 0 4px",
    fontSize: 13,
    fontWeight: 700,
    color: "var(--ink)",
  },
  sectionHint: { margin: "0 0 14px", fontSize: 12, color: "var(--ink-secondary)", lineHeight: 1.45 },
  grid: {
    display: "grid",
    gridTemplateColumns: "repeat(auto-fit, minmax(230px, 1fr))",
    alignItems: "start",
    gap: 12,
  },
  card: {
    minWidth: 0,
    textAlign: "left",
    borderRadius: 10,
    border: "1px solid var(--border)",
    backgroundColor: "var(--bg-elevated)",
    padding: 13,
    boxSizing: "border-box",
    transition: "border-color 120ms ease, background-color 120ms ease",
  },
  cardActive: {
    borderColor: "var(--accent)",
    backgroundColor: "var(--accent-soft)",
    boxShadow: "0 0 0 2px var(--accent-soft)",
  },
  cardSelected: {
    borderColor: "var(--accent-btn)",
    boxShadow: "0 0 0 2px var(--accent-soft)",
  },
  cardTop: {
    display: "flex",
    alignItems: "flex-start",
    justifyContent: "space-between",
    gap: 8,
    minHeight: 28,
    marginBottom: 8,
  },
  cardIcon: {
    display: "inline-flex",
    alignItems: "center",
    justifyContent: "center",
    width: 28,
    height: 28,
    flex: "0 0 28px",
    borderRadius: 8,
    backgroundColor: "var(--accent-soft)",
    color: "var(--accent)",
  },
  cardTitle: { margin: 0, fontSize: 13, fontWeight: 700, color: "var(--ink)" },
  cardMeta: { margin: "3px 0 0", fontSize: 12, color: "var(--ink-secondary)", lineHeight: 1.4 },
  detailGrid: {
    display: "grid",
    gridTemplateColumns: "repeat(auto-fit, minmax(210px, 1fr))",
    gap: 10,
    marginTop: 14,
  },
  detail: {
    minWidth: 0,
    borderRadius: 8,
    border: "1px solid var(--border)",
    backgroundColor: "var(--bg-elevated)",
    padding: 10,
  },
  detailLabel: {
    display: "flex",
    alignItems: "center",
    gap: 6,
    fontSize: 11,
    fontWeight: 700,
    letterSpacing: "0.08em",
    textTransform: "uppercase",
    color: "var(--ink-secondary)",
    marginBottom: 5,
  },
  detailValue: { fontSize: 12, color: "var(--ink)", lineHeight: 1.45, overflowWrap: "anywhere" },
  notice: {
    display: "flex",
    alignItems: "flex-start",
    gap: 10,
    marginTop: 16,
    padding: 12,
    borderRadius: 9,
    border: "1px solid var(--border-strong)",
    backgroundColor: "var(--surface-2)",
    fontSize: 12,
    lineHeight: 1.6,
    color: "var(--ink-secondary)",
  },
  toolbar: {
    display: "flex",
    alignItems: "center",
    flexWrap: "wrap",
    gap: 8,
    marginBottom: 14,
  },
  metricRow: {
    display: "grid",
    gridTemplateColumns: "repeat(auto-fit, minmax(140px, 1fr))",
    gap: 10,
    marginBottom: 14,
  },
  metric: {
    borderRadius: 9,
    border: "1px solid var(--border)",
    backgroundColor: "var(--bg-elevated)",
    padding: 11,
    minWidth: 0,
  },
  metricLabel: { fontSize: 11, textTransform: "uppercase", letterSpacing: "0.08em", color: "var(--ink-secondary)", fontWeight: 700 },
  metricValue: { marginTop: 5, fontSize: 16, fontWeight: 700, color: "var(--ink)", overflowWrap: "anywhere" },
  button: {
    display: "inline-flex",
    alignItems: "center",
    justifyContent: "center",
    gap: 7,
    minHeight: 32,
    padding: "7px 11px",
    borderRadius: 7,
    border: "1px solid var(--border-strong)",
    backgroundColor: "var(--surface-solid)",
    color: "var(--ink)",
    fontSize: 12,
    fontWeight: 650,
  },
  buttonPrimary: {
    backgroundColor: "var(--accent-btn)",
    borderColor: "var(--accent-btn)",
    color: "var(--accent-btn-ink)",
  },
  buttonDisabled: { opacity: 0.55, cursor: "not-allowed" },
  buttonPrimaryDisabled: {
    backgroundColor: "#1e3a8a",
    borderColor: "#1e3a8a",
    color: "#ffffff",
    opacity: 1,
    cursor: "not-allowed",
  },
  badge: {
    display: "inline-flex",
    alignItems: "center",
    gap: 5,
    padding: "4px 8px",
    borderRadius: 999,
    border: "1px solid var(--border)",
    backgroundColor: "var(--surface-2)",
    color: "var(--ink-secondary)",
    fontSize: 11,
    fontWeight: 750,
    letterSpacing: "0.06em",
    textTransform: "uppercase",
    whiteSpace: "nowrap",
  },
  tableWrap: {
    width: "100%",
    maxWidth: "100%",
    overflowX: "auto",
    border: "1px solid var(--border)",
    borderRadius: 9,
    backgroundColor: "var(--bg-elevated)",
  },
  table: { width: "100%", borderCollapse: "collapse", fontSize: 12, minWidth: 720 },
  th: {
    position: "sticky",
    top: 0,
    textAlign: "left",
    padding: "9px 10px",
    fontSize: 11,
    fontWeight: 750,
    letterSpacing: "0.07em",
    textTransform: "uppercase",
    color: "var(--ink-secondary)",
    backgroundColor: "var(--surface-2)",
    borderBottom: "1px solid var(--border)",
    whiteSpace: "nowrap",
  },
  td: {
    padding: "9px 10px",
    borderBottom: "1px solid var(--border)",
    color: "var(--ink-secondary)",
    verticalAlign: "top",
  },
  mono: { fontFamily: "var(--font-mono)", fontSize: 11.5, color: "var(--ink-secondary)" },
  textarea: {
    width: "100%",
    minHeight: 150,
    boxSizing: "border-box",
    resize: "vertical",
    borderRadius: 9,
    border: "1px solid var(--border-strong)",
    backgroundColor: "var(--code-bg)",
    color: "var(--ink)",
    padding: 11,
    fontFamily: "var(--font-mono)",
    fontSize: 12,
    lineHeight: 1.6,
  },
  label: { display: "block", fontSize: 12, fontWeight: 700, color: "var(--ink-secondary)", marginBottom: 7 },
  pre: {
    margin: 0,
    padding: 11,
    borderRadius: 9,
    border: "1px solid var(--border)",
    backgroundColor: "var(--code-bg)",
    color: "var(--ink)",
    fontFamily: "var(--font-mono)",
    fontSize: 12,
    lineHeight: 1.6,
    whiteSpace: "pre-wrap",
    wordBreak: "break-word",
    maxHeight: 220,
    overflowY: "auto",
  },
  list: { display: "flex", flexDirection: "column", gap: 8, maxHeight: 260, overflowY: "auto", paddingRight: 2 },
  listItem: {
    minWidth: 0,
    borderRadius: 8,
    border: "1px solid var(--border)",
    backgroundColor: "var(--bg-elevated)",
    padding: 10,
  },
  row: { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" },
  empty: {
    borderRadius: 8,
    border: "1px dashed var(--border-strong)",
    backgroundColor: "var(--surface-2)",
    padding: 14,
    color: "var(--ink-secondary)",
    fontSize: 12,
    textAlign: "center",
  },
  message: {
    display: "flex",
    alignItems: "center",
    gap: 7,
    marginTop: 12,
    padding: "9px 11px",
    borderRadius: 8,
    border: "1px solid var(--border)",
    backgroundColor: "var(--surface-2)",
    color: "var(--ink-secondary)",
    fontSize: 12,
  },
  subhead: {
    display: "flex",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
    flexWrap: "wrap",
    margin: "18px 0 8px",
  },
  applyRow: {
    display: "flex",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
    flexWrap: "wrap",
    marginTop: 14,
    padding: "10px 12px",
    borderRadius: 9,
    border: "1px solid var(--border)",
    backgroundColor: "var(--surface-2)",
  },
  applyCopy: { display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: "1 1 260px" },
  applyTitle: { fontSize: 12, fontWeight: 700, color: "var(--ink)" },
  applyHint: { fontSize: 11, color: "var(--ink-secondary)", lineHeight: 1.45 },
};

function isDeploymentProfile(value: string): value is DeploymentProfile {
  return PROFILES.some((p) => p.id === value);
}

function networkPolicyLabel(policy: McpPinView["network_policy"]): string {
  if (!policy) return "network: none";
  if (typeof policy === "string") return `network: ${policy}`;
  const hosts = (policy as { allowed_hosts?: unknown }).allowed_hosts;
  if (Array.isArray(hosts) && hosts.length > 0) return `allowlist: ${hosts.join(", ")}`;
  return "network: none";
}

function noticeStyle(notice: Notice): React.CSSProperties {
  return { borderColor: toneColor(notice.tone), color: "var(--ink-secondary)" };
}

function Chip({ children, tone, title }: { children: React.ReactNode; tone?: Tone; title?: string }) {
  return (
    <StatusPill tone={tone} toneBorder="color" style={S.badge} title={title}>
      {children}
    </StatusPill>
  );
}

function Metric({ label, value, icon: Icon }: { label: string; value: React.ReactNode; icon?: LucideIcon }) {
  return (
    <div style={S.metric}>
      <div style={S.metricLabel}>{Icon ? <Icon size={11} style={{ verticalAlign: -2, marginRight: 5 }} /> : null}{label}</div>
      <div style={S.metricValue}>{value}</div>
    </div>
  );
}

function EmptyState({ children }: { children: React.ReactNode }) {
  return <div style={S.empty}>{children}</div>;
}

export const PolicyAuditInspector: React.FC<{ onProfileChange?: (profile: DeploymentProfile) => void }> = ({
  onProfileChange,
}) => {
  const [activeTab, setActiveTab] = useState<TabId>("profiles");
  const [activeProfile, setActiveProfile] = useState<DeploymentProfile>("standard");
  const [selectedProfileId, setSelectedProfileId] = useState<DeploymentProfile>("standard");
  const [applyingProfile, setApplyingProfile] = useState<DeploymentProfile | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);

  const [chainStatus, setChainStatus] = useState<AuditChainStatus | null>(null);
  const [events, setEvents] = useState<AuditEvent[]>([]);
  const [loadingAudit, setLoadingAudit] = useState(true);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [checkpoint, setCheckpoint] = useState<SignedCheckpoint | null>(null);
  const [bundle, setBundle] = useState<BundleSummary | null>(null);
  const [busyAction, setBusyAction] = useState<"checkpoint" | "export" | null>(null);

  const [scanText, setScanText] = useState("");
  const [scanResult, setScanResult] = useState<DlpScanResult | null>(null);
  const [scanning, setScanning] = useState(false);

  const [skills, setSkills] = useState<SignedSkillView[]>([]);
  const [mcpServers, setMcpServers] = useState<McpPinView[]>([]);
  const [holds, setHolds] = useState<LegalHold[]>([]);
  const [loadingTrust, setLoadingTrust] = useState(true);
  const [trustError, setTrustError] = useState<string | null>(null);

  const loadProfile = useCallback(async () => {
    try {
      const view = await getDeploymentProfile();
      if (isDeploymentProfile(view.profile)) {
        setActiveProfile(view.profile);
        setSelectedProfileId(view.profile);
      }
    } catch (error) {
      setNotice({ tone: "warning", text: `Could not load deployment profile: ${error instanceof Error ? error.message : String(error)}` });
    }
  }, []);

  const loadAudit = useCallback(async () => {
    setLoadingAudit(true);
    const errors: string[] = [];
    const [statusResult, eventsResult] = await Promise.allSettled([getAuditChainStatus(), listAuditEvents(250)]);
    if (statusResult.status === "fulfilled") {
      setChainStatus(statusResult.value);
    } else {
      errors.push(`Audit status unavailable: ${statusResult.reason instanceof Error ? statusResult.reason.message : String(statusResult.reason)}`);
    }
    if (eventsResult.status === "fulfilled") {
      setEvents([...eventsResult.value].sort((a, b) => a.seq - b.seq));
    } else {
      errors.push(`Event log unavailable: ${eventsResult.reason instanceof Error ? eventsResult.reason.message : String(eventsResult.reason)}`);
    }
    setAuditError(errors.length ? errors.join(" · ") : null);
    setLoadingAudit(false);
  }, []);

  const loadTrust = useCallback(async () => {
    setLoadingTrust(true);
    const results = await Promise.allSettled([listSignedSkills(), listPinnedMcpServers(), listLegalHolds()]);
    const failures: string[] = [];
    if (results[0].status === "fulfilled") setSkills(results[0].value);
    else failures.push("signed skills");
    if (results[1].status === "fulfilled") setMcpServers(results[1].value);
    else failures.push("MCP pins");
    if (results[2].status === "fulfilled") setHolds(results[2].value);
    else failures.push("legal holds");
    setTrustError(failures.length ? `Unavailable: ${failures.join(", ")}` : null);
    setLoadingTrust(false);
  }, []);

  useEffect(() => {
    void loadProfile();
    void loadAudit();
    void loadTrust();
    // Initial governance-state hydration only.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const orderedEvents = useMemo(() => [...events].sort((a, b) => a.seq - b.seq), [events]);
  const verifiedSkills = useMemo(() => skills.filter((skill) => skill.verified).length, [skills]);
  const activeHolds = useMemo(() => holds.filter((hold) => !hold.released_at), [holds]);
  const chainValid = chainStatus?.valid === true;

  const selectProfile = (profile: DeploymentProfile) => {
    if (applyingProfile) return;
    setSelectedProfileId(profile);
    setNotice(null);
  };

  const applySelectedProfile = async () => {
    if (applyingProfile || selectedProfileId === activeProfile) return;
    const profile = selectedProfileId;
    setApplyingProfile(profile);
    setNotice(null);
    try {
      const view = await setDeploymentProfile(profile);
      const next = isDeploymentProfile(view.profile) ? view.profile : profile;
      setActiveProfile(next);
      setSelectedProfileId(next);
      onProfileChange?.(next);
      setNotice({ tone: "success", text: `${PROFILES.find((p) => p.id === next)?.label ?? next} profile applied to policy engine, air-gap guard, and MCP broker.` });
      void loadAudit();
    } catch (error) {
      setNotice({ tone: "danger", text: `Profile change failed: ${error instanceof Error ? error.message : String(error)}` });
    } finally {
      setApplyingProfile(null);
    }
  };

  const runCheckpoint = async () => {
    if (busyAction) return;
    setBusyAction("checkpoint");
    setNotice(null);
    try {
      const result = await createAuditCheckpoint();
      setCheckpoint(result);
      await loadAudit();
      setNotice({ tone: "success", text: `Ed25519 checkpoint signed through event #${result.up_to_seq}.` });
    } catch (error) {
      setNotice({ tone: "danger", text: `Checkpoint failed: ${error instanceof Error ? error.message : String(error)}` });
    } finally {
      setBusyAction(null);
    }
  };

  const runExport = async () => {
    if (busyAction) return;
    setBusyAction("export");
    setNotice(null);
    try {
      const result = await exportAuditSiemBundle();
      setBundle(result);
      await loadAudit();
      setNotice({ tone: "success", text: `SIEM/WORM bundle exported: ${truncateHash(result.bundle_digest, { head: 12, tail: 8 })}.` });
    } catch (error) {
      setNotice({ tone: "danger", text: `Export failed: ${error instanceof Error ? error.message : String(error)}` });
    } finally {
      setBusyAction(null);
    }
  };

  const runScan = async () => {
    if (scanning) return;
    if (!scanText.trim()) {
      setNotice({ tone: "warning", text: "Enter text to scan before running DLP redaction." });
      return;
    }
    setScanning(true);
    setNotice(null);
    try {
      const result = await scanDlpText(scanText);
      setScanResult(result);
      setNotice({
        tone: result.clean ? "success" : "warning",
        text: result.clean ? "No PII, PHI, secrets, or CUI markings detected." : `Redacted ${result.finding_count} finding${result.finding_count === 1 ? "" : "s"} before egress or logging.`,
      });
    } catch (error) {
      setNotice({ tone: "danger", text: `DLP scan failed: ${error instanceof Error ? error.message : String(error)}` });
    } finally {
      setScanning(false);
    }
  };

  const selectedProfile = PROFILES.find((p) => p.id === selectedProfileId) ?? PROFILES[0];
  const activeProfileMeta = PROFILES.find((p) => p.id === activeProfile) ?? PROFILES[0];
  const profileUnchanged = selectedProfileId === activeProfile;

  return (
    <section data-testid="policy-audit-inspector" style={S.root} aria-label="Enterprise Governance and Security Inspector">
      <header style={S.header}>
        <div style={{ minWidth: 0 }}>
          <div style={S.eyebrow}>Kotoba v2 · Work Harness</div>
          <SectionHeader as="h2" style={S.title}>Enterprise Governance &amp; Security Inspector</SectionHeader>
          <p style={S.subtitle}>
            Deployment policy, tamper-evident audit evidence, deterministic DLP, and signed trust anchors in one controlled surface.
          </p>
        </div>
        <Chip tone={chainValid ? "success" : "danger"} title="SHA-256 hash-chain verification state">
          <Fingerprint size={12} /> SHA-256 {chainValid ? "VERIFIED" : chainStatus ? "INVALID" : "PENDING"}
        </Chip>
      </header>

      <div role="tablist" aria-label="Governance sections" style={S.tabList}>
        {TABS.map((tab) => {
          const Icon = tab.icon;
          const selected = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              id={`policy-tab-${tab.id}`}
              aria-controls={`policy-panel-${tab.id}`}
              aria-selected={selected}
              data-testid={`policy-tab-${tab.id}`}
              onClick={() => setActiveTab(tab.id)}
              style={{ ...S.tab, ...(selected ? S.tabActive : {}) }}
            >
              <Icon size={14} /> {tab.label}
            </button>
          );
        })}
      </div>

      {activeTab === "profiles" && (
        <div role="tabpanel" id="policy-panel-profiles" aria-labelledby="policy-tab-profiles" style={S.panel}>
          <SectionHeader as="h3" style={S.sectionTitle} icon={<Shield size={15} />}>Deployment Profile</SectionHeader>
          <p style={S.sectionHint}>
            Select a signed policy profile, then apply it to propagate changes to the policy engine, air-gap guard, and MCP pin broker.
          </p>
          <div style={S.grid}>
            {PROFILES.map((profile) => {
              const Icon = profile.icon;
              const isActive = profile.id === activeProfile;
              const isSelected = profile.id === selectedProfileId;
              return (
                <button
                  key={profile.id}
                  type="button"
                  aria-pressed={isSelected}
                  disabled={applyingProfile !== null}
                  data-testid={`deployment-profile-${profile.id}`}
                  onClick={() => selectProfile(profile.id)}
                  style={{
                    ...S.card,
                    ...(isActive ? S.cardActive : {}),
                    ...(isSelected && !isActive ? S.cardSelected : {}),
                    ...(applyingProfile !== null && !isSelected ? S.buttonDisabled : {}),
                  }}
                >
                  <div style={S.cardTop}>
                    <span style={S.cardIcon}><Icon size={15} /></span>
                    {isActive ? (
                      <Chip tone="success"><CheckCircle2 size={11} /> Active</Chip>
                    ) : isSelected ? (
                      <Chip>Selected</Chip>
                    ) : (
                      <Chip>{profile.shortLabel}</Chip>
                    )}
                  </div>
                  <p style={S.cardTitle}>{profile.label}</p>
                  <p style={S.cardMeta}>{profile.tagline}</p>
                  <div style={{ marginTop: 10, display: "grid", gap: 6 }}>
                    <div style={{ ...S.detailValue, fontSize: 12, color: "var(--ink-secondary)", display: "flex", gap: 6 }}><Globe2 size={12} style={{ flex: "0 0 auto", color: "var(--accent)", marginTop: 2 }} /><span>{profile.egress}</span></div>
                    <div style={{ ...S.detailValue, fontSize: 12, color: "var(--ink-secondary)", display: "flex", gap: 6 }}><Lock size={12} style={{ flex: "0 0 auto", color: "var(--accent)", marginTop: 2 }} /><span>{profile.dlp}</span></div>
                  </div>
                </button>
              );
            })}
          </div>

          <div style={S.applyRow}>
            <div style={S.applyCopy}>
              <div style={S.applyTitle}>
                {profileUnchanged ? `${selectedProfile.label} is active` : `Ready to apply ${selectedProfile.label}`}
              </div>
              <div style={S.applyHint}>
                {profileUnchanged
                  ? "Select another profile to change policy enforcement."
                  : `${activeProfileMeta.label} is currently active. Applying updates the policy engine, air-gap guard, and MCP broker.`}
              </div>
            </div>
            <button
              type="button"
              data-testid="apply-profile-button"
              disabled={applyingProfile !== null || profileUnchanged}
              onClick={() => void applySelectedProfile()}
              style={{
                ...S.button,
                ...S.buttonPrimary,
                ...(applyingProfile !== null || profileUnchanged ? S.buttonDisabled : {}),
                ...(applyingProfile !== null || profileUnchanged ? S.buttonPrimaryDisabled : {}),
              }}
            >
              {applyingProfile ? <RefreshCw size={13} /> : <ShieldCheck size={13} />}
              {applyingProfile ? "Applying…" : profileUnchanged ? "Profile active" : `Apply ${selectedProfile.shortLabel} profile`}
            </button>
          </div>

          <div style={{ ...S.detailLabel, marginTop: 16 }}>Selected policy preview</div>
          <div style={{ ...S.detailGrid, marginTop: 6 }}>
            <div style={S.detail}>
              <div style={S.detailLabel}><Globe2 size={12} /> Network egress policy</div>
              <div style={S.detailValue}>{selectedProfile.egress}</div>
            </div>
            <div style={S.detail}>
              <div style={S.detailLabel}><Lock size={12} /> Encryption &amp; DLP mode</div>
              <div style={S.detailValue}>{selectedProfile.dlp}</div>
            </div>
            <div style={S.detail}>
              <div style={S.detailLabel}><Server size={12} /> Local AI / models</div>
              <div style={S.detailValue}>{selectedProfile.localAi}</div>
            </div>
            <div style={S.detail}>
              <div style={S.detailLabel}><ScrollText size={12} /> Audit &amp; approvals</div>
              <div style={S.detailValue}>{selectedProfile.audit}</div>
            </div>
          </div>

          <div data-testid="compliance-responsibility-notice" style={S.notice}>
            <AlertTriangle size={16} style={{ flex: "0 0 auto", color: "var(--warning)", marginTop: 1 }} />
            <div>
              <strong style={{ color: "var(--ink)" }}>Compliance Responsibility Notice.</strong> Software architecture enables compliant deployments but does not by itself constitute HIPAA compliance, CMMC certification, SOC 2 assurance, or ISO 27001 certification. Organizational governance, BAAs, risk assessments, physical security, and independent audits remain the deployer&apos;s responsibility.
            </div>
          </div>
          {notice ? <div role="status" style={{ ...S.message, ...noticeStyle(notice) }}>{notice.tone === "success" ? <CheckCircle2 size={13} /> : <AlertTriangle size={13} />}{notice.text}</div> : null}
        </div>
      )}

      {activeTab === "audit" && (
        <div role="tabpanel" id="policy-panel-audit" aria-labelledby="policy-tab-audit" style={S.panel}>
          <div style={S.subhead}>
            <div style={{ minWidth: 0 }}>
              <SectionHeader as="h3" style={{ ...S.sectionTitle, marginBottom: 2 }} icon={<Activity size={15} />}>
                Tamper-Evident Audit Chain
              </SectionHeader>
              <p style={{ ...S.sectionHint, marginBottom: 0 }}>Canonical, hash-only events. Raw prompts, document bodies, PII, and PHI are never written to this log.</p>
            </div>
            <div style={S.toolbar}>
              <button type="button" data-testid="audit-checkpoint-button" onClick={() => void runCheckpoint()} disabled={busyAction !== null} style={{ ...S.button, ...(busyAction ? S.buttonDisabled : {}) }}>
                <KeyRound size={13} /> {busyAction === "checkpoint" ? "Signing…" : "Ed25519 Checkpoint"}
              </button>
              <button type="button" data-testid="audit-export-button" onClick={() => void runExport()} disabled={busyAction !== null} style={{ ...S.button, ...S.buttonPrimary, ...(busyAction ? S.buttonDisabled : {}) }}>
                <Download size={13} /> {busyAction === "export" ? "Exporting…" : "SIEM / WORM Export"}
              </button>
            </div>
          </div>

          {auditError ? <div style={{ ...S.message, ...noticeStyle({ tone: "danger", text: auditError }) }}><AlertTriangle size={13} />{auditError}</div> : null}

          <div style={S.metricRow}>
            <Metric label="Chain status" icon={Fingerprint} value={<Chip tone={chainValid ? "success" : "danger"}>{chainValid ? "VERIFIED" : chainStatus ? "INVALID" : "PENDING"}</Chip>} />
            <Metric label="Audit events" icon={ScrollText} value={chainStatus?.events ?? orderedEvents.length} />
            <Metric label="Signed checkpoints" icon={KeyRound} value={chainStatus?.checkpoints ?? 0} />
            <Metric
              label="Tip hash"
              icon={Hash}
              value={<HashChip as="span" style={S.mono} title={chainStatus?.tip_hash} hash={chainStatus?.tip_hash ?? ""} />}
            />
          </div>

          {chainStatus && !chainStatus.valid ? (
            <div style={{ ...S.message, marginBottom: 12, ...noticeStyle({ tone: "danger", text: "Chain invalid" }) }}>
              <ShieldAlert size={13} />
              {chainStatus.first_invalid_seq != null ? `First invalid sequence: #${chainStatus.first_invalid_seq}. ` : ""}
              {chainStatus.errors.join(" · ") || "Hash-chain verification failed."}
            </div>
          ) : null}

          {checkpoint ? (
            <div style={{ ...S.detail, marginBottom: 12 }}>
              <div style={S.detailLabel}><KeyRound size={12} /> Latest Ed25519 checkpoint</div>
              <div style={S.row}>
                <span style={S.mono}>through #{checkpoint.up_to_seq} · {truncateHash(checkpoint.tip_hash, { head: 12, tail: 8 })}</span>
                <Chip tone="success"><ShieldCheck size={11} /> SIGNED</Chip>
              </div>
              <HashChip
                as="div"
                style={{ ...S.mono, marginTop: 6 }}
                title={checkpoint.signature_hex}
                hash={checkpoint.signature_hex}
                truncate={{ head: 14, tail: 10 }}
                label="sig "
              />
            </div>
          ) : null}

          {bundle ? (
            <div style={{ ...S.detail, marginBottom: 12 }}>
              <div style={S.detailLabel}><Download size={12} /> Latest SIEM / WORM bundle</div>
              <div style={{ ...S.detailValue, overflowWrap: "anywhere" }}>
                {truncateHash(bundle.path, { head: 18, tail: 12 })} · {bundle.event_count} events · {bundle.checkpoint_count} checkpoints
              </div>
              <HashChip
                as="div"
                style={{ ...S.mono, marginTop: 5 }}
                title={bundle.bundle_digest}
                hash={bundle.bundle_digest}
                truncate={{ head: 14, tail: 10 }}
                label="sha256 "
              />
            </div>
          ) : null}

          <SectionHeader as="h4" style={{ ...S.sectionTitle, marginTop: 4 }} icon={<ScrollText size={14} />}>
            Canonical Event Log
          </SectionHeader>
          {loadingAudit && !orderedEvents.length ? <EmptyState>Loading canonical audit events…</EmptyState> : orderedEvents.length === 0 ? <EmptyState>No audit events recorded yet.</EmptyState> : (
            <div style={S.tableWrap}>
              <table style={S.table}>
                <thead>
                  <tr>
                    <th scope="col" style={S.th}>Seq</th>
                    <th scope="col" style={S.th}>Timestamp (UTC)</th>
                    <th scope="col" style={S.th}>Action</th>
                    <th scope="col" style={S.th}>Decision</th>
                    <th scope="col" style={S.th}>Outcome</th>
                    <th scope="col" style={S.th}>Event hash</th>
                  </tr>
                </thead>
                <tbody>
                  {orderedEvents.map((event) => (
                    <tr key={event.seq} data-testid={`audit-event-${event.seq}`}>
                      <td style={{ ...S.td, ...S.mono }}>#{event.seq}</td>
                      <td style={{ ...S.td, ...S.mono, whiteSpace: "nowrap" }}>{formatShortIso(event.timestamp_utc)}</td>
                      <td style={S.td}>{event.action}</td>
                      <td style={S.td}><Chip tone={event.policy_decision.toLowerCase().includes("deny") ? "danger" : event.policy_decision.toLowerCase().includes("approval") ? "warning" : "success"}>{event.policy_decision}</Chip></td>
                      <td style={S.td}>{event.outcome}</td>
                      <td style={{ ...S.td, ...S.mono }} title={event.event_hash}>{truncateHash(event.event_hash, { head: 12, tail: 8 })}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          {notice && activeTab === "audit" ? <div role="status" style={{ ...S.message, ...noticeStyle(notice) }}>{notice.tone === "success" ? <CheckCircle2 size={13} /> : <AlertTriangle size={13} />}{notice.text}</div> : null}
        </div>
      )}

      {activeTab === "dlp" && (
        <div role="tabpanel" id="policy-panel-dlp" aria-labelledby="policy-tab-dlp" style={S.panel}>
          <SectionHeader as="h3" style={S.sectionTitle} icon={<Search size={15} />}>Offline DLP Scanner &amp; Redactor</SectionHeader>
          <p style={S.sectionHint}>Deterministic regex + checksum detectors identify PII, PHI, secrets, and CUI markings before export, logging, or egress.</p>
          <label htmlFor="dlp-input" style={S.label}>Text to inspect</label>
          <textarea
            id="dlp-input"
            data-testid="dlp-input"
            style={S.textarea}
            value={scanText}
            onChange={(event) => setScanText(event.target.value)}
            placeholder="Paste a draft, clinical note, or export payload here…"
          />
          <div style={S.toolbar}>
            <button type="button" data-testid="dlp-scan-button" onClick={() => void runScan()} disabled={scanning} style={{ ...S.button, ...S.buttonPrimary, ...(scanning ? S.buttonDisabled : {}) }}>
              {scanning ? <RefreshCw size={13} /> : <Search size={13} />} {scanning ? "Scanning…" : "Scan & Redact"}
            </button>
            <button
              type="button"
              onClick={() => { setScanText("Patient Jane Doe (MRN-884219), DOB 1962-04-17, SSN 123-45-6789. CUI//SP-PRVCY — contact jane.doe@example.test or 415-555-0188. Token sk-live-8f2a91c4d7. "); setScanResult(null); }}
              style={S.button}
            >
              Load sample
            </button>
            <button type="button" onClick={() => { setScanText(""); setScanResult(null); setNotice(null); }} style={S.button}>Clear</button>
          </div>

          {scanResult ? (
            <>
              <div style={S.metricRow}>
                <Metric label="Findings" icon={AlertTriangle} value={scanResult.finding_count} />
                <Metric label="Severity" icon={ShieldAlert} value={<Chip tone={scanResult.clean ? "success" : "warning"}>{scanResult.severity.toUpperCase()}</Chip>} />
                <Metric label="Detected kinds" icon={Fingerprint} value={scanResult.kinds.length} />
              </div>
              <SectionHeader as="h4" style={{ ...S.sectionTitle, marginTop: 4 }} icon={<ShieldAlert size={14} />}>Detected Findings</SectionHeader>
              {scanResult.kinds.length === 0 ? <EmptyState>No PII, PHI, secrets, or CUI markings detected.</EmptyState> : (
                <div style={{ display: "flex", flexWrap: "wrap", gap: 7, marginBottom: 12 }}>
                  {scanResult.kinds.map((kind) => {
                    const meta = FINDING_META[kind] ?? { label: kind.replaceAll("_", " "), family: "PII" as const };
                    return (
                      <Chip
                        key={kind}
                        tone={meta.family === "SECRET" ? "danger" : meta.family === "CUI" || meta.family === "PHI" ? "warning" : undefined}
                        title={`${meta.family} — ${meta.label}`}
                      >
                        {meta.family} · {meta.label}
                      </Chip>
                    );
                  })}
                </div>
              )}
              <div style={{ ...S.message, marginTop: 0, marginBottom: 12 }}>
                <CheckCircle2 size={13} /> {scanResult.safe_summary}
              </div>
              <SectionHeader as="h4" style={S.sectionTitle} icon={<Lock size={14} />}>Redacted Output</SectionHeader>
              <pre data-testid="dlp-redacted-output" style={S.pre}>{scanResult.redacted || "—"}</pre>
            </>
          ) : (
            <EmptyState>Run a scan to see categorical findings and a redacted, egress-safe output.</EmptyState>
          )}
          {notice ? <div role="status" style={{ ...S.message, ...noticeStyle(notice) }}>{notice.tone === "success" ? <CheckCircle2 size={13} /> : <AlertTriangle size={13} />}{notice.text}</div> : null}
        </div>
      )}

      {activeTab === "trust" && (
        <div role="tabpanel" id="policy-panel-trust" aria-labelledby="policy-tab-trust" style={S.panel}>
          <SectionHeader as="h3" style={S.sectionTitle} icon={<Database size={15} />}>Skills, MCP &amp; Legal Holds</SectionHeader>
          <p style={S.sectionHint}>Signed skill trust roots, pinned MCP digests with rug-pull detection, and deletion-blocking legal holds.</p>
          {trustError ? <div style={{ ...S.message, ...noticeStyle({ tone: "danger", text: trustError }) }}><AlertTriangle size={13} />{trustError}</div> : null}

          <div style={S.metricRow}>
            <Metric label="Signed skills" icon={ShieldCheck} value={`${verifiedSkills} / ${skills.length}`} />
            <Metric label="Pinned MCP servers" icon={Server} value={mcpServers.length} />
            <Metric label="Rug-pull blocks" icon={ShieldAlert} value={mcpServers.filter((server) => server.blocked).length} />
            <Metric label="Active legal holds" icon={Scale} value={activeHolds.length} />
          </div>

          <div style={S.subhead}><SectionHeader as="h4" style={{ ...S.sectionTitle, margin: 0 }} icon={<ShieldCheck size={14} />}>Signed Built-in Skills</SectionHeader></div>
          {loadingTrust && !skills.length ? <EmptyState>Loading signed skill pack…</EmptyState> : skills.length === 0 ? <EmptyState>No signed skills available.</EmptyState> : (
            <div data-testid="signed-skills-list" style={S.list}>
              {skills.map((skill) => (
                <div key={skill.skill_id} data-testid={`signed-skill-${skill.skill_id}`} style={S.listItem}>
                  <div style={S.row}>
                    <div style={{ minWidth: 0 }}>
                      <strong style={{ fontSize: 12, color: "var(--ink)" }}>{skill.skill_id}</strong>
                      <span style={{ ...S.cardMeta, marginLeft: 8 }}>v{skill.version} · {skill.risk_tier}</span>
                    </div>
                    <Chip tone={skill.verified ? "success" : "danger"}>
                      {skill.verified ? <><ShieldCheck size={11} /> ED25519 VERIFIED</> : <><ShieldAlert size={11} /> UNVERIFIED</>}
                    </Chip>
                  </div>
                  <HashChip
                    as="div"
                    style={{ ...S.mono, marginTop: 6 }}
                    title={skill.sha256_tree}
                    hash={skill.sha256_tree}
                    truncate={{ head: 14, tail: 10 }}
                    label="tree "
                  />
                  {skill.reason ? <div style={{ ...S.cardMeta, marginTop: 4 }}>{skill.reason}</div> : null}
                </div>
              ))}
            </div>
          )}

          <div style={S.subhead}><SectionHeader as="h4" style={{ ...S.sectionTitle, margin: 0 }} icon={<Server size={14} />}>Pinned MCP Servers</SectionHeader></div>
          {loadingTrust && !mcpServers.length ? <EmptyState>Loading MCP pin registry…</EmptyState> : mcpServers.length === 0 ? <EmptyState>No MCP servers are pinned.</EmptyState> : (
            <div data-testid="mcp-pins-list" style={S.list}>
              {mcpServers.map((server) => (
                <div key={server.server_id} data-testid={`mcp-pin-${server.server_id}`} style={S.listItem}>
                  <div style={S.row}>
                    <div style={{ minWidth: 0 }}>
                      <strong style={{ fontSize: 12, color: "var(--ink)" }}>{server.server_id}</strong>
                      <span style={{ ...S.cardMeta, marginLeft: 8 }}>{networkPolicyLabel(server.network_policy)}</span>
                    </div>
                    <Chip tone={server.blocked ? "danger" : "success"}>
                      {server.blocked ? <><ShieldAlert size={11} /> RUG-PULL BLOCKED</> : <><CheckCircle2 size={11} /> PIN STABLE</>}
                    </Chip>
                  </div>
                  <div style={{ ...S.mono, marginTop: 6 }} title={server.binary_sha256}>
                    bin {truncateHash(server.binary_sha256, { head: 14, tail: 10 })} · tools{" "}
                    {truncateHash(server.tool_schema_sha256, { head: 10, tail: 8 })}
                  </div>
                  {server.blocked && server.block_reason ? <div style={{ ...S.cardMeta, marginTop: 4, color: "var(--danger)" }}>{server.block_reason}</div> : null}
                </div>
              ))}
            </div>
          )}

          <div style={S.subhead}><SectionHeader as="h4" style={{ ...S.sectionTitle, margin: 0 }} icon={<Scale size={14} />}>Active Legal Holds</SectionHeader></div>
          {loadingTrust && !holds.length ? <EmptyState>Loading legal-hold registry…</EmptyState> : activeHolds.length === 0 ? <EmptyState>No active legal holds.</EmptyState> : (
            <div data-testid="legal-holds-list" style={S.list}>
              {activeHolds.map((hold) => (
                <div key={hold.id} data-testid={`legal-hold-${hold.id}`} style={S.listItem}>
                  <div style={S.row}>
                    <div style={{ minWidth: 0 }}>
                      <strong style={{ fontSize: 12, color: "var(--ink)" }}>{hold.id}</strong>
                      <span style={{ ...S.cardMeta, marginLeft: 8 }}>matter {hold.matter_id}</span>
                    </div>
                    <Chip tone="warning"><Scale size={11} /> DELETE BLOCKED</Chip>
                  </div>
                  <div style={{ ...S.cardMeta, marginTop: 5 }}>{hold.reason || "No reason provided"} · {hold.artifact_id ? `artifact ${hold.artifact_id}` : "entire matter"} · placed {formatShortIso(hold.created_at)}</div>
                </div>
              ))}
            </div>
          )}
          {notice && activeTab === "trust" ? <div role="status" style={{ ...S.message, ...noticeStyle(notice) }}>{notice.tone === "success" ? <CheckCircle2 size={13} /> : <AlertTriangle size={13} />}{notice.text}</div> : null}
        </div>
      )}
    </section>
  );
};


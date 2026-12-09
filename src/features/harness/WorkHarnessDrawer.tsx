import React, { lazy, Suspense, useEffect, useRef, useState } from "react";
import { ShieldCheck, X } from "lucide-react";
import type { DeploymentProfile } from "../../lib/harnessTypes";
import { useDialogFocus } from "../../lib/useDialogFocus";

/**
 * The four harness surfaces are code-split: only the selected tab is
 * fetched and mounted, and switching tabs unmounts the previous surface.
 */
const PolicyAuditInspector = lazy(() =>
  import("./PolicyAuditInspector").then((m) => ({ default: m.PolicyAuditInspector })),
);
const PlanVerifyStepper = lazy(() =>
  import("./PlanVerifyStepper").then((m) => ({ default: m.PlanVerifyStepper })),
);
const FormatAwareDiffViewer = lazy(() =>
  import("./FormatAwareDiffViewer").then((m) => ({ default: m.FormatAwareDiffViewer })),
);
const ClaimLedgerPanel = lazy(() =>
  import("./ClaimLedgerPanel").then((m) => ({ default: m.ClaimLedgerPanel })),
);

export type WorkHarnessTab = "inspector" | "stepper" | "diff" | "claims";

interface WorkHarnessDrawerProps {
  open: boolean;
  onClose: () => void;
  initialTab?: WorkHarnessTab;
  onProfileChange?: (profile: DeploymentProfile) => void;
}

const TABS: { id: WorkHarnessTab; label: string }[] = [
  { id: "inspector", label: "Governance & Audit" },
  { id: "stepper", label: "Plan & Verify" },
  { id: "diff", label: "Office Diff" },
  { id: "claims", label: "Claim Ledger" },
];

function normalizeTab(tab: WorkHarnessTab | undefined): WorkHarnessTab {
  return TABS.some((entry) => entry.id === tab) ? (tab as WorkHarnessTab) : "inspector";
}

function HarnessLoading() {
  return (
    <div
      role="status"
      aria-busy="true"
      className="flex h-full w-full items-center justify-center"
      style={{ color: "var(--ink-secondary)" }}
    >
      <span className="font-mono-code text-[12px] leading-[18px] tracking-[0.08em]">
        loading harness surface
      </span>
    </div>
  );
}

export const WorkHarnessDrawer: React.FC<WorkHarnessDrawerProps> = ({
  open,
  onClose,
  initialTab,
  onProfileChange,
}) => {
  const normalizedInitialTab = normalizeTab(initialTab);
  const [activeTab, setActiveTab] = useState<WorkHarnessTab>(normalizedInitialTab);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);

  // WAI-ARIA tablist keyboard grammar (automatic activation): arrows move
  // selection + focus with wrap-around; Home/End jump to the ends.
  const onTabKeyDown = (event: React.KeyboardEvent, index: number) => {
    let nextIndex: number | null = null;
    switch (event.key) {
      case "ArrowRight":
        nextIndex = (index + 1) % TABS.length;
        break;
      case "ArrowLeft":
        nextIndex = (index - 1 + TABS.length) % TABS.length;
        break;
      case "Home":
        nextIndex = 0;
        break;
      case "End":
        nextIndex = TABS.length - 1;
        break;
      default:
        return;
    }
    event.preventDefault();
    setActiveTab(TABS[nextIndex].id);
    tabRefs.current[nextIndex]?.focus();
  };

  // Use the shared dialog stack: Escape closes only the frontmost overlay,
  // Tab stays inside the drawer, and focus returns to the pill that opened it.
  useDialogFocus("work-harness", panelRef, { open, onEscape: onClose });

  useEffect(() => {
    if (open) setActiveTab(normalizedInitialTab);
  }, [open, normalizedInitialTab]);

  useEffect(() => {
    if (open) closeRef.current?.focus();
  }, [open]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-[80] flex items-stretch justify-end p-[12px] sm:p-[20px]"
      style={{ backgroundColor: "var(--modal-scrim)" }}
      data-testid="work-harness-scrim"
      data-tauri-drag-region="false"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="work-harness-title"
        data-testid="work-harness-drawer"
        data-tauri-drag-region="false"
        className="bg-[var(--surface-solid)] flex h-full w-full max-w-[1320px] min-w-0 flex-col overflow-hidden rounded-[14px]"
        style={{
          border: "1px solid var(--border-strong)",
          boxShadow: "var(--shadow-floating)",
          color: "var(--ink)",
        }}
      >
        <div
          className="shrink-0"
          style={{ borderBottom: "1px solid var(--border)" }}
        >
          <div className="px-6 pt-[14px] pb-[8px]">
            <div className="flex min-w-0 items-start gap-[10px]">
              <span
                className="flex h-[30px] w-[30px] shrink-0 items-center justify-center rounded-[8px]"
                style={{
                  backgroundColor: "var(--surface-2)",
                  border: "1px solid var(--border)",
                  color: "var(--accent)",
                }}
                aria-hidden="true"
              >
                <ShieldCheck className="h-[16px] w-[16px]" strokeWidth={1.75} />
              </span>
              <div className="min-w-0 flex-1">
                <h2
                  id="work-harness-title"
                  className="truncate text-[14px] leading-[19px] font-semibold"
                  style={{ color: "var(--ink)" }}
                >
                  Work Harness
                </h2>
                <p
                  className="truncate text-[12px] leading-[17px]"
                  style={{ color: "var(--ink-secondary)" }}
                >
                  Governance · deterministic verification · bound evidence
                </p>
              </div>
              <button
                ref={closeRef}
                type="button"
                onClick={onClose}
                aria-label="Close work harness"
                title="Close (Esc)"
                data-testid="work-harness-close"
                className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
              >
                <X className="h-[15px] w-[15px]" strokeWidth={1.75} />
              </button>
            </div>
          </div>

          <div
            role="tablist"
            aria-label="Work harness sections"
            className="mt-[4px] flex min-w-0 flex-wrap items-center gap-[6px] px-6 pb-[14px]"
          >
            {TABS.map((tab, index) => {
              const selected = tab.id === activeTab;
              return (
                <button
                  key={tab.id}
                  ref={(el) => {
                    tabRefs.current[index] = el;
                  }}
                  id={`work-harness-tab-${tab.id}`}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  aria-controls={`work-harness-panel-${tab.id}`}
                  tabIndex={selected ? 0 : -1}
                  data-testid={`work-harness-tab-${tab.id}`}
                  onClick={() => setActiveTab(tab.id)}
                  onKeyDown={(event) => onTabKeyDown(event, index)}
                  className="font-mono-code kt-transition max-w-full truncate rounded-full px-[10px] py-[5px] text-[12px] leading-[16px] font-medium tracking-[0.01em]"
                  style={{
                    color: selected ? "var(--ink)" : "var(--ink-secondary)",
                    backgroundColor: selected ? "var(--accent-soft)" : "var(--surface-2)",
                    border: `1px solid ${selected ? "var(--accent)" : "var(--border)"}`,
                  }}
                >
                  {tab.label}
                </button>
              );
            })}
          </div>
        </div>

        <div
          id={`work-harness-panel-${activeTab}`}
          role="tabpanel"
          tabIndex={0}
          aria-labelledby={`work-harness-tab-${activeTab}`}
          className="min-h-0 min-w-0 flex-1 overflow-x-hidden overflow-y-auto px-6 pt-[16px] pb-[24px]"
        >
          <Suspense fallback={<HarnessLoading />}>
            {activeTab === "inspector" ? (
              <PolicyAuditInspector onProfileChange={onProfileChange} />
            ) : activeTab === "stepper" ? (
              <PlanVerifyStepper />
            ) : activeTab === "diff" ? (
              <FormatAwareDiffViewer />
            ) : (
              <ClaimLedgerPanel />
            )}
          </Suspense>
        </div>
      </div>
    </div>
  );
};

import React, { useEffect, useState } from "react";
import { FileText, FolderOpen, ListChecks, PanelRight, Sparkles, X } from "lucide-react";

export interface PdfDocumentState {
  path: string;
  name: string;
  base64: string;
  textPreview: string;
  byteLen: number;
}

interface PdfStudioProps {
  doc: PdfDocumentState | null;
  onOpenFile: () => void;
  onAskAboutPdf: (prompt: string) => void;
  onClose?: () => void;
}

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export const PdfStudio: React.FC<PdfStudioProps> = ({ doc, onOpenFile, onAskAboutPdf, onClose }) => {
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);

  useEffect(() => {
    setBlobUrl(null);
    setLoadError(false);
    if (!doc) return;
    let url: string | undefined;
    try {
      const encoded = doc.base64.replace(/^data:application\/pdf;base64,/i, "");
      const binary = atob(encoded);
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
      url = URL.createObjectURL(new Blob([bytes], { type: "application/pdf" }));
      setBlobUrl(url);
    } catch {
      setLoadError(true);
    }
    return () => { if (url) URL.revokeObjectURL(url); };
  }, [doc?.base64]);

  return (
    <section aria-label="PDF Studio" data-testid="pdf-studio" className="relative flex h-full min-w-0 flex-1 flex-col overflow-hidden" style={{ backgroundColor: "var(--bg)" }}>
      <header className="flex h-[42px] shrink-0 items-center gap-[8px] overflow-x-auto px-[12px]" style={{ backgroundColor: "var(--surface)", borderBottom: "1px solid var(--border)" }}>
        <FileText className="h-[18px] w-[18px] shrink-0" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
        <span className="min-w-[80px] max-w-[220px] flex-1 truncate text-[13px] font-semibold" style={{ color: "var(--ink)" }} title={doc?.name}>{doc?.name ?? "PDF Studio"}</span>
        {doc && <span className="shrink-0 rounded-full px-[7px] py-[2px] text-[10px] font-medium" style={{ backgroundColor: "var(--surface-hover)", color: "var(--muted)" }}>{formatSize(doc.byteLen)}</span>}
        <div className="ml-auto flex shrink-0 items-center gap-[4px]">
          <button type="button" onClick={onOpenFile} className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[8px] text-[12px] font-medium" style={{ color: "var(--ink-secondary)" }}><FolderOpen className="h-[14px] w-[14px]" />Open PDF</button>
          {doc && <>
            <button type="button" onClick={() => onAskAboutPdf(`Summarize the PDF "${doc.name}". Cite relevant passages or pages where available.`)} className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[8px] text-[12px] font-medium" style={{ color: "var(--accent)" }}><Sparkles className="h-[14px] w-[14px]" />Summarize PDF</button>
            <button type="button" onClick={() => onAskAboutPdf(`Extract the key points from the PDF "${doc.name}". Cite relevant passages or pages where available.`)} className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[8px] text-[12px] font-medium" style={{ color: "var(--ink-secondary)" }}><ListChecks className="h-[14px] w-[14px]" />Extract Key Points</button>
            <button type="button" onClick={() => setDrawerOpen((open) => !open)} aria-expanded={drawerOpen} aria-controls="pdf-extracted-text" className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[8px] text-[12px] font-medium" style={{ color: drawerOpen ? "var(--accent)" : "var(--ink-secondary)" }}><PanelRight className="h-[14px] w-[14px]" />Extracted Text</button>
          </>}
          {onClose && <button type="button" onClick={onClose} aria-label="Close PDF Studio" className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"><X className="h-[14px] w-[14px]" /></button>}
        </div>
      </header>
      {doc ? (
        <div className="relative flex min-h-0 flex-1 overflow-hidden">
          <div className="min-w-0 flex-1">
            {blobUrl ? <iframe src={blobUrl} title={doc.name} className="h-full w-full border-0" /> : <div role="status" className="flex h-full items-center justify-center text-[13px]" style={{ color: "var(--muted)" }}>{loadError ? "Unable to open this PDF." : "Opening PDF…"}</div>}
          </div>
          {drawerOpen && <aside id="pdf-extracted-text" aria-label="Extracted text" className="flex w-[272px] max-w-[45%] shrink-0 flex-col overflow-hidden" style={{ backgroundColor: "var(--surface)", borderLeft: "1px solid var(--border)" }}>
            <div className="flex h-[40px] shrink-0 items-center justify-between px-[12px]" style={{ borderBottom: "1px solid var(--border)" }}><span className="text-[12px] font-semibold" style={{ color: "var(--ink)" }}>Extracted Text</span><button type="button" onClick={() => setDrawerOpen(false)} aria-label="Close extracted text" className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"><X className="h-[14px] w-[14px]" /></button></div>
            <div className="min-h-0 flex-1 overflow-y-auto p-[12px]"><p className="whitespace-pre-wrap break-words text-[12px] leading-[19px]" style={{ color: doc.textPreview ? "var(--ink-secondary)" : "var(--muted)" }}>{doc.textPreview || "No extracted text is available for this PDF."}</p></div>
          </aside>}
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 items-center justify-center p-[24px]">
          <div className="flex max-w-[360px] flex-col items-center text-center">
            <div className="mb-[18px] flex h-[64px] w-[64px] items-center justify-center rounded-[18px]" style={{ backgroundColor: "var(--surface)", border: "1px solid var(--border)", color: "var(--accent)" }}><FileText className="h-[30px] w-[30px]" strokeWidth={1.5} /></div>
            <h2 className="text-[18px] font-semibold" style={{ color: "var(--ink)" }}>Open a PDF in Studio</h2>
            <p className="mt-[8px] text-[13px] leading-[20px]" style={{ color: "var(--ink-secondary)" }}>Kotoba can read, summarize, and cite text-based PDFs alongside your chat.</p>
            <button type="button" onClick={onOpenFile} className="kt-btn-primary mt-[20px] flex h-[36px] items-center gap-[7px] px-[14px] text-[13px] font-medium"><FolderOpen className="h-[15px] w-[15px]" />Open a PDF file</button>
          </div>
        </div>
      )}
    </section>
  );
};

import React from "react";
import ReactDOM from "react-dom/client";
// Offline variable fonts (bundled woff2, no network fetch): Plus Jakarta
// Sans for UI, Source Serif 4 for Docs/long-form, JetBrains Mono for code.
import "@fontsource-variable/plus-jakarta-sans";
import "@fontsource-variable/source-serif-4";
import "@fontsource-variable/jetbrains-mono";
import "./index.css";
import App from "./App";

// StrictMode double-mounts every component (and double-fires effects / the
// Tauri IPC bootstrap) in dev on Windows WebView2, so it is opt-in only.
const strictMode = import.meta.env.VITE_STRICT_MODE === "1";

/* Top-level safety net: an uncaught render error anywhere in the tree would
   otherwise unmount the whole React root and leave a white screen. This
   boundary swaps in a clean, recoverable fallback card with a Reload button
   instead. It deliberately renders no app state (which may be the broken
   part) and no error stack -- just enough for the user to recover. */
class RootErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { error: Error | null }
> {
  state: { error: Error | null } = { error: null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: React.ErrorInfo) {
    console.error("[Kotoba] Uncaught render error; showing recovery screen.", error, info);
  }

  render() {
    if (!this.state.error) return this.props.children;

    return (
      <div
        style={{
          alignItems: "center",
          backgroundColor: "var(--surface)",
          color: "var(--ink)",
          display: "flex",
          fontFamily: "var(--font-ui)",
          justifyContent: "center",
          minHeight: "100vh",
          padding: "24px",
        }}
      >
        <main
          role="alert"
          aria-live="assertive"
          style={{
            backgroundColor: "var(--surface-solid)",
            border: "1px solid var(--border)",
            borderRadius: "10px",
            boxShadow: "var(--shadow-sheet)",
            maxWidth: "480px",
            padding: "24px",
            width: "100%",
          }}
        >
          <h1 style={{ fontSize: "18px", lineHeight: "24px", margin: "0 0 8px" }}>
            Kotoba ran into a problem
          </h1>
          <p style={{ color: "var(--muted)", fontSize: "13px", lineHeight: "19px", margin: "0 0 16px" }}>
            An unexpected error stopped the app from rendering. Reloading usually
            clears a stuck screen.
          </p>
          {this.state.error.message ? (
            <pre
              style={{
                backgroundColor: "var(--code-bg)",
                border: "1px solid var(--border)",
                borderRadius: "8px",
                color: "var(--danger)",
                fontFamily: "var(--font-mono)",
                fontSize: "12px",
                lineHeight: "18px",
                margin: "0 0 16px",
                maxHeight: "160px",
                overflow: "auto",
                padding: "10px 12px",
                whiteSpace: "pre-wrap",
                wordBreak: "break-word",
              }}
            >
              {this.state.error.message}
            </pre>
          ) : null}
          <button
            type="button"
            onClick={() => window.location.reload()}
            style={{
              backgroundColor: "var(--accent-btn)",
              border: "1px solid var(--border)",
              borderRadius: "8px",
              color: "var(--accent-btn-ink)",
              cursor: "pointer",
              fontFamily: "inherit",
              fontSize: "13px",
              fontWeight: 600,
              lineHeight: "18px",
              padding: "8px 16px",
            }}
          >
            Reload
          </button>
        </main>
      </div>
    );
  }
}

const app = strictMode ? (
  <React.StrictMode>
    <App />
  </React.StrictMode>
) : (
  <App />
);

ReactDOM.createRoot(document.getElementById("root")!).render(
  <RootErrorBoundary>{app}</RootErrorBoundary>,
);

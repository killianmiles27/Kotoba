import React from "react";
import ReactDOM from "react-dom/client";
import "./index.css";
import App from "./App";

// StrictMode double-mounts every component (and double-fires effects / the
// Tauri IPC bootstrap) in dev on Windows WebView2, so it is opt-in only.
const strictMode = import.meta.env.VITE_STRICT_MODE === "1";

ReactDOM.createRoot(document.getElementById("root")!).render(
  strictMode ? (
    <React.StrictMode>
      <App />
    </React.StrictMode>
  ) : (
    <App />
  ),
);

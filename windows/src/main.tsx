import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./styles/app.css";

const windowKind =
  typeof window !== "undefined"
    ? new URLSearchParams(window.location.search).get("window")
    : null;
if (windowKind && typeof document !== "undefined") {
  document.documentElement.dataset.window = windowKind;
}

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <StrictMode>
      <App />
    </StrictMode>
  );
}

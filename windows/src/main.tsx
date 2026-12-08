import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./styles/app.css";

const windowKind = typeof window !== "undefined" ? new URLSearchParams(window.location.search).get("window") : null;
if (typeof document !== "undefined") {
  if (windowKind) document.documentElement.dataset.window = windowKind;
  const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
  const syncTheme = () => {
    const pref = document.documentElement.dataset.themePref;
    document.documentElement.dataset.theme = pref === "dark" || pref === "light" ? pref : (mq?.matches ? "dark" : "light");
  };
  syncTheme();
  mq?.addEventListener?.("change", syncTheme);
}

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <StrictMode>
      <App />
    </StrictMode>
  );
}

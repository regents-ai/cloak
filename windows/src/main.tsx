import { lazy, StrictMode, Suspense, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { isTauriRuntime } from "./lib/rpc";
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

const DevBreakUiHarness = import.meta.env.DEV
  ? lazy(async () => {
      const [{ BreakUiToggle }, { getPreviewConfig, setPreviewConfig }] = await Promise.all([
        import("./dev/BreakUiToggle"),
        import("./lib/breakUiFixtures"),
      ]);
      function Harness() {
        const [cfg, setCfg] = useState(() => getPreviewConfig());
        useEffect(() => {
          document.documentElement.dir = cfg.dir;
        }, [cfg.dir]);
        return (
          <>
            <App key={`${cfg.dataset}-${cfg.os}-${cfg.dir}`} />
            <BreakUiToggle config={cfg} onChange={(patch) => setCfg(setPreviewConfig(patch))} />
          </>
        );
      }
      return { default: Harness };
    })
  : null;

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <StrictMode>
      {DevBreakUiHarness && !isTauriRuntime() ? (
        <Suspense fallback={<App />}>
          <DevBreakUiHarness />
        </Suspense>
      ) : (
        <App />
      )}
    </StrictMode>
  );
}

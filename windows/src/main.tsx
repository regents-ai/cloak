import { lazy, StrictMode, Suspense, useEffect, useRef, useState } from "react";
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

const DevBreakUiHarness = import.meta.env.DEV && !isTauriRuntime()
  ? lazy(async () => {
      const [{ BreakUiToggle }, { getUnifiedPreviewConfig, initialPreviewTargetScreen, setUnifiedPreviewConfig }, { emitDevTauriEvent }] = await Promise.all([
        import("./dev/BreakUiToggle"),
        import("./lib/previewFixtures"),
        import("./lib/rpc"),
      ]);
      function Harness() {
        const [cfg, setCfg] = useState(() => getUnifiedPreviewConfig());
        const reopenScreenRef = useRef<string | null>(initialPreviewTargetScreen);
        useEffect(() => {
          document.documentElement.dir = cfg.dir;
        }, [cfg.dir]);
        useEffect(() => {
          const sp = new URLSearchParams(window.location.search);
          const targetScreen = reopenScreenRef.current ?? sp.get("screen");
          reopenScreenRef.current = null;
          if (!targetScreen) return;
          const timer = window.setTimeout(() => emitDevTauriEvent("cloak://open-screen", targetScreen), 50);
          return () => window.clearTimeout(timer);
        }, [cfg.dataset, cfg.os, cfg.dir]);
        const handleChange = (patch: Partial<typeof cfg>) => {
          if (document.querySelector('[data-testid="cloak-tm-refresh"]')) reopenScreenRef.current = "taskmarket";
          setCfg(setUnifiedPreviewConfig(patch));
        };
        return (
          <>
            <App key={`${cfg.dataset}-${cfg.os}-${cfg.dir}`} />
            {!windowKind && <BreakUiToggle config={cfg} onChange={handleChange} />}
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
      {DevBreakUiHarness ? (
        <Suspense fallback={null}>
          <DevBreakUiHarness />
        </Suspense>
      ) : (
        <App />
      )}
    </StrictMode>
  );
}

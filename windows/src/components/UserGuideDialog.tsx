import { useEffect, useRef, useState } from "react";
import { ExternalBrowserConfirmModal, Modal } from "./Controls";
import { guideExternalURL } from "../lib/userGuide";

export default function UserGuideDialog({ onClose }: { onClose: () => void }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const close = useRef(onClose);
  const removeFrameKeys = useRef<(() => void) | null>(null);
  const [externalURL, setExternalURL] = useState<string | null>(null);
  useEffect(() => { close.current = onClose; }, [onClose]);

  useEffect(() => {
    const receive = (event: MessageEvent) => {
      const url = guideExternalURL(event, frame.current?.contentWindow ?? null, window.location.origin);
      if (url) setExternalURL(url);
    };
    window.addEventListener("message", receive);
    return () => { window.removeEventListener("message", receive); removeFrameKeys.current?.(); };
  }, []);

  const frameLoaded = () => {
    removeFrameKeys.current?.();
    removeFrameKeys.current = null;
    const view = frame.current?.contentWindow;
    if (!view) return;
    try {
      if (view.location.origin !== window.location.origin) return;
      const keydown = (event: KeyboardEvent) => {
        if (event.defaultPrevented) return;
        if (event.key === "Escape" || ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "w")) {
          event.preventDefault(); close.current();
        }
      };
      view.addEventListener("keydown", keydown);
      removeFrameKeys.current = () => view.removeEventListener("keydown", keydown);
    } catch { /* A different origin cannot acquire a parent keyboard handler. */ }
  };

  return (
    <>
      <Modal open title="Cloak User Guide" subtitle="Included with this version of Cloak. Available offline." onClose={onClose}
        maxWidth="max-w-6xl" bodyClassName="h-[68vh] min-h-0 pt-3">
        <iframe ref={frame} src="/user-guide/index.html" title="Cloak documentation" onLoad={frameLoaded}
          sandbox="allow-scripts allow-same-origin" referrerPolicy="no-referrer"
          className="block h-full w-full border-0 rounded-[6px] bg-canvas" />
      </Modal>
      <ExternalBrowserConfirmModal url={externalURL} onClose={() => setExternalURL(null)} />
    </>
  );
}

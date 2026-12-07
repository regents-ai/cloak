import { useCallback, useEffect, useState } from "react";
import { CopySnippet } from "./Controls";
import { cloakIpc } from "../lib/ipc";
import { useTauriEvent } from "../lib/hooks";

const quoted = (w: string) => (/^[\p{L}\p{N}_\-./:\\=]+$/u.test(w) ? w : `'${w.replace(/['‘’‚‛]/g, "$&$&")}'`);

export default function StartedCommands({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [commands, setCommands] = useState<string[][] | null>(null);
  const read = useCallback(() => { void cloakIpc.startedCommands().then(setCommands, () => {}); }, []);
  useEffect(() => { read(); }, [read]);
  useTauriEvent(cloakIpc.onTorChanged, read);

  const text = (commands ?? []).map((cmd) => `& ${cmd.map(quoted).join(" ")}`).join("\n");
  return (
    <section aria-labelledby="commands-heading" className="cloak-card">
      <h2 id="commands-heading" className="px-4 pt-4 text-[14px] font-semibold">Commands</h2>
      <div className="h-[158px] px-4 pb-4 pt-3 box-content">
        {commands !== null && (text
          ? <CopySnippet value={text} label="commands" multiline onCopied={onAnnounce} />
          : <p className="text-[12.5px] text-sec">Nothing has started yet.</p>)}
      </div>
    </section>
  );
}

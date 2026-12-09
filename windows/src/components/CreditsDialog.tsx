import { useEffect, useState } from "react";
import { Disclosure, Modal, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";
import { useAsyncAction } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";

interface CreditEntry { name: string; version: string; licence: string | null }
interface CreditsPayload { programs: CreditEntry[]; sealed_vm: CreditEntry[]; models: CreditEntry[]; npm: CreditEntry[]; rust: CreditEntry[] }
const GROUPS: Array<[keyof CreditsPayload, string, string]> = [
  ["programs", "Programs", "programs"], ["sealed_vm", "Sealed VM", "parts"], ["models", "Models", "models"], ["npm", "Interface", "packages"], ["rust", "Engine", "crates"],
];
const LINKS: Array<[string, string, string?]> = [
  ["https://regents.sh/cloak", "regents.sh/cloak"], ["https://x.com/regents_sh", "@regents_sh", "@regents_sh on X"], ["https://regents.sh/patchbay/cloak", "Feedback", "Feedback on Patchbay"],
];

export default function CreditsDialog({ onClose }: { onClose: () => void }) {
  const [open, setOpen] = useState<string | null>(null), [notices, setNotices] = useState<string | null>(null), [credits, setCredits] = useState<CreditsPayload | null>(null);
  const noticesAct = useAsyncAction(async () => setNotices(await cloakIpc.readLicenseNotices()), (err) => setNotices(err));

  useEffect(() => { void fetch("/credits.json").then((r) => (r.ok ? (r.json() as Promise<CreditsPayload>) : null)).then((p) => { if (p) setCredits(p); }).catch(() => {}); }, []);

  return (
    <Modal open title="Credits" subtitle="Open-source parts in Regents Cloak, with their licenses." onClose={onClose} maxWidth="max-w-2xl">
      {notices !== null ? (
        <div className="space-y-3 pt-2">
          <pre className="font-mono-cloak max-h-[52vh] overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] bg-subtle border border-hairline p-3 text-[11.5px]">{notices}</pre>
          <div className="flex justify-end gap-2">
            <button type="button" className="cloak-btn-secondary" onClick={() => setNotices(null)}>Back</button>
            <button type="button" className="cloak-btn-primary" onClick={onClose}>Done</button>
          </div>
        </div>
      ) : (
        <>
          <div className="space-y-2">
            {GROUPS.map(([key, title, unit]) => {
              const entries = credits ? credits[key] : [];
              return (
                <Disclosure key={title} title={title} subtitle={`${entries.length} ${unit}`} open={open === title} onToggle={() => setOpen((c) => (c === title ? null : title))}>
                  <ul className="divide-y divide-hairline">
                    {entries.map((e) => (
                      <li key={`${e.name} ${e.version}`} className="flex items-center justify-between gap-3 py-1.5">
                        <span className="min-w-0"><span className="block truncate text-[12.5px] font-medium">{e.name}</span><span className="block truncate text-[11.5px] text-muted">{e.version}</span></span>
                        <StatusPill tone={e.licence === null ? "amber" : "neutral"}>{e.licence ?? "Unknown"}</StatusPill>
                      </li>
                    ))}
                  </ul>
                </Disclosure>
              );
            })}
          </div>
          <p className="mt-4 text-[12px] text-sec">Not listed yet: the Linux system inside the sealed VM and the libraries built into its programs, the Workspace tools helper with Deno and sql.js, Python with its packages, and the Visual C++ and LLVM OpenMP runtimes.</p>
          <div className="mt-4 flex flex-wrap items-center justify-between gap-2 border-t border-hairline pt-4">
            <div className="flex flex-wrap items-center gap-2">
              <button type="button" disabled={noticesAct.busy} className="cloak-btn-secondary" onClick={() => void noticesAct.run()}>{noticesAct.busy ? "Loading…" : "Full License Notices…"}</button>
              {LINKS.map(([href, label, name]) => <OutsideLink key={href} href={href} label={label} name={name} />)}
            </div>
            <button type="button" className="cloak-btn-primary" onClick={onClose}>Done</button>
          </div>
        </>
      )}
    </Modal>
  );
}

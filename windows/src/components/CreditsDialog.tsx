import { useState } from "react";
import { Disclosure, Modal, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";
import { MODELS, NPM, PROGRAMS, RUST, SEALED_VM, type CreditEntry } from "../lib/credits";
import { cloakIpc } from "../lib/ipc";

const GROUPS: Array<{ title: string; unit: string; entries: CreditEntry[] }> = [
  { title: "Programs", unit: "programs", entries: PROGRAMS },
  { title: "Sealed VM", unit: "parts", entries: SEALED_VM },
  { title: "Models", unit: "models", entries: MODELS },
  { title: "Interface", unit: "packages", entries: NPM },
  { title: "Engine", unit: "crates", entries: RUST },
];

/** The open-source parts the Windows app ships, each with its license (`CreditsView.swift:231`). */
export default function CreditsDialog({ onClose }: { onClose: () => void }) {
  const [open, setOpen] = useState<string | null>(null);
  const [notices, setNotices] = useState<string | null>(null);
  const [loadingNotices, setLoadingNotices] = useState(false);

  const openNotices = async () => {
    setLoadingNotices(true);
    try {
      setNotices(await cloakIpc.readLicenseNotices());
    } catch (err) {
      setNotices(String(err));
    } finally {
      setLoadingNotices(false);
    }
  };

  return (
    <Modal open title="Credits" subtitle="Open-source parts in Regents Cloak, with their licenses." onClose={onClose} maxWidth="max-w-2xl">
      {notices !== null ? (
        <div className="space-y-3 pt-2">
          <pre
            className="font-mono-cloak max-h-[52vh] overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] p-3 text-[11.5px]"
            style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
          >
            {notices}
          </pre>
          <div className="flex justify-end gap-2">
            <button type="button" className="cloak-btn-secondary" onClick={() => setNotices(null)}>
              Back
            </button>
            <button type="button" className="cloak-btn-primary" onClick={onClose}>
              Done
            </button>
          </div>
        </div>
      ) : (
        <>
          <div className="space-y-2">
            {GROUPS.map((group) => (
              <Disclosure
                key={group.title}
                title={group.title}
                subtitle={`${group.entries.length} ${group.unit}`}
                open={open === group.title}
                onToggle={() => setOpen((current) => (current === group.title ? null : group.title))}
              >
                <ul className="divide-y" style={{ borderColor: "var(--border-hairline)" }}>
                  {group.entries.map((entry) => (
                    <li
                      key={`${entry.name} ${entry.version}`}
                      className="flex items-center justify-between gap-3 py-1.5"
                      style={{ borderColor: "var(--border-hairline)" }}
                    >
                      <span className="min-w-0">
                        <span className="block truncate text-[12.5px] font-medium">{entry.name}</span>
                        <span className="block truncate text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                          {entry.version}
                        </span>
                      </span>
                      {entry.licence === null ? (
                        <StatusPill tone="amber">Unknown</StatusPill>
                      ) : (
                        <StatusPill tone="neutral">{entry.licence}</StatusPill>
                      )}
                    </li>
                  ))}
                </ul>
              </Disclosure>
            ))}
          </div>

          <p className="mt-4 text-[12px]" style={{ color: "var(--text-secondary)" }}>
            Not listed yet: the Linux system inside the sealed VM and the libraries built into its programs, the Workspace
            tools helper with Deno and sql.js, Python with its packages, and the Visual C++ and LLVM OpenMP runtimes.
          </p>

          <div
            className="mt-4 flex flex-wrap items-center justify-between gap-2 pt-4"
            style={{ borderTop: "1px solid var(--border-hairline)" }}
          >
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={loadingNotices}
                className="cloak-btn-secondary"
                onClick={() => void openNotices()}
              >
                {loadingNotices ? "Loading…" : "Full License Notices…"}
              </button>
              <OutsideLink href="https://regents.sh/cloak" label="regents.sh/cloak" />
              <OutsideLink href="https://x.com/regents_sh" label="@regents_sh" name="@regents_sh on X" />
              <OutsideLink href="https://regents.sh/patchbay/cloak" label="Feedback" name="Feedback on Patchbay" />
            </div>
            <button type="button" className="cloak-btn-primary" onClick={onClose}>
              Done
            </button>
          </div>
        </>
      )}
    </Modal>
  );
}

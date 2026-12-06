import { useEffect, useState } from "react";
import { CopySnippet } from "./Controls";
import { cloakIpc } from "../lib/ipc";

/** One word as PowerShell takes it: in single quotes when it holds anything PowerShell reads specially. */
function quoted(word: string): string {
  return /^[\p{L}\p{N}_\-./:\\=]+$/u.test(word) ? word : `'${word.replace(/['‘’‚‛]/g, "$&$&")}'`;
}

/** A command as PowerShell runs it, so it can be pasted there (`SettingsView.swift:3709`). */
function line(command: string[]): string {
  return `& ${command.map(quoted).join(" ")}`;
}

/** The programs Cloak started and how, Tor then the local model server (`SettingsView.swift:3626`). */
export default function StartedCommands({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [commands, setCommands] = useState<string[][] | null>(null);

  useEffect(() => {
    let current = true;
    const read = () =>
      cloakIpc.startedCommands().then(
        (next) => {
          if (current) setCommands(next);
        },
        () => {},
      );
    void read();
    const stop = cloakIpc.onTorChanged(read);
    return () => {
      current = false;
      void stop.then((unlisten) => unlisten());
    };
  }, []);

  const text = (commands ?? []).map(line).join("\n");

  return (
    <section aria-labelledby="commands-heading" className="cloak-card">
      <h2 id="commands-heading" className="px-4 pt-4 text-[14px] font-semibold">
        Commands
      </h2>
      {/* The snippet's full eight lines, so the card keeps its size whether or not anything has started. */}
      <div className="h-[158px] px-4 pb-4 pt-3 box-content">
        {commands !== null &&
          (text ? (
            <CopySnippet value={text} label="commands" multiline onCopied={onAnnounce} />
          ) : (
            <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
              Nothing has started yet.
            </p>
          ))}
      </div>
    </section>
  );
}

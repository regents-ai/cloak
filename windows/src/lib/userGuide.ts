/** Only the bundled guide frame may request an external-link confirmation. */
export function guideExternalURL(
  event: Pick<MessageEvent, "data" | "source" | "origin">,
  frame: MessageEventSource | null,
  expectedOrigin: string,
): string | null {
  if (!frame || event.source !== frame || event.origin !== expectedOrigin) return null;
  const message: unknown = event.data;
  if (!message || typeof message !== "object" || !("type" in message) || message.type !== "cloak-guide-external"
    || !("url" in message) || typeof message.url !== "string") return null;
  try {
    const url = new URL(message.url);
    return ["https:", "http:"].includes(url.protocol) && url.hostname && !url.username && !url.password ? url.href : null;
  } catch { return null; }
}

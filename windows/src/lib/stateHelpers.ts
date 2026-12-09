/** Pure, runtime-free state machine primitives shared by hooks, HUDs, and wallet views. */

export interface KeyedBusyTracker {
  enter(key: string): ReadonlySet<string>;
  leave(key: string): ReadonlySet<string>;
  isBusy(key: string): boolean;
  hasPrefix(prefix: string): boolean;
  latestKey(): string | null;
  size(): number;
  snapshot(): ReadonlySet<string>;
}

export function createKeyedBusyTracker(): KeyedBusyTracker {
  const counts = new Map<string, number>();
  const snapshot = (): ReadonlySet<string> => new Set(counts.keys());
  return {
    enter(key: string) {
      counts.set(key, (counts.get(key) ?? 0) + 1);
      return snapshot();
    },
    leave(key: string) {
      const next = (counts.get(key) ?? 0) - 1;
      if (next <= 0) counts.delete(key);
      else counts.set(key, next);
      return snapshot();
    },
    isBusy: (key: string) => (counts.get(key) ?? 0) > 0,
    hasPrefix: (prefix: string) => {
      for (const k of counts.keys()) if (k.startsWith(prefix)) return true;
      return false;
    },
    latestKey: () => {
      let last: string | null = null;
      for (const k of counts.keys()) last = k;
      return last;
    },
    size: () => counts.size,
    snapshot,
  };
}

export interface InFlightCounter {
  enter(): boolean;
  leave(): boolean;
  busy(): boolean;
  count(): number;
}

export function createInFlightCounter(): InFlightCounter {
  let n = 0;
  return {
    enter: () => (++n > 0),
    leave: () => { n = Math.max(0, n - 1); return n > 0; },
    busy: () => n > 0,
    count: () => n,
  };
}

export interface HudPromptTracker {
  activeId(): string | null;
  hasResolved(id: string): boolean;
  accept(id: string): boolean;
  beginResolve(id: string): boolean;
  finishResolve(id: string, ok: boolean): { shouldClearActive: boolean };
}

/** Deduplicates retried/duplicate HUD deliveries and prevents Prompt 1 completion from clearing Prompt 2. */
export function createHudPromptTracker(initialId: string | null = null, maxResolved = 64): HudPromptTracker {
  let active: string | null = initialId;
  const resolvingSet = new Set<string>();
  const resolvedOrder: string[] = [];
  const resolvedSet = new Set<string>();

  const rememberResolved = (id: string) => {
    if (!id || resolvedSet.has(id)) return;
    resolvedSet.add(id);
    resolvedOrder.push(id);
    while (resolvedOrder.length > maxResolved) {
      const oldest = resolvedOrder.shift();
      if (oldest !== undefined) resolvedSet.delete(oldest);
    }
  };

  return {
    activeId: () => active,
    hasResolved: (id: string) => Boolean(id && resolvedSet.has(id)),
    accept(id: string) {
      if (id && (active === id || resolvingSet.has(id) || resolvedSet.has(id))) return false;
      active = id || null;
      return true;
    },
    beginResolve(id: string) {
      if (!id || active !== id || resolvingSet.has(id) || resolvedSet.has(id)) return false;
      resolvingSet.add(id);
      return true;
    },
    finishResolve(id: string, ok: boolean) {
      resolvingSet.delete(id);
      if (!ok) return { shouldClearActive: false };
      rememberResolved(id);
      if (active === id) {
        active = null;
        return { shouldClearActive: true };
      }
      return { shouldClearActive: false };
    },
  };
}

export function shouldAutoOpenShieldedWallet(
  status: { hasWallet: boolean; locked?: boolean; isOpen: boolean; sidecarVerified: boolean },
  forceOpen = false,
): boolean {
  return Boolean(status.hasWallet && !status.locked && (forceOpen || !status.isOpen) && status.sidecarVerified);
}

export function createRefreshLock() {
  let seq = 0;
  let activeRefreshSeq: number | null = null;
  return {
    bump: () => ++seq,
    isCurrent: (token: number) => seq === token,
    beginRefresh(force = false): number | null {
      if (activeRefreshSeq !== null && !force) return null;
      const token = ++seq;
      activeRefreshSeq = token;
      return token;
    },
    endRefresh(token: number): boolean {
      if (activeRefreshSeq !== token) return false;
      activeRefreshSeq = null;
      return true;
    },
    isRefreshing: () => activeRefreshSeq !== null,
  };
}

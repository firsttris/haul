import type { QueryClient } from '@tanstack/react-query';

/** The lists each topic of the server's `changed` events stands for. */
const topicKeys: Record<string, string[]> = {
  downloads: ['packages', 'stats'],
  accounts: ['accounts', 'stats'],
  plugins: ['plugins'],
  settings: ['settings', 'stats', 'captcha-solver', 'notifications'],
  files: ['files'],
  captchas: ['captchas'],
  scripts: ['scripts'],
};

/** Every list again, after a time without events. Fetches from before are dropped: over the broken
 *  connection they may never be answered. */
export function refreshAll(qc: QueryClient) {
  const names = new Set(Object.values(topicKeys).flat());
  void qc.invalidateQueries({ predicate: (q) => names.has(String(q.queryKey[0])) });
}

/** Fetches the lists of topics again. TanStack Query would drop a fetch under way for the next one;
 *  with changes coming faster than a slow server answers, nothing new would ever be shown. So a
 *  running fetch is let finish, and one more follows for what changed in the meantime. */
export function refresher(qc: QueryClient) {
  const running = new Set<string>();
  const again = new Set<string>();

  const refresh = async (name: string): Promise<void> => {
    const queryKey = [name];
    if (running.has(name)) {
      again.add(name);
      return;
    }
    running.add(name);
    // The page's own fetch may have been answered before the change: it does not count.
    if (qc.isFetching({ queryKey, type: 'active' }) > 0) again.add(name);
    await qc.invalidateQueries({ queryKey }, { cancelRefetch: false });
    running.delete(name);
    if (again.delete(name)) await refresh(name);
  };

  return (topic: string) => {
    for (const name of topicKeys[topic] ?? []) void refresh(name);
  };
}

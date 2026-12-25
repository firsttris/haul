import type { Query, QueryClient } from '@tanstack/react-query';

/** The lists each topic of the server's `changed` events stands for, as query keys joined with `/`. */
const topicKeys: Record<string, string[]> = {
  downloads: ['packages/queue', 'packages/collector', 'stats'],
  accounts: ['accounts', 'stats'],
  plugins: ['plugins'],
  settings: ['settings', 'stats', 'captcha-solver', 'notifications'],
  files: ['files'],
  captchas: ['captchas'],
  scripts: ['scripts'],
};

/** The lists to fetch for a `changed` event. `view`: of `downloads`, the only list that changed. */
export function listsOf(topic: string, view?: 'queue' | 'collector'): string[] {
  const lists = topicKeys[topic] ?? [];
  return view ? lists.filter((l) => !l.startsWith('packages/') || l === `packages/${view}`) : lists;
}

/** Every list again, after a time without events. Fetches from before are dropped: over the broken
 *  connection they may never be answered. By hand, because TanStack Query keeps a first load. */
export function refreshAll(qc: QueryClient) {
  const names = new Set(Object.values(topicKeys).flatMap((lists) => lists.map((l) => l.split('/')[0])));
  const lists = { predicate: (q: Query) => names.has(String(q.queryKey[0])) };
  void qc.cancelQueries(lists).then(() => qc.invalidateQueries(lists, { cancelRefetch: false }));
}

/** Fetches lists again. TanStack Query would drop a fetch under way for the next one;
 *  with changes coming faster than a slow server answers, nothing new would ever be shown. So a
 *  running fetch is let finish, and one more follows for what changed in the meantime. Each query on
 *  its own: a folder that was left must not hold up the one shown now. */
export function refresher(qc: QueryClient) {
  const running = new Set<Query>();
  const again = new Set<Query>();

  const refresh = async (query: Query): Promise<void> => {
    if (running.has(query)) {
      again.add(query);
      return;
    }
    running.add(query);
    // The page's own fetch may have been answered before the change: it does not count.
    if (query.state.fetchStatus !== 'idle') await query.fetch().catch(() => {});
    await qc.invalidateQueries({ predicate: (q) => q === query }, { cancelRefetch: false });
    running.delete(query);
    if (again.delete(query)) await refresh(query);
  };

  return (lists: Iterable<string>) => {
    for (const name of lists) for (const query of qc.getQueryCache().findAll({ queryKey: name.split('/') })) void refresh(query);
  };
}

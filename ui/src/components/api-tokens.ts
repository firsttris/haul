/** A token right after its creation, the only time it can be shown. */
export type Created = { id: number; name: string; token: string };

/** What stays on screen once the token `removed` is gone: a new one that was not copied yet must
 * survive the removal of another, such as the old one it replaces. */
export const shownAfterRemoval = (created: Created | null, removed: number): Created | null => (created?.id === removed ? null : created);

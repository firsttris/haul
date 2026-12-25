/** 495 → `08:15`, as a time field wants it. */
export const time = (minutes: number) => [Math.floor(minutes / 60), minutes % 60].map((n) => String(n).padStart(2, '0')).join(':');

/** `08:15` → 495; null for an emptied field. */
export function minutes(time: string): number | null {
  const [, h, min] = /^(\d\d):(\d\d)/.exec(time) ?? [];
  return h === undefined ? null : Number(h) * 60 + Number(min);
}

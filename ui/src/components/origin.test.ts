import { describe, expect, it } from 'vitest';
import { ANY_ORIGIN, hasOrigin, originLabel, originOptions, sourceName } from './origin';

const manual = { source: 'manual', category: null };
const clicked = { source: 'cnl', category: null };
const movie = { source: 'quasarr', category: 'movies' };
const show = { source: 'quasarr', category: 'tv' };
const values = (packages: (typeof manual | typeof movie)[], current = ANY_ORIGIN) => originOptions(packages, current).map((o) => o.value);

describe('where packages come from', () => {
  it('offers no filter while a person added everything', () => {
    expect(values([manual, clicked])).toEqual([]);
  });

  it('offers what was added by hand, then each program and its categories', () => {
    expect(values([show, movie, clicked, manual])).toEqual(['', 'manual', 'quasarr', 'quasarr\nmovies', 'quasarr\ntv']);
  });

  it('keeps the chosen one after its last package is gone', () => {
    expect(values([manual], 'quasarr')).toEqual(['', 'manual', 'quasarr']);
  });

  it('matches by hand, a program, and one of its categories', () => {
    const shown = (origin: string) => [manual, clicked, movie, show].filter((p) => hasOrigin(p, origin));
    expect(shown(ANY_ORIGIN)).toHaveLength(4);
    expect(shown('manual')).toEqual([manual, clicked]);
    expect(shown('quasarr')).toEqual([movie, show]);
    expect(shown('quasarr\nmovies')).toEqual([movie]);
  });

  it('labels the row of a program', () => {
    expect(originLabel(movie)).toBe('Quasarr · movies');
    expect(originLabel({ source: 'quasarr', category: null })).toBe('Quasarr');
    expect(originLabel(clicked)).toBeNull();
  });

  it('counts an empty source as added by hand', () => {
    const unnamed = { source: '', category: null };
    expect(values([unnamed])).toEqual([]);
    expect(values([unnamed, movie])).toEqual(['', 'manual', 'quasarr', 'quasarr\nmovies']);
    expect(hasOrigin(unnamed, 'manual')).toBe(true);
    expect(originLabel(unnamed)).toBeNull();
    expect(sourceName('')).toBe(sourceName('manual'));
  });
});

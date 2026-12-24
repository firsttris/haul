import { expect, it } from 'vitest';
import { doneDisk } from './storage';

const disk = (label: string) => ({ label, path: '/', total: 2, free: 1 });

it('finds the disk of the finished files, also when the unfinished ones share it', () => {
  expect(doneDisk([disk('tmp'), disk('fertig')])?.label).toBe('fertig');
  expect(doneDisk([disk('both')])?.label).toBe('both');
  expect(doneDisk([])).toBeUndefined();
});

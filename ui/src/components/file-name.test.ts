import { describe, expect, it } from 'vitest';
import { fileName, isCalled, renaming } from './file-name';

const file = (name: string, newName: string | null = null, kind: 'video' | 'file' | null = 'file') => ({ name, newName, kind });

describe('the name of a file', () => {
  it('is the one the user gave it, and the search knows both', () => {
    const d = file('a8f3.mkv', 'Holiday.mkv');
    expect(fileName(d)).toBe('Holiday.mkv');
    expect([isCalled(d, 'holi'), isCalled(d, 'a8f3'), isCalled(d, 'x')]).toEqual([true, true, false]);
    expect(fileName(file('a8f3.mkv'))).toBe('a8f3.mkv');
  });

  it('is edited without its ending', () => {
    expect(renaming(file('a8f3.mkv', 'Holiday.mkv'))).toEqual({ stem: 'Holiday', ending: '.mkv', archive: false });
    expect(renaming(file('x.tar.gz'))).toMatchObject({ stem: 'x', ending: '.tar.gz' });
    expect(renaming(file('README'))).toMatchObject({ stem: 'README', ending: '' });
    expect(renaming(file('.hidden'))).toMatchObject({ stem: '.hidden', ending: '' });
  });

  it('is a title while a video loads', () => {
    expect(renaming(file('Vol. 2.zip', null, 'video'))).toEqual({ stem: 'Vol. 2.zip', ending: '', archive: false });
  });

  it('stays for an archive and its parts', () => {
    const archives = ['a.part1.rar', 'a.rar', 'a.r00', 'a.7z', 'a.7z.001', 'a.ZIP', 'a.z01'];
    expect(archives.map((name) => renaming(file(name)).archive)).toEqual(archives.map(() => true));
    expect(['a.mkv', 'a.001', 'rar'].map((name) => renaming(file(name)).archive)).toEqual([false, false, false]);
  });

  it('has the ending the server keeps (`the_ending_stays` in engine/rename.rs)', () => {
    const endings = ['A8F3.MKV', 'x.torrent', 'x.TAR.GZ', 'a.b c', 'a.12345678901', '.tar.gz'].map((name) => renaming(file(name)).ending);
    expect(endings).toEqual(['.MKV', '.torrent', '.TAR.GZ', '', '', '.gz']);
  });
});

import type { Download } from '../api';

/** What a file is called in the list: the user's name, else the hoster's. */
export const fileName = (d: Pick<Download, 'name' | 'newName'>) => d.newName ?? d.name;

/** Whether the search finds the file, by either of its names. */
export const isCalled = (d: Pick<Download, 'name' | 'newName'>, search: string) =>
  [d.name, d.newName ?? ''].some((name) => name.toLowerCase().includes(search));

/** What the dialog for another name starts with. As in the server's `engine/rename.rs`: the ending is
 *  not the user's to change, a video has a title until it is loaded, and an archive keeps its name. */
export function renaming(d: Pick<Download, 'name' | 'newName' | 'kind'>): { stem: string; ending: string; archive: boolean } {
  const name = fileName(d);
  if (d.kind === 'video') return { stem: name, ending: '', archive: false };
  const ending = /.((?:\.tar)?\.[a-z\d]{1,10})$/i.exec(d.name)?.[1] ?? '';
  const archive = /\.(?:rar|zip|7z|[rz]\d\d|(?:rar|zip|7z)\.\d+)$/i.test(d.name);
  return { stem: name.slice(0, name.length - ending.length), ending, archive };
}

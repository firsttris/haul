import { describe, expect, it } from 'vitest';
import type { PluginList } from '../api';
import { searchPlugins } from './plugin-search';

const plugin = (id: string, name: string, domains?: string[]) =>
  ({ id, name, domains, matches: [] as { source: string; flags: string }[] }) as PluginList['plugins'][number];
const plugins = [plugin('k2s', 'Keep2Share', ['k2s.cc', 'keep2share.cc']), plugin('mega', 'MEGA', ['mega.nz']), plugin('generic', 'Direct links')];
const found = (text: string) => searchPlugins(plugins, text).map((p) => p.id);

describe('the search in the plugin list', () => {
  it('shows all without a text', () => expect(found('  ')).toEqual(['k2s', 'mega', 'generic']));
  it('finds by name, id and domain, whatever the case', () => {
    expect(found('mEgA')).toEqual(['mega']);
    expect(found('K2S')).toEqual(['k2s']);
    expect(found('keep2share.cc')).toEqual(['k2s']);
  });
  it('finds the hoster of a pasted link', () => {
    expect(found('https://www.mega.nz/file/abc')).toEqual(['mega']);
    expect(found('https://notmega.nz/file/abc')).toEqual([]);
  });
  it('finds the hoster by a pattern whose domain is not listed', () => {
    const drive = {
      ...plugin('gdrive', 'Google Drive', ['drive.google.com']),
      matches: [{ source: '^https?://drive\\.usercontent\\.google\\.com/', flags: 'i' }],
    };
    expect(searchPlugins([...plugins, drive], 'https://drive.usercontent.google.com/download?id=X').map((p) => p.id)).toEqual(['gdrive']);
  });
});

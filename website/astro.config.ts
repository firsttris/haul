// docs/ as a website at https://firsttris.github.io/haul/; most of it comes from @speicherstadt/docs
// (Speicherstadt/bausteine). .github/workflows/docs.yml publishes it.
import { docsConfig } from '@speicherstadt/docs';
import { defineConfig } from 'astro/config';
import {
  Archive,
  Bell,
  Blocks,
  BookOpen,
  Bot,
  Cloud,
  Code,
  FileCode,
  Globe,
  HardDrive,
  Link,
  Network,
  Puzzle,
  Server,
  ShieldCheck,
  Smartphone,
  Terminal,
  Video,
  Wrench,
} from 'lucide-static';
import { footer } from './src/footer.ts';
import { nav } from './src/nav.ts';
import { DESCRIPTION, LANGUAGES, REPO, SITE, structuredData } from './src/site.ts';

// The preview picture of a shared link (docs/social-preview.png, bun run screenshots)
const preview = [
  ['og:image:width', '1280'],
  ['og:image:height', '640'],
  ['og:image:alt', 'Haul: self-hosted download manager for file hosters'],
] as const;

export default defineConfig(
  docsConfig({
    site: SITE,
    title: 'Haul',
    description: DESCRIPTION,
    languages: LANGUAGES,
    // The orange of the app's icon, darker on white so that it can be read there (5.4:1)
    accent: { light: '#96590a', dark: '#f0a43a', button: true },
    repo: REPO,
    nav,
    // The cards on the overview
    icons: {
      installation: Server,
      nas: HardDrive,
      hosters: Cloud,
      captchas: Puzzle,
      cloudflare: ShieldCheck,
      proxies: Network,
      extraction: Archive,
      notifications: Bell,
      scripts: Terminal,
      videos: Video,
      'browser-extension': Blocks,
      'extension-privacy': ShieldCheck,
      'click-n-load': Link,
      shortcut: Smartphone,
      api: Code,
      architecture: Network,
      plugins: FileCode,
      'plugins-with-claude': Bot,
      development: Wrench,
      contributing: Globe,
      index: BookOpen,
    },
    footer,
    // What the old site served from docs/
    files: ['screenshot*.png', 'social-preview.png', 'assets/icon.svg'],
    pictures: 'screenshot*.png',
    previewImage: 'social-preview.png',
    structuredData,
    starlight: {
      logo: { src: '../docs/assets/icon.svg' },
      head: preview.map(([property, content]) => ({ tag: 'meta', attrs: { property, content } })),
      customCss: ['./src/styles/start.css'],
    },
  }),
);

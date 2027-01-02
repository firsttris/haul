import type { Footer } from '@speicherstadt/docs';
import { IMAGE, REPO } from './site.ts';

export const footer: Footer = {
  claim: { en: 'The self-hosted download manager.', de: 'Der selbst gehostete Download-Manager.' },
  columns: [
    {
      title: { en: 'Project', de: 'Projekt' },
      links: [
        { label: { en: 'Source code on GitHub', de: 'Quellcode auf GitHub' }, href: REPO },
        { label: { en: 'Image on Docker Hub', de: 'Image auf Docker Hub' }, href: IMAGE },
      ],
    },
  ],
  legal: {
    text: { en: 'License AGPL-3.0', de: 'Lizenz AGPL-3.0' },
    links: [],
    note: {
      en: 'Haul is not affiliated with any of the hosters, video sites or services it supports. Use it only for files you are allowed to download, and within their terms.',
      de: 'Haul steht in keiner Verbindung zu den Hostern, Videoseiten und Diensten, die es unterstützt. Nutze es nur für Dateien, die du herunterladen darfst, und im Rahmen ihrer Bedingungen.',
    },
  },
};

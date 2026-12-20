import { Link, useParams } from '@tanstack/react-router';
import type { ReactNode } from 'react';
import type { SettingsView } from '../api';
import { PageHeader, useSettings } from '../components/Layout';
import { VideoSettings } from '../components/VideoSettings';
import * as m from '../paraglide/messages';
import { CaptchasSection } from './settings/Captchas';
import { DownloadsSection } from './settings/Downloads';
import { ExtractionSection } from './settings/Extraction';
import { useSettingsForm } from './settings/form';
import { GeneralSection } from './settings/General';
import { IntegrationSection } from './settings/Integration';
import { NetworkSection } from './settings/Network';

function VideosSection() {
  const form = useSettingsForm();
  if (!form.s) return null;
  return <VideoSettings s={form.s} onChange={form.set} onSave={form.save} saving={form.saving} />;
}

/** The areas of the settings, each its own page under /einstellungen/<id>. */
const SECTIONS: { id: string; label: () => string; Page: (p: { data: SettingsView }) => ReactNode }[] = [
  { id: 'downloads', label: m.settings_sectionDownloads, Page: DownloadsSection },
  { id: 'entpacken', label: m.settings_sectionExtraction, Page: ExtractionSection },
  { id: 'videos', label: m.settings_sectionVideos, Page: VideosSection },
  { id: 'netzwerk', label: m.settings_sectionNetwork, Page: NetworkSection },
  { id: 'captchas', label: m.settings_sectionCaptchas, Page: CaptchasSection },
  { id: 'integration', label: m.settings_sectionIntegration, Page: IntegrationSection },
  { id: 'allgemein', label: m.settings_sectionGeneral, Page: GeneralSection },
];

export function SettingsPage() {
  const { bereich } = useParams({ from: '/einstellungen/$bereich' });
  const { data } = useSettings();
  const section = SECTIONS.find((s) => s.id === bereich) ?? SECTIONS[0];
  return (
    <>
      <PageHeader title={m.settings_title()} />
      <div className="content settings-layout">
        <nav className="settings-nav" aria-label={m.settings_navAria()}>
          {SECTIONS.map((s) => (
            <Link key={s.id} to="/einstellungen/$bereich" params={{ bereich: s.id }} activeProps={{ className: 'active' }}>
              {s.label()}
            </Link>
          ))}
        </nav>
        <div className="settings-body">{data && <section.Page key={section.id} data={data} />}</div>
      </div>
    </>
  );
}

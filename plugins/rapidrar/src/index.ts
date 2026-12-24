/**
 * RapidRAR, a plain XFileSharing site: free downloads without an account, premium with one.
 *
 * Neither JD's public source nor pyLoad has a plugin for it, so this is the XFS base with the
 * site's domains. Checked live on 2026-12-24: the page of a removed file and the login page (the
 * usual form, no captcha). Free and premium downloads are not tested.
 */
import { definePlugin } from '@haul/plugin-sdk';
import { createXfsPlugin } from '@haul/plugin-sdk/xfs';

export default definePlugin(
  createXfsPlugin({
    id: 'rapidrar',
    name: 'RapidRAR',
    version: 1,
    domains: ['rapidrar.com', 'rapidrar.cloud'],
    accountRequired: false,
    free: true,
  }),
);

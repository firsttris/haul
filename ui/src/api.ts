import { localize, type PluginText } from './i18n';

type Status = 'collected' | 'crawling' | 'queued' | 'resolving' | 'downloading' | 'paused' | 'finished' | 'failed';

export interface Download {
  id: number;
  packageId: number;
  url: string;
  pluginId: string | null;
  status: Status;
  online: 'unknown' | 'online' | 'offline';
  name: string;
  size: number | null;
  bytesDone: number;
  error: string | null;
  attempts: number;
  retryAt: number | null;
  createdAt: number;
  finishedAt: number | null;
  /** The hoster's checksum type, if it published one. */
  hashType: 'md5' | 'sha1' | 'sha256' | 'mega' | null;
  /** Checked after the download: matched, did not match, or not checked. */
  hashOk: boolean | null;
  /** Folder inside the package folder from the crawled folder (`CD1/Extras`), if any. */
  subdir: string | null;
  /** `video`: yt-dlp fetches it; `file`: the usual way; null: not looked at yet. */
  kind: 'video' | 'file' | null;
}

/** What fetches a download, for the hoster column: its plugin, yt-dlp, or plain HTTP. */
export function fetcherOf(d: Pick<Download, 'pluginId' | 'kind'>): string {
  return d.kind === 'video' ? 'yt-dlp' : (d.pluginId ?? 'http');
}

export interface Package {
  id: number;
  name: string;
  targetDir: string;
  /** `manual`, `cnl`, `extension`, `clipboard`, or the program that sent the package. */
  source: string;
  sourcePage: string | null;
  /** From the program in `source`: its category and its own id for the package. */
  category: string | null;
  externalId: string | null;
  collector: boolean;
  extract: 'pending' | 'running' | 'done' | 'failed' | null;
  extractError: string | null;
  /** Something was extracted already, also if `extract` is `failed`. */
  extracted: boolean;
  createdAt: number;
  /** The package as a whole, for programs that use the API; the UI shows the downloads. */
  status: 'collected' | 'crawling' | 'queued' | 'downloading' | 'paused' | 'extracting' | 'finished' | 'failed';
  /** The package folder on the server. */
  folder: string;
  /** Bytes per second. */
  speed: number;
  /** Seconds left to download; null while nothing loads or a size is unknown. */
  eta: number | null;
  hasPasswords: boolean;
  /** The proxy profile the package's downloads go through; null: direct. */
  proxyId: number | null;
  /** Extraction settings the package brought along (`POST /api/links`); null: the setting. */
  autoExtract: boolean | null;
  deleteArchives: boolean | null;
  removeArchiveDownloads: boolean | null;
  askArchivePassword: boolean | null;
  downloads: Download[];
}

/** A named outbound proxy (`GET /api/proxies`); the password is never sent back. */
export interface ProxyProfile {
  id: number;
  name: string;
  url: string;
  username: string | null;
  hasPassword: boolean;
}

export interface Stats {
  active: number;
  slots: number;
  connectionsPerFile: number;
  queued: number;
  queuedBytes: number;
  finishedToday: number;
  finishedTodayBytes: number;
  /** The last 14 days of the viewer, oldest first, today last */
  finishedDays: { day: number; files: number; bytes: number }[];
  /** The limit that holds now (0: none), and whether it is the slow one. */
  speedLimitKib: number;
  slow: boolean;
  storage: { label: string; path: string; total: number; free: number }[];
  premium: { pluginId: string; trafficLeft: number | null; validUntil: number | null }[];
}

export interface Account {
  id: number;
  pluginId: string;
  pluginName: string | null;
  user: string;
  enabled: boolean;
  status: 'unchecked' | 'checking' | 'valid' | 'invalid' | 'error';
  premium: boolean | null;
  trafficLeft: number | null;
  validUntil: number | null;
  error: string | null;
  checkedAt: number | null;
  /** Multihosters: the hosters the account downloads from. */
  hosts: string[];
}

interface Plugin {
  id: string;
  name: string;
  version: string;
  matches: { source: string; flags: string }[];
  /** The hoster's domains, if the plugin names them. */
  domains?: string[];
  accountRequired: boolean;
  /** A multihoster (debrid service): its accounts download links of other hosters. */
  multihoster: boolean;
  /** Plugin texts: plain or one per language. */
  /** `secretMultiline`: the secret is several lines, e.g. exported browser cookies. */
  account: { userLabel?: PluginText; secretLabel?: PluginText; help?: PluginText; secretMultiline?: boolean } | null;
  hasCheck: boolean;
  hasCheckAccount: boolean;
  builtin: boolean;
  file: string;
  /** A custom plugin that hides the built-in one; `newer`: the built-in version is higher. */
  replaces: { version: string; file: string; newer: boolean } | null;
}

export interface PluginList {
  plugins: Plugin[];
  errors: { file: string; error: string }[];
}

export interface FileEntry {
  name: string;
  path: string;
  dir: boolean;
  size: number;
  modified: number | null;
  kind: 'archive' | 'video' | 'other' | null;
  package: { id: number; name: string; extract: Package['extract']; extractError: string | null } | null;
  archives: number;
  extracting: number | null;
  error: string | null;
}

export interface FolderView {
  path: string;
  root: string;
  entries: FileEntry[];
  extracting: number | null;
  error: string | null;
}

export interface Settings {
  maxParallel: number;
  connectionsPerFile: number;
  speedLimitKib: number;
  slowLimitKib: number;
  /** Slow every day between these minutes after midnight in `timeZone`. */
  slowDaily: boolean;
  slowFrom: number;
  slowTo: number;
  timeZone: string;
  maxRetries: number;
  autoExtract: boolean;
  deleteArchives: boolean;
  /** Remove the extracted archives' downloads from the list after a successful extraction. */
  removeArchiveDownloads: boolean;
  /** Ask for the password when none of the known ones opens an archive. */
  askArchivePassword: boolean;
  /** Verify a checksum the hoster published after the download. */
  verifyChecksums: boolean;
  /** Address of a Cloudflare solver (Byparr or FlareSolverr); empty: `HAUL_CF_SOLVER`. */
  cloudflareSolver: string;
  /** Videos (yt-dlp): best, at most 1080p, or only the sound. */
  videoQuality: 'best' | 'max1080' | 'audio';
  /** Videos (yt-dlp): SponsorBlock segments left, marked as chapters, or cut out. */
  videoSponsorblock: 'off' | 'mark' | 'remove';
  /** The proxy profile new packages use unless the add dialog says otherwise; null: direct. */
  defaultProxy: number | null;
  /** Seconds a post-processing script may run before it is stopped. */
  scriptTimeoutSecs: number;
  checkVersion: boolean;
}

/** An API token of a program (`GET /api/tokens`); the token itself is shown once, on creation. */
export interface ApiToken {
  id: number;
  name: string;
  createdAt: number;
  /** To the minute; null: never. */
  lastUsedAt: number | null;
}

/** What a script can listen to. */
export type ScriptEvent =
  | 'queue.started'
  | 'package.started'
  | 'download.started'
  | 'download.finished'
  | 'download.failed'
  | 'captcha.waiting'
  | 'extract.started'
  | 'extract.failed'
  | 'package.finished'
  | 'queue.finished';

/** One recorded run of a script. */
export interface ScriptRun {
  id: number;
  event: ScriptEvent;
  startedAt: number;
  durationMs: number;
  outcome: 'ok' | 'failed' | 'timeout' | 'error';
  /** null when it was stopped, ended by a signal or never started. */
  exitCode: number | null;
  /** The last lines of what it printed. */
  output: string;
  /** Started with the Test button. */
  test: boolean;
}

/** An executable file of the scripts folder with what the settings chose for it. */
export interface Script {
  name: string;
  executable: boolean;
  enabled: boolean;
  events: ScriptEvent[];
  runs: ScriptRun[];
}

/** `GET /api/scripts` */
export interface ScriptsState {
  dir: string;
  events: ScriptEvent[];
  scripts: Script[];
}

export interface SettingsView extends Settings {
  tmpDir: string;
  doneDir: string;
  pluginDir: string;
  apiTokenSet: boolean;
  version: string;
  /** A newer version of Haul, if there is one and the check is on. */
  newVersion: string | null;
  extractors: string[];
  /** The solver address from `HAUL_CF_SOLVER`, used while the setting is empty. */
  cloudflareSolverEnv: string | null;
  /** Desktop mode: whether Haul starts at login; null on a server. */
  autostart: boolean | null;
  /** Desktop mode: copied links into the link grabber; null on a server. */
  clipboard: ClipboardState | null;
  /** Desktop mode: the download folder; null on a server (HAUL_DONE_DIR or the volume). */
  downloadFolder: DownloadFolder | null;
}

/** The desktop's download folder: where it is, where it would be by default, and whether
 *  HAUL_DONE_DIR fixes it. */
interface DownloadFolder {
  path: string;
  defaultPath: string;
  fixed: boolean;
}

/** Watching the clipboard (desktop mode): on or off, and whether it works on this desktop. */
export type ClipboardState = { enabled: boolean } & (
  | { state: 'starting' }
  | { state: 'watching'; via: 'wayland' | 'x11' }
  | { state: 'unavailable'; reason: string }
);

/** yt-dlp for video sites (`GET /api/ytdlp`). */
export interface YtdlpState {
  /** The program in use; null: yt-dlp is missing. */
  path: string | null;
  version: string | null;
  /** Whether Haul updates this program (its own copy). */
  managed: boolean;
  /** When the last update check succeeded (ms). */
  checkedAt: number | null;
  error: string | null;
  busy: boolean;
  /** ffmpeg's path; null: missing. */
  ffmpeg: string | null;
  /** Deno's path, the JavaScript runtime yt-dlp needs for YouTube; null: missing. */
  deno: string | null;
}

export type NotifyKind = 'finished' | 'failed' | 'captcha';

/** Messages to the phone (`GET /api/settings/notifications`); never the token itself. */
export interface NotifySettings {
  /** Empty: off. */
  service: '' | 'ntfy' | 'telegram';
  /** ntfy: the topic's address. */
  address: string;
  /** Telegram: the chat's id. */
  chat: string;
  kinds: NotifyKind[];
  /** Where a tap leads. */
  link: string;
  keySet: boolean;
  /** Why the last message could not be sent. */
  error: string | null;
}

export type SolverKind = 'turnstile' | 'recaptcha' | 'hcaptcha' | 'image';

/** A captcha solving service Haul knows (solver/presets.rs). */
export interface SolverPreset {
  id: '2captcha' | 'capsolver' | 'anticaptcha' | 'custom';
  /** Its API address; null: the user enters it. */
  base: string | null;
  /** Whether it tells a meaningful balance. */
  balance: boolean;
  kinds: SolverKind[];
}

/** The captcha solving service (`GET /api/settings/captcha-solver`); never the key itself. */
export interface CaptchaSolver {
  /** The chosen service; empty: the one from `HAUL_CAPTCHA_SOLVER`, or none. */
  provider: string;
  address: string;
  kinds: SolverKind[];
  keySet: boolean;
  env: { provider: string; address: string | null; keySet: boolean } | null;
  presets: SolverPreset[];
  state: {
    status: 'off' | 'ready' | 'paused';
    provider: SolverPreset['id'] | null;
    kinds: SolverKind[];
    reason: string | null;
    pausedUntil: number | null;
    lastError: string | null;
    solved: number;
    failed: number;
  };
}

/** A captcha or download password waiting for the user (see captcha.rs). */
export interface Captcha {
  id: string;
  secret: string;
  pluginId: string;
  pluginName: string;
  kind: 'recaptcha' | 'hcaptcha' | 'turnstile' | 'image' | 'grid' | 'password' | 'archive-password';
  siteKey: string;
  pageUrl: string;
  host: string;
  enterprise: boolean;
  /** Image captchas: the picture as a data: URL; grid captchas: the example. */
  image: string | null;
  /** Grid captchas: the pictures to choose from as data: URLs, and how many fit in a row. */
  images: string[];
  columns: number | null;
  link: string | null;
  /** Password questions: the download's (or archive's) name, and whether the last password was wrong. */
  name: string | null;
  wrong: boolean;
  /** A solving service works on it: nobody needs to answer (no secret). */
  solver: boolean;
  createdAt: number;
  expiresAt: number;
}

export interface AuthState {
  setupRequired: boolean;
  /** Desktop mode (`haul desktop`, the AppImage): no login, the window logs in by itself. */
  desktop: boolean;
  loggedIn: boolean;
  /** Logged in by the reverse proxy (single sign-on): no logout and no password in Haul. */
  proxy: boolean;
  user: string | null;
}

export class ApiError extends Error {
  constructor(
    public status: number,
    /** As sent by the server, possibly in both languages. */
    public raw: string,
  ) {
    super(raw);
    // Always in the language shown right now, also for errors kept in the query cache.
    Object.defineProperty(this, 'message', { get: () => localize(this.raw) });
  }
}

export async function api<T = void>(path: string, init?: { method?: string; body?: unknown }): Promise<T> {
  const res = await fetch(`/api${path}`, {
    method: init?.method ?? 'GET',
    headers: init?.body !== undefined ? { 'content-type': 'application/json' } : undefined,
    body: init?.body !== undefined ? JSON.stringify(init.body) : undefined,
    credentials: 'same-origin',
  });
  if (!res.ok) {
    let msg = `HTTP ${res.status}`;
    try {
      const data = await res.json();
      if (data?.error) msg = data.error;
    } catch {
      /* not JSON */
    }
    throw new ApiError(res.status, msg);
  }
  if (res.status === 204 || res.status === 202) return undefined as T;
  const text = await res.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

export const post = <T = void>(path: string, body?: unknown) => api<T>(path, { method: 'POST', body });

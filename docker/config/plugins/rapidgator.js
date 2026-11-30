"use strict";
var __plugin = (() => {
  var __defProp = Object.defineProperty;
  var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var __getOwnPropNames = Object.getOwnPropertyNames;
  var __hasOwnProp = Object.prototype.hasOwnProperty;
  var __defNormalProp = (obj, key, value) => key in obj ? __defProp(obj, key, { enumerable: true, configurable: true, writable: true, value }) : obj[key] = value;
  var __export = (target, all) => {
    for (var name in all)
      __defProp(target, name, { get: all[name], enumerable: true });
  };
  var __copyProps = (to, from, except, desc) => {
    if (from && typeof from === "object" || typeof from === "function") {
      for (let key of __getOwnPropNames(from))
        if (!__hasOwnProp.call(to, key) && key !== except)
          __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
    }
    return to;
  };
  var __toCommonJS = (mod) => __copyProps(__defProp({}, "__esModule", { value: true }), mod);
  var __publicField = (obj, key, value) => __defNormalProp(obj, typeof key !== "symbol" ? key + "" : key, value);

  // plugins/rapidgator/src/index.ts
  var index_exports = {};
  __export(index_exports, {
    default: () => index_default
  });

  // packages/plugin-sdk/src/index.ts
  function definePlugin(plugin) {
    return plugin;
  }
  function bilingual(de, en) {
    const clean = (s) => s.replace(/[\u0002\u0003\u001f]/g, "");
    return `${clean(de)}${clean(en)}`;
  }
  var toText = (m) => typeof m === "string" ? m : bilingual(m.de, m.en);
  var PluginError = class extends Error {
    constructor(kind, message, waitSeconds) {
      super(toText(message));
      __publicField(this, "haulKind");
      /** Seconds until the next try, if the hoster said (see `TemporaryError`). */
      __publicField(this, "haulWait");
      this.haulKind = kind;
      if (waitSeconds !== void 0 && waitSeconds > 0) this.haulWait = Math.ceil(waitSeconds);
    }
  };
  var OfflineError = class extends PluginError {
    constructor(message = { de: "Datei offline", en: "File offline" }) {
      super("offline", message);
    }
  };
  var TemporaryError = class extends PluginError {
    constructor(message, waitSeconds) {
      super("temporary", message, waitSeconds);
    }
  };
  var HosterLimitError = class extends PluginError {
    constructor(message, waitSeconds) {
      super("temporary", message, waitSeconds);
      __publicField(this, "haulScope", "hoster");
    }
  };
  var AccountError = class extends PluginError {
    constructor(message) {
      super("account", message);
    }
  };
  var UNITS = {
    B: 1,
    KB: 1024,
    KIB: 1024,
    MB: 1024 ** 2,
    MIB: 1024 ** 2,
    GB: 1024 ** 3,
    GIB: 1024 ** 3,
    TB: 1024 ** 4,
    TIB: 1024 ** 4
  };
  function parseSize(text) {
    if (!text) return void 0;
    const m = /([\d.,]+)\s*([KMGT]?i?B)?/i.exec(text.trim());
    if (!m) return void 0;
    let num = m[1];
    if (num.includes(",") && num.includes(".")) {
      num = num.lastIndexOf(",") > num.lastIndexOf(".") ? num.replace(/\./g, "").replace(",", ".") : num.replace(/,/g, "");
    } else {
      num = num.replace(",", ".");
    }
    const value = parseFloat(num);
    if (isNaN(value)) return void 0;
    const unit = (m[2] || "B").toUpperCase();
    return Math.round(value * (UNITS[unit] ?? 1));
  }

  // plugins/rapidgator/src/index.ts
  var SITE = "https://rapidgator.net";
  var API = "https://rapidgator.net/api";
  var HOSTS = "(?:www\\.)?(?:rapidgator\\.net|rg\\.to)";
  var FILE_URL = new RegExp(`^https?://${HOSTS}/file/([a-z0-9]{6,14})`, "i");
  var USER_AGENT = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36";
  var ajaxHeaders = {
    "User-Agent": USER_AGENT,
    Accept: "application/json, text/javascript, */*; q=0.01"
  };
  function findName(html) {
    return /Downloading:\s*<\/strong>\s*<a[^>]*>\s*([^<]+?)\s*<\/a>/i.exec(html)?.[1] ?? /<title>\s*Download\s+file\s+(.+?)\s*<\/title>/i.exec(html)?.[1];
  }
  function findSize(html) {
    const size = /File\s+size:\s*<strong>([^<]+)<\/strong>/i.exec(html)?.[1];
    return size ? parseSize(size.trim()) : void 0;
  }
  function pageErrors(html, res) {
    if (/File\s+not\s+found|file\s+was\s+deleted|file\s+has\s+been\s+removed/i.test(html)) {
      throw new OfflineError({ de: "RapidGator: Datei nicht gefunden", en: "RapidGator: file not found" });
    }
    const wait = /You\s+(?:have\s+to\s+wait|have\s+reached).*?(\d+)\s*(second|minute)/i.exec(html);
    if (wait) {
      const n = Number(wait[1]);
      throw new HosterLimitError(
        { de: `RapidGator: Limit, warte ${n} ${/min/i.test(wait[2]) ? "Min" : "Sek"}`, en: `RapidGator: limit, wait ${n} ${/min/i.test(wait[2]) ? "min" : "sec"}` },
        /min/i.test(wait[2]) ? n * 60 : n
      );
    }
    if (res.status >= 500) throw new TemporaryError(`RapidGator: HTTP ${res.status}`);
  }
  async function apiGet(ctx, path, params) {
    const qs = Object.entries(params).map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join("&");
    const res = await ctx.http.get(`${API}${path}?${qs}`, { headers: ajaxHeaders });
    try {
      return res.json();
    } catch {
      throw new TemporaryError(`RapidGator API: HTTP ${res.status}`);
    }
  }
  async function apiLogin(ctx) {
    const acc = ctx.account.get();
    const r = await apiGet(ctx, "/user/login", { username: acc.user.trim(), password: acc.secret });
    if (r.response_status !== 200 || !r.response?.session_id) {
      throw new AccountError({
        de: `RapidGator: Login fehlgeschlagen (${r.response_details ?? r.response_status})`,
        en: `RapidGator: login failed (${r.response_details ?? r.response_status})`
      });
    }
    const sid = String(r.response.session_id);
    await ctx.http.get(`${SITE}/`, { headers: { "User-Agent": USER_AGENT, Cookie: `rg_api_sid=${sid}` } }).catch(() => {
    });
    return sid;
  }
  async function getSid(ctx) {
    return apiLogin(ctx);
  }
  var index_default = definePlugin({
    id: "rapidgator",
    name: "RapidGator",
    version: 3,
    domains: ["rapidgator.net", "rg.to"],
    matches: [FILE_URL],
    accountRequired: false,
    account: {
      userLabel: { de: "E-Mail", en: "E-mail" },
      secretLabel: { de: "Passwort", en: "Password" },
      help: {
        de: "E-Mail und Passwort des RapidGator-Accounts. Premium l\xE4dt direkt \xFCber die API ohne Wartezeit und Captcha.",
        en: "E-mail and password of the RapidGator account. Premium downloads directly through the API without waiting or captcha."
      }
    },
    async checkAccount(ctx) {
      const sid = await getSid(ctx);
      const r = await apiGet(ctx, "/user/info", { sid });
      if (r.response_status !== 200) {
        return { valid: false, message: r.response_details ?? "API error" };
      }
      const resp = r.response ?? {};
      const expireDate = resp.expire_date;
      const trafficLeft = resp.traffic_left;
      const premium = expireDate !== void 0 && expireDate !== "" && expireDate !== "0000-00-00";
      return {
        valid: true,
        premium,
        trafficLeft: premium && trafficLeft !== void 0 ? Math.min(Math.round(trafficLeft * 1024 * 1024 * 1024), Number.MAX_SAFE_INTEGER) : void 0,
        validUntil: expireDate ? typeof expireDate === "number" ? expireDate * 1e3 : new Date(expireDate).getTime() : void 0,
        message: premium ? `Premium (bis ${expireDate})` : "Free"
      };
    },
    async check(link, ctx) {
      const res = await ctx.http.get(link, { headers: { "User-Agent": USER_AGENT } });
      pageErrors(res.body, res);
      return { online: true, name: findName(res.body), size: findSize(res.body) };
    },
    async resolve(link, ctx) {
      if (ctx.account.get()) {
        const sid = await getSid(ctx);
        const info = await apiGet(ctx, "/file/info", { sid, url: link });
        let name2;
        let size2;
        let hash;
        if (info.response_status === 200 && info.response) {
          name2 = info.response.filename;
          size2 = info.response.size;
          const md5 = info.response.hash;
          if (md5 && /^[a-f0-9]{32}$/i.test(md5)) hash = { type: "md5", value: md5 };
        }
        const dl = await apiGet(ctx, "/file/download", { sid, url: link });
        if (dl.response_status === 200 && dl.response?.url) {
          return {
            url: String(dl.response.url),
            headers: { "User-Agent": USER_AGENT },
            name: name2,
            size: size2,
            hash,
            maxConnections: 1
          };
        }
        if (dl.response_details) {
          if (/not found|deleted/i.test(dl.response_details)) throw new OfflineError(`RapidGator: ${dl.response_details}`);
          throw new TemporaryError(`RapidGator: ${dl.response_details}`);
        }
        throw new TemporaryError({
          de: "RapidGator: API lieferte keinen Link (vermutlich Rate-Limit bei parallelen Downloads)",
          en: "RapidGator: API returned no link (likely rate limit on parallel downloads)"
        });
      }
      const res = await ctx.http.get(link, { headers: { "User-Agent": USER_AGENT, Referer: SITE } });
      pageErrors(res.body, res);
      const html = res.body;
      const name = findName(html);
      const size = findSize(html);
      const fid = /var\s+fid\s*=\s*(\d+)/.exec(html)?.[1] ?? FILE_URL.exec(link)?.[1];
      if (!fid) throw new PluginError("fatal", { de: "RapidGator: File-ID nicht gefunden", en: "RapidGator: file id not found" });
      const startRes = await ctx.http.get(`${SITE}/download/AjaxStartTimer?fid=${fid}`, { headers: { ...ajaxHeaders, Referer: res.url, "X-Requested-With": "XMLHttpRequest" } });
      let startData;
      try {
        startData = startRes.json();
      } catch {
        throw new TemporaryError("RapidGator: ung\xFCltige Timer-Antwort");
      }
      if (startData.state === "error") {
        throw new HosterLimitError(
          { de: `RapidGator: Timer-Fehler (${startData.code ?? "?"})`, en: `RapidGator: timer error (${startData.code ?? "?"})` },
          60 * 60
        );
      }
      if (!startData.sid) throw new TemporaryError("RapidGator: keine sid");
      const secs = Number(/var\s+secs\s*=\s*(\d+)/.exec(html)?.[1] ?? 45);
      if (secs > 180) {
        throw new HosterLimitError(
          { de: `RapidGator: Wartezeit ${Math.round(secs / 60)} Min`, en: `RapidGator: wait ${Math.round(secs / 60)} min` },
          secs
        );
      }
      await ctx.wait(secs);
      const dlRes = await ctx.http.get(`${SITE}/download/AjaxGetDownloadLink?sid=${startData.sid}`, {
        headers: { ...ajaxHeaders, Referer: res.url, "X-Requested-With": "XMLHttpRequest" }
      });
      let dlData;
      try {
        dlData = dlRes.json();
      } catch {
        throw new TemporaryError("RapidGator: ung\xFCltige DL-Antwort");
      }
      if (dlData.state === "done") {
        throw new PluginError("fatal", {
          de: "RapidGator: Cloudflare-Turnstile-Captcha \u2014 nur mit Premium-Account umgehbar (in Haul: Konten & Plugins \u2192 RapidGator \u2192 E-Mail/Passwort)",
          en: "RapidGator: Cloudflare Turnstile captcha \u2014 avoidable with a premium account (Haul: Accounts & plugins \u2192 RapidGator \u2192 e-mail/password)"
        });
      }
      if (dlData.link) {
        return { url: dlData.link, headers: { "User-Agent": USER_AGENT, Referer: res.url }, name, size, maxConnections: 1 };
      }
      throw new PluginError("fatal", { de: "RapidGator: kein Link erhalten", en: "RapidGator: no link received" });
    }
  });
  return __toCommonJS(index_exports);
})();

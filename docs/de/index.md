---
title: Selbst gehosteter Download-Manager für Direktlinks, Videos, Cloud-Speicher und Filehoster
description: >-
  Haul lädt Direktlinks, Videos, Cloud-Speicher und Filehoster auf deinem Server, NAS oder Raspberry Pi.
  Premium-Accounts und Gratis-Downloads, Click'n'Load, Entpacken, Hoster-Plugins, die ein Agent schreibt.
image: social-preview.png
hide:
  - navigation
  - toc
---

<!-- Die Übersetzung von ../index.md: gleicher Text, gleiche Bilder, gleiche Reihenfolge. -->

<div class="showcase-hero" markdown>

# Haul

<p class="showcase-claim">Der selbst gehostete Download-Manager für Direktlinks, Videos, Cloud-Speicher und
Filehoster. Dein Server lädt, entpackt und sortiert, dein Browser zeigt es live. Eine Headless-Alternative zu JDownloader und pyLoad.</p>

[Installieren](../installation.md){ .md-button .md-button--primary } [Alle Funktionen](overview.md){ .md-button }

<p class="showcase-hinweis" markdown><strong>Beta:</strong> Hoster ändern ihre Seiten, dann geht ein Plugin kaputt. Lies vor dem Aktualisieren die [Release Notes](https://github.com/firsttris/haul/releases).</p>

</div>

<div class="showcase-shot showcase-shot--hero" markdown>
![Die Download-Liste von Haul: fünf Pakete, fünf laufende Downloads unter einem Limit von 60 MB/s, zwei warten](../screenshot.png){ .showcase-wide width="1440" height="860" }
![Die Download-Liste auf dem Handy: Pakete mit Fortschritt, Geschwindigkeit und Restzeit](../screenshot-mobile.png){ .showcase-narrow width="390" height="844" loading="lazy" }
</div>

<div class="showcase-feature" markdown>
<div markdown>
<span class="showcase-kicker">Linksammler</span>

## Links prüfen, bevor es losgeht { #check-the-links-before-you-start }

Füge eine ganze Liste ein oder lass sie über Click'n'Load oder die Browser-Erweiterung kommen. Haul prüft
jeden Link, zeigt Name und Größe, und du legst Paketname, Zielordner und Passwort fest, bevor etwas lädt.
Einzelne Dateien wählst du per Häkchen aus, um sie zu starten oder zu entfernen.

[Browser-Erweiterung](../browser-extension.md) · [Click'n'Load](../click-n-load.md)
</div>
<div class="showcase-shot" markdown>
![Linksammler mit einem Paket geprüfter Links, jeder mit Name, Größe und Status](../screenshot-collector.png){ width="1440" height="860" loading="lazy" }
</div>
</div>

<div class="showcase-feature showcase-feature--flip" markdown>
<div markdown>
<span class="showcase-kicker">Downloads</span>

## Läuft, während du weg bist { #runs-while-you-are-away }

Eine parallele Warteschlange mit Segment-Downloads über Range-Requests, Fortsetzen nach einem Neustart,
neue Versuche mit wachsendem Abstand und ein Bandbreitenlimit für alles. Wartezeiten und Countdowns der
Gratis-Downloads werden eingehalten, Grenzen der Hoster beachtet, Prüfsummen geprüft.

[So läuft ein Download ab](../architecture.md)
</div>
<div class="showcase-phone" markdown>
![Die Download-Liste auf dem Handy: Pakete mit Fortschritt, Geschwindigkeit und Restzeit](../screenshot-mobile.png){ width="390" height="844" loading="lazy" }
</div>
</div>

<div class="showcase-feature" markdown>
<div markdown>
<span class="showcase-kicker">Entpacken</span>

## Entpackt, ein Ordner pro Paket { #extracted-one-folder-per-package }

RAR, 7z und ZIP werden entpackt, sobald ein Paket vollständig ist, mit einer Passwortliste, die dazulernt.
Mehrteilige Archive warten, bis alle Teile da sind. Die Ansicht **Fertig** zeigt den Download-Ordner, wie er
auf der Platte liegt, mit Entpacken, Verschieben und Löschen.

[Entpacken](../extraction.md)
</div>
<div class="showcase-shot" markdown>
![Ansicht Fertig: der Download-Ordner mit einem entpackten Fotoarchiv und einem fertigen Video](../screenshot-done.png){ width="1440" height="860" loading="lazy" }
</div>
</div>

<div class="showcase-feature showcase-feature--flip" markdown>
<div markdown>
<span class="showcase-kicker">Hoster</span>

## Mit deinen Accounts oder gratis { #your-accounts-or-free }

1fichier, Datanodes, ddownload, DepositFiles, FileJoker, FileQ, Filekeeper, Gofile, Google Drive, Keep2Share, MEGA,
Mediafire, MegaUp, RapidGator und Send, dazu jeder Direktlink. Premium-Accounts, wo du welche hast, Gratis-Downloads, wo nicht,
Ordnerlinks werden in ihre Dateien aufgelöst.

[Unterstützte Hoster](../hosters.md#supported-hosters)
</div>
<div class="showcase-shot" markdown>
![Accounts & Plugins: die installierten Hoster-Plugins und die dazu eingetragenen Accounts](../screenshot-accounts.png){ width="1440" height="860" loading="lazy" }
</div>
</div>

<div class="showcase-center" markdown>

<span class="showcase-kicker">Wenn ein Hoster nachfragt</span>

## Captchas und Prüfungen, in deinem Browser { #captchas-and-checks-in-your-browser }

</div>

<div class="showcase-cards" markdown>
<div markdown>
**🧩 Einfache Captchas**

Die Textcaptchas von XFileSharing-Seiten liest Haul selbst, Bildcaptchas tippst du in einem Banner ab.
[Captchas](../captchas.md)
</div>
<div markdown>
**🖱️ reCaptcha, hCaptcha, Turnstile**

Gelöst in deinem eigenen Browser über Hauls Erweiterung oder ein Userscript, oder von einem optionalen Lösedienst; der Download läuft auf dem Server weiter.
[Erweiterung oder Userscript](../captchas.md#in-your-browser)
</div>
<div markdown>
**☁️ Cloudflare**

Manche Hoster zeigen zuerst eine Browser-Prüfung. Ein optionaler Solver neben Haul beantwortet sie, wo die
Bedingungen des Hosters es erlauben.
[Cloudflare-Prüfung](../cloudflare.md)
</div>
<div markdown>
**🔐 Passwörter**

Passwortgeschützte Dateien und Ordner, ein Passwort pro Paket für Download und Archiv.
[Passwortgeschützte Dateien](../hosters.md#password-protected-files)
</div>
</div>

<div class="showcase-center" markdown>

<span class="showcase-kicker">Plugins</span>

## Ein Hoster fehlt? Ein Agent schreibt ihn. { #a-hoster-is-missing-an-agent-writes-it }

<p class="showcase-claim">Jeder Hoster ist ein kleines Plugin in TypeScript. Nenne den Hoster, und ein Coding-Agent
schreibt das Plugin samt Tests und beweist es am echten Hoster.</p>

</div>

<div class="showcase-cards" markdown>
<div markdown>
**🔎 Schaut sich den Hoster an**

Als Gast in einem Headless-Browser, mit deinem Login in einem Browserprofil unter deiner Kontrolle, und in den Plugins von
JDownloader und pyLoad.
</div>
<div markdown>
**🧪 Schreibt und beweist**

Plugin und Tests gegen gekürzte Kopien der Hoster-Seiten, danach `haul probe` am echten Hoster.
</div>
<div markdown>
**🛠️ Repariert**

Geht ein Plugin kaputt, speichert Haul die Seiten, die der Hoster geschickt hat, und der Agent repariert es damit.
[Einen Hoster debuggen](../plugins.md#debugging-a-hoster)
</div>
<div markdown>
**📦 Läuft ohne KI**

Das fertige Plugin läuft in Hauls QuickJS-Sandbox; eigene lädst du mit einem Klick aus `/config/plugins`.
[Plugins mit Claude Code](../plugins-with-claude.md)
</div>
</div>

<div class="showcase-center" markdown>

## Warum Haul? { #why-haul }

<p class="showcase-claim">Ein Download-Manager, gebaut für den Server, mit Hoster-Plugins, die du selbst reparieren kannst.</p>

</div>

<div class="showcase-cards showcase-cards--six" markdown>
<div markdown>
**🖥️ Für den Server gemacht**

Ein Rust-Binary mit eingebauter Weboberfläche. Kein VNC, kein Konto in fremder Cloud. Auf deinem PC läuft
dasselbe Haul als [AppImage](../installation.md#desktop-appimage) im eigenen Fenster.
</div>
<div markdown>
**🪶 Schlank**

Ein Debian-slim-Image mit `7z`, `unrar` und SQLite, für amd64 und arm64, auch für den Raspberry Pi.
</div>
<div markdown>
**🔑 Deine eigenen Accounts**

Kein Debrid-Dienst dazwischen: Haul nutzt deine Premium-Accounts und Gratis-Downloads, auf deinem Server.
</div>
<div markdown>
**🔧 Plugins, die du reparieren kannst**

Kleine TypeScript-Dateien statt eines Plugin-Systems, das nur seine Autoren verstehen.
[Plugins](../plugins.md)
</div>
<div markdown>
**🌍 Drei Sprachen**

Deutsch, Englisch und vereinfachtes Chinesisch, samt jeder Meldung des Servers und der Erweiterung.
</div>
<div markdown>
**🔌 Offen für Skripte**

Eine REST-API, eigene [Skripte](../scripts.md) nach einem Download, [Nachrichten](../notifications.md) über ntfy
oder Telegram, und Open Source unter AGPL-3.0.
[API für Programme](../api.md)
</div>
</div>

<div class="showcase-center" markdown>

## Was du brauchst { #what-you-need }

</div>

<div class="showcase-cards" markdown>
<div markdown>
**🏠 Ein Server, den du hast**

Ein Heimserver, ein NAS wie Synology oder Unraid, ein VPS oder ein Raspberry Pi, mit Docker oder Podman.
</div>
<div markdown>
**🐳 Ein Container**

`tristanteu/haul` mit Docker Compose, als Podman Quadlet oder mit `docker run`; das Binary läuft auch ohne Docker.
[Installation](../installation.md)
</div>
<div markdown>
**🤖 Oder lass es einen Agenten einrichten**

Gib Claude Code oder einem anderen Coding-Agenten das Repository und SSH-Zugriff auf deinen Server.
[Installation](../installation.md)
</div>
</div>

<div class="showcase-hero" markdown>

## Deine Downloads. <span class="showcase-accent">Dein Server.</span> { #your-downloads-your-server }

<p class="showcase-claim">Für alle, die regelmäßig große Dateien laden und ohnehin einen Server laufen haben.</p>

[Installieren](../installation.md){ .md-button .md-button--primary } [Plugin schreiben](../plugins-with-claude.md){ .md-button } [Quellcode auf GitHub](https://github.com/firsttris/haul){ .md-button }

</div>

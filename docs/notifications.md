---
description: >-
  Get a message on your phone when a package is finished, something failed or a captcha waits, through ntfy or a Telegram bot.
---

# Notifications

Get a message on your phone when a package is finished, something failed or a captcha waits, through
[ntfy](https://ntfy.sh) or a Telegram bot, with the browser closed. Set it up under
**Settings → Integration → Notifications**.

> [!NOTE]
> Package and file names and error messages (links shortened to the host) go to the service you choose.
> With your own ntfy server they stay with you.

## ntfy

1. Install the ntfy app and subscribe to a topic with a name nobody guesses, such as `haul-` plus random
   letters: on `ntfy.sh` everybody who knows the name can read it.
2. In Haul choose **ntfy** and enter the topic's address, for example `https://ntfy.sh/haul-x7k2p9` (own
   server: `https://ntfy.example.org/haul`).
3. An **access token** is needed only for a protected topic.

## Telegram

1. Write to **@BotFather** in Telegram, send `/newbot` and copy the token it gives you.
2. Open the chat with your new bot and send it any message: a bot may not write to you first.
3. In Haul choose **Telegram**, enter the token and your chat ID. Bots such as **@userinfobot** tell you
   your ID; a group's is negative.

## What comes and when

| Message | When |
|---|---|
| Finished packages | every file of the package is loaded and, with automatic extraction on, extracted |
| Failed downloads and extractions | a download failed for good (retries used up, file offline, or it needs you), or an archive could not be extracted |
| Waiting captchas | at once, at most one per minute; not for passwords Haul asks for |

- What finishes or fails within 15 seconds comes as one message with up to five names. When Haul stops,
  waiting messages are sent at once.
- Messages are in the language of the browser that saved the settings.
- **Haul's address** opens when you tap the notification: enter it as your phone reaches Haul, or leave it
  empty.
- **Send a test** uses the saved settings. If a message cannot be sent, Haul tries once more, then shows
  the reason next to the button; downloads go on.
- The token is stored encrypted and never shown again. If you change the ntfy server, enter it again.

For anything else (Discord, Matrix, a webhook), use a [script](scripts.md#example-call-a-webhook).

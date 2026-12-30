---
description: >-
  Get a message on your phone when a package is finished, something failed or a captcha waits, through ntfy or a Telegram bot.
---

# Notifications

Haul can tell you on your phone when a package is finished, when something failed and when a captcha
waits for you. It sends them through [ntfy](https://ntfy.sh) or a Telegram bot, so the browser does not have
to be open. **Settings → Integration → Notifications**.

> [!NOTE]
> The names of packages and files, and error messages (links in them shortened to the host), go to the service you choose. With an ntfy
> server of your own they stay with you.

## ntfy

1. Install the ntfy app and subscribe to a topic with a name nobody guesses, for example
   `haul-` and some random letters: on `ntfy.sh` everybody who knows the name can read it.
2. In Haul choose **ntfy** and enter the topic's address, for example `https://ntfy.sh/haul-x7k2p9`. An own server
   works the same way: `https://ntfy.example.org/haul`.
3. The **access token** is needed only if the topic is protected.

## Telegram

1. Write to **@BotFather** in Telegram, send `/newbot` and copy the token it gives you.
2. Open the chat with your new bot and send it any message: a bot may not write to you first.
3. In Haul choose **Telegram**, enter the token and your chat ID. Bots such as **@userinfobot** tell you
   your ID; that of a group is negative.

## What comes and when

| Message | When |
|---|---|
| Finished packages | every file of the package is loaded |
| Failed downloads and extractions | a download has used up its retries, or an archive could not be extracted |
| Waiting captchas | at once, at most one per minute |

What finishes or fails within 15 seconds comes as one message, with up to five names; when Haul stops, what still waits is sent at once. The messages are
in the language Haul had in the browser that saved the settings.

**Haul's address** opens when you tap the notification. Enter it the way your phone reaches Haul,
or leave it empty.

**Send a test** uses the saved settings. If a message cannot be sent, Haul tries once more
and then shows the reason next to the button; downloads go on as usual.

The token is stored encrypted and never shown again. If you change the ntfy server, enter it anew.

For anything else (Discord, Matrix, a webhook), use a [script](scripts.md#example-call-a-webhook).

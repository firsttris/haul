# Checklist for security-check

Questions for step 2. None is a finding by itself: a finding needs the attack test from step 3. Read only the
sections that apply.

## Login, sessions, tokens

- Is a new route behind `require_auth`? If not, is that meant, and what does it give away?
- Does the setup code hold against guesses sent all at once, and is it gone once there is a user?
- Do old sessions end after logging out or changing the password? Does a revoked API token stop working?
- Forward auth: does the header count only from a trusted address, and only once? Can another website use the
  proxy's login for a changing request?
- Are secrets compared in constant time and stored only as hashes, where Haul need not read them?

## Websites against Haul (CSRF, CORS, framing)

- Can a page in the user's browser change something with the user's session? No change over `GET`.
- Does a new answer allow other origins, or show data on the Click'n'Load port?
- Can text from a hoster (file name, error, folder name) reach the UI, the extension or the userscript as HTML?
- Links from outside: only `http:` and `https:` become clickable.

## Files and paths

- Names come from hosters, containers, archives and programs: do `../`, absolute paths, `\`, null bytes, very long
  names and reserved names stay inside the package's folder?
- Archives: entries with `../` and symbolic links that lead out of the folder. What happens with an archive that
  unpacks to a huge size?
- Does something check a path first and use it later, while it can change in between?
- Is a file deleted or overwritten that does not belong to the package?

## Other programs and scripts

- Arguments as a list, never through a shell. Can a name or URL that starts with `-` become an option?
- Do secrets end up in arguments or in a script's environment? Scripts get a cleared environment.

## Plugins

- What can a plugin reach through a new `ctx` function: files, other accounts' cookies, addresses in the network?
- Do cookies and `Authorization` stay with the hoster, also after a redirect to another host?
- Are hosts compared on the parsed address, not on the text? Try `https://hoster.com@evil.example`,
  `https://hoster.com.evil.example`, `\` instead of `/`.
- Does a page of any size, or a regular expression with nested repeats, stall the server?

## Secrets

- A key, token, cookie or private link in the code, a test page or the history of the pull request?
- Do passwords, tokens or full private links appear in logs, errors, API answers or saved debug pages?
- A missing setting must not lead to a known replacement or switch a check off.

## Docker, installer, dependencies

- Is a new port or file open by default? Click'n'Load belongs on the host's loopback.
- Does `install.sh` check the SHA-256 of what it downloads? Who can read the files with secrets?
- A new package: is it what it claims to be, is it maintained, does it run a script when it is installed, is it
  needed at all? Lockfiles are part of the change.

## Workflows

- `${{ github.event.* }}` with text from outsiders (title, body, branch, comment) never directly in `run:`, only
  through `env:` and in quotes.
- `pull_request_target` and `workflow_run` run with secrets: they never check out or run the pull request's code.
- `permissions:` as narrow as possible. Actions of others pinned or from a trusted source.
- Secrets only for the steps that need them, not in artifacts or caches (`hoster-probe.yml` uses account data).

## Races

- Can the same request take effect twice when it is sent many times at once? Checking and writing belong in one
  transaction or under one lock.

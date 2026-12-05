# Privacy in Arara

Arara has no account, no usage telemetry and sends us nothing about what you
do. This page lists everything that leaves your computer, when it does, and
how to turn it off. It is also shown in the browser at `arara://about/privacy`.
(The Portuguese version, `PRIVACIDADE.md`, is the reference text.)

## What leaves your computer

### The sites you open

As in any browser, each site receives your IP address and the requests the
page makes. AraraShield blocks known trackers and ads before the request is
sent, and tracking parameters (`utm_*`, `fbclid`…) are removed from links.

### Search

What you type in the address bar only goes to the search engine you chose
(DuckDuckGo by default; Google and Bing are options) when you press Enter.
**Arara doesn't ask the search engine for suggestions as you type**: the
suggestions come only from history and bookmarks on this computer. If search
engine suggestions are ever added, they will be off by default.

### Update checks

When the browser opens (never in a private window), Arara downloads a small
file from the release server saying which version is the newest and, if
there is one, its package. The request carries no identifier, account or list
of sites. The server sees your IP address to answer, but doesn't store it.
Packages are verified (Ed25519 signature and SHA-256) before any install.

- Turn off automatic installs: Settings › Updates.

### AraraShield lists

Every four days (and in each private window, which doesn't keep the lists), Arara downloads the public block lists (EasyList and
EasyPrivacy from `easylist.to`, the StevenBlack lists from
`raw.githubusercontent.com` and the AdGuard list from `adguardteam.github.io`).
Those servers see your IP address, as with any download. Nothing about the
sites you visit is sent: blocking is decided on your computer.

### Crash reports (only with your consent)

Off by default. If you turn them on (on first run or in Settings › Privacy
and security), each crash sends:

- the crash reason and stack trace, with paths in your home folder replaced
  by `~`;
- Arara's version, the operating system and the architecture;
- the address of the open page, **without** parameters, fragment, user name or
  password.

Reports also stay on your computer at `arara://crashes`, where you can read
and delete them.

### "Site not working" (only when you send it)

In the menu, "Site not working…" opens `arara://report`, which shows exactly
what will be sent before anything is sent: the page address without
parameters, the kind of problem you pick, your comment (if you write one), up
to ten error messages from the page console, the version and the system.
Nothing is sent until you click "Send report".

## What doesn't leave your computer

- History, bookmarks, cookies, the session and settings stay in
  your profile folder.
- In a private window none of that is stored, and the temporary folder is
  deleted on close.
- Importing bookmarks from another browser reads its files on this computer
  (from a copy, without changing the original).
- Making Arara the default browser only changes your system settings.
- Developer tools and WebDriver listen on `127.0.0.1` only and are off by
  default.

## On the server

The report collector (`arara-collector`) stores only the report content,
rewritten from the expected format (extra fields are dropped) and cleaned
again (address without parameters, size limits). The sender's IP address is
kept only in memory, to limit uploads to 30 per hour, and is never written to
disk. How long reports are kept will be published here when the official
server goes live.

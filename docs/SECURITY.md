# Security

The panel and API can ban players and end connections, so they are the part of
the filter most worth attacking. This is what protects them, and what does not.

## What is built

- **Off by default.** Without `[admin] listen` there is no API and no panel.
- **Address allowlist first.** A request from outside `[admin] allow` is
  answered `403` before its token is looked at. The default list is loopback.
- **A token for everything.** Every route except `/health` needs a bearer
  token, on loopback too. A web page open in the operator's browser can send
  requests to `127.0.0.1`; without a token on loopback such a page could place
  bans.
- **Tokens are random and not stored.** `openfilter token` makes 256 random
  bits from the operating system. The configuration holds only the SHA-256,
  which is compared without leaking timing. `/config` hides even the hashes.
- **Roles.** `read` tokens cannot change anything. `site` tokens, for a
  website's backend, read only `/api/v1/site/*` (and `/whoami`): public facts
  with no account, address, PC or chat game answer in them. The panel will
  not sign in with one.
- **Lockout.** Ten wrong tokens from an address, and that address is refused
  for a while without its tokens being checked.
- **No cross-origin access.** No CORS headers are sent; state-changing routes
  need the `Authorization` header, which a cross-site form or image cannot
  send. The panel keeps its token in the tab's session storage, not in a
  cookie, so there is nothing for a cross-site request to ride on.
- **Headers on every answer:** a content security policy that allows only the
  panel's own script and style (no inline script, no external resources),
  `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`, `Cache-Control: no-store`.
- **The panel never builds markup from data.** Names, reasons and addresses are
  placed as text nodes.
- **Small bodies.** Requests larger than 16 KiB are refused.
- **A listener beyond loopback must name who may reach it.** The filter refuses
  to start with an empty allowlist or a `/0` range when `[admin] listen` is not
  loopback, and warns that the connection is plain HTTP.
- **Actions are attributed.** Bans, kicks, reloads and changed settings are
  recorded with the token's name.
- **An admin token cannot widen its own reach.** `PATCH /config` changes
  limits and rules only. Listeners, the API's addresses and tokens, file
  paths, the game server's link and alerts can be changed only in the file,
  by someone who can already write it. The edited file keeps the
  permissions the file had.

- **Generating a key is separate from installing one.** Only an administrator
  can request a fresh signing key. The filter returns that new key once,
  protected by the supplied passphrase, with caching disabled. It keeps no
  copy. The generator cannot read an installed key. Use HTTPS or localhost
  and store the download separately from its passphrase.
- **The installed signing key stays on the filter.** The launcher
  installs programs on players' machines, so this is the most powerful thing
  the panel does. The private key lies in `releases/key.json`, readable by
  the filter's user only; the API answers with its public half and never logs
  or repeats the key or its passphrase. By default the passphrase is not kept
  and asked for at each publication: then neither a stolen admin token nor a
  copy of the disk is enough to sign. With "keep it on the filter's machine",
  an admin token is enough. Publishing, notices and changes of the key are in
  the audit trail, the passphrase is not.
- **A launcher's own certificate is no secret from players.** With mTLS the
  key for it is in every launcher given away. It keeps out who has no
  launcher; it does not tell players apart. The panel never gives the key
  back. Pictures for the design are read as pictures before they are kept, and
  the design is checked by the code the launcher reads it with.
- **OpenLauncher's programs are checked before they are used.** The list of
  their SHA3-384 hashes must carry TrueSRO's OpenPGP signature, or one by the
  keys in `programs_keys`. An older version than the one here is refused.
- **The launchers' host hands out `releases/host/v1` only.** Object names are
  parsed as hashes and the path is made from the hash, never from the request.
  A launcher checks the signature and every piece by itself, so a mirror or a
  CDN needs no trust.

## What is not built

- **TLS.** The API speaks plain HTTP (DECIDED for now). A token sent over an
  untrusted network can be read. Reach the panel through an SSH tunnel or a
  VPN, or put a TLS reverse proxy in front of it. Note that behind a reverse
  proxy the filter sees the proxy's address: the allowlist then guards only
  the proxy, so restrict access at the proxy as well.
- **Users and passwords.** There are tokens, not accounts. Rotate one by
  replacing its hash and restarting.
- **A tamper-proof audit log.** What operators do is kept in `audit.json` in
  the state directory (the newest 1,000 actions) and shown on the panel's
  Audit trail page, but it is an ordinary file: whoever can write to the
  state directory can change it.

## The game side

- The filter refuses frames; it does not make the server correct. A message
  the rules allow reaches the server as it was sent.
- Per-address limits are evaded by anyone with many addresses, and punish
  players who share one. `[gate] allow` exists for the second case.
- Bans are by address. They are kept in `state/bans.json`, written atomically.
- The pack host serves only the files that were in the pack folder at start,
  by exact name. A request's name is compared against that list, never joined
  to a path. Downloads are limited in total and per address.
- A pack that changes on disk while the filter runs is no longer served (its
  hash would be wrong); restart the filter to name the new one.
- The filter never logs a payload. A login is recorded by account name.

## Keeping the server behind the filter

A filter that can be walked around protects nothing. Bind the game server to
loopback or a private address, or firewall its port to the filter's host.

## Reporting a vulnerability

Please report privately to the maintainers through the repository's security
advisories on GitHub rather than in a public issue.

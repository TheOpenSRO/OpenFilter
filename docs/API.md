# The REST API

Everything the panel does, it does through this API (BUILT). It is served on
`[admin] listen`, under `/api/v1`.

## Access

1. The caller's address must be inside `[admin] allow`, or the answer is `403`.
2. Every route but `/health` needs `Authorization: Bearer <token>`, or the
   answer is `401`. `openfilter token` makes a token; the configuration holds
   only its SHA-256.
3. A `read` token may use every `GET`. Only an `admin` token may change
   anything; a `read` token gets `403`.

After ten wrong tokens an address is answered `429` for a while, whatever it
sends.

Errors are JSON: `{"error": "what was wrong"}`. Every answer carries
`Cache-Control: no-store` and the security headers described in `SECURITY.md`.
No route sets CORS headers, so a page from another origin cannot read answers.

## Routes

| Method | Path | Role | What |
| --- | --- | --- | --- |
| GET | `/health` | none | `{"status":"ok","version":"..."}` |
| GET | `/whoami` | read | `{"name":"...","role":"admin"}` |
| GET | `/status` | read | version, counters, listeners, ban and pack counts |
| GET | `/sessions` | read | open connections |
| DELETE | `/sessions/{id}` | admin | end a connection |
| GET | `/bans` | read | bans in force |
| POST | `/bans` | admin | place a ban |
| DELETE | `/bans?target=...` | admin | lift a ban, by its exact target |
| GET | `/account-bans` | read | account bans in force |
| POST | `/account-bans` | admin | ban an account |
| DELETE | `/account-bans?account=...` | admin | lift an account's ban |
| GET | `/opcodes` | read | per-opcode counts since start |
| GET | `/events` | read | event history (`?after=<seq>&limit=<n>`, at most 1000) |
| GET | `/events/stream` | read | events as they happen (Server-Sent Events) |
| GET | `/packs` | read | the packs named to clients |
| GET | `/config` | read | the configuration in force, token hashes hidden |
| POST | `/reload` | admin | read the file again |

### `GET /status`

```json
{
  "version": "0.0.1",
  "now_unix": 1797297565,
  "stats": {
    "uptime_secs": 120, "connections": 3, "addresses": 2, "accounts": 2,
    "accepted": 40, "closed": 37,
    "rejected": {"banned": 0, "connect_rate": 1, "denied": 0, "full": 0, "too_many_from_address": 2},
    "violations": {"opcode_blocked": 4, "...": 0},
    "client_frames": 9000, "client_bytes": 120000,
    "server_frames": 15000, "server_bytes": 900000,
    "forwarded_frames": 8996, "refused_frames": 4,
    "answered": 12, "logins": 9, "login_failures": 3, "login_refusals": 1,
    "upstream_failures": 0
  },
  "listeners": [{"name": "game", "bind": "0.0.0.0:15779", "upstream": "127.0.0.1:15778", "mode": "opensro", "proxy_header": false}],
  "bans": 1,
  "account_bans": 0,
  "packs": 1,
  "answers": {"theme": true, "packs": true}
}
```

### `GET /sessions`

```json
{"sessions": [{
  "id": 17, "listener": "game", "ip": "198.51.100.4", "port": 51234,
  "opened_unix": 1797297000, "authenticated": true, "username": "Pain",
  "client_frames": 420, "client_bytes": 9000,
  "server_frames": 800, "server_bytes": 64000, "violations": 0
}]}
```

### `POST /bans`

```json
{"target": "203.0.113.0/24", "reason": "flood", "duration_secs": 3600}
```

`target` is an address or a CIDR range. `duration_secs` is optional; without it
the ban holds until lifted. A `/0` range is refused. Open connections the ban
covers are ended. Answers `201` with `{"ban": {...}}`.

### `POST /account-bans`

```json
{"account": "Pain", "reason": "botting", "duration_secs": 86400}
```

`account` is the account's name, 1 to 64 characters, matched without regard to
case. `duration_secs` is optional; without it the ban holds until lifted.
Connections logged in as the account are ended, and its next login is refused
before it reaches the server: the player is shown the reason and when the ban
ends. Answers `201` with `{"ban": {"account": "Pain", "reason": "botting",
"by": "owner", "created_unix": ..., "expires_unix": ...}}`.

The filter knows an account only by the name in its login; it does not check
that the account exists. This ban is the filter's own, kept in
`account-bans.json` in the state folder: it is not written to the server's
account store, and it does not hold for a client that reaches the server
without passing the filter.

### `GET /events`

```json
{"events": [
  {"seq": 41, "unix": 1797297565, "type": "violation", "session": 17, "ip": "198.51.100.4",
   "username": "Pain", "opcode": 28705, "reason": "opcode_rate", "inspector": null, "action": "drop"},
  {"seq": 42, "unix": 1797297570, "type": "banned",
   "ban": {"target": "198.51.100.4", "reason": "strikes", "by": "auto", "created_unix": 1797297570, "expires_unix": 1797298170}}
]}
```

Types: `session_opened`, `session_closed`, `rejected`, `violation`, `login`,
`login_failed` (the server refused a wrong name or password), `login_refused`
(the filter refused the login: `reason` is `account_banned`,
`account_address`, `account_sessions` or `address_accounts`), `banned`,
`unbanned`, `ban_expired`, `account_banned`, `account_unbanned`,
`account_ban_expired`, `kicked`, `reloaded`. `seq` rises by one
per event; pass the last one seen as `after` to continue. The history keeps the
most recent 2,000. An event never carries a payload, a password or a token.

### `GET /events/stream`

Server-Sent Events. Each message's `id` is the event's `seq` and its `data` is
the event as above. A reader that falls behind receives `event: lagged` with
the number of events it missed, and can fetch them from `/events`.

```sh
curl -N -H "Authorization: Bearer $TOKEN" http://127.0.0.1:15790/api/v1/events/stream
```

Browsers' `EventSource` cannot send the header; use `fetch` with a stream
reader, or poll `/events?after=`.

### `POST /reload`

```json
{"reloaded": true, "warnings": [], "restart_needed_for": ["listener"]}
```

`422` with the reason if the file is not valid; then nothing has changed.

## Stability

The API is version 1 of an early program (DECIDED): fields may be added;
a field will not change meaning or be removed without `/api/v2`.

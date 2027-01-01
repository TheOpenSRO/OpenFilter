# The REST API

Everything the panel does, it does through this API (BUILT). It is served on
`[admin] listen`, under `/api/v1`.

## Access

1. The caller's address must be inside `[admin] allow`, or the answer is `403`.
2. Every route but `/health` needs `Authorization: Bearer <token>`, or the
   answer is `401`. `openfilter token` makes a token; the configuration holds
   only its SHA-256.
3. A `read` token may use every `GET`. Only an `admin` token may change
   anything; a `read` token gets `403`. A `site` token reads `/site/*` and
   `/whoami` only (below).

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
| GET | `/sessions` | read | open connections; in pages, see "Pages of a long list" |
| DELETE | `/sessions/{id}` | admin | end a connection |
| GET | `/bans` | read | bans in force |
| POST | `/bans` | admin | place a ban |
| DELETE | `/bans?target=...` | admin | lift a ban, by its exact target |
| GET | `/account-bans` | read | account bans in force |
| POST | `/account-bans` | admin | ban an account |
| DELETE | `/account-bans?account=...` | admin | lift an account's ban |
| GET | `/accounts` | read | accounts logged in, with their connections |
| GET | `/records?q=...&limit=<n>` | read | every account the filter remembers, online or not (see below) |
| DELETE | `/accounts/{name}/sessions` | admin | end every connection of an account |
| DELETE | `/characters/{name}/sessions` | admin | end the connection a character is in the world on |
| GET | `/chat` | read | the chat log (`?after=<seq>&limit=<n>`, at most 1000) |
| GET | `/mutes` | read | mutes in force |
| POST | `/mutes` | admin | mute an account or a character |
| DELETE | `/mutes?kind=...&name=...` | admin | lift a mute |
| POST | `/inspect/assets` | read | look up item and skill metadata by ID |
| GET | `/inspect/icon/{kind}/{id}` | read | item, skill or slot icon as PNG |
| GET | `/inspect/model/{name}` | read | visible character mesh, textures and optional effects |
| GET | `/map` | read | field region IDs and dungeon layers |
| GET | `/map/players` | read | map roster with layer assignments |
| GET | `/map/tiles/{span}/{id}` | read | map tile as PNG |
| any | `/server/<path>` | read / admin | passed on to the game server's control API (see below) |
| GET | `/maintenance` | read | whether maintenance is on |
| PUT | `/maintenance` | admin | turn maintenance on or off |
| GET | `/schedule` | read | planned operations (see below) |
| POST | `/schedule` | admin | plan one |
| DELETE | `/schedule/{id}` | admin | remove a plan; one that is running is ended first |
| GET | `/rankings` | read | a ranking board, or one character's standing (see below) |
| DELETE | `/rankings` | admin | start the rankings over |
| POST | `/handout` | admin | give silk or an item to everyone in the world (see below) |
| GET | `/uniques` | read | every unique monster seen: standing or not, where, who last killed it |
| GET | `/automations` | read | the automations (see below) |
| POST | `/automations` | admin | add one |
| PUT | `/automations/{id}` | admin | replace one (to pause it, send it with `"enabled": false`) |
| DELETE | `/automations/{id}` | admin | remove one |
| POST | `/schedule/{id}/stop` | admin | end a running plan now; one that repeats still comes round again || GET | `/metrics` | read | the counters in Prometheus' text format |
| GET | `/history?minutes=<n>` | read | the last minutes, one sample each (at most a day); `?hours=<n>` for a sample an hour (at most thirty days) |
| GET | `/top?limit=<n>` | read | the addresses there has been the most trouble with in the last day |
| POST | `/alerts/test` | admin | posts one line to every `[[alert]]`: `{"alerts": [{"name": "staff", "ok": true, "error": null}]}`; `404` when none is set up. An error names the kind of failure, never the webhook's address |
| GET | `/audit` | read | what operators did, oldest first: `{"audit": [{"unix": 1797297000, "by": "owner", "event": {"type": "banned", ...}}]}`. The newest 1,000 (`?limit=`, default 200): bans, mutes and kicks placed or lifted by hand, maintenance, reloads, requests to the game server. Kept apart from `/events` and, in `audit.json` in the state folder, across a restart |
| GET | `/opcodes` | read | per-opcode counts since start |
| GET | `/opcodes/names` | read | TrueSRO's name for each opcode its server code names: `{"names": [{"opcode": 24834, "hex": "0x6102", "name": "gateway login"}]}`. For showing to people; no rule goes by a name |
| GET | `/events` | read | event history (`?after=<seq>&limit=<n>`, at most 1000) |
| GET | `/events/stream` | read | events as they happen (Server-Sent Events) |
| GET | `/packs` | read | the packs named to clients |
| GET | `/releases` | read | the launcher's releases: what players have, what is prepared, the key's public half; `releases` is null without `[releases]` |
| POST | `/releases/settings` | admin | `name`, `next_patch` |
| POST | `/releases/uploads` | admin | begin a file: `group` (`all` or a system), `path`, `size`; gives `id` and `part`, the most bytes of a part |
| PUT | `/releases/uploads/{id}?offset=N` | admin | the next part, as it is; gives `have` |
| POST | `/releases/uploads/{id}` | admin | the file is complete; 202 |
| GET | `/releases/uploads/{id}` | admin | `done`, or the error; told once |
| DELETE | `/releases/uploads/{id}` | admin | give it up |
| POST | `/releases/incoming` | admin | take in what lies in `releases/incoming`; 202, then `task` in `GET /releases` |
| POST | `/releases/remove` | admin | `group`, `path`: a file, or a folder with all in it |
| POST | `/releases/start` | admin | `group`, `path`: the program the launcher starts |
| POST | `/releases/kind` | admin | `group`, `path`, `kind`: `managed`, `once` or `launcher` |
| POST | `/releases/undo` | admin | back to what players have |
| POST | `/releases/publish` | admin | `version` (omit to count up), `passphrase` unless it is kept |
| PUT, DELETE | `/releases/key` | admin | `private`, `passphrase`, `remember`; never given back |
| GET | `/releases/design` | read | `look`: the launcher's `design` (OpenLauncher's `docs/DESIGN.md`), `addresses`, `icon` (its hash, null for OpenLauncher's own), `programs`, `built`; `start_window`: `size`, `seconds`, `pictures` |
| PUT | `/releases/design` | admin | the whole design; refused when a launcher could not draw it |
| POST | `/releases/design/look` | admin | begin again: `from` is `own` or `client` (the `Media.pk2` in the release), and `home`, `guide`, `movie` for its links |
| POST | `/releases/design/files` | admin | a picture or font, as it is; gives `hash`, `size` and, for a picture, `size_px` |
| GET | `/releases/design/files/{hash}` | read | the same file |
| PUT | `/releases/start-window` | admin | the game's start window: `size`, `seconds`, `pictures` |
| POST | `/releases/programs` | admin | fetches OpenLauncher's newest programs from `programs_url` and checks their signed list; gives `version` |
| PUT | `/releases/programs/{system}` | admin | a system's program of your own, as it is |
| PUT | `/releases/launcher` | admin | `addresses`, `authorities`, `certificate`, `key` (never given back); what is left out stays |
| GET | `/releases/launcher/icon` | read | the icon launchers get (PNG) |
| PUT | `/releases/launcher/icon` | admin | a picture, as it is; an empty body brings OpenLauncher's own icon back |
| POST | `/releases/launcher/build` | admin | builds the launcher for every system with a program and puts it into the next release; gives `built` |
| GET | `/releases/launcher/{system}` | admin | the launcher built last |
| GET | `/releases/notices` | read | the launcher's notices |
| PUT | `/releases/notices` | admin | `notices` (`title`, `date`, `text`), `passphrase` unless it is kept |
| GET | `/config` | read | the configuration in force, token hashes hidden |
| POST | `/reload` | admin | read the file again |

### Pages of a long list

`/sessions`, `/accounts`, `/bans`, `/account-bans`, `/mutes` and `/records`
take the same query, every part of it optional:

| Parameter | What |
| --- | --- |
| `q` | only rows that hold this text, without regard to case |
| `sort` | the column to sort by, see below; digits in a name count as numbers |
| `desc` | `true` turns the order round |
| `limit` | how many rows, at most 1,000 |
| `offset` | how many rows to pass over first |

The answer then also has `matched`, how many rows match, and `total`, how many
there are. With none of these parameters a route answers with its whole list
and without the two (`/records` always has them, and 50 rows unless told).
A parameter or a column it does not know is a `400`.

| Route | Columns | `q` looks at |
| --- | --- | --- |
| `/sessions` | `id`, `account`, `character`, `level`, `where`, `state`, `address`, `device`, `connected`, `traffic`, `violations` | names, address, device tag, listener, zone, `#17`, `bot` |
| `/accounts` | `account`, `connections`, `from` | name, addresses |
| `/bans` | `target`, `reason`, `by`, `placed`, `ends` | target, reason, by |
| `/account-bans` | `account`, `reason`, `by`, `placed`, `ends` | account, reason, by |
| `/mutes` | `name`, `kind`, `reason`, `by`, `placed`, `ends` | name, reason, by |
| `/records` | `account`, `characters`, `found`, `logins`, `last`, `first` | see `GET /records` |

`connected`, `placed`, `last` and `first` run from the newest to the oldest.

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
  "listeners": [{"name": "game", "bind": "0.0.0.0:15779", "upstream": "127.0.0.1:15778", "mode": "truesro", "proxy_header": false, "shared_links": 0}],
  "bans": 1,
  "account_bans": 0,
  "maintenance": null,
  "packs": 1,
  "answers": {"theme": true, "packs": true}
}
```

### `GET /sessions`

```json
{"sessions": [{
  "id": 17, "listener": "game", "ip": "198.51.100.4", "port": 51234,
  "opened_unix": 1797297000, "authenticated": true, "username": "alice", "character": "Aster", "device": "a0b1c2d3e4f5", "bot": null,
  "client_frames": 420, "client_bytes": 9000,
  "server_frames": 800, "server_bytes": 64000, "violations": 0
}]}
```

`device` is the first 12 hex characters of the device id the client sent
before logging in, or `null` for a client that sent none. Connections with
the same one are the same installed client. The whole id is never returned.

Asked for a page, each connection also has `same_device`, how many connections
share its device id, and `game`, what the game server says of its character:
`{"level", "zone", "region", "x", "z", "job_suit", "pk_state", "berserk"}`, or
`null`. That is at most five seconds old. The answer's own `game` is `false`
when there is no `[control]` or the game server did not answer; `states` says
whether anyone online has a job suit, a PK state or a berserk.

A `login` event carries the same `device`.

`bot` is `external`, `beside-client` or `builtin` for a connection whose
client told the server it runs a bot and was accepted, else `null`. The filter
reads it from the bot hello and the server's answer as they pass (TrueSRO's
`docs/protocol/bot_hello.md`); it does not decide anything and does not detect
a bot that hides.

### `POST /bans`

```json
{"target": "203.0.113.0/24", "reason": "flood", "duration_secs": 3600}
```

`target` is an address or a CIDR range. `duration_secs` is optional; without it
the ban holds until lifted. A `/0` range is refused. Open connections the ban
covers are ended. Answers `201` with `{"ban": {...}}`.

### `POST /account-bans`

```json
{"account": "alice", "reason": "botting", "duration_secs": 86400}
```

`account` is the account's name, 1 to 64 characters, matched without regard to
case. `duration_secs` is optional; without it the ban holds until lifted.
Connections logged in as the account are ended, and its next login is refused
before it reaches the server: the player is shown the reason and when the ban
ends. Answers `201` with `{"ban": {"account": "alice", "reason": "botting",
"by": "owner", "created_unix": ..., "expires_unix": ...}}`.

The filter knows an account only by the name in its login; it does not check
that the account exists. This ban is the filter's own, kept in
`account-bans.json` in the state folder: it is not written to the server's
account store, and it does not hold for a client that reaches the server
without passing the filter.

### `GET /accounts`

```json
{"accounts": [{"account": "alice", "sessions": [17, 21], "addresses": ["198.51.100.4"]}]}
```

One entry per account, names matched without regard to case, in name order.
`DELETE /accounts/alice/sessions` ends those connections and answers
`{"kicked": 2}`, or `404` when the account is not logged in.

### `GET /accounts/{name}`

Everything the filter holds about one account, the name matched without
regard to case:

``json
{"account": "alice", "online": true, "record": {...}, "alts": [...], "sessions": [],
 "characters": ["Aster"], "addresses": ["198.51.100.4"], "devices": ["a0b1c2d3e4f5"],
 "ban": null, "mutes": [], "events": [], "chat": []}
``

`sessions` are its open connections as `GET /sessions` lists them; `ban`
its account ban, if any; `mutes` the mutes on it and on the characters seen
on it; `events` the last 300 events that name it or a connection of its, as
`GET /events` writes them; `chat` its last 300 lines of the chat log.
`characters`, `addresses` and `devices` are the ones those connections,
events and the record show. `record` is what the players' records remember
(below), or `null`; `alts` the other accounts that logged in from an address
or a PC it did, those sharing a PC first: `[{"account": "Mule_A",
"last_unix": ..., "devices": ["a0b1c2d3e4f5"], "addresses": []}]`, at most
100. The events and chat come from what the filter keeps in memory, so they
reach back only as far as it does. An account nothing is known about is
answered with empty lists, not `404`.

### `GET /records`

BUILT. The players' records: for each account, the addresses and PCs it
logged in from and the characters it took into the world, each with when it
was first and last seen and how often. They are kept across restarts in
`players.json` in the state folder, written every five minutes when they have
changed and as the filter stops.

```json
{"remember_days": 180, "total": 1843, "records": [
  {"account": "alice", "first_unix": 1797200000, "last_unix": 1797297565, "logins": 480,
   "characters": ["Aster", "Birch"], "matched": "address", "value": "198.51.100.4"}]}
```

`q` finds accounts whose name or a character's holds it (without regard to
case), or that logged in from an address or a PC tag that starts with it
(`198.51.100.` finds the range's addresses). Without `q`, every account. The
most recently seen first, unless `sort` says otherwise. `matched` is how many
were found, `total` how many accounts are remembered; `remember_days` is `null` when
`[state] remember_players = false`.

What is remembered is forgotten `[state] remember_days` (default 180,
DECIDED) after it was last seen. At most 50,000 accounts (DECIDED, not
measured), 32 addresses, 16 PCs and 32 characters each: past that, what was
seen longest ago makes room. A PC is its 12-character tag, never the whole
identifier. Records begin when the filter is first run with them; nothing
before is filled in. Two accounts that used one address may not have used it
at the same time (OPEN: whether to compare times as well).

### `GET /chat`

```json
{"lines": [{"seq": 12, "unix": 1797297565, "session": 17, "ip": "198.51.100.4",
  "account": "alice", "character": "Aster", "channel": "all", "target": "",
  "text": "hello world", "refused": null}],
 "logging": {"public": true, "private": false}}
```

The chat players sent, oldest first; pass the last `seq` as `after` to
continue. Nothing is kept unless `[chat] log = true`, and private channels
(`whisper`, `party`, `guild`, `union`, `academy`) only with `log_private = true`
as well; `logging` says which is on. `channel` is one of those or `all`,
`global`, `stall`, `notice`, `other`. `refused` is why the chat rules dropped
the line (`chat_muted`, `chat_word`, `chat_length`, `chat_link`, `chat_repeat`), or `null` when it went on
to the server: the server may still have refused it for its own reasons. The
text is cut at 512 characters. The last 5,000 lines are kept in memory; with
`[log] chat_file` they are also appended to a file, as the events are.

### `POST /mutes`

```json
{"kind": "character", "name": "Aster", "reason": "spam", "duration_secs": 3600}
```

`kind` is `character` or `account` (every character of the account).
`duration_secs` is optional; without it the mute holds until lifted. Chat from
a muted account or character is dropped by the filter: it stays connected and
is told nothing. Answers `201` with `{"mute": {...}}`. Mutes are kept in
`mutes.json` in the state folder. `DELETE /mutes?kind=character&name=Aster`
lifts one.

The filter learns a character's name when it enters the world; a character
mute does not apply before that.

### Character inspection

**BUILT** — These endpoints require a read or admin token. Site tokens cannot
access them. `GET /status` reports `map.inspection` once the catalog is ready.
Invalidate the view on a change to `map.generation`.

- `POST /inspect/assets` accepts `{"items":[42],"skills":[]}` with up to
  256 unsigned IDs in total. Results have two dictionaries keyed by decimal ID.
  Unknown rows are absent. The `icon` flag reports an indexed file.
- `GET /inspect/icon/{kind}/{id}` accepts `item`, `skill` or `slot`.
  Equipment uses slots 0–12 and avatar backgrounds use 13–17.
- `GET /inspect/model/{name}` reads the character and items from the control
  API and returns `parts` and `textures`. Parts contain positions, normals,
  UV coordinates, triangle indices, a texture index and material settings.
  Textures are base64 PNGs. When the equipped gear and local archives supply
  effects, the response also includes `particles` and `particle_meshes`.
  Each clip has attachment transforms, frame timing, a `seal` flag and
  animation tracks. The bundled renderer plays these clips without access
  to the archives. Unavailable previews and icons return 404.

**DECIDED** — The browser component takes data and callbacks so another
front end can reuse it. Load `ui/inspector.css`, `ui/model.js`,
`ui/inspector-stats.js` and `ui/inspector.js` from `crates/openfilter`.
Call `TrueSROInspector.mount(host, {character, items, storage, guild}, source)`.
Supply `source.assets(batch, signal)` and `source.model(name, signal)` returning
JSON promises, and `source.icon(kind, id, signal)` returning a Blob promise.
Set `source.backdrops` to request slot art. Call `view.update(snapshot)` on the
returned view for counts or buffs and `view.dispose()` before changing the
appearance, target or archive generation.

**PROPOSED** — A player-facing site needs its own server-side access checks
and a projection limited to public appearance and worn items. Never give a
player an operator token or forward the operator snapshot. Omit private
bags, currency, pets, account details and storage at the server boundary.

### World map

**BUILT** — `GET /status` includes `map.generation` (an opaque string changed on reload)
and `map.regions` (null while scanning, zero if unavailable, otherwise the total field and dungeon tile count).
Discard cached tiles on a generation change. `GET /map` returns `{"regions":[10770]}`
for a single field tile named `18x42.ddj`. The additional
`layers` array lists dungeon floors. Each entry includes a numeric `id`, `folder`,
`floor`, optional display `label`, matching region IDs in `regions`, tile IDs in
`tiles` and a `needs_geometry` flag. An empty index returns two empty lists.
For a dungeon request use `id * 65536 + tile` as the tile key, with the column
in the low byte of `tile` and row in the high byte. IDs are generation-local.
The field retains layer zero and the original tile keys.

`GET /map/tiles/1/10770` returns the PNG for that region. Span 8 requests a
256-pixel overview of eight by eight regions by the southwest corner ID. Both
bytes must be multiples of eight. North is up. Missing artwork returns 404 for
a single tile and transparent space inside an overview. No archive path is accepted.
Only read and admin tokens may use either endpoint.

**DECIDED** — To bound operator requests the decoder accepts at most 4 MiB per
source tile and 1024 pixels per side. Four renders can run concurrently and the
filter keeps up to 128 rendered tiles in memory. These are starting limits.

`GET /map/players` projects the control roster onto the current map. Each player has
`name`, `level`, `zone`, `bot`, `local` and `layer`. Layer zero means the field, a
positive ID identifies a floor, and null means the position could not be resolved.
Account, device and network identifiers are omitted. Field mobs optionally use `GET /server/monsters` when
`GET /server/capabilities` includes `routes["monsters.read"] = true`. See
`TRUESRO_INTEGRATION.md` for the optional server contract.

### `/server/<path>`: the game server's control API

With `[control]` set, a request for `/api/v1/server/<path>` is passed on to
TrueSRO's control API as `/v1/<path>`, under the filter's own token for it,
and the server's answer comes back as it is. The routes, bodies and answers
are TrueSRO's (`docs/CONTROL_API.md` there): `status`, `settings`, `players`,
`notice`, `notices/schedule`, `kick`, `mute`, `unmute`, `ban`, `unban`,
`bans`, and round 921's grants: `message` (a line to one player), `silk`
(give or take an account's silk, online or not) and `items` (an item into a
character's bag). Round 923's reads are passed on too: `capabilities` (which
optional groups the server offers now), `characters` and
`characters/{name}`, `characters/{name}/items`, `accounts/{name}/storage`,
`guilds`, `guilds/{guild}`, `guilds/{guild}/storage`, `unions` and
`unions/{id}`; round 936's `regions` and `regions/{id}` (an id of up to five
digits, or negative for a dungeon). A name in the path is sent
percent-encoded, 1 to 64 bytes. A list takes `q`, `limit` and `offset` (and
the regions' `town` and `occupied`), and no other query: anything else is
refused here with `400` and not sent. Round 924's writes (TrueSRO v0.1.694,
its "Writes") are passed on with an admin token: `PATCH characters/{name}`
(`character`), `POST accounts/{name}/storage/items` and
`guilds/{guild}/storage/items` (`storage`), `PATCH guilds/{guild}`
(`guild`), the takes `DELETE characters/{name}/items/{bag}/{slot}` (`bag`
one of `inventory`, `bag`, `equipment`, `job_slot`, `avatar`),
`accounts/{name}/storage/items/{slot}` and `guilds/{guild}/storage/items/{slot}`
(`take`), `DELETE guilds/{guild}/members/{character}` (`guild_kick`),
`POST guilds/{guild}/master` (`guild_master`), `DELETE guilds/{guild}`
(`guild_disband`), `DELETE unions/{id}/guilds/{guild}` (`union_expel`),
`POST unions/{id}/leader` (`union_leader`) and `DELETE unions/{id}`
(`union_break`); the word in brackets is the `server_control` event's
`what`. A `DELETE` takes only `request_id` and `count` as its query. Whether
the server answers each is its own setting (`control_disabled_routes`,
`control_enabled_routes`; the destructive groups are off until turned on),
shown by `GET capabilities`. Nothing else is passed on. A grant
takes a `request_id`: sent again, it is given once. The panel makes one per
dialog.

```sh
curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:15790/api/v1/server/settings
curl -H "Authorization: Bearer $TOKEN" -X PATCH -d '{"exp_rate": 3}' \
     http://127.0.0.1:15790/api/v1/server/settings
curl -H "Authorization: Bearer $TOKEN" -X POST -d '{"device": "a0b1c2d3e4f5", "minutes": 1440, "reason": "botting"}' \
     http://127.0.0.1:15790/api/v1/server/ban
```

Check `GET server/settings` for available fields before sending a patch.
On servers that offer them (TrueSRO's `docs/CONTROL_API.md`), these settings
can be changed independently. Send `null` for a field to reset it.

- `durability_enabled` is a boolean, default `true`. Set it to `false` to prevent combat wear and new durability flaws from failed reinforcement. See TrueSRO `docs/CONTROL_API.md`.
- `weather_enabled` takes a boolean. The default is `true`.
- `seasonal_decorations` replaces the whole array. Each entry names one
  `set` (`christmas`, `halloween`, `summer`, `obt`, `newyear`) and a `mode` (`on`, `off`,
  `scheduled`). A schedule requires RFC 3339 `start` (inclusive) and `end`
  (exclusive) times. Omitted sets are off. The default is `[]`.
- `stack_sizes` replaces the category overrides on TrueSRO servers that
  offer it. Each value is a whole number from 1 through 32767. For example,
  `{"stack_sizes":{"hp_potions":5000,"arrows":2500}}` sets two categories.
  Omit a key to use the server baseline for that category. Send
  `{"stack_sizes":null}` to reset all categories. See TrueSRO
  `docs/CONTROL_API.md` and `server/internal/settings/stacks.go` for the
  supported keys and the item classification.
- `new_player_gifts` (`true` or `false`), `new_account_silk`, `new_character_gold` and
  `new_character_items` are what new players start with, on TrueSRO servers that
  offer them (v0.1.890). The items are a list of `CODE_NAME:count`, for example
  `{"new_player_gifts":true,"new_account_silk":500,"new_character_items":["ITEM_NAME:20"]}`.
  The server refuses an item it does not have. The amounts stay while the switch is off. See
  TrueSRO `docs/CONTROL_API.md` and `server/internal/settings/gifts.go`.
- `minimap_buttons` replaces all five positions. Use distinct integers
  from 1 through 12. The default layout is
  `{"macro":1,"chest":2,"server_menu":3,"quests":4,"letters":5}`.

- A `GET` takes any token; anything else takes an admin token, and is
  recorded as a `server_control` event (`by`, `what`, `detail`: the request as
  sent, and `refused`: the server's reason, or `null`).
- An error has this API's shape, `{"error": "..."}`, with the server's message:
  `400` a bad request, `404`, `409` refused by the game's rules (final: show
  it as it is), `413`.
- `502`: the server did not answer, or did not accept the filter's token.
  `503`: `[control]` is not set, or the token file cannot be read. The
  server's own `401` is never passed on: it is about the filter's token, not
  yours.
- `/status` says whether it is set: `"control": true`. It also says how silk
  per hour stands: `"silk_per_hour": {"on", "rule", "earning"}`, where `on`
  needs both an amount and `[control]`, and `earning` is how many accounts
  are counting toward a payment.

### `PUT /maintenance`

```json
{"on": true, "note": "patch day", "kick": true}
```

While maintenance is on, a login is refused before it reaches the server and
the client is given the answer TrueSRO's server gives when it is under
inspection. The accounts in `[accounts] maintenance_accounts` and anyone at an
address in `[gate] allow` still log in; an account ban still applies to them.
`note` is optional and is for the other operators: players are not shown it.
`kick` is optional and goes only with `"on": true`: it also ends the
connections logged in as anyone who is not staff (their sessions close with
the reason `maintenance`). Connections that have not logged in are left alone.

Answers `{"maintenance": {"by": "owner", "since_unix": ..., "note": "patch
day"}, "kicked": 4}`; `maintenance` is `null` when it is off, here, in
`GET /maintenance` and in `/status`. The switch is kept in `maintenance.json`
in the state folder, so a restart of the filter does not open the doors.

### `/schedule`: planned operations

BUILT. A plan does one thing at a time it is given, and undoes it when its
time is up:

```json
{"name": "Double experience", "start_unix": 1797300000, "duration_secs": 172800,
 "every_days": 7, "action": {"kind": "settings", "set": {"exp_rate": 2, "sp_rate": 2}},
 "warn_minutes": [30], "warn_text": "Double experience starts in {minutes} minutes!",
 "start_text": "Double experience has begun!", "end_text": "Double experience is over."}
```

- `action.kind` is `settings` (the game server's rules, by its names, as
  `PATCH /server/settings` takes them: at most 20), `maintenance` (with
  `kick`, as `PUT /maintenance`), `notice` (sends `start_text`; no
  `duration_secs`) or `handout` (`{"kind": "handout", "handout": {...}}`: the
  body of `POST /handout` without `request_id` and `dry_run`; no
  `duration_secs`). Each run of a hand-out is given under an id made from the
  plan's number and the run's time, so a run reaches each player once and the
  next run is a new hand-out. Its `reason` is the plan's name unless it names
  one. The `scheduled` event of the start says what was given, e.g.
  `"25 silk given to 40, 2 could not get it"`, and a `handout` event by
  `schedule: <name>` follows as for one from the panel.
- `chat_game` (`{"kind": "chat_game", "game": 3}`) starts a chat game from
  `/chatgames` by its number; no `duration_secs`, it ends by itself. A game
  that is not there is refused with `422`; one removed later fails when its
  time comes, as does one that finds another game being played.
- `settings`, `notice`, `handout` and `chat_game` plans, and any plan with a
  text, go through the game server's control API: without `[control]` they
  are refused with `422`.
- At the start a `settings` plan reads the rules it is about to change and
  keeps what they were; at the end it puts them back. A rule that had no
  override gets its override taken away again. Maintenance started by a plan
  ends with it, unless maintenance was already on when it started.
- `every_days` (1 to 365) repeats it; a plan must end before it comes round
  again. Without `duration_secs` a `settings` or `maintenance` plan starts and
  is never undone.
- `warn_minutes` (at most 6, each 1 to 1440) sends `warn_text` that many
  minutes before the start, `{minutes}` replaced by the number. Only the
  latest warning due is sent: a filter that was down does not send three at
  once.
- A start more than an hour late is not made up: the run is recorded as
  `missed` and the plan moves to its next time (DECIDED: a weekend event that
  starts on Monday is worse than none). A start in the past is refused unless
  the plan repeats.
- Two plans that change the same rule do not run at once: the second is
  recorded as `conflict` and skipped.
- When the game server does not answer at the end, the filter tries again
  every minute until the rules are back or the plan is removed.

`GET /schedule` answers `{"now_unix": ..., "control": true, "schedule":
[{"id": 1, "plan": {...}, "by": "owner", "created_unix": ..., "next_unix":
..., "last_unix": ..., "warned": [30], "running": {"started_unix": ...,
"ends_unix": ..., "undo": {"exp_rate": null}}}]}`. `next_unix` is `null` once
a plan that does not repeat is done; it is dropped thirty days later. `POST`
answers `201` with `{"entry": ...}`, `DELETE` with `{"removed": ...}`, a stop
of a plan that is not running `409`. Plans are kept in `schedule.json` in the
state folder. What they do is recorded as `scheduled` events, and their calls
to the game server as `server_control` with `by` `schedule: <name>`, both in
the audit trail.

### `/rankings`: who leads, by the game's own facts

Counted from the game server's events (`game`): `unique_killed` with a
killer, to the killer; `pvp_kill`, a kill to the killer and a death to the
victim; `plus_reached`, the highest plus to the character; `stall_sold`, the
price and the count to the seller. Kept in `rankings.json` in the state
directory (written once a minute when changed, and at a stop), for at most
100,000 characters (a starting point, not measured; one more is counted in
`dropped`). What happened before the filter saw the feed is not known.

`GET /rankings?board=<board>&limit=<1-500, default 100>`: `board` is
`uniques` (the default), `kills`, `job_kills`, `guild_war_kills`, `deaths`,
`plus` or `sales`. Characters with nothing on the board are left out; a tie
goes to who got there first.

```json
{"board": "uniques", "boards": ["uniques", "kills", "..."], "since_unix": 1797300000,
 "characters": 214, "dropped": 0,
 "rows": [{"place": 1, "character": "Aria", "account": "alice", "uniques": 41,
           "kills": 12, "job_kills": 2, "guild_war_kills": 6, "free_pvp_kills": 3,
           "murders": 1, "deaths": 4, "plus": 11, "plus_item": "ITEM_...",
           "sales": 0, "sold": 0, "last_unix": 1797378000}]}
```

`GET /rankings?character=<name>`: that character's tally and its place on
each board it is on, `{"since_unix", "tally", "places": {"uniques": 3}}`;
`404` when nothing is counted for it. `DELETE /rankings` (admin) starts every
count over and records `rankings_reset`.

`GET /uniques` follows each unique monster by its code name from
`unique_spawned` and `unique_killed`: `{"uniques": [{"code", "name", "alive"
(the world ids standing, as far as the feed has told), "zone", "region",
"local" (the region-local point the server sent, TrueSRO round 927, or null),
"spawned_unix", "killed_unix", "killer", "killer_account", "party_kill",
"by_gm" (a GM spawned it last: one spawned in a town is removed at once with no death in the feed, so it may be shown standing when it is not),
"spawns", "kills"}]}`, those standing first. It is kept in the same file, for
at most 2,000 monsters, and is not cleared when the rankings start over. A
unique that leaves the world without dying (the server stopping) stays
standing until it appears or dies again.

Since v0.1.2, both unique endpoints also return a top-level `history`
array. The latest 100 deaths appear newest first. Each record contains
`monster` (display name or code), `zone`, `killer` (character or empty),
`party_kill` and `killed_unix` (when the filter received the event).
History starts empty on upgrade, persists with rankings and survives a
ranking reset. It contains no account names, addresses or device tags.

### `/handout`: reward everyone online

Gives silk to each account in the world, or an item into each character's
bag, through the game server's grants (TrueSRO round 921). Admin only.

```json
{"silk": {"amount": 100, "balance": "gift"}, "min_level": 30, "one_per": "device",
 "bots": false, "reason": "weekend event", "request_id": "panel-x1", "dry_run": true}
```

`silk` (`amount` 1 to 1,000,000; `balance` `silk`, `gift` or `point`) or
`item` (`item` by id or code name, `count`, `plus`): one of the two.
`one_per` is `device` (the default: one account per PC, or per address
without one), `address` or `account`; where several share one, the highest
level gets it, then the first account by name. `request_id` (as the game
server takes them) makes each player's grant id, so the same hand-out sent
again gives nobody anything twice. With `dry_run` the answer is who would get
it, `{"would", "online", "accounts"}` (at most 100 named), and nothing is
given. Otherwise `{"what", "given", "already", "failures", "failed",
"accounts"}`, and a `handout` event (`by`, `what`, `given`, `already`,
`accounts`, `failed`). At most 5,000 players a hand-out (a starting point,
not measured). `503` when the game server cannot be asked.

### `/chatgames`: trivia, guess the number, a lottery

BUILT. Games played in the game's public chat. The filter asks by notice
(`POST /v1/notice`), hears the answers in what players say to everyone near
or to all (whether or not the chat log keeps it; never whispers, party,
guild or union lines, never a line the chat rules dropped), and gives the
prize through the control API: silk to the winner's account, an item into
the winning character's bag, each under `request_id` `of-game-<play>-<n>`,
so a prize is given once however often it is asked.

```json
{"name": "Evening trivia", "seconds": 45,
 "prize": {"silk": {"amount": 20, "balance": "gift"}},
 "game": {"kind": "trivia", "rounds": 5, "questions": [
   {"q": "The capital of the east?", "a": ["Jangan", "Chang'an"]}]}}
```

- `game.kind`: `trivia` (`questions`, 1 to 500, each with 1 to 8 answers;
  `rounds` of them asked, drawn at random, none twice), `number` (`min`,
  `max` up to 1,000,000, `rounds`: a number drawn each round) or `lottery`
  (`word` to type to enter, `winners` 1 to 50, drawn at random when entries
  close; each account and each PC, or address without one, enters once).
- `seconds` (10 to 3600, default 60): a round, or how long a lottery takes
  entries. Between rounds there is a pause of 5 seconds.
- `prize`: `silk` (`amount`, `balance`) or `item` (`item`, `count`, `plus`),
  as `/handout` takes them, or `{}` for none.
- An answer is compared plainly: case, spaces and punctuation do not count,
  so `chang an` answers `Chang'an`. The first right answer of a round wins it;
  one character may win several rounds.

`GET /chatgames` answers `{"games": [{"id", "game", "by", "created_unix"}],
"playing": {...} | null, "control": bool}`. `playing` is the game being
played, or the last one (`over: true`): `name`, `kind`, `round`, `rounds`,
`ends_unix`, `pause`, `asked`, `answer` (for operators: players are not told
before the round ends), `entrants`, `winners`. Admins: `POST /chatgames`
(`201`), `PUT /chatgames/{id}`, `DELETE /chatgames/{id}`,
`POST /chatgames/{id}/start` (`409` while another is played or without
`[control]`), `POST /chatgames/stop` (`409` when none is). At most 50 games.
A game being played is not kept across a restart.

Events: `chat_game` (`id`, `name`, `kind`, `step`: `started`, `won`,
`unanswered`, `drawn`, `ended`, `stopped` or `failed`, with the winner's
`character` and `account` and a `detail`) and `chat_game_changed` (`by`,
`change`, `id`, `name`; in the audit trail). The game log keeps `chat_game`.
`staff` (default `false`): whether staff may win: the accounts in
`[accounts] maintenance_accounts` (not the gate's allow list, which may hold
an address players share). Turn it on to try a game out.

### `/site/*`: for a server's website

BUILT. What a server's website shows (who is online, the rankings, the
uniques, what is planned), without an account, an address, a PC or an
answer in it. A token with `role = "site"` reads these and `/whoami`, and
nothing else (`403`); admins and readers may read them too. The website's
backend holds the token and calls the filter, so the API's port stays
behind `[admin] allow` as before: the token is not for a browser.

- `GET /site/status`: `{"online": 118, "maintenance": false}`, `online`
  counting the characters in the world through this filter.
- `GET /site/online?hours=`: `{"every": "hour", "samples": [{"unix",
  "online"}], "peak"}`, hour by hour (`hours` 1 to 720, default 24) the
  most accounts logged in at once through this filter, and the most of
  all those hours.
- `GET /site/rankings?board=&limit=`: as `/rankings` (`limit` 1 to 100,
  default 50), each row without `account`.
- `GET /site/uniques`: `{"uniques": [{"code", "name", "alive" (how many
  stand), "zone", "spawned_unix", "killed_unix", "killer" (a character),
  "by_gm", "spawns", "kills"}], "history": [...]}`, standing ones first.
- `GET /site/events`: `{"planned": [{"name", "kind", "next_unix",
  "running", "ends_unix", "duration_secs", "every_days"}], "chat_game":
  {"name", "kind", "round", "rounds", "ends_unix", "winners"} | null}`: the
  plans still to come or running, soonest first, and the chat game being
  played. A plan's settings, hand-out and texts are not shown.

### `/automations`: when this happens, do that

BUILT. A rule names a kind of event, the fields it must have, how many it
takes and for whom they are counted, and what to do then:

```json
{"name": "Mute chat spammers", "enabled": true,
 "when": {"event": "chat_refused", "match": {"reason": ["chat_word", "chat_link"]},
          "count": {"at_least": 3, "within_secs": 600, "per": "character"}},
 "then": [{"kind": "mute", "minutes": 30, "reason": "{count} blocked chat lines"},
          {"kind": "alert", "text": "{character} ({username}) muted for spam"}],
 "cooldown_secs": 1800, "spare_staff": true}
```

- `when.event` is a type from `GET /events` (not `automation`). `match`
  holds fields the event must have, by name (`ban.reason` for one inside
  another): a value or a list of which any will do; text is compared without
  regard to case. At most 8 fields.
- `count` (optional): `at_least` 1 to 1000 events within `within_secs` (at
  most a day), counted apart `per` `address`, `account`, `character` or
  `everyone`. Left out, every event counts, and the cooldown is one for
  everyone.
- `then`: 1 to 5 of `notice` (`text`, to everyone in the game; needs
  `[control]`), `kick` (the event's connection, else its account's or
  character's), `mute` (its character, else its account), `ban_account`,
  `ban_address` (each with `reason` and `minutes`, left out for until
  lifted), `alert` (`text`, for the operators), and through the game server
  (`[control]`): `message` (`text` and `as`: `system`, `whisper` or `banner`,
  to the event's character), `silk` (`amount`, not 0 and at most 1,000,000
  either way, below 0 to take; `balance`: `silk`, `gift` or `point`;
  `reason`; to its account, online or not) and `item` (`item`, an id or code
  name; `count`; `plus`; into its character's bag, in the world and with
  room). Each grant is sent with a `request_id` made of the rule, the event
  and the action, so the server gives it once. In a text, `{field}` is the
  event's field of that name (`{monster.name}` for one inside another) and
  `{count}` the number of events it took; `{character}`, `{account}` and
  `{username}` are whom the event is about, the killer of a kill and the
  seller of a sale included.
- `cooldown_secs` (default 300): after firing for someone, it waits this
  long before it fires for them again. `spare_staff` (default true): events
  about a maintenance account or an address the gate allows are left alone.

What an automation does is signed `automation: <name>`, so it is in the audit
trail, and an event recording it never sets an automation off. All
automations together fire at most 30 times a minute (DECIDED, not measured);
past that, they are held back and an `automation` event with `step` `held`
says so, once a minute. Each firing is an `automation` event: `id`, `name`,
`step` (`fired` or `held`), the event's `ip`, `account` and `character`,
`count`, `did`, `failed` and the alert's `text`. An `[[alert]]` that is sent
`automation` events (by default it is) posts one only when it has a `text` or
something failed: the bans and mutes are posted as themselves.

The rules are kept in `automations.json` in the state folder; what they are
counting is not, so a restart starts every count again. Events missed
because the automations fell behind are skipped, with a line in the log.

### `GET /metrics`

The counters of `/status` as Prometheus text (`text/plain; version=0.0.4`),
each named `openfilter_...`: gauges for `connections`, `addresses`,
`accounts`, `bans`, `account_bans`, `maintenance` and `uptime_seconds`, and
counters ending in `_total`. `rejected_total` and `violations_total` carry a
`reason` label whose values are the filter's own reason names; nothing a
player sent is ever a label. It needs a token like every other route: give
the scraper a `read` token as its bearer token.

### `GET /history`

```json
{"every": "minute",
 "samples": [{"unix": 1797297540, "connections": 3, "accounts": 2,
  "accepted": 4, "rejected": 0, "violations": 1, "logins": 2,
  "login_failures": 0, "client_bytes": 5120, "server_bytes": 88000}]}
```

One sample a minute, oldest first. `connections` and `accounts` are as they
stood when the minute ended; the rest is what happened during it
(`login_failures` counts wrong passwords and logins the filter refused).
`minutes` defaults to 60 and is held to 1 to 1440.

With `hours` (held to 1 to 720) the samples are an hour each, `"every":
"hour"`: `unix` is when the hour began, `connections` and `accounts` are the
most any of its minutes ended with, and the rest is the hour's sum. The last
sample is the hour that has not ended, as far as it has got.

With a state directory the history is kept across a restart in
`history.json`, written every five minutes and as the filter stops; the time
the filter was not running is missing from it, not filled in. Without one it
starts when the filter does.

### `GET /top`

```json
{"addresses": [{"ip": "198.51.100.4", "rejected": 1930, "violations": 12,
  "login_failures": 0, "total": 1942, "first_unix": 1797290000,
  "last_unix": 1797297500, "banned": true}]}
```

The addresses with the most counted against them, the worst first: connections
turned away at the door, refused frames and timeouts, and logins refused (a
wrong password, or a rule of the filter's). `banned` says whether a ban holds
for the address now. `limit` defaults to 20 and is held to 1 to 200.

An address is forgotten a day after it was last counted. The table is kept in
memory and starts when the filter does. It holds at most 4,096 addresses
(DECIDED, not measured): when it is full, those not counted in the last hour
make room, and if none are, a new address is not entered until some are. Under
a flood from very many addresses it therefore shows who came first, not
necessarily who is worst.

### `GET /events`

```json
{"events": [
  {"seq": 41, "unix": 1797297565, "type": "violation", "session": 17, "ip": "198.51.100.4",
   "username": "alice", "opcode": 28705, "reason": "opcode_rate", "inspector": null, "action": "drop"},
  {"seq": 42, "unix": 1797297570, "type": "banned",
   "ban": {"target": "198.51.100.4", "reason": "strikes", "by": "auto", "created_unix": 1797297570, "expires_unix": 1797298170}}
]}
```

Types: `session_opened`, `session_closed`, `rejected`, `violation`, `login`,
`login_failed` (the server refused a wrong name or password), `login_refused`
(the filter refused the login: `reason` is `account_banned`,
`account_address`, `account_sessions`, `address_accounts` or `maintenance`),
`banned`, `unbanned`, `ban_expired`, `account_banned`, `account_unbanned`,
`account_ban_expired`, `character_entered` (a character entered the world:
`username`, `character`), `bot_declared` (the server answered a client that
said it runs a bot or no longer does: `username`, `kind`, `on`, `verdict`
which is `accepted`, `refused`, `builtin_only` or `address_limit`), `chat_refused` (the chat rules dropped a line:
`channel`, `reason`; the text is only in the chat log), `muted`, `unmuted`,
`mute_expired`, `gm_command` (a GM console line: `username`, `character`,
`line`, and `refused`, which is `gm_account` or `gm_command` when the GM rules
dropped it and `null` when it went on to the server; sent with `[gm] log`, and
always for a dropped line), `server_control` (see `/server/<path>`),
`server` (something the game server did, read from its event feed with
`[control]` set: `kind`, `code`, and where they apply `action`, `character`,
`account`, `ip`, `device`, `message`, `message_key`, `subject`,
`subject_id`, `limit`, `rule`, `zone`, `region`, `destination` (`zone`,
`region`, `world`: where a refused teleport would have arrived, round 936),
`reason`, `by`, `until`,
`forever`, `suppressed`, `time`; the kinds and codes are TrueSRO's, in its
`docs/CONTROL_API.md`: a `rule_refused` for a blocked skill, item or job
names it in `subject` (and the skill's or item's id in `subject_id`), one for
a job limit gives the `limit`, and one for a scoped rule (round 934, code
`scoped_rule`) names the rule in `rule` and where the character stood in
`zone` and `region`), `game` (round 921: something that happened in the game, or a grant
made through the control API, read from the same feed: `kind`
(`unique_spawned`, `unique_killed`, `pvp_kill`, `exchange_done`,
`stall_sold`, `plus_reached`, `level_up`, `message_sent`, `silk_granted`,
`item_granted`), `code`, `time`, and the server's own fields under its names,
such as `killer`, `victim`, `monster`, `item`, `sides`, `price`, `from` and
`to`; text is cleaned and lists are cut at 50. These are kept apart from
`server` so that an alert following the server's refusals is not sent every
level gained), `kicked`, `maintenance` (turned on or off: `on`, `by`,
`kicked`), `reloaded`, `releases_changed` (`what`: `published`,
`notices`, `key`, `key_removed`, `program` or `built`), `config_edited` (settings changed through
`PATCH /config`: `by`, `changes`), `scheduled` (a plan did something: `id`,
`name`, `step`, which is `warned`, `started`, `ended`, `missed`, `conflict`
or `failed`, and `detail`), `schedule_changed` (an operator planned, stopped
or removed one: `by`, `change`, `id`, `name`), `automation` and
`automation_changed` (see `/automations`), `silk_per_hour` (a round of
payments: `accounts` paid, at most 100 named, `paid` counting them all,
`amount`, `balance`, and `failed`, each with why), `rankings_reset` (`by`,
`characters`: how many were counted), `handout` (see `/handout`),
`chat_game` and `chat_game_changed` (see `/chatgames`), and `ui`: a player's use
of the windows in the game (`kind` `ui_menu`, `ui_action` or `ui_closed`; `teleported` for an arrival by teleport,
the `character` and `account`, the `entry` picked or the `window` and
`button`, and for a press the window's `inputs` as typed and `picks`, from
TrueSRO's UI hook, its round 949). `seq` rises by one
per event; pass the last one seen as `after` to continue. The history keeps the
most recent 2,000. An event never carries a password or a token (the hook has no password
field), and no payload but one: the line of a `gm_command`.

With `[log] events_file` set, the same objects are also appended to that file,
one a line, from the moment the filter starts. When the file would pass
`events_max_mb` it is renamed to `<name>.1`, replacing the one before. `seq`
starts again at 1 when the filter restarts; `unix` does not.

### `GET /gamelog`

BUILT. The game log: the events of types `game`, `server`, `gm_command`,
`character_entered`, `handout` and `silk_per_hour`, as `GET /events` writes
them, kept on disk in `gamelog/` in the state folder, a file a UTC day
(`YYYY-MM-DD.jsonl`), for `[log] game_days` days (default 90; 0 keeps none).
A day past `[log] game_day_max_mb` (default 256) keeps none of its later
events, and the filter's log says so once. Older days are deleted at start
and when the day turns. Readers may search it.

```json
{"days": 90, "next": "2026-12-14:120", "events": [
  {"seq": 980, "unix": 1797310000, "type": "game", "kind": "stall_sold", "code": "stall",
   "seller": {"character": "Mule_A", "account": "mule"}, "buyer": {"character": "Aster"},
   "item": {"id": 3812, "code": "ITEM_X", "plus": 7, "count": 1}, "price": 48000000}]}
```

Newest first. Every part given must hold:

- `character`, `account`: a name the event carries anywhere, without regard
  to case. A character is a `character` field or one in `party`; an account
  an `account`, `username` or one in `accounts`. So a trade is found by
  either side, a stall sale by its buyer or seller, a kill by killer or
  victim.
- `kind`: comma-separated game or server kinds (`exchange_done`,
  `rule_refused`...) or event types (`gm_command`, `game`...).
- `q`: text anywhere in the event's line, without regard to case: an item's
  code, an address, a word of a GM command.
- `from`, `to`: Unix seconds, both ends included.
- `limit`: 1 to 500, default 100.
- `before`: the `next` of the answer before, to go on further back. `next`
  is `null` when the search reached the oldest day. One search reads at most
  256 MB of the log; past that it answers what it found and a `next`.

A wrong part is `400`. The log only holds what happened while the filter ran
with it; the game's own events need `[control]` and the server's event feed.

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

### `PATCH /config`

Admin only. Changes settings in the configuration file and puts them in force,
as a reload would.

```json
{"set": {"accounts.max_sessions": 1, "gate.connect_rate": {"burst": 20, "per_second": 1},
         "chat.blocked_words": ["cheap gold"]},
 "unset": ["session.idle_timeout_secs", "strikes"]}
```

`set` writes a setting, named `section.key`; `unset` takes one out of the
file, so that its default holds. Only the settings `GET /config` lists under
`editable` can be changed, and of whole tables only `strikes` can be taken
out. They are limits and rules a reload applies at once. Listeners, the API's
own addresses and tokens, files and folders, `[control]`, `[[alert]]`,
`[[opcode]]` rules and the restricted-account lists are changed in the file by
hand (DECIDED: a token for the API is not a way to widen what that token can
reach).

The answer is `/reload`'s, with `"backup": "<file name>.bak"`. The change is
made in the text of the file: comments, order and everything not named stay as
they were. The result is loaded and checked as a reload checks it before the
file is replaced, and the file as it was is kept beside it as `<name>.bak`
(one backup: the next change overwrites it). `422` with the reason if a
setting cannot be changed here or the result is not a valid configuration;
then neither the file nor what is in force has changed. A change is recorded
as a `config_edited` event and in the audit trail.

## Stability

The API is version 1 of an early program (DECIDED): fields may be added;
a field will not change meaning or be removed without `/api/v2`.

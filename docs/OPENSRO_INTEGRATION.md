# OpenFilter with OpenSRO

What is said here about OpenSRO comes from its source and documents
(`server/README.md`, `docs/protocol/`, `server/internal/rates`). Statements are
marked **BUILT**, **DECIDED**, **PROPOSED** or **OPEN**.

## Character appearance

**PROPOSED** — Keep appearance as an additive extension of the existing
character and item reads. The server stays independent of all asset files.

**BUILT** — OpenFilter understands the fields documented in OpenSRO
v0.1.857 `docs/CONTROL_API.md` under Reads. It uses `ref_obj_id`, `scale`,
`bag_size`, `model_item_id`, decimal `variance` and `sockets`. With older
character responses the panel keeps its tables. OpenFilter reads the
operator's own archives using the client's mixed archive order
(`asset_archives.gd`), equipment camera (`paper_doll.gd`) and tooltip
rules (`ItemTooltipLines`). No game assets are part of the distribution.

## Optional, but shipped together

The server runs without the filter (BUILT: nothing in OpenSRO refers to it).
The aim is that a default install has both, with the filter in front:

```
players ──► openfilter 0.0.0.0:15779 ──► server 127.0.0.1:15778
```

Remove the filter by pointing the server's `-addr` back at the public port.

A compose sketch (PROPOSED; no image is published yet):

```yaml
services:
  server:
    image: opensro/server
    command: ["-addr", "0.0.0.0:15778"]
    env_file: server.env            # written by `openfilter server-env`
    # no published port: only the filter reaches it
  filter:
    image: opensro/openfilter
    command: ["run", "-c", "/etc/openfilter/openfilter.toml"]
    ports:
      - "15779:15779"               # players
      - "15780:15780"               # packs
      - "127.0.0.1:15790:15790"     # panel, loopback only
    volumes:
      - ./openfilter.toml:/etc/openfilter/openfilter.toml:ro
      - ./packs:/etc/openfilter/packs:ro
      - filter-state:/etc/openfilter/state
```

In the configuration the listener's `upstream` would be `server:15778`, and the
admin `allow` list must include the address compose forwards from.

## What the filter reads of OpenSRO's wire

BUILT, from `docs/protocol`:

- The frame header and the 32,767-byte payload limit.
- `0x6102` login as current clients send it (content id, account name,
  password, shard id) and `0xA102` its answer; and the older `0x0001` login
  (account name, password) with `0x0002` its result. The filter reads the
  account name and never keeps the password.
- `0x0005` → `0x0006` the front-end theme.
- `0x0009` → `0x000A` the pack manifest.
- `0x000B` the device id a client sends right before its login, never
  answered (`OpDeviceHello`, `server/internal/session/device.go`,
  `docs/protocol/device_id.md`). The filter lets it through before login and
  keeps the id's first 12 hex characters, the tag OpenSRO's server itself
  shows (`ID.Tag`, `server/internal/device/device.go`), for the session list
  and the login event (BUILT). It reads a hello as the server does
  (`DecodeHello`: version 1, 33 bytes, not the zero id; the last one before
  the login counts). The whole id is never kept or logged (DECIDED: it is what
  a device ban goes by). Limits and bans by device are the server's.
- `0x000C` a client saying it runs a bot, before its login or after it, which
  the server answers with `0x000D` (`OpBotHello`, `OpBotAnswer`,
  `docs/protocol/bot_hello.md`, OpenSRO round 907). The filter lets it through
  before login, unchanged, and never answers it (BUILT): whether bots are
  allowed is the server's policy. It reads the hello and the answer only to
  show which connections the server accepted as bots (BUILT): a hello is
  matched to its answer by order, as the document says every readable hello
  gets exactly one answer, in order. A bot the server refuses before login is closed by the
  server; the filter passes that on as an ordinary close.
- The pre-login set `0x0001, 0x6102, 0x0003, 0x0005, 0x0007, 0x0009, 0x000B,
  0x000C`.

Everything else is forwarded by opcode and size alone.

## What the filter writes of OpenSRO's wire

BUILT. The filter never changes a frame it forwards. It writes a frame of its
own in three cases, each in place of the server's answer:

- `0x0006` and `0x000A`, the theme and the pack manifest (below).
- The answer to a login the account rules refuse (`[accounts]`, account
  bans). The login is not sent on; the client gets the answer OpenSRO's
  server gives for the same outcome, so it shows its own message
  (`server/internal/session/loginack.go`, `LoginAck.Encode`):

  | Refusal | Answer to `0x6102` (`0xA102`) | Answer to `0x0001` (`0x0002`) |
  | --- | --- | --- |
  | The account is banned | `[2, 2, 1, reason, end time]`: blocked, with the reason and when it ends | `[0, "account blocked: <reason> (until <time> UTC)"]` |
  | The account may not log in from this address | `[2, 6]`: the generic failure | `[0, "login failed"]` |
  | The account is logged in on as many connections as allowed | `[2, 3]`: already connected | `[0, "this account is already connected"]` |
  | The address has as many accounts logged in as allowed | `[2, 8]`: the per-address limit | `[0, "too many accounts are connected from your address"]` |
  | The filter is in maintenance and the account is not staff | `[2, 2, 2]`: blocked, the server is under inspection | `[0, "Cannot connect to the server because the server is now in inspection."]` (`LoginRefusedInspection`, `server/internal/session/serverstatus.go`) |

  The filter's maintenance is its own switch (DECIDED): it does not set the
  server's `inspection` setting, which needs a server restart, and the status
  the server reports (`0x0008`) still says it is operating. Answering that
  question from the filter during maintenance is PROPOSED.

  The end time is written in UTC; OpenSRO's server writes its own local time
  there. A ban until lifted is written as ending 9999-12-31. How the client
  words each answer is the client's own (OPEN: not checked against a client
  build here).

A wrong password is recognised by `0xA102` `[2, 1, ..]`, and for the older
login by the words OpenSRO's server writes (`LegacyReason`,
`server/internal/session/loginservice.go`): "invalid username or password".

After login the filter reads, and never changes (BUILT):

| Message | Layout | From |
| --- | --- | --- |
| `0x7001` enter the world | `string name` | `StartRequest`, `server/internal/session/lobby.go` |
| `0xB001` its answer | `[1]`, or `[2, u16 code]` | `StartResult`, the same file |
| `0x0020` enter the world | `string name`, nothing after it | `EnterWorldRequest`, `server/internal/session/world.go` |
| `0x0021` its answer | first byte not zero: entered | `EnterWorldResult`, the same file |
| `0x00A5` chat | `u8 type, u8 index, string target, string message` | `ChatSendRequest`, `server/internal/session/chat.go` |
| `0x00A8` global chat | 8-byte inventory slot, `string message` | `ChatGlobalRequest`, the same file |
| `0x00F1` GM console line | `string name, string line`, 8-byte selected monster | `GMCommandRequest`, `server/internal/session/gm.go` |

A GM console line with an empty `line` is the question every client asks on
entering the world (is this account a GM?); the filter passes it and counts
it as no command. The command of a line is its first word as the server
takes it (`Run`, `server/internal/gm/gm.go`: the line trimmed, one leading
`/` removed, split at white space, lowered). The server lowers by Unicode's
rules; the filter does not claim to copy those letter for letter, so where a
`[gm]` rule goes by the command, a word with a character outside ASCII is
refused rather than guessed at (DECIDED). The server's answer (`0x00F2`) is
not read: the filter knows a command was sent on, not that it ran.

The chat types are OpenSRO's (`ChatAll` 0x01, `ChatWhisper` 0x02, `ChatAllGM`
0x03, `ChatParty` 0x04, `ChatGuild` 0x05, `ChatGlobal` 0x06, `ChatNotice`
0x07, `ChatStall` 0x09, `ChatUnion` 0x0b, `ChatAcademy` 0x10). A character's
name is taken as known only once the server's answer says it entered. A chat
line the filter's rules refuse is dropped, not answered: the filter writes
nothing into the stream of a connection that is in the game (DECIDED, at
OpenSRO's request; notices and the like are to go through the server's
control API when it exists).

Account names are matched without regard to ASCII case. OpenSRO's account
store matches a name exactly (`server/internal/account/sqlstore.go`), so two
accounts that differ only in case are one account to the filter's rules.

## Branding

`[theme]` sets the login screen's intro, music, logo, copyright line and bands
(BUILT). The values follow OpenSRO's theme rules and are checked at start. The
filter answers the client's theme question itself, so the server's own
`OPENSRO_LOGIN_*` settings are not consulted for clients that come through it.

## A server's own assets

`[packs]` is the filter's half of OpenSRO's server packs
(`docs/protocol/asset_packs.md`) (BUILT):

1. Build packs with OpenSRO's `pk3pack` and put them in the pack folder.
2. At start the filter hashes each one and orders them by OpenSRO's cascade
   rule (by file stem, lower-cased; later wins).
3. Before login the client asks for the list; the filter answers with name,
   size and SHA-256, marked required.
4. The client downloads what it lacks from the filter
   (`http://<host>:<port>/packs/<name>`, resumable) or from `base_url`,
   verifies each, and layers exactly those packs over its base archives.

So changed items, icons, art or text reach every player at their next login,
from the operator's host, not from OpenSRO's. OpenSRO's client accepts plain
HTTP only from the game server's own host, so serve packs from the same host
name players connect to, or use an `https` `base_url`.

Use either the filter's `[packs]` or the server's `OPENSRO_CLIENT_PACKS`, not
both: with the filter in front, the filter's answer is the one clients get.

Building packs from the panel (choosing an icon, editing an item) is PROPOSED.

Where the client connects is the client's own setting; OpenFilter does not
rebuild clients (PROPOSED as tooling, OPEN where it should live).

## Server settings in one place

`[server]` holds the game server's settings an operator most often changes
(BUILT), and `openfilter server-env -o server.env` writes them as the
`OPENSRO_*` variables the server reads **when it starts**:

| Key | Variable | Bounds (the server's own) |
| --- | --- | --- |
| `exp_ratio` | `OPENSRO_EXP_RATIO` | 100-1000000 (percent: 1x to 1000x) |
| `exp_ratio_party` | `OPENSRO_EXP_RATIO_PARTY` | 100-100000 |
| `sp_ratio` | `OPENSRO_SP_RATIO` | 100-100000; left out, it follows `exp_ratio` |
| `sp_ratio_party` | `OPENSRO_SP_RATIO_PARTY` | 100-100000; left out, it follows `exp_ratio_party` |
| `drop_item_ratio` | `OPENSRO_DROP_ITEM_RATIO` | 100-100000; the server carries it and nothing there applies it yet |
| `drop_gold_ratio` | `OPENSRO_DROP_GOLD_AMOUNT_COEF` | 100-100000 |
| `global_chat_min_level` | `OPENSRO_GLOBAL_CHAT_MIN_LEVEL` | 0-255, 0 = none |
| `exchange_min_level` | `OPENSRO_EXCHANGE_MIN_LEVEL` | 0-255; both sides of the exchange |
| `stall_min_level` | `OPENSRO_STALL_MIN_LEVEL` | 0-255 |
| `party_match_min_level` | `OPENSRO_PARTY_MATCH_MIN_LEVEL` | 0-255 |
| `party_create_min_level` | `OPENSRO_PARTY_CREATE_MIN_LEVEL` | 0-255; the server's default is 5 |
| `global_chat_delay_secs` | `OPENSRO_GLOBAL_CHAT_DELAY_SECONDS` | 0-86400 |
| `exchange_delay_secs` | `OPENSRO_EXCHANGE_DELAY_SECONDS` | 0-86400 |
| `stall_delay_secs` | `OPENSRO_STALL_DELAY_SECONDS` | 0-86400 |
| `logout_secs` | `OPENSRO_LOGOUT_SECONDS` | 0-255; default 5 |
| `logout_trade_secs` | `OPENSRO_LOGOUT_TRADE_SECONDS` | 0-255; default 60 |
| `max_plus` | `OPENSRO_MAX_PLUS` | 0-250; default 250 |
| `level_cap` | `OPENSRO_LEVEL_CAP` | 0-255; 0 = the level table's own |
| `max_accounts_per_device` | `OPENSRO_MAX_ACCOUNTS_PER_DEVICE` | 0 = no limit |
| `require_device_id` | `OPENSRO_REQUIRE_DEVICE_ID` | |
| `bot_policy` | `OPENSRO_BOT_POLICY` | `allowed`, `builtin` or `refused`; for bots that declare themselves (round 907, `server/cmd/server/bot.go`) |
| `max_bots_per_ip` | `OPENSRO_MAX_BOTS_PER_IP` | 0 = no limit |
| `max_players` | `OPENSRO_MAX_PLAYERS` | 1-65535 |
| `max_users_per_ip` | `OPENSRO_MAX_USERS_PER_IP` | 0-65535, 0 = no limit |
| `login_failure_tolerance` | `OPENSRO_LOGIN_FAILURE_TOLERANCE` | 1-100 |
| `login_failure_block_min` | `OPENSRO_LOGIN_FAILURE_BLOCK_MIN` | 0-525600 |
| `inventory_size` | `OPENSRO_INVENTORY_SIZE` | 1-96 |
| `starting_silk` | `OPENSRO_STARTING_SILK` | |
| `gm_accounts` | `OPENSRO_GM_ACCOUNTS` | |
| `inspection` | `OPENSRO_INSPECTION` | |
| `player_killing` | `OPENSRO_PLAYER_KILLING` | |
| `teleport_free` | `OPENSRO_TELEPORT_FREE` | |
| `[server.env]` | any `OPENSRO_*` | not checked beyond the name |

A value the server would clamp or refuse is refused by `openfilter check` with
the reason, rather than written and silently changed. The bounds are the
server's: the rates' in `server/internal/rates/rates.go` (`MaxRatio`), the
rules' in `server/cmd/server/serverrules.go` and
`server/internal/settings/settings.go`, the device settings' in
`server/cmd/server/device.go`.

The table takes effect when the server starts. To change a rule while the
server runs, use the control API below; a change made there and kept in the
server's state file wins over the table at the next start (OpenSRO's
precedence, `docs/CONTROL_API.md`), until it is reset there.

## The server's control API

OpenSRO's server has an HTTP API for an operator's tools
(`docs/CONTROL_API.md` in OpenSRO; `server/internal/control`): its rules
changed live, notices now and on a schedule, a welcome line, and kick, mute
and ban by character, account or device. It is off unless the server is given
`-control-addr` and `-control-token-file`.

With `[control]` set, the filter passes requests on to it (BUILT):

```toml
[control]
url = "http://127.0.0.1:9470"       # the server's -control-addr
token_file = "control-token.txt"    # the filter's secret for it, alone in a file
```

- Give the filter its own line in the server's token file
  (`openfilter:<secret>`), as OpenSRO's document advises: what it does is then
  audited there as `who=openfilter`.
- `GET|POST|PATCH|PUT|DELETE /api/v1/server/<path>` goes to the server's
  `/v1/<path>`, for the routes that document lists and no others. Reading
  takes any of the filter's tokens; changing takes an admin token and is
  recorded as a `server_control` event with who asked.
- The server's answer is the answer. A refusal from the game's rules (409)
  reaches the operator in the server's words.
- The filter follows the server's event feed (`GET /v1/events`, OpenSRO
  v0.1.675 and later) and reports each event as its own `server` event: a
  login the server refused (device limit, address limit, ban, full), a kick,
  a message or trade it dropped, a punishment placed or lifted. They appear in
  Activity, the event log and the event stream beside the filter's own. It
  starts from what happens after the filter started; a server without the
  feed is asked again every five minutes. The feed itself is not passed on
  at `/api/v1/server/events` (DECIDED): the filter's `/events` carries it.
- The filter keeps no copy of the server's rules, bans or schedule (DECIDED):
  the server is the one place they live.
- The token is read from its file at each request, sent in one header, and
  never logged or returned. The API has no TLS: keep it on loopback, or reach
  it through a tunnel.

A mute or ban made here is the game's own: the player is told, and it holds
however they connect. The filter's own mutes and bans (`/mutes`, `/bans`,
`/account-bans`) are separate, act at the filter, and need no control API.

## What OpenSRO would need to change

Nothing in OpenSRO is changed from this repository. These are what the filter
needs from it, in the order they matter.

### 1. Read PROXY protocol v2 on the gateway — BUILT (OpenSRO round 901)

Behind the filter the server sees the filter's address for every player, so
`max_users_per_ip` and the addresses in its logs stop meaning anything. The
filter sends a PROXY v2 header (`proxy_header = true` on the listener), and
OpenSRO's gateway reads it from the addresses named in `-proxy-trusted`
(env `OPENSRO_PROXY_TRUSTED`; addresses or CIDR ranges; empty, the default,
is off). What OpenSRO's server does with it (`server/README.md`):

- From a trusted address the header is **required**. Its source becomes the
  player's address everywhere: logs, login lines, the per-address limit.
- From any other address nothing is parsed: a player cannot claim an address.

**Switch both on in one step.** Either half alone locks every player out: a
trusted filter that sends no header is refused, and a server without the
setting waits on the header's bytes as a frame that never completes.

1. Stop the filter.
2. Add `-proxy-trusted=<the filter's address>` to the server (for a filter on
   the same host, `127.0.0.1/32`) and restart it.
3. Set `proxy_header = true` on the listener and start the filter.

To go back, remove both and restart both. Once it is on, anything that
connects to the server's port directly from a trusted address without the
header is refused, so local tools should connect through the filter.

In the compose sketch above the filter connects from its container's address,
so the server needs `-proxy-trusted=<the compose network's subnet>`.

An `opaque` listener can send the header too, for a server listener that
reads it.

### 2. A device identity — BUILT (OpenSRO round 905)

The client sends a device id before its login (`0x000B`,
`docs/protocol/device_id.md` in OpenSRO), and the server limits accounts per
device and bans devices. The identifier is whatever the client says: an
unmodified client reports it faithfully, a modified one reports anything. It
raises the cost of multi-clienting; it does not prevent it. The filter shows
only its 12-character tag.

### 3. A control API — BUILT (OpenSRO round 906)

See "The server's control API" above.

### 4. Message documentation — ongoing

Every game message OpenSRO documents in `docs/protocol` is one the filter can
then write an exact rule for (sizes, order, rate) instead of a generic one.

### 5. Game rules that need the server's knowledge — BUILT in OpenSRO

OpenSRO built these in v0.1.684 (round 913) as `blocked_skills`,
`blocked_items`, `blocked_jobs`, `max_jobs_per_ip` and `max_jobs_per_device`,
each refused with the server's own answer and reported as a `rule_refused`
event with `subject`, `subject_id` and `limit` (OpenSRO
`docs/CONTROL_API.md`, "The settings fields" and "The event"). The filter's
panel sets them on the Game server page and shows each refusal in Activity
(BUILT).

Before that, the filter had `[game]` rules of its own that dropped a request
to use a listed skill (`0x0072`) or to join a listed job (`0x70E1`), with no
answer to the player, because a proxy cannot answer in the server's place.
They were withdrawn once the server had the rules (DECIDED): the filter
follows the server; it does not keep a second, worse copy of a rule the
server enforces.

### 6. Rules by place and time, regions, the server's name — BUILT in OpenSRO

OpenSRO built these as generic settings and reads; the filter's panel edits
and shows them (BUILT), and enforces none of them itself:

- **A character's state** (round 931, v0.1.699): title, berserk, job suit,
  murder record and PvP state, buffs, on `GET /v1/characters/{name}` and
  `/v1/players`. The character page and the Players page show them.
- **Rules by place** (round 934, v0.1.701): `rules`, refusing a skill's or
  item's use, an exchange, trade goods, a stall, a party or a strike on a
  player, only where a rule's scope holds (regions, zones, instance worlds,
  town, job suit), reported as `rule_refused` with code `scoped_rule` and the
  rule's id. Game server page, *Refused by place*.
- **Teleports and hours** (round 936, v0.1.703): teleport actions with a
  destination scope (`to`), and `when` (hours and days on the server's clock)
  for any rule; `destination` on the refusal. The same editor.
- **Regions** (round 936): `GET /v1/regions` and `/v1/regions/{id}` (group
  `regions.read`), passed on by the filter; the panel's Regions page.
- **The server's name** (round 936): `server_name`, live. OpenSRO's login has
  no captcha (`capabilities.login.captcha` is `false`), so there is none to
  switch.
- **More actions** (round 940, v0.1.707): berserk, trace, riding, restart and
  exit (the countdown only), drops (items and gold) and alchemy, in the same
  editor. The panel offers whatever actions `capabilities.rules.actions`
  lists, with a made-up word for one it does not know yet.

What OpenSRO does not run is not proposed here as a rule: fortress war, the
battle arena and capture the flag (its rules refuse those scopes by name).

### 7. A character's state, changed — BUILT in OpenSRO

Round 944 (v0.1.709) made round 931's reads writable on
`PATCH /v1/characters/{name}` (group `characters.write`, OpenSRO's
`docs/CONTROL_API.md`, "Writes"): `hwan_level` (0 to 255) and `custom_title`
(which is 255), `pk.daily`, `pk.total` and `pk.penalty` (`set` or `add`),
`pk.state: "neutral"` to clear a murderer or an assaulter, `berserk.orbs`
(0 to 5; raising them during a berserk is 409 `berserk_active`), and
`buffs` `{"remove": [skill_id, ...]}` or `{"clear": true}`. The PvP state and
the buffs are in the world only (409 `not_in_world`). Round 945 (v0.1.710) reads the stored berserk orbs from the login on, and runs the 48-hour keeper of
`pk.total` as the game does: from when the penalty reaches 0, at once for a
`total` set through the API with no penalty, and none after a `total` of 0. The filter passes the
body on as it does round 924's fields; the panel's **Change…** dialog offers
the title, murder record, state and orbs, and the Buffs table ends one buff
or all.

### 8. Windows the server draws in the client — BUILT in OpenSRO

**DECIDED** (2026-12-16): what a filter shows inside the game goes through a
hook in OpenSRO first, so the stock client shows it and a player installs
nothing. A client plugin of the filter's own may follow for what the hook
cannot draw. The hook holds no feature: the server passes on what an
operator's program describes and reports what the player pressed, so any
filter can use it and a server without one shows nothing.

Asked of OpenSRO on 2026-12-16. Its round 949 builds it (OpenSRO's
`docs/CONTROL_API.md`, "The UI hook", and `docs/protocol/ui_hook.md`; released as
v0.1.717 with round 950's rename):

- `GET` / `PUT /v1/ui/menu`: the whole menu, `{"entries":[{"id","label"}]}`,
  kept by the server in memory only.
- `PUT` / `DELETE /v1/players/{character}/ui/windows/{id}`: a window's
  document (`title`, and `blocks` of the kinds `text`, `table`, `list`,
  `input`, `buttons`, `tabs`); `.../ui/hud/{id}`: a line with an optional
  countdown. 409 `ui_unsupported` for a client without the hook.
- The feed's `ui_menu`, `ui_action` and `ui_closed`.
- On the game connection, OpenSRO's own opcodes `0x0140` to `0x0145`. The
  filter forwards them as any other frame; with `unlisted = "drop"` an
  operator adds rules for `0x0140` and `0x0145` (client to server).

What the filter does with it (**BUILT**, `[ingame]`, off unless turned on):

- `openfilter_core::ingame` builds the documents; `openfilter::ingame` reads
  the server's menu once a minute and puts the filter's entries (ids
  starting `of.`) in it when they are not there, leaving another tool's
  entries as they are; a `ui_menu` or a **Refresh** press is answered with
  the window.
- The filter's `/api/v1/server/` passes the routes on, the writes for an
  admin token, so another tool behind the filter can use the hook too.
- The feed's three kinds, and `teleported`, become the filter's `ui` event.

- **Event register** (`of.events`) uses the event's character and account
  and the proxy's authenticated session for lottery entry. Each button
  names the draw it belongs to. Form fields never determine eligibility.
- **Kill history** (`of.history`) uses the same round 921 `unique_killed`
  feed as the rankings. Both windows use the round 949 UI hook. Neither
  requires a new game setting or a client plugin.
- **Titles** (`[[ingame.title]]`): a player wears a title it has earned by
  the rankings' counts, as `custom_title` on `PATCH /v1/characters/{name}`
  (round 944); the title it had before is kept in `state/ingame.json` and
  given back with `hwan_level` when it takes the filter's off.
- **A name change** (`[ingame.rename]`): the price is taken with
  `POST /v1/silk` (a negative amount; `changed` says what moved), then
  `{"name"}` on `PATCH /v1/characters/{name}` (round 950, which disconnects
  the player and retires the old name). A name the server refuses gives the
  price back. Each request carries a `request_id`.

- OpenSRO v0.1.859 adds `auto_equip_visibility: true` to
  `GET /v1/ui/menu`. When advertised, OpenFilter includes an `auto_equip`
  object on the button in `PUT /v1/ui/menu` with the same `grade`,
  `below_top`, `plus` and `cleric_rod` used for grants. OpenSRO filters
  the menu for each character. See OpenSRO's `docs/CONTROL_API.md`.
  Older servers receive the original menu.

- **Auto-equip** (`[ingame.auto_equip]`, off unless turned on; round 1181,
  v0.1.852): the menu entry `of.autoequip`, which the client draws as a
  button of its own. A pick sends `POST /v1/characters/{name}/autoequip` with
  `"mode":"all"`; the feed's `teleported` sends it with `"upgrade"`, which
  changes only gear an earlier one gave. The game server chooses the pieces
  and keeps the rules (what may be worn, room in the bag, the 1-gold price);
  the filter sends the operator's settings. The player is told with `POST
  /v1/message`; an upgrade that changed nothing, or was refused, says
  nothing. The route is in OpenSRO's group `characters.dress`, on by default.

Run against v0.1.717: the menu is taken by the server. **OPEN**: the windows
have not yet been looked at in a client.

**PROPOSED**, still: HUD lines for what is about to start.

## Operator map

**BUILT** — The panel reads `/v1/players` via the existing control connection.
For field positions the low region byte runs east and the high byte north.
Local x and z cover 1920 units per tile. The canvas inverts the vertical axis.
Sources are OpenSRO `docs/protocol/minimap.md`, `server/internal/worldmap/local.go`
and `docs/CONTROL_API.md` (round 927). The local archive reader uses OpenSRO's
portable native core without a Godot runtime.

**PROPOSED** — A server can advertise the optional group `monsters.read`
and serve `GET /v1/monsters`. The panel already supports this contract.
The JSON object contains `species`, an array of objects with `name`, `code`,
`level` and numeric `rank`, and `mobs`, an array of rows
`[id, speciesIndex, region, localX, localZ]`. The index is zero-based within
this snapshot. Only living field monsters are plotted. `unmapped` counts living
monsters without field positions. Servers can share a snapshot for two seconds.
The group is optional and independent of the filter.

### Dungeon floors

**BUILT** — [OpenSilkroadMap's tile generator](https://github.com/Silkroad-Developer-Community/OpenSilkroadMap/blob/main/scripts/generate_pmtiles.py)
provided the reference for grouping dungeon tiles by floor prefix. OpenFilter
keeps the folder in the key too. It reads the operator's local archives directly.

The coordinate conversion follows OpenSRO `World3D._refresh_dungeon_minimap`.
For each horizontal axis use 128 plus the dungeon coordinate divided by 1920,
then invert north for the canvas. Region assignments use the Dungeonmap table
described in OpenSRO `docs/protocol/WORLDMAP_FORMAT.md` and enabled definitions
from `docs/protocol/dungeon.md`. Overlapping blocks use the nearest containing
centre in three dimensions, matching `DofReader.Dof.block_at`. A missing
height or ambiguous floor is left unresolved.

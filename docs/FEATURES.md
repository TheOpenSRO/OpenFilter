# Features: what filters offer, and where each stands here

This list is drawn from how filters for this game are publicly described: their
feature lists, forum threads and operators' requests. It describes what they
do, not how; nothing here was taken from their code.

- **BUILT**: in this repository, with tests.
- **SERVER**: already a setting of OpenSRO's server; the filter's `[server]`
  table writes it out (applied when the server starts).
- **NEEDS OPENSRO**: cannot be done by a proxy alone; what the server would
  have to offer is in `OPENSRO_INTEGRATION.md`.
- **WITHDRAWN**: was built, and taken out when the server came to do it better.
- **PROPOSED**: not built. Most need the meaning of game messages, which the
  filter learns only from OpenSRO's protocol documents.

## Protection

| Feature | State | Notes |
| --- | --- | --- |
| Opcode blacklist | BUILT | `[[opcode]] action = "drop"` or `"disconnect"` |
| Opcode whitelist | BUILT | `[session] unlisted = "drop"` with a rule per allowed opcode |
| Malformed-size protection | BUILT | `min_payload` / `max_payload` per opcode; `max_payload` for all |
| Oversized-frame refusal before the payload is read | BUILT | |
| Pre-login restriction (only login-screen messages until logged in) | BUILT | `pre_login_opcodes`, `pre_login_max_frames`, `pre_login_timeout_secs` |
| Flood protection per connection | BUILT | frame and byte rates |
| Flood protection per opcode | BUILT | `rate` per opcode |
| Connection flood protection | BUILT | `connect_rate`, `max_per_ip`, `max_connections` |
| Block lists from files | BUILT | `[gate] deny_files`: one address or range a line, read at start and at every reload; overlapping ranges are merged and looked up by binary search. The filter does not fetch lists itself (DECIDED); a scheduled job writes the file and calls `/reload` |
| Automatic ban of repeat offenders | BUILT | `[strikes]` |
| Idle connection timeout | BUILT | `idle_timeout_secs` |
| Exploit signatures for specific messages | PROPOSED | as inspectors, one per documented message |
| Injection checks on text fields | PROPOSED | the server validates its own input; an inspector could add a second check |

## Limits

| Feature | State | Notes |
| --- | --- | --- |
| Connections per address | BUILT | `[gate] max_per_ip` |
| Accounts per address | BUILT / SERVER | `[accounts] max_per_ip` in the filter; `max_users_per_ip` in the server (needs `proxy_header` and the server's `-proxy-trusted`, or it sees only the filter's address) |
| Logins per account | BUILT | `[accounts] max_sessions`; the player is shown "already connected" |
| Server capacity | SERVER / BUILT | `max_players` in the server, `max_connections` in the filter |
| HWID / PC limit | SERVER | OpenSRO's client sends a device id before login (`0x000B`, OpenSRO's `docs/protocol/device_id.md`) and the server limits accounts per device (`OPENSRO_MAX_ACCOUNTS_PER_DEVICE`) and bans devices itself; `[server] max_accounts_per_device` and `require_device_id` set them. The id is made by the client, so a modified client can change it. The filter lets the message through and shows a 12-character tag of the id per connection and login (BUILT), so several accounts on one installed client can be seen |
| Per-activity limits (per address or device in a job, fortress war, arena) | PROPOSED | needs game meaning and, for devices, the above |
| Login attempts before a block | SERVER / BUILT | per account in the server: `login_failure_tolerance`, `login_failure_block_min`. Per address in the filter: `[accounts.login_failures]` bans an address after repeated wrong passwords across any accounts; and a login `rate` |

## Rates and game settings

| Feature | State | Notes |
| --- | --- | --- |
| Experience rate | SERVER | `exp_ratio`, `exp_ratio_party`; 100-100000 (1x to 1000x) |
| Skill point rate | SERVER | `sp_ratio`, `sp_ratio_party`; left out, they follow the experience rates |
| Gold rate | SERVER | `drop_gold_ratio`, 100-100000 |
| Drop rate | SERVER | `drop_item_ratio`, 100-100000. OpenSRO's server carries the setting and does not apply it yet |
| Level needed for global chat, exchange, a stall, party matching, forming a party | SERVER | `global_chat_min_level`, `exchange_min_level`, `stall_min_level`, `party_match_min_level`, `party_create_min_level` |
| Delay between global messages, exchange requests, stalls | SERVER | `global_chat_delay_secs`, `exchange_delay_secs`, `stall_delay_secs` |
| Logout countdown | SERVER | `logout_secs`, `logout_trade_secs` |
| Cooldown on any other action | BUILT | `[[opcode]] cooldown_secs` on the action's opcode, per connection; what comes too soon is dropped and the player is not told. Fits actions with an opcode of their own (party create `0x7060`, party invite `0x7062`: `server/internal/session/party.go`). It cannot single out one kind of item operation: buying, selling and moving items share `0x7034` (`server/internal/session/itemop.go`), so an item-mall cooldown is NEEDS OPENSRO |
| Block a skill or a job in the filter | WITHDRAWN | the filter once dropped requests to use a listed skill (`0x0072`) or join a listed job (`0x70E1`) itself, without an answer to the player. The game server does it properly since OpenSRO v0.1.684 (the row below), so `[game]` is gone; a file that still has it is refused with a pointer to the server's settings |
| Block a skill, an item or a job, the server's way | SERVER | OpenSRO v0.1.684 (round 913): `blocked_skills`, `blocked_items` (ids or code names; a skill's whole group), `blocked_jobs`, refused with the server's own answer so the player is told why; learning a blocked skill is refused too, and a character already in a closed job cannot put its suit on (OpenSRO `docs/CONTROL_API.md`, "The settings fields"). Set from the panel's Game server page; each refusal is in Activity with what was refused |
| Job limit per address or device | SERVER | OpenSRO v0.1.684: `max_jobs_per_ip`, `max_jobs_per_device` count characters wearing a job suit and refuse the next suit; joining is not limited, nobody already over is stripped, GM accounts are exempt (same source). Set from the Game server page |
| Plus cap, level cap | SERVER | `max_plus` (0-250), `level_cap` |
| Inventory size, starting silk, GM accounts, inspection mode, PK, free teleport | SERVER | |
| Any other `OPENSRO_*` setting | SERVER | `[server.env]` |
| Changing these without a restart | BUILT | the panel's Game server page and `/api/v1/server/settings`, passed on to OpenSRO's control API (`[control]`); the server applies a change at once |
| Which connections are declared bots, and of what kind, on the Players page and in the session list; each declaration and the server's answer in Activity | BUILT | Read from the bot hello and the server's answer as they pass (`docs/protocol/bot_hello.md`). The filter decides nothing here, and a bot that hides is not detected |
| Bot policy: declared bots allowed, only the client's built-in bot, or refused; declared bots per address | BUILT | OpenSRO's rules (`bot_policy`, `max_bots_per_ip`, round 907, `docs/protocol/bot_hello.md`), set from the Game server page on a server that has them. It governs bots that declare themselves; it does not detect one that hides |
| Notices now and on a schedule, a welcome line | BUILT | the same way: `/api/v1/server/notice`, `/notices/schedule`, the `welcome_text` rule. The server sends them; the filter writes nothing into a game stream |
| Ban, mute, kick in the game by character, account or PC | BUILT | the same way: `/api/v1/server/ban`, `/mute`, `/kick`. The game's own punishments: the player is told |
| Guild and union limits | PROPOSED | belong in the server's rules; the filter could only refuse messages |

## Management

| Feature | State | Notes |
| --- | --- | --- |
| Live session list with account names | BUILT | |
| Each character's level and zone in the session list and on its account's page | BUILT | from the game server's `GET /v1/players` (OpenSRO's `docs/CONTROL_API.md`) with `[control]`, joined by character name; without it the columns are not shown |
| Alerts to Discord or any webhook: bans, mutes, kicks, GM commands, what the game server reports, or any kinds of event you name | BUILT | `[[alert]]`; events are gathered into at most one post every few seconds; the webhook's address is read from a file and never logged or shown; mentions are switched off, since names and chat are what players typed. A failed post is dropped, not queued |
| Audit trail: who banned, muted, kicked, reloaded or changed a server rule, and when | BUILT | the newest 1,000 operator actions, apart from the event list and kept across a restart (`audit.json` in the state directory); `GET /api/v1/audit` and its own page |
| Opcodes shown by name in the traffic list and in violations | BUILT | the names OpenSRO's server code gives them, 540 of them (`tools/opcode_names.py` writes the table from its `Op` constants; the table's head says from which commit). An opcode OpenSRO does not name is shown by number |
| A page per account: its connections, characters, addresses, devices, ban and mutes, recent activity and chat, with kick, mute and ban on it | BUILT | `GET /api/v1/accounts/{name}`; activity and chat from the lists in memory, so only as far back as they reach; where it played from from the players' records |
| Player records: every account's addresses, PCs and characters with first and last seen, kept across restarts; search everyone who has played, online or not, by name, character, address or PC | BUILT | `[state] remember_players`, `remember_days` (180 by default); `players.json`; `GET /api/v1/records` and the Players page's *Everyone* view. Only what passes through the filter: logins and characters entering the world |
| Alt detection: the other accounts that used the same PC or address | BUILT | on each account's page, a shared PC first. The filter shows; a person decides. A shared address may be a household, a cafe or a changed address |
| Kick | BUILT | one connection, or every connection of an account |
| Accounts logged in, with their connections and addresses | BUILT | `/accounts` |
| Maintenance mode | BUILT | a switch in the panel and the API, kept across restarts: players' logins are refused with the game's "server under inspection" answer, staff (`[accounts] maintenance_accounts`, the gate's allow list) still log in, and players online can be disconnected when it is turned on. The server is not restarted |
| Events file | BUILT | `[log] events_file`: every event as a line of JSON, rotated at `events_max_mb` with one old file kept |
| Metrics for Prometheus | BUILT | `/metrics`, text format, behind a token like every other route |
| Ban by address or range, timed or until lifted | BUILT | kept across restarts |
| Ban by account | BUILT | timed or until lifted, kept across restarts; the login is refused before it reaches the server and the player is shown the reason and the end time. The filter's own list, not the server's account store |
| Ban by character | BUILT | through the server's control API (`[control]`): it bans the character's account |
| Event history and live stream | BUILT | `/events`, `/events/stream` |
| What the game server refused or punished, in the same list | BUILT | with `[control]`: its event feed is followed, so a login refused for the PC limit, a kick, a dropped message or a ban shows in Activity with the reason the player saw |
| Counters and per-opcode statistics | BUILT | |
| A day of history a sample a minute, thirty days a sample an hour | BUILT | `/history`; kept across a restart in `history.json` when there is a state directory. The Overview draws 1 hour to 30 days |
| The addresses giving the most trouble | BUILT | `/top` and the Overview: turned-away connections, violations and failed logins by address over the last day, with a ban button. In memory, at most 4,096 addresses |
| Web panel | BUILT | overview with charts, players, bans, activity feed, traffic, packs, settings; no external resources |
| REST API | BUILT | |
| Reload without restart | BUILT | rules and limits; not sockets |
| Change limits and rules from the panel | BUILT | `PATCH /api/v1/config` and the Settings page: connection and address limits, allow and deny lists, per-connection rates, strikes, account limits, wrong-password bans, chat and GM rules. The change is made in the file's text (comments kept), checked as a reload checks it before the file is replaced, the file as it was kept as `.bak`, and recorded in the audit trail. What decides who can reach the filter or its API is not changeable this way |
| GM address whitelist | BUILT | `[[accounts.restricted]]`: the accounts named log in only from the addresses named |
| GM command log | BUILT | `[gm] log`: every GM console line (`0x00F1`) in an event, with the account, the character and the address. Whether the server ran it is not read |
| GM command permissions | BUILT | `[gm] accounts` (only these may send commands), `blocked_commands` (nobody may), `[[gm.limited]]` (helpers held to a list of commands). A second lock: the server's own GM list still decides who is a GM. A refused line is dropped and the sender is not told |
| Event schedule: rate events ("double experience this weekend"), maintenance and notices planned ahead, once or repeating, with warnings before the start, undone by themselves at the end | BUILT | the Schedule page and `/api/v1/schedule`, kept in `schedule.json`. A rate event keeps the rules as they were and puts them back; maintenance it started ends with it; a start more than an hour late is recorded as missed, not made up; two plans on the same rule do not run at once. Rates and notices go through the game server's control API (`[control]`) |
| Automations ("conditionals"): when an event happens, perhaps a number of times for the same address, account or character, do something: a notice, a kick, a mute, a ban, an alert | BUILT | the Automations page and `/api/v1/automations`, with recipes (mute chat spammers, ban password guessers, tell staff about refused GM commands, greet characters). Signed with the rule's name in the audit trail; an automation's own doing never sets one off; all together at most 30 actions a minute. Game events such as kills and trades come with OpenSRO's round 921 (PROPOSED there) |
| Rankings, unique and plus notices | PROPOSED | need game events the server does not report yet |
| Discord and other integrations | via the API | the event stream is made for this |
| Character names | BUILT | read when a character enters the world (`0x7001`, `0x0020`); shown on the players page, in events and in the chat log; kick by character |
| Chat log | BUILT | `[chat] log`, and `log_private` for whispers, party, guild, union and academy; `/chat`, the panel's Chat page, and `[log] chat_file`. Off unless asked for |
| Chat word filter and length limit | BUILT | `[chat] blocked_words`, `max_chars`: a line that breaks them is dropped. Plain substring matching, so it is easily got around; OpenSRO's server has its own abuse filter for names (`OPENSRO_ABUSE_FILTER`) |
| Repeated lines dropped | BUILT | `[chat] repeat = { limit, window_secs }`: one connection gets the same line through at most `limit` times in the window; compared without regard to case or spaces. Counted per connection, so a reconnect starts again (DECIDED: the connection limits are what make reconnecting cost something). A changed letter makes a different line: this stops pasting, not a determined advertiser |
| Lines with a web address dropped | BUILT | `[chat] block_links`, with `allowed_links` for your own site. A plain reading: `http://`, `https://`, `www.`, or a dotted name with a common ending (the list is in `chat.rs`; DECIDED, not measured). An address written to dodge it (`site dot com`) gets through, and the word list is the tool for that |
| Mute by account or character | BUILT | timed or until lifted, kept across restarts. The line is dropped and the sender is not told (DECIDED: the filter does not write frames into a running game stream) |
| Chat spam limit | BUILT | an `[[opcode]]` `rate` on `0x00A5` and `0x00A8` |
| Level requirement and cooldown for global chat | SERVER | `[server] global_chat_min_level`, `global_chat_delay_secs` |

## Client and branding

| Feature | State | Notes |
| --- | --- | --- |
| Login screen theme (intro, music, logo, copyright, bands) | BUILT | `[theme]`, answered by the filter |
| Custom assets delivered to every client | BUILT | `[packs]`: named before login, downloaded, verified by size and SHA-256 |
| Assets updated automatically from the operator's own host | BUILT | a changed pack has a new hash; clients fetch it at next login |
| Server address in the client | client side | set where the client is built or configured; not a filter function |
| Editing items, icons, NPCs, art from the panel | PROPOSED | packs are built with OpenSRO's `pk3pack` today |
| Client-side protection modules | not planned | the filter does not ship code into players' machines |

## What is deliberately different

- **Open.** No licence server, no connection cap by subscription, no packed
  binary. The code that sits in front of your server can be read.
- **Not required.** Remove it and the server still runs.
- **No fake numbers.** The filter does not offer an inflated player count.
- **Honest limits.** A device or HWID limit is enforced on whatever identity
  the client reports, so a modified client can evade it. When it exists here
  it will be described as that.

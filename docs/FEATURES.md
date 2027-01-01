# Features: what filters offer, and where each stands here

This list is drawn from how filters for this game are publicly described: their
feature lists, forum threads and operators' requests. It describes what they
do, not how; nothing here was taken from their code.

- **BUILT**: in this repository, with tests.
- **SERVER**: already a setting of TrueSRO's server; the filter's `[server]`
  table writes it out (applied when the server starts).
- **NEEDS TRUESRO**: cannot be done by a proxy alone; what the server would
  have to offer is in `TRUESRO_INTEGRATION.md`.
- **WITHDRAWN**: was built, and taken out when the server came to do it better.
- **PROPOSED**: not built. Most need the meaning of game messages, which the
  filter learns only from TrueSRO's protocol documents.
- **CLIENT**: belongs in the game client, not in a filter or the server.
- **DECLINED**: will not be offered, with the reason.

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
| Connections per address | BUILT | `[gate] max_per_ip`; shared addresses (a net cafe) their own: `shared`, `shared_max_per_ip` |
| Accounts per address | BUILT / SERVER | `[accounts] max_per_ip` in the filter; `max_users_per_ip` in the server (needs `proxy_header` and the server's `-proxy-trusted`, or it sees only the filter's address) |
| Logins per account | BUILT | `[accounts] max_sessions`; the player is shown "already connected" |
| Server capacity | SERVER / BUILT | `max_players` in the server, `max_connections` in the filter |
| HWID / PC limit | SERVER | TrueSRO's client sends a device id before login (`0x000B`, TrueSRO's `docs/protocol/device_id.md`) and the server limits accounts per device (`TRUESRO_MAX_ACCOUNTS_PER_DEVICE`) and bans devices itself; `[server] max_accounts_per_device` and `require_device_id` set them. The id is made by the client, so a modified client can change it. The filter lets the message through and shows a 12-character tag of the id per connection and login (BUILT), so several accounts on one installed client can be seen |
| Per-activity limits (per address or device in a job, fortress war, arena) | PROPOSED | needs game meaning and, for devices, the above |
| Login attempts before a block | SERVER / BUILT | per account in the server: `login_failure_tolerance`, `login_failure_block_min`. Per address in the filter: `[accounts.login_failures]` bans an address after repeated wrong passwords across any accounts; and a login `rate` |

## Rates and game settings

| Feature | State | Notes |
| --- | --- | --- |
| Experience rate | SERVER | `exp_ratio`, `exp_ratio_party`; 100-100000 (1x to 1000x) |
| Skill point rate | SERVER | `sp_ratio`, `sp_ratio_party`; left out, they follow the experience rates |
| Gold rate | SERVER | `drop_gold_ratio`, 100-100000 |
| Drop rate | SERVER | `drop_item_ratio`, 100-100000. The server applies it to what monsters drop by their level, for which it needs its drop tables (`-drops-dir`) |
| Level needed for global chat, exchange, a stall, party matching, forming a party | SERVER | `global_chat_min_level`, `exchange_min_level`, `stall_min_level`, `party_match_min_level`, `party_create_min_level` |
| Delay between global messages, exchange requests, stalls | SERVER | `global_chat_delay_secs`, `exchange_delay_secs`, `stall_delay_secs` |
| Logout countdown | SERVER | `logout_secs`, `logout_trade_secs` |
| Cooldown on any other action | BUILT | `[[opcode]] cooldown_secs` on the action's opcode, per connection; what comes too soon is dropped and the player is not told. Fits actions with an opcode of their own (party create `0x7060`, party invite `0x7062`: `server/internal/session/party.go`). It cannot single out one kind of item operation: buying, selling and moving items share `0x7034` (`server/internal/session/itemop.go`), so an item-mall cooldown is NEEDS TRUESRO |
| Block a skill or a job in the filter | WITHDRAWN | the filter once dropped requests to use a listed skill (`0x0072`) or join a listed job (`0x70E1`) itself, without an answer to the player. The game server does it properly since TrueSRO v0.1.684 (the row below), so `[game]` is gone; a file that still has it is refused with a pointer to the server's settings |
| Block a skill, an item or a job, the server's way | SERVER | TrueSRO v0.1.684 (round 913): `blocked_skills`, `blocked_items` (ids or code names; a skill's whole group), `blocked_jobs`, refused with the server's own answer so the player is told why; learning a blocked skill is refused too, and a character already in a closed job cannot put its suit on (TrueSRO `docs/CONTROL_API.md`, "The settings fields"). Set from the panel's Game server page; each refusal is in Activity with what was refused |
| Job limit per address or device | SERVER | TrueSRO v0.1.684: `max_jobs_per_ip`, `max_jobs_per_device` count characters wearing a job suit and refuse the next suit; joining is not limited, nobody already over is stripped, GM accounts are exempt (same source). Set from the Game server page |
| Plus cap, level cap | SERVER | `max_plus` (0-250), `level_cap` |
| Inventory size, starting silk, GM accounts, inspection mode, PK, free teleport | SERVER | |
| Any other `TRUESRO_*` setting | SERVER | `[server.env]` |
| Changing these without a restart | BUILT | the panel's Game server page and `/api/v1/server/settings`, passed on to TrueSRO's control API (`[control]`); the server applies a change at once |
| Gifts for new players | BUILT | Game server → Gifts for new players: silk for a new account, gold and items for a new character, with a switch. The server checks the items. |
| Stack limits by category | BUILT | Game server → Stack sizes sets or clears one category at a time. Unchanged categories retain the server's per-item limits. |
| Equipment durability | BUILT | Game server → Durability controls combat wear and new reinforcement flaws when TrueSRO offers `durability_enabled` (TrueSRO `docs/CONTROL_API.md`). |
| Operator world and dungeon maps with floor selection, pan, zoom, follow and filters | BUILT | Optional local `[assets]` PK2/PK3 folder. Players use TrueSRO round 927 local positions. Mob display is off by default and needs the separate `monsters.read` capability. |
| Weather on or off, seasonal decorations on, off or scheduled by set, minimap button slots | BUILT | Game server page when offered by TrueSRO (`weather_enabled`, `seasonal_decorations`, `minimap_buttons`, TrueSRO's `docs/CONTROL_API.md`). The server runs the schedules. |
| Which connections are declared bots, and of what kind, on the Players page and in the session list; each declaration and the server's answer in Activity | BUILT | Read from the bot hello and the server's answer as they pass (`docs/protocol/bot_hello.md`). The filter decides nothing here, and a bot that hides is not detected |
| Bot policy: declared bots allowed, only the client's built-in bot, or refused; declared bots per address | BUILT | TrueSRO's rules (`bot_policy`, `max_bots_per_ip`, round 907, `docs/protocol/bot_hello.md`), set from the Game server page on a server that has them. It governs bots that declare themselves; it does not detect one that hides |
| Notices now and on a schedule, a welcome line | BUILT | the same way: `/api/v1/server/notice`, `/notices/schedule`, the `welcome_text` rule. The server sends them; the filter writes nothing into a game stream |
| Ban, mute, kick in the game by character, account or PC | BUILT | the same way: `/api/v1/server/ban`, `/mute`, `/kick`. The game's own punishments: the player is told |
| Guild and union limits | PROPOSED | belong in the server's rules; the filter could only refuse messages |

## Management

| Feature | State | Notes |
| --- | --- | --- |
| Live session list with account names | BUILT | |
| Long lists in pages, searched and sorted by the filter | BUILT | 50, 100 or 250 rows; `docs/API.md`, "Pages of a long list". Characters, guilds and regions come in the game server's own order |
| Character and guild inspection | BUILT | Optional equipment preview with Seal effects and enhancement glows, item and buff icons, tooltips, inventory (32 slots per page), pet bags (28), account and guild storage (30). Uses local archives and TrueSRO's protected reads. |
| Each character's level and zone in the session list and on its account's page | BUILT | from the game server's `GET /v1/players` (TrueSRO's `docs/CONTROL_API.md`) with `[control]`, joined by character name; without it the columns are not shown |
| Alerts to Discord or any webhook: bans, mutes, kicks, GM commands, what the game server reports, or any kinds of event you name | BUILT | `[[alert]]`; events are gathered into at most one post every few seconds; the webhook's address is read from a file and never logged or shown; mentions are switched off, since names and chat are what players typed. A failed post is dropped, not queued |
| Audit trail: who banned, muted, kicked, reloaded or changed a server rule, and when | BUILT | the newest 1,000 operator actions, apart from the event list and kept across a restart (`audit.json` in the state directory); `GET /api/v1/audit` and its own page |
| Opcodes shown by name in the traffic list and in violations | BUILT | the names TrueSRO's server code gives them, 540 of them (`tools/opcode_names.py` writes the table from its `Op` constants; the table's head says from which commit). An opcode TrueSRO does not name is shown by number |
| A page per account: its connections, characters, addresses, devices, ban and mutes, recent activity and chat, with kick, mute and ban on it | BUILT | `GET /api/v1/accounts/{name}`; activity and chat from the lists in memory, so only as far back as they reach; where it played from from the players' records |
| Characters, their items and storage; guilds, their members and storage; unions; online or offline, searchable | BUILT | the Characters and Guilds pages, from TrueSRO's round 923 reads (v0.1.692, its `docs/CONTROL_API.md` "Reads"), shown only when `GET /v1/capabilities` says the server offers them |
| Change a character (level, experience, skill points, gold, stat points, send to town), give into and take out of bags and storage, change, hand over and disband guilds, manage unions | BUILT | from the panel's character and guild pages, through TrueSRO's round 924 writes (v0.1.694, its `docs/CONTROL_API.md` "Writes"); the destructive groups are the server's to turn on, and the Game server page has the switches |
| Player records: every account's addresses, PCs and characters with first and last seen, kept across restarts; search everyone who has played, online or not, by name, character, address or PC | BUILT | `[state] remember_players`, `remember_days` (180 by default); `players.json`; `GET /api/v1/records` and the Players page's *Everyone* view. Only what passes through the filter: logins and characters entering the world |
| Alt detection: the other accounts that used the same PC or address | BUILT | on each account's page, a shared PC first. The filter shows; a person decides. A shared address may be a household, a cafe or a changed address |
| Kick | BUILT | one connection, or every connection of an account |
| Accounts logged in, with their connections and addresses | BUILT | `/accounts` |
| Maintenance mode | BUILT | a switch in the panel and the API, kept across restarts: players' logins are refused with the game's "server under inspection" answer, staff (`[accounts] maintenance_accounts`, the gate's allow list) still log in, and players online can be disconnected when it is turned on. The server is not restarted |
| Events file | BUILT | `[log] events_file`: every event as a line of JSON, rotated at `events_max_mb` with one old file kept |
| Game log: trades, stall sales, plus, levels, uniques, kills, grants, operators' changes, GM commands, refusals, kept for weeks and searched by character, account, kind, text and day, with a CSV download | BUILT | the Game log page and `GET /api/v1/gamelog`; a file a UTC day in `state/gamelog/`, kept `[log] game_days` (default 90, DECIDED, not measured). The game's events come from TrueSRO's event feed (round 921 on) |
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
| Automations ("conditionals"): when an event happens, perhaps a number of times for the same address, account or character, do something: a notice, a kick, a mute, a ban, an alert | BUILT | the Automations page and `/api/v1/automations`, with recipes (mute chat spammers, ban password guessers, tell staff about refused GM commands, greet characters). Signed with the rule's name in the audit trail; an automation's own doing never sets one off; all together at most 30 actions a minute. Game events such as kills and trades come with TrueSRO's round 921 (PROPOSED there) |
| Unique, plus, level and PvP notices; rewards for them | BUILT | TrueSRO v0.1.690 reports them (round 921); the filter shows them in Activity under Game and offers them to automations, which can announce them, message the player, or give silk or an item (recipes: reward unique kills, announce high plus, congratulate milestone levels) |
| Give or take silk, give items, message a player | BUILT | from an account's page and from automations, through TrueSRO's `POST /v1/silk`, `/v1/items`, `/v1/message` (round 921), each with a `request_id` so it is given once. Taking items, gold, levels and the rest: TrueSRO round 924 (PROPOSED there) |
| Rankings | BUILT | unique kills, player kills (job and guild war apart), deaths, highest plus, stall sales: counted from the game server's events (TrueSRO round 921), kept across restarts, started over by an admin. `GET /api/v1/rankings` |
| Unique tracker: which uniques stand, where, who killed each last | BUILT | from `unique_spawned` and `unique_killed` (TrueSRO round 921); the Rankings page's "Uniques now", `GET /api/v1/uniques` |
| Reward everyone online: silk or an item, from a level, one per PC, address or account | BUILT | `POST /api/v1/handout` and the Game server page, through TrueSRO's grants (round 921); a preview first, and given once per player per hand-out |
| Website feed: online count and chart, rankings, unique status, what is planned | BUILT | a `site` token reads `/api/v1/site/*` only, with no account, address, PC or answer in it; the website's backend calls the filter |
| A character's title, berserk, job suit, murder record, PvP state and buffs | BUILT | the character page and a State column on Players, from TrueSRO round 931 (`GET /v1/characters/{name}`, `/v1/players`, v0.1.699); what the server does not keep for a character out of the world is `null` there and not shown |
| Lists to a spreadsheet | BUILT | **Download CSV** under the panel's lists (players, accounts, bans, mutes, characters, guilds, unions, rankings, uniques, traffic) and on the Game log; made in the browser from what is shown, a cell that would be a formula quoted |
| Chat games: trivia, guess the number, a lottery, with prizes | BUILT | the Chat games page and `/api/v1/chatgames`: asked by notice, answered in the public chat, prizes through TrueSRO's grants (round 921), each given once; started by hand or planned on the Schedule. One game at a time |
| Planned hand-outs: the same, at a set time, once or repeating | BUILT | a `handout` plan on the Schedule page; each run is its own hand-out, under an id from the plan and the run, so a run is given once per player |
| Discord and other integrations | via the API | the event stream is made for this |
| Character names | BUILT | read when a character enters the world (`0x7001`, `0x0020`); shown on the players page, in events and in the chat log; kick by character |
| Chat log | BUILT | `[chat] log`, and `log_private` for whispers, party, guild, union and academy; `/chat`, the panel's Chat page, and `[log] chat_file`. Off unless asked for |
| Chat word filter and length limit | BUILT | `[chat] blocked_words`, `max_chars`: a line that breaks them is dropped. Plain substring matching, so it is easily got around; TrueSRO's server has its own abuse filter for names (`TRUESRO_ABUSE_FILTER`) |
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
| Releases of the whole game for the launcher | BUILT | `[releases]`: files added in the panel or from a folder on the machine, a version set by hand or counted up, signed with the operator's OpenPGP key, published in one step; players download only the pieces that changed; the release before is deleted after a time of grace |
| The host for launchers | BUILT | a port of its own (443 with a certificate, 15781 without), HTTPS, mTLS, limits per address; or any web server with the folder `releases/host` |
| Notices in the launcher | BUILT | written, ordered and previewed in the panel, signed, published without a new release |
| Designing the launcher in the panel | BUILT | its window as players see it: parts are dragged, resized, added and changed, with own pictures, fonts and texts by language; begins from OpenLauncher's own look or from the launcher in the operator's client |
| Building the launcher in the panel | BUILT | one file for Windows or Linux, or an app for macOS, that knows the address, the key and the look; it goes into the next release, so players' launchers renew themselves |
| OpenLauncher's programs fetched by the panel | BUILT | one button; their signed list is checked, and an older version is refused |
| The game's start window | BUILT | pictures, size and pace set in the panel, sent with the release |
| Server address in the client | client side | set where the client is built or configured; not a filter function |
| Editing items, icons, NPCs, art from the panel | PROPOSED | packs are built with TrueSRO's `pk3pack` today |
| Client-side protection modules | not planned | the filter does not ship code into players' machines |

## The full checklist

Every line of a feature list operators pointed to as the bar (gathered
2026-12-15), with where each stands. "Hook" means the generic thing TrueSRO's
server would offer so that this filter, or another, can do it; the hooks are
proposed to TrueSRO, which decides their shape. The server's runtime settings
named here are in TrueSRO's `docs/CONTROL_API.md` ("The settings fields", as
of v0.1.689).

### Logging in

| Feature | State | Notes |
| --- | --- | --- |
| Server name in the server list | SERVER | `server_name` (TrueSRO round 936), on the Game server page; the filter does not rewrite the list it forwards |
| Most players online | SERVER / BUILT | `max_players`; `[gate] max_connections` |
| Fake players | DECLINED | an inflated count misleads players (see below) |
| Captcha on or off | NEEDS TRUESRO | TrueSRO's login asks no image code (its `docs/CONTROL_API.md`, round 936: `capabilities.login.captcha` is `false`); a proxy cannot add one |
| Clientless clients | SERVER / BUILT | `bot_policy` for bots that declare themselves; one that hides is not detected |
| Accounts left out of the limits | BUILT | staff are spared maintenance and automations; shared addresses (a net cafe, a school) have their own per-address limits: `[gate] shared`, `shared_max_per_ip`, `[accounts] shared_max_per_ip`, also on the Settings page. The server's own limits (`max_users_per_ip`, per PC) are not changed by it, and wrong passwords from a shared address still count toward its ban |

### Delays and cooldowns

| Feature | State | Notes |
| --- | --- | --- |
| Global chat, stall, exchange | SERVER | `global_chat_delay_seconds`, `stall_delay_seconds`, `exchange_delay_seconds` |
| Restart and logout | SERVER | `logout_seconds`, `logout_trade_seconds` |
| Reverse return scroll, resurrection scroll, berserk | NEEDS TRUESRO | hook: a cooldown on an action or item; the scoped rules below refuse, they have no cooldown |

### Limits in the game

| Feature | State | Notes |
| --- | --- | --- |
| Most plus | SERVER | `max_plus` |
| Most plus on devil spirits, guild members, union guilds | NEEDS TRUESRO | hook: caps as settings |
| Level for global chat, a stall | SERVER | `global_chat_min_level`, `stall_min_level` |
| Level for battle arena, capture the flag, reverse scroll, resurrection scroll | NEEDS TRUESRO | hook: a level minimum; the scoped rules have none |

### Rules by place and by situation

TrueSRO's scoped rules (round 934, v0.1.701; its `docs/CONTROL_API.md`,
"Scoped rules") refuse a skill's use, an item's use, or an action (exchange,
trade goods, stall, party, striking a player) only **where** a rule holds:
named regions, zones or instance worlds, in a town or out of one, in a job
suit or out of one. The first rule that fits answers; GMs are not exempt. The
panel edits them on the Game server page, **Refused by place**, and each
refusal is in Activity and the game log with the rule's name and where the
character stood.

| Feature | State | Notes |
| --- | --- | --- |
| Skills blocked everywhere | SERVER | `blocked_skills` |
| Skills blocked in a job suit, a region, a zone, a dungeon, in or out of town | SERVER | `rules` (round 934); a skill stands for its whole group, its use is refused |
| Skills blocked in fortress war, the battle arena, capture the flag | NEEDS TRUESRO | TrueSRO runs none of these modes yet; its rules refuse those scopes by name |
| Safe towns (no PvP), no PvP in a region or a job suit | SERVER | `rules`, action `pk`: every strike on a player, their pet or transport |
| In a job: reverse scroll, resurrection scroll, premium scrolls | SERVER | `rules`, by item, `job_mode: true` |
| In a job: berserk, trace, pet riding | SERVER | `rules`, actions `berserk`, `trace`, `ride` (TrueSRO round 940, v0.1.707), `job_mode: true` |
| In fortress war: anything | NEEDS TRUESRO | TrueSRO has no fortress war (`server/internal/siege` is not built) |
| By region: party, skills, scrolls, exchange, stall, trade goods | SERVER | `rules`, `where.regions` or `zones` |
| By region: berserk, restart, exit | SERVER | `rules`, actions `berserk`, `restart`, `exit` (round 940); exit refuses only the countdown, closing the game always works |
| Stall and scrolls outside town | SERVER | `rules`, `town: false` (needs the server's town table) |
| Drops in town, alchemy by place | SERVER | `rules`, actions `drop` (items and gold) and `alchemy` (starting any operation), round 940 |
| Berserk while riding, a duel, buying through the stall network | NEEDS TRUESRO | a rule cannot name a state such as riding; TrueSRO handles no duel or stall-network buy as a request of its own (its `docs/CONTROL_API.md`, round 940) |
| Academy: create, invite, join, ban, leave | NEEDS TRUESRO | hook: academy actions in the same rules |
| Teleports closed at set hours, from or to a place | SERVER | `rules` with teleport actions, `to` and `when` (TrueSRO round 936, v0.1.703): gates and teleport NPCs, walking into a cave, return scrolls, portals, recalls; on the Game server page |
| Teleports only for thieves, hunters or traders | SERVER | a teleport rule with `where.job_mode: false` refuses those not in a suit (any suit; a rule cannot name one job) |
| Any rule only at some hours or days | SERVER | `rules`, `when` (the server's local clock) |
| Regions: town, fights allowed, who is there, which rules hold | BUILT | the panel's Regions page, from TrueSRO's `GET /v1/regions` (round 936) |
| PvP cape put on by region; names, titles and guilds hidden in a region | NEEDS TRUESRO | hook: region settings |

### PC and address limits

| Feature | State | Notes |
| --- | --- | --- |
| Connections per address | BUILT | `[gate] max_per_ip`, `[accounts] max_per_ip` |
| Accounts per PC | SERVER | `max_accounts_per_device` |
| Job suits per address or PC | SERVER | `max_jobs_per_ip`, `max_jobs_per_device` |
| Battle arena, capture the flag, fortress war, a region: per PC | NEEDS TRUESRO | a count per PC in a scope; the scoped rules refuse, they do not count |
| Block by PC or address | BUILT / SERVER | address bans here; device bans in the server (`/devban`, `POST /v1/ban`), from the panel |

### Rewards

| Feature | State | Notes |
| --- | --- | --- |
| Silk per hour: on or off, level minimum, how often, how much | BUILT | `[silk_per_hour]`, on the Settings page: the player list (`GET /v1/players`) read once a minute, time in the game counted per account and paid through `POST /v1/silk` (round 921) with a request id per account and minute, so a retry never pays twice; one earner per PC, per address or per account; bots left out unless asked. The count is in memory: a restart of the filter starts it again |
| Rewards for capture the flag kills and wins, battle arena results by mode | NEEDS TRUESRO | TrueSRO runs neither mode yet (its `docs/CONTROL_API.md`, round 931: "not built, so not in the feed"); once it does and sends their results as events, an automation gives the reward, as it already can for unique kills, levels and plus |

### Chat

| Feature | State | Notes |
| --- | --- | --- |
| Word filter | BUILT | `[chat] blocked_words`, links, repeats |
| Global chat colors | NEEDS TRUESRO / CLIENT | the server would carry a color and the client show it |

### GM

| Feature | State | Notes |
| --- | --- | --- |
| GM login by address only | BUILT | `[[accounts.restricted]]` |
| GM commands on or off, one by one; commands such as `makeitem` limited | BUILT | `[gm]` |

### The client's interface

Title manager, unique status, event times, name changer, custom titles,
global item links, kill counters, name, title and notice colors, character
icons, AFK bubbles, item comparison, Discord presence, unique target, website,
Facebook and Discord buttons: **CLIENT**. What they show can come from the
server or this filter (the events and the API); drawing it is the client's.

Some of it the filter shows itself, in windows the stock client draws
through TrueSRO's UI hook (`docs/TRUESRO_INTEGRATION.md`, section 8):

| Feature | State | Notes |
| --- | --- | --- |
| Event register | BUILT | With the UI hook, players browse scheduled chat games, see the current round, prize and results, and enter a live lottery. Trivia and number answers still use public chat. Match registration awaits support for those modes in TrueSRO. |
| Unique kill history | BUILT | The latest 100 deaths with character, party credit, time and zone in the game, panel and website feed. No backfill. |
| Unique status and event times, in the game | BUILT | `[ingame]`: the menu's **Uniques and events** window. Needs TrueSRO v0.1.717 (round 949) and its client |
| Rankings and a player's own kill counters, in the game | BUILT | `[ingame]`: the **Rankings** window |
| Title manager, in the game | BUILT | `[[ingame.title]]`: titles earned by the rankings' counts, put on and taken off by the player (the game's custom title, TrueSRO round 944) |
| Auto-equip, in the game | BUILT | `[ingame.auto_equip]`: a button that dresses the player in Seal gear for its level, and upgrades that gear after a teleport. Needs TrueSRO v0.1.852 (round 1181) and its client. With TrueSRO v0.1.859, higher-degree gear stays on and the button disappears after the final set. |
| Name changer, in the game | BUILT | `[ingame.rename]`: a new name for a price in silk, through TrueSRO's rename (round 950); the price is given back when the name is refused |

### The game server

| Feature | State | Notes |
| --- | --- | --- |
| Highest character level | SERVER | `level_cap` |
| Highest pet level, Chinese and European mastery level, grab pet inventory size, astral stone item levels, PK level minimum, job NPCs on or off, quest event messages | NEEDS TRUESRO | hook: settings |
| A crash fix for null object instances | not needed | a fix for another server's bug, not TrueSRO's |
| Instant changes to a character: items, gold, skill points, experience, stat points, level, send to town or to another character or a unique | BUILT | TrueSRO rounds 921 and 924 (`/v1/items`, `/v1/silk`, `PATCH /v1/characters/{name}`); the character page |
| Instant changes to a character: title level and custom title, murder record, clearing a murderer or an assaulter, berserk orbs, ending one buff or all | BUILT | TrueSRO round 944 (v0.1.709, `PATCH /v1/characters/{name}`); the character page's **Change…** and its Buffs table. Buffs and the PvP state only for a character in the world |
| Instant changes to a character: reload, damage | NEEDS TRUESRO | hook: more fields on `PATCH /v1/characters/{name}` |
| Monsters spawned near players or at a position | NEEDS TRUESRO | hook: a spawn route |
| Many players over a few connections to the server | BUILT | `shared_links` on a listener whose server is behind a Unix socket; the protocol is in TrueSRO's `docs/protocol/proxy_link.md` (v0.1.894). Off by default |

## What is deliberately different
- **Open.** No licence server, no connection cap by subscription, no packed
  binary. The code that sits in front of your server can be read.
- **Not required.** Remove it and the server still runs.
- **No fake numbers.** The filter does not offer an inflated player count.
- **Honest limits.** A device or HWID limit is enforced on whatever identity
  the client reports, so a modified client can evade it. When it exists here
  it will be described as that.

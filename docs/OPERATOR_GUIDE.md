# Running OpenFilter

For the person who runs a server. It goes through setting the filter up once,
then each page of the panel, then the things you will actually be asked to do
at two in the morning. Where another document has the detail, this one points
at it instead of repeating it.

Everything described here is in the code and tested unless it says otherwise.

## What it is

The filter is a program that sits between your players and the game server.
Players connect to the filter; the filter connects to the server. Every
message a player sends passes through it, and it can refuse a connection, drop
a message, or end a connection before the server ever sees them. Messages it
lets through reach the server exactly as they were sent.

The server does not need it. Stop the filter, point players back at the
server's own port, and everything works as before.

Two things follow from where it sits:

- It knows what is on the wire: addresses, logins, chat, which kind of message
  is being sent and how often.
- It does not know what the server knows: a character's level, what is in a
  bag, who is wearing a job suit. Rules that need those belong to the server,
  and the panel's **Game server** page changes them there.

## Setting up

1. **Build it and make a configuration.**

   ```sh
   cargo build --release
   cp openfilter.example.toml openfilter.toml
   ```

   The example file explains every setting beside it. You can leave almost all
   of it alone to begin with.

2. **Make yourself a token.** The panel and the API take a token, not a
   password.

   ```sh
   ./target/release/openfilter token owner
   ```

   It prints the token once and a few lines to paste under `[admin]` in the
   file. Keep the token like a password; the file only holds its hash. Make a
   second one with `role = "read"` for anyone who should look but not touch.

3. **Put the server behind it.** Give the game server an address only the
   filter can reach (`127.0.0.1:15778`, say), and let the filter listen where
   players connect:

   ```toml
   [[listener]]
   name = "game"
   bind = "0.0.0.0:15779"
   upstream = "127.0.0.1:15778"
   ```

   If the server's port stays open to the world, players can walk around the
   filter. Close it in the firewall.

   **A full server on the same machine:** use a Unix socket. Start TrueSRO
   v0.1.869 or later with `-proxy-socket /path/to/game.sock`, as the same user
   as the filter, and set `upstream = "unix:/path/to/game.sock"` with
   `proxy_header = true`. On macOS, local TCP gave out at about 200,000 small
   messages a second (measured); the socket carried 300,000 without a delay.

   With thousands of players, add `shared_links = 4` (TrueSRO v0.1.894 or
   later): all players then share four connections to the server, which costs
   both programs less. A slow player holds up nobody else, but if one of the
   connections breaks, every player on it is disconnected. An older server
   does not know them; the filter says so in its log and opens a connection
   for each player, as without the setting.

4. **Check, then run.**

   ```sh
   ./target/release/openfilter check     # says what the file means, in words
   ./target/release/openfilter run
   ```

   `check` refuses a file with a mistake in it and says where. It is worth
   running after every edit by hand.

5. **Let the server see players' real addresses.** Behind the filter the
   server sees the filter's address for everyone, so its own per-address limit
   and its logs stop meaning anything. `proxy_header = true` on the listener
   fixes that, together with `-proxy-trusted` on the server. The two must be
   switched on in one step or nobody can log in; the steps are in
   [TRUESRO_INTEGRATION.md](TRUESRO_INTEGRATION.md), "Read PROXY protocol v2".

6. **Connect the Game server page** (optional). With `[control]` set, the
   panel can change the server's rates and rules while it runs, send notices,
   and ban by character or PC. The example file says how, above `[control]`.

Run it as a service so it comes back after a reboot. It stops cleanly on the
usual signal: bans and history are written out first.

## Opening the panel

The panel is at the address in `[admin] listen`: `http://127.0.0.1:15790/` by
default, on the machine the filter runs on. Paste your token to sign in. The
token is kept for that browser tab only; closing the tab signs you out.

From another machine, do not open the port to the internet. Tunnel to it
(`ssh -L 15790:127.0.0.1:15790 your-server`) or put it behind a VPN or a
reverse proxy that does its own sign-in. The panel speaks plain HTTP.
[SECURITY.md](SECURITY.md) has the whole picture.

## The pages

The lists of players, accounts, bans, mutes, characters, guilds, unions,
rankings, uniques and traffic have **Download CSV** under them: the list as
shown, filtered and sorted, for a spreadsheet.

### Overview

How things stand: who is online, how many were turned away, and two charts.
**Coming up** lists the chat game being played and the next four plans from
the Schedule (what is running now, then what starts soonest); it is hidden
when nothing is planned.
The upper chart is connections and logged-in accounts; the lower is trouble
(connections refused at the door, messages refused, failed logins). The
buttons above them choose 1 hour to 30 days. Up to a day the charts are a
point a minute; beyond that, a point an hour. The time the filter was not
running is simply missing.

**Refused at the door** and **Violations** say why. **Most trouble from**
lists the addresses behind it over the last day, with a button to ban each.
That table starts again when the filter restarts.

**Maintenance** closes the door to logins while the server keeps running.
Players see the game's own "server under inspection" message. Accounts you
name in `maintenance_accounts` still get in, so you can test before reopening.
"Turn on and disconnect players" also ends the connections that are open.

### Character and storage inspection

**BUILT** — Open a character, or an account with one active character.
Drag the preview or press the left and right arrow keys to turn it. Use plus
and minus to zoom, and Home or double-click to reset. Hover, tap or focus any
item for its tooltip. Switch tabs for the bag, each pet and shared account
storage. A guild has its own storage view. The tables below retain the usual
operator actions.

The grids follow the game's slot order from left to right, then top to
bottom. Account and guild storage have 30 slots per page (6 × 5), character
inventory has 32 (4 × 8) and pet bags have 28 (7 × 4). A lock marks a cell
beyond the available capacity on the last page.

Use the same `[assets]` directory as the world map. Supply your own matching
Media and Data archives (PK2 or PK3), including any overlay packs used by
your client. Reload after changing them. Keep this directory private and
separate from `[packs]`. Nothing needs to be extracted. OpenFilter ships no
artwork. The inspector reads local files only and sends the rendered icons,
visible meshes, textures and animation frames to the authenticated operator's browser.

For Seal effects, add the matching `Particles.pk2` or `Particles.pk3` alongside
Media and Data, then reload. Weapons and shields use the effects listed in
Media's `resinfo/itemrare.txt` even at +0. Higher enhancements can add effects
from `itemoptionefp.txt`. A missing particle archive leaves the character and
its enhancement glow visible. Reduced motion shows a still frame.

Character previews need TrueSRO server v0.1.857 or later and `[control]`
with `characters.read` and `items.read`. Storage follows the existing control
permissions. The model uses the inventory pose with neutral lighting. It
does not follow weather, transformations or combat animations. Browsers
without WebGL 2 can use the grids. Missing model data leaves the normal
tables in place. A missing individual icon shows the record number instead.

### World map

**BUILT** — Put your own archives in a directory readable by the OpenFilter process.
Add this top-level table in `openfilter.toml` and use **Settings → Reload the configuration file**.

```toml
[assets]
dir = "assets"
```

A relative path starts beside the configuration file. An absolute path also works,
including a Windows literal such as `dir = 'D:\Game'`. Use a trusted folder.
OpenFilter scans just that directory, reads the archives in place and never serves
the files through this setting. Keep it separate from the public client packs folder.
Only the file can set this path. Settings reports how many tiles were indexed.

The map becomes available as soon as the scan finds a decodable field or dungeon tile.
Normally these are in Media.pk2 under `minimap`. Missing or unreadable files leave
the rest of the filter running. Reload after adding, replacing or removing archives.
PK2 files load first, then PK3 files in case-insensitive filename order. Later readable
tiles override earlier ones. A PK3 can use `minimap/`, `media/minimap/` or
`media.pk2/minimap/` with names like `18x42.ddj` or `18x42.png`.

Drag or use the arrow keys to pan. Scroll over a point to zoom, or use + and −.
Home fits the current map or floor. With `[control]` set, blue circles
show players. Filter by character, zone or declared bot status. Pick a player to
follow the yellow marker. Panning stops following. Turn on **Mobs** for orange
squares, then choose a rank or search by name or code. A comma separates alternative
search terms. Point at a marker for its name and position.

Live reads run about every three seconds while the page is visible. Mob reads start
only when checked and require a server advertising `monsters.read`. A missing
capability only disables those controls. Players need the region-local positions
added in TrueSRO round 927. The unmapped count covers positions without enough information to place a marker.

**Dungeons** — Pick a dungeon in **Map** and a level in **Floor**. Use **Back to world**
to return to the field. Point at open ground to read coordinates. Following a player
changes maps automatically when the next position identifies a floor. The player
count distinguishes the selected floor from other maps. Mob snapshots cover the field only.

The selectors appear when there are readable tiles under
`minimap_d/<folder>/<floor>_<column>x<row>.ddj` in Media.pk2 or a PK3 overlay.
The media tables connect artwork to region IDs. For stacked floors sharing a
region, put your own Data.pk2 alongside Media.pk2 and reload. OpenFilter uses
the enabled dungeon definitions, room bounds and player height to identify the
floor. An unresolved player stays unmapped. You can browse artwork even when
the server has no matching region.

### Players

Everyone connected, by connection or by account. Search by account, character
or address. From here you can kick a connection or an account, or ban.
**Everyone** searches every account the filter remembers, online or not: by
account or character name, by address (`198.51.100.` finds the range) or by
PC tag.

With `[control]` set, each character's **Level** and **Where** (its zone)
come from the game server; hover over the zone for the region and position.
A tag beside a character shows a bot the server accepted as declared. It
only shows bots that say they are bots; it does not detect one that hides.

Click an account's name for its own page: where it is connected from, its
characters, the PCs it has used (a short tag, never the full identifier), its
bans and mutes, and its recent activity and chat. You can look up an account
that is offline with the box at the top.

With `[control]` set, the account page also has **Silk…** (give or take any of
its three balances, online or not), and while a character is in the world,
**Item…** (into its bag, by the item's id or code name; a full bag gets
nothing) and **Message…** (a notice line, a whisper or a banner to that player
alone). Each is in the audit trail, and clicking twice gives once.

Under **Where it played from** are every address, PC and character the
account has used, with when each was first and last seen, kept across
restarts for `remember_days` (180 by default, under `[state]`). **Other
accounts from the same PC or address** lists who else used them. The same PC
is a strong sign of one person; the same address is weaker (a household, a
net cafe, or an address that has changed hands). The filter only shows this:
it bans nobody for it.

With the game server's reads on (TrueSRO v0.1.692 or later), the account
page also shows its **Storage**: the warehouse every character of the account
shares, with its gold.

### Characters and Guilds

These two pages appear when the game server offers them: the filter asks it
which reads it serves (`GET /v1/capabilities`) and hides what is off. They
read the game's own records and change nothing.

**Characters** finds any character, online or not, by its name or its
account's. Click one for its page: level, experience, skill and stat points,
life and mana, gold, the three silk balances, where it stands (or was last
saved), its guild and job, its title, the suit it wears, its berserk orbs and
whether a berserk runs, its murder record and PvP state, and its buffs with
the time each has left (TrueSRO v0.1.699 and later; what the server does not
keep for a character out of the world is not shown); then what it wears, its bag, its pets' bags and its
account's storage, each item with its plus, durability and blue options. A
character's name anywhere in the panel links here. On **Players**, a State
column tags who wears a job suit, who is an assaulter or a murderer, and who
is in a berserk.

**Guilds** lists every guild with its level, points, members, master and
union; **Unions** lists the unions and their guilds. A guild's page shows its
notice, its members (role, level, points given, what each may do, war kills
and deaths) and the guild storage.

With the game server's writes (TrueSRO v0.1.694 or later), admins can also
change things from these pages. Each change goes the game's own way: a player
in the world sees it at once, and an offline one finds it when they enter.
Each is in the audit trail and in Activity.

- A character: **Change…** (level, experience, skill points, gold, stat
  points; with TrueSRO v0.1.709, its title or custom title, its murder
  record, its berserk orbs, and making a murderer or an assaulter neutral)
  and **Move…**: to its return point, or, with TrueSRO's round 927,
  to where another character or a unique is. **Uniques now** has **Send
  someone…** beside each unique the server has placed. A character in the
  world has **End** beside each of its buffs and **End every buff…** above
  them (v0.1.709).
- Storage, an account's or a guild's: **Put in…** an item or gold.
- **Take…** beside an item in a bag, equipment or storage removes it, or part
  of a stack.
- A guild: **Change…** (name, level, points, stored gold, notice),
  **Make master**, **Expel** and **Disband…**; on its union, make it the
  leader, take it out, or end the union.

Taking items or gold away, managing guilds and managing unions destroy what
players own, so the game server keeps them off until you turn them on: on the
**Game server** page, under **What the panel may do in the game**. The
buttons appear only for what is on.
### Rankings

Who leads in unique kills, player kills (all of them, the job war's and guild
wars' apart), deaths, the highest plus reached and gold taken in at a stall.
The filter counts these from what the game server reports as it happens, so
they start the day the filter first saw them, and need `[control]`. A
character's page shows where it stands. **Start over** (admins) sets every
count back to nothing, for a new season; it is in the audit trail.

**Uniques now**, the first view, lists every unique monster the game server
has reported: which are standing and for how long, where, and who killed each
last (with a party or alone). It is not cleared when the rankings start over.
To be told on Discord when a unique appears or dies, add an alert for `game`
events or an automation on "a unique appears".
### Bans

Two lists: addresses and accounts. A ban can be for a time or until lifted,
and carries a reason and who placed it. An address ban may be a range
(`203.0.113.0/24`). A banned account is told so at login, in the game's own
words. Bans placed by the filter itself (strike-outs, too many wrong
passwords) are marked `auto` and expire on their own. A strike-out bans the
address, or only the account when others are logged in from the same address.

Bans by PC are the server's, on the Game server page.

### Chat

The chat log, if `[chat] log` is on (and `log_private` for whispers, party and
guild chat; think about whether your players expect that). A line the rules
dropped is shown with the reason. Mute an account or a character from a line
or from the Mutes tab: a muted player's chat is dropped silently, and they
stay connected.

### Activity

Everything that happened, newest first, with filters for connections, logins,
violations, bans, the game and operators. **Game** is what the game server
reports from play (TrueSRO v0.1.690 and later, with `[control]`): uniques
appearing and killed, player kills, trades, stall sales, high plus, levels. It holds the last 2,000 events; set
`events_file` under `[log]` to keep all of them on disk.

### Game log

What happened in the game, kept on the filter's disk for 90 days
(`[log] game_days`): trades with both sides' gold and items, stall sales,
plus reached, levels, uniques, player kills, silk and items given, the
operators' changes to characters, storage and guilds, GM commands, the
server's refusals and characters entering the world. Pick a kind, type a
character, an account or a word (an item's code, an address), or choose a
day to look back from; **Older** goes further back. **Download CSV** saves
what is shown for a spreadsheet. A character's page and an account's page
have a **Game log** button that opens it searched for them.

It holds only what happened while the filter ran with it, and the game's own
events need `[control]`.

### Audit trail

Only what operators did: bans, mutes and kicks by hand, maintenance, reloads,
settings changed, requests to the game server, each with whose token did it.
It is kept apart from Activity so a busy day cannot push it out, and it
survives a restart.

### Game server

The server's own rules, through its control API: experience, skill point and
gold rates; level needed for global chat, trading, stalls and parties;
delays; the level and plus caps; the player limit; the welcome message; the
bot policy. A change applies at once, without restarting the server. The
server keeps it across its own restart only if it was started with
`-control-state-file` (TrueSRO's `docs/CONTROL_API.md`); otherwise its start-up
settings come back.

Also here: send a notice now or on a schedule, and ban, mute or kick by
character, account or PC. These are the server's own punishments, so the
player is told properly and they hold even if the filter is taken away.

The page is empty unless `[control]` is set.

When TrueSRO offers these settings, admins can also change the following.

- Under **Durability**, choose **Disable wear** or **Enable wear**. Changes apply immediately. Existing damage stays until repaired. With wear off, combat costs no durability and failed reinforcement cannot add durability flaws. Enhancement loss and item destruction are still possible. See TrueSRO `docs/CONTROL_API.md` for `durability_enabled`.
- Under **Stack sizes**, choose **Set limit** and select a category. Enter
  the number of items per inventory slot and save. A blank value restores
  that category's original per-item limits. Reset clears every category.
  Equipment and unique items stay separate. Lowering a limit preserves
  larger stacks already held and prevents adding to them. This requires
  an TrueSRO server that offers `stack_sizes`.
- **Gifts for new players** gives every new account silk, and every new
  character gold and items in its bag. **Give gifts** and **Stop gifts** switch
  it; **Change gifts** sets the amounts, which are kept while it is off. Items
  are one a line, a code name, a colon and how many. Accounts and
  characters that already exist get nothing. This requires an TrueSRO server
  that offers `new_player_gifts` (v0.1.890).
- **Weather** lets rain and snow come and go by region. Turn it off for
  clear skies.
- **Seasonal decorations** lets you change Christmas, Halloween, Summer
  festival and China open beta separately. Choose **On a schedule** and
  enter both times in the browser time zone shown. The panel sends UTC to the game server.
  Decorations appear at the start and disappear at the end, even if
  the panel is closed. Switching to **On** or **Off** keeps the saved
  dates for later. **Reset** restores all four sets to server defaults.
- **Minimap buttons** shows six rows of slots. Choose **Arrange**, pick
  a button, then choose a slot. Choosing an occupied slot swaps the two
  buttons. Slot 1 is top left, 2 top right and 3 starts the second row.
  The gap lines up with South on the minimap. Hidden buttons keep their
  slots. Choose **Save layout** to apply or **Reset** to restore defaults.

**Reward everyone online** (admins) gives silk to every account in the world,
or an item to every character, for an event or an apology. Choose the
lowest level, whether one per PC, per address or every account, and whether
declared bots get it. The next step says how many would get it before
anything is given, and a second click gives nobody anything twice.

### Schedule
Things to happen at a set time, and to undo themselves: a rate event (the
experience, skill point, gold or drop rate for a weekend), maintenance, a
notice, or a hand-out (as **Reward everyone online**, given to whoever is in
the world when its time comes). Each can happen once or every day or week, and warn players a few
minutes before. A rate event keeps the rates it found and puts them back at
the end, so a change you make on the Game server page during the event is
replaced by the old value when it ends. **Stop now** ends a running plan
early; **Remove** takes it away for good. If the filter was not running when
a plan was due, a start more than an hour late is skipped and Activity says
so.

Rate events, notices and hand-outs need `[control]`; maintenance does not.

A hand-out has no preview when it is planned: who gets it depends on who is
online then. Each time it comes round is a hand-out of its own, so a weekly
one gives each player once a week, and Activity says how many got it.

### Automations

Rules of your own: when something happens (a blocked chat line, a wrong
password, a GM command, something the game server reports), perhaps a few
times for the same character, account or address, do something about it:
mute, kick, ban, send a notice, or tell staff; or, from what happens in the
game (a unique killed, a level reached, a high plus), reward the player with
silk or an item, message them, or announce it. **New automation** starts from
a recipe you can change. **Only when** narrows it to events with certain
details: the names are the ones Activity shows when you open an event. One
recipe tells staff about a character refused ten times in ten minutes by the
rules by place (someone pushing at a closed gate, say), naming the last rule;
match `rule=` to watch one rule only.

Each automation waits a while (**Then wait**) before acting again for the
same person, leaves staff alone unless told otherwise, and never reacts to
what an automation did. All of them together act at most 30 times a minute,
so one written wrong cannot ban everybody. What they do is in the audit trail
under their name. **Pause** keeps a rule without it acting.

### Chat games

Trivia, guess the number and a lottery, played in the game's chat. Make a
game once (**New trivia**, **New number game**, **New lottery**), then
**Start** it, or **Plan…** it on the Schedule, every evening at 20:00 for
instance. The filter asks by notice and listens to what players say to
everyone near or to all; the first right answer wins the round. A lottery
takes one entry per account and per PC, and draws its winners when entries
close. Prizes (silk, an item, or nothing) are given by the filter at once,
never twice. Staff (the maintenance accounts) do not win
unless the game says they can: turn that on to try one out yourself. While a
game runs this page shows the question, the answer
(only you see it), the time left and the winners; **End now** stops it.

Trivia questions are typed one a line, the question, then `|` and the
answers taken: `The capital of the east? | Jangan | Chang'an`. Case, spaces
and punctuation do not matter.

### Traffic

Every kind of message seen since the filter started, by name, busiest first,
with how many were refused. A kind of message your server has no use for is a
candidate for an `[[opcode]]` rule.

### Releases and launcher notices

The game as the launcher (OpenLauncher) installs it. Add `[releases]` to the
configuration and restart the filter.

1. Give the server its name. Players read it in the launcher and at the bottom
   left of the login screen.
2. On **Releases**, choose **Generate a key** over HTTPS or localhost. Keep
   ECC P-384 or select ECC P-256 or Ed25519. Enter the passphrase twice and
   click **Generate and download**. Back up the encrypted private `.asc` file
   and keep the passphrase separately. OpenFilter generates a fresh key in
   memory for this download and leaves any installed key alone.
   Choose **Add a key** to load this file or an existing armored OpenPGP
   private key. By default you enter the passphrase each time you publish.
   Only the **public** key belongs in launchers. Existing launchers trust the
   key they were built with, so plan their update before replacing it.
3. Add the files. Archives such as pk2 belong to **For every system**, programs
   to their own system. Buttons add files or a whole folder; both can also be
   dropped on a group. For very large files, put them into
   `releases/incoming/<group>` on the machine and press **Take files from the
   server's folder**. The first program of a system is taken for the game;
   **Change** picks another.
   Add the `sro_client.exe` of your client to `pk2` as well: the game takes its
   mouse pointers from it.
4. Tell the game its server. Without `setting/config.yaml` in the release it
   asks players for an address. **Set the address** writes that file for you;
   it is offered as long as the release has none.
5. **Publish**. The version is yours to write, or its last number counts up by
   itself. Players get it the next time they open the launcher.

For the next release add only what is new or changed. A file with the same
path takes the place of the old one; **Remove** deletes it at players, too.
Files below `setting/` are put there once and then left to the player, but for
`config.yaml`, `start_window/` and `bot/`, which stay as the server has them.
Whoever is up to date downloads only the pieces that changed.

The folder of a TrueSRO download can be handed in as it is, its launcher
included. **A launcher** is recognised whatever it is called, and shown as *the
launcher itself*: players' launchers replace themselves with it. A release has
one launcher for each system. If you built one, the plain one of the download is
left out, and the page says so.

**The bot, plugins and settings** are files like any other:

- A new version of the built-in bot is its library, `obot_godot.dll` on
  Windows, `libobot_godot.so` on Linux. On macOS it is inside the game's app,
  which comes as a whole.
- Plugins for it (`.wasm`) go into `plugins/`, for every system.
- `setting/bot/profile.toml` is the bot's profile for every character that has
  none of its own, and names the plugins: `wasm = "plugins/hello.wasm"`. A
  profile a player saved is never written over.
- Any other settings file goes where the game reads it.

Plugins and the profile need a TrueSRO client newer than v0.1.915.

**HTTPS on port 443** gets through networks that let only web traffic out. Set
`certificate` and `key`. A renewed certificate is picked up within ten
minutes. A filter that does not run as root needs, on Linux, `setcap
cap_net_bind_service=+ep openfilter` or the same right from its service for a
port below 1024. To have the files elsewhere, set `serve = false` and let any
web server or CDN hand out `releases/host`.

**Launcher design** shows the launcher as players see it. Click a part to
change it, drag it to move it, drag its corners to resize it; *Add a part*
adds texts, pictures, buttons and the rest. *Show it* switches between the
states a player meets, so the progress bars and the panels can be changed too.
*Take the look from my client* uses the launcher pictures in the `Media.pk2`
you added to the release. Changes are saved as you make them and reach players
with the next release.

To give players a launcher, on the same page:

1. Set where it finds releases: the address players reach `[releases]` under,
   such as `https://patch.example.org`. More lines are mirrors. *Icon* takes a
   picture of yours, best a square one with 512 pixels each way.
2. **Get OpenLauncher's programs**. They come from its releases, and nothing is
   taken whose signature is not right. You can also add programs of your own.
3. **Build the launcher**, then download it. That one file is all a player
   needs. Build it again after changing the address, the icon, a certificate or the
   key:
   the next release brings the new one to players.

The launcher in a TrueSRO download can do the same without being built: *Use the
launcher of the game's download* shows the lines for `setting/config.yaml` and
saves the public key that goes beside it. It needs TrueSRO v0.1.917. Put both
into your releases too, so that an update does not take the lines away.

The launcher for macOS comes as a zip with an app in it. It is signed, but by
nobody Apple knows: a player who downloaded it has to allow it once under
Privacy & Security in the system's settings.

A launcher nobody designed takes the original launcher's look from the release's
own `.pk2` and `.pk3` files when they hold all of its pictures, from the second
start on. The designer shows this project's look until you take one or change it.

**The game's start window** is the small window without a frame that shows
while the game loads. Without pictures of your own it shows the client's.

**Launcher notices** writes what the launcher shows under Notice: a headline, a
date and a text with bold and coloured words. They are signed and published by
themselves, without a new release.

### Client packs

The asset packs the filter tells every client about, if you use `[packs]`.

### Settings

The filter's own limits and rules, grouped as you would think of them. Press
**Change** beside one, and it is written into the configuration file and in
force straight away. Three things make that safe:

- The change is checked exactly as `openfilter check` would check it before
  the file is touched. A value the filter would not accept changes nothing.
- The file as it was is kept beside it as `openfilter.toml.bak`.
- Your comments and the order of the file are left alone.

What decides who can reach the filter or the panel (listeners, tokens,
allowed addresses, files, the link to the game server, alerts) is not offered
here on purpose. Edit those in the file, run `check`, then press **Reload the
configuration file**, or restart for the ones that need it. The page says
which those are.

### Silk per hour

At the bottom of Settings. Set **Silk each time** above 0 and every account
with a character in the game is paid that much every **Minutes in the game
for each payment**, as long as it stays in. Leaving, or a restart of the
filter, starts its count again. **Lowest level that earns** keeps fresh
characters from farming it, and **Several accounts on one PC or address**
decides whether a player with five clients open earns five times (by default
only one account per PC earns: the one that has been earning longest).
Activity shows each round of payments under Game. It needs `[control]` and
TrueSRO v0.1.690 or later.

### In the game

With `[ingame] enabled = true` in the file, the filter puts its own entries
in a menu inside the game, behind a button the game's client draws:

- **Uniques and events**: every unique monster the server has told of, with
  whether it stands now, where, when it last died and who killed it; and on
  a second page what the Schedule has planned or running and the chat game
  being played. **Kill history** opens the latest 100 unique deaths, ten
  per page. **Older** and **Newer** move between pages. **Latest** returns
  to the first page. Rankings → Uniques now in the web panel has the same
  history. A rankings reset keeps it. Recording starts with this update.
- **Event register** shows the next ten scheduled chat games, the current
  prompt, time left when refreshed, prize and up to five recent winners.
  Start a lottery in Chat games and players can select **Enter draw** until
  the deadline. Players can still enter by chat. Both paths count one
  entry per account and device (address when no device is known), with the
  same staff policy. The button needs a matching authenticated connection
  through this filter. Trivia and number guesses stay in public chat.
  Set `event_register = false` in `[ingame]` to hide the entry.
- **Rankings**: the player's own counts and places first, then the first
  ten of the boards for uniques, PvP, the job war, guild wars, plus and
  stall sales.

- **Titles**, when the file has `[[ingame.title]]`: the titles you offer,
  each with what earns it by the Rankings' counts (ten unique kills, say)
  and how far the player is. **Wear** puts the picked one beside the
  player's name, as the game's custom title; **Take it off** gives back the
  title the character had before. A title is checked again when it is put
  on, and the counts start over when you start the rankings over.
- **Auto-equip**, when `[ingame.auto_equip]` has `enabled = true`: a button
  beside the minimap that gives the player a full Seal set for its level,
  of the armour and weapon type it wears. On TrueSRO v0.1.859 and later,
  the button disappears when the character has the last pieces allowed
  by the server and your settings. Higher-degree gear stays equipped.
  Other gear that the set replaces moves to the bag;
  with no room there, nothing changes and the player is told. Each slot
  has the best piece the level allows, so the set grows piece by piece:
  players press again, or teleport (`on_teleport`), to get what a new level
  brings. `below_top = 1` stops one degree under the level cap's highest.
  European characters also get a cleric rod in the bag. The gear sells for
  1 gold and cannot be dismantled. It needs TrueSRO v0.1.852 or newer, server
  and client; an older client has it in the menu instead.
- **Change name**, when `[ingame.rename]` has a price: the player types a
  new name and pays in silk, gift silk or points. The price is taken first
  and given back if the game server refuses the name (taken, not allowed).
  The game server then disconnects the player, who logs in under the new
  name; the old name cannot be taken again by anyone. The Game log has the
  silk taken and the rename.

Each window has **Refresh**. The windows are the game's own: the filter
describes them to the game server and the client draws them, so players
install nothing, and each begins with the client's own line saying it comes
from the server. It needs `[control]` and an TrueSRO server and client with
the UI hook (round 949); a client without it is shown nothing and misses
nothing. Activity shows who opened what, under Game. `status = false` or
`rankings = false` leaves one window out. Another tool's entries in the same
menu are left alone.

## Things you will be asked to do

**"Someone is flooding the login."** Overview, *Most trouble from*: ban the
address. If it is many addresses, lower *How fast one address may connect* and
*Connections from one address* in Settings, and turn on *Wrong passwords* so
an address that keeps guessing bans itself.

**"He is back on another account."** Open the banned account's page and
look under *Other accounts from the same PC or address*, or search the PC tag
or the address under Players, *Everyone*. Ban the PC on the Game server page.
That stops an ordinary client; a modified one can claim to be any PC.

**"Advertisers in chat."** Settings, *Chat*: add their phrases to *Words a
line may not contain*, turn on *Drop lines with a web address* (and list your
own site under the sites that may be named), and set *The same line, over and
over*. All three read the text plainly: someone who writes `site dot com` or
changes a letter each time gets through, and then it is a mute or a ban.

**"We are patching."** Overview, *Maintenance*, turn on. Patch. Log in with a
maintenance account to check. Turn off. To patch tonight without staying up,
Schedule, *Plan maintenance*: players are warned at 10, 5 and 1 minutes and
the door opens again by itself.

**"Double experience this weekend."** Schedule, *Plan a rate event*: the
experience rate, Saturday at 18:00, 48 hours, every week if it is a standing
event. It applies to the next kill and goes back as it was on its own.

**"Silk for everyone online every Saturday evening."** Schedule, *Plan a
hand-out*: 50 gift silk from level 20, one per PC, Saturday at 20:00, every
week, with a notice when it is given.

**"That skill is bugged, turn it off."** Game server, *Blocked skills*, add
the skill's id or code name. The server refuses it, tells the player the
skill is not allowed, stops it being learned too, and Activity names each
refusal. *Blocked items*, *Closed jobs* and the job suit limits sit beside
it.

**"No fighting in town, and no stalls out in the field."** Game server,
**Refused by place**, *Add a rule*: name it `safe-towns`, tick *Striking
players*, set *Town* to *Only in a town*. Another, `stalls-in-town`, ticks
*Stalls* with *Only outside towns*. The rules are read top to bottom and the
first that fits answers, so put a narrow one above a broad one (the arrows
move them). Each rule can refuse skills and items as well, by id or code
name, and hold only in some regions, zones or dungeons, or only in a job
suit. The player gets the game's own answer and your line if you wrote one;
Activity names the rule and where the character stood. Town needs the
server's town table: without it a rule that names town never holds. (TrueSRO
v0.1.701 and later.)

**"Close the gates to Donwhang at night on weekends."** (TrueSRO v0.1.703 and
later.) *Add a rule*, tick *Gates and teleport NPCs*, put Donwhang's region in
*Arriving in the regions* (the **Regions** page finds its id), `22:00-06:00`
in *Only at the hours*, and tick Sat and Sun. Hours are on the game server's
clock, which the dialog shows; a window past midnight belongs to the day it
starts on. The teleport kinds are gates and teleport NPCs, walking into a
cave, return scrolls, portals into dungeons and answering a recall, or any of
them; a GM's or the panel's move, the return after death and a dungeon's exit
are never refused. Hours work on every rule, not only teleports: stalls only
in the evening, say.

From TrueSRO v0.1.707 a rule can also refuse going berserk, tracing a player,
riding (mounting and ride scrolls), dropping items or gold, alchemy, and the
Restart and Exit countdowns: no drops in town, no mounts in a cave, or "stay
until the event ends" for an hour in one region. A refused Exit never keeps a
player in: closing the game always works. What is already running when a
player walks in (a berserk, a ride) is not ended.

**Regions** (when the game server offers `regions.read`) lists the regions it
knows: zone, continent and area, whether it is a town, whether fights are
allowed there, how many stand there, and which rules hold there now (red) or
at other hours (grey; an arrow marks a rule that holds for arriving). Type a
region id to look at one.

**Server name.** On the Game server page; it changes the name in the server
list at once, and *Reset* goes back to the one the server was started with.
TrueSRO's login has no captcha, so there is nothing to turn on.

**"Tell me when something happens."** Make a webhook in a Discord channel's
settings, put its address alone in a file only the filter's user can read, and
name the file in an `[[alert]]` section. Restart, then press **Send a test
alert** in Settings. By default you are told about bans, mutes, kicks,
maintenance, GM commands and what the game server reports.

**"Where did that sword go?"** Game log, the item's code in the search box,
or the character's name and *Trades* or *Stalls*: each trade shows what both
sides gave.

**"Who did that?"** Audit trail. A plan's own changes are under `schedule: <its name>`.

## What is kept, and where

In the folder named by `[state] dir`:

| File | Holds |
| --- | --- |
| `bans.json`, `account-bans.json` | the bans |
| `mutes.json` | the mutes |
| `maintenance.json` | maintenance, while it is on |
| `audit.json` | the audit trail, newest 1,000 |
| `history.json` | the charts: a day of minutes, thirty days of hours |
| `players.json` | each account's addresses, PCs and characters, for `remember_days` |
| `automations.json` | the automations, and how often each has fired |
| `schedule.json` | the Schedule's plans, and what a running one is to put back |
| `chatgames.json` | the Chat games operators made (not a game being played) |
| `gamelog/YYYY-MM-DD.jsonl` | the Game log, a file a UTC day, deleted after `[log] game_days` |

Back the folder up with the configuration file. The session list, the
Activity list, the chat log and the trouble table live in memory and start
again with the filter, unless you set the files under `[log]`.

The filter will not start if it cannot read its bans: it would rather stay
down than come up having forgotten them. A damaged history file is the
opposite: it is started again and the filter comes up.

## Updating

Replace the program, run `check` against your file, restart. Keep the old
program beside the new one until you have seen players log in. Connected
players are disconnected by a restart, so use Maintenance and a notice first
if it matters.

## What it does not do

It is better to know these than to find them out.

- **It does not detect cheats or hidden bots.** It limits how fast and how
  much, refuses what is malformed, and shows you who is doing what.
- **It does not encrypt anything.** The game's own connection is as the game
  makes it, and the panel is plain HTTP.
- **It is not a DDoS shield.** It turns away connections cheaply, but a flood
  big enough to fill the machine's network link is stopped upstream of the
  machine or not at all.
- **Limits by address are rough.** Players behind one router share an address;
  someone with many addresses has many allowances. `[gate] allow` is for the
  first case.
- **It cannot block an item or limit jobs per household.** Those need the
  server's knowledge; they have been asked of TrueSRO
  ([TRUESRO_INTEGRATION.md](TRUESRO_INTEGRATION.md), 5).

[FEATURES.md](FEATURES.md) lists every feature and says honestly where each
stands.

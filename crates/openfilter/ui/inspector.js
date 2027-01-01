// The inspector accepts only the containers the caller is allowed to show.
// No panel globals or credentials. The caller supplies a catalog lookup,
// PNG blobs and an optional model, all scoped to the mounted view.
globalThis.TrueSROInspector = (() => {
  'use strict';

  const equipment = ['Head', 'Chest', 'Shoulder', 'Hands', 'Legs', 'Feet', 'Weapon',
    'Shield', 'Job suit', 'Earring', 'Necklace', 'Left ring', 'Right ring'];
  const avatars = ['Hat', 'Dress', 'Attachment', 'Flag', 'Spirit'];
  // TrueSRO client/scripts/ui/hud/{hud_panels,hud_cos_window}.gd and
  // client/scripts/net/guild_storage_net.gd. Skills use a separate list.
  const inventory = { columns: 4, rows: 8 };
  const warehouse = { columns: 6, rows: 5 };
  const petBag = { columns: 7, rows: 4 };
  let nextID = 0;

  function node(tag, cls, text) {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }

  function control(label, cls, action) {
    const n = node('button', cls, label);
    n.type = 'button';
    n.addEventListener('click', action);
    return n;
  }

  // The order, blank lines and colours follow the client's ItemTooltipLines.
  function lines(tip, name, info, row, skill, character, catalog) {
    const add = (text, cls) => tip.append(node('div', cls, text));
    const options = row.magic_options || [];
    add(name, 'oi-name ' + (info.seal ? 'oi-gold' : options.length ? 'oi-blue' : ''));
    if (skill) {
      if (row.level) add('Level ' + row.level, 'oi-beige');
      if (info.description) add(info.description);
      return;
    }
    if (info.seal) add(info.seal, 'oi-gold');
    if (info.set_name) add(info.set_name, 'oi-green');
    if (info.type) add('Sort of item: ' + info.type, 'oi-beige');
    if (info.position) add('Mounting part: ' + info.position, 'oi-beige');
    if (info.degree && info.equipment) add('Degree: ' + info.degree + ' degrees', 'oi-beige');
    if (info.description) add(info.description, 'oi-break');
    if (info.attachment) add('Attachment: ' + info.attachment, 'oi-beige');
    const stats = trueSROItemStats(info, row);
    stats.forEach((line, i) => add(line, (i ? '' : 'oi-break ') +
      (row.durability === 0 && line.startsWith('Durability') ? 'oi-red' : '')));
    if (info.level || info.req_str || info.req_int || info.req_gender || info.req_country || info.req_masteries?.length) {
      add('', 'oi-break');
      const requirement = (label, need, have) => {
        if (need) add(label + ' ' + need, have != null && have < need ? 'oi-red' : '');
      };
      requirement('Required level', info.level, info.req_masteries?.length ? null : character?.level);
      for (const mastery of info.req_masteries || []) add('Mastery level: ' + mastery);
      requirement('Str', info.req_str, character?.str);
      requirement('Int', info.req_int, character?.int);
      const sex = character?.gender?.split('_')[1];
      const gender = { woman: 'Female', man: 'Male' }[sex];
      const country = { china: 'Chinese', europe: 'European' }[character?.race];
      if (info.req_gender) add(info.req_gender, gender && gender !== info.req_gender ? 'oi-red' : '');
      if (info.req_country) add(info.req_country, country && country !== info.req_country ? 'oi-red' : '');
    }
    if (info.max_options != null) add('Max. no. of magic options: ' + info.max_options + 'Unit', 'oi-beige');
    options.forEach((o, i) => add(trueSROOption(o, info), i ? 'oi-blue' : 'oi-break oi-blue'));
    if (row.adv_plus) add('Advanced elixir used (+' + row.adv_plus + ')', 'oi-used');
    else if (info.equipment) add('Able to use Advanced elixir.', 'oi-grey');
    (row.sockets || []).forEach((hole, i) => {
      const stone = catalog.items[hole.stone];
      const option = catalog.skills[hole.option];
      const line = hole.stone ? (stone?.name || '#' + hole.stone) + ' Lv' + hole.level : 'Empty slot';
      const part = node('div', i ? 'oi-used' : 'oi-break oi-used', line);
      if (option?.name) part.append(node('span', 'oi-beige', ' · ' + option.name));
      tip.append(part);
    });
    if (row.creator) add('Created by ' + row.creator, 'oi-beige');
    if (row.count > 1) add('Quantity: ' + row.count, 'oi-beige');
  }

  // A focusable slot also opens the bubble by tap. Keep long descriptions
  // scrollable on small screens, even when the bubble covers the slot.
  function tooltip(root, signal) {
    const tip = node('div', 'oi-tip');
    tip.id = 'oi-tooltip-' + ++nextID;
    tip.setAttribute('role', 'tooltip');
    tip.hidden = true;
    root.append(tip);
    let owner;
    function hide() {
      owner?.removeAttribute('aria-describedby');
      owner = null;
      tip.hidden = true;
    }
    function show(slot, paint) {
      if (owner === slot) return;
      hide();
      owner = slot;
      tip.replaceChildren();
      paint(tip);
      slot.setAttribute('aria-describedby', tip.id);
      tip.hidden = false;
      tip.scrollTop = 0;
      tip.classList.toggle('oi-scroll', tip.scrollHeight > tip.clientHeight);
      const r = slot.getBoundingClientRect();
      const w = document.documentElement.clientWidth;
      const x = r.right + tip.offsetWidth + 6 <= w ? r.right : r.left - tip.offsetWidth;
      tip.style.left = Math.max(6, Math.min(x, w - tip.offsetWidth - 6)) + 'px';
      tip.style.top = Math.max(6, Math.min(r.top, innerHeight - tip.offsetHeight - 6)) + 'px';
    }
    document.addEventListener('keydown', e => { if (e.key === 'Escape') hide(); }, { signal });
    document.addEventListener('pointerdown', e => {
      if (!tip.contains(e.target) && !owner?.contains(e.target)) hide();
    }, { signal });
    window.addEventListener('resize', hide, { signal });
    window.addEventListener('scroll', e => { if (e.target !== tip) hide(); }, { capture: true, signal });
    tip.addEventListener('pointerleave', hide);
    function bind(slot, paint) {
      slot.addEventListener('pointerenter', e => { if (e.pointerType !== 'touch') show(slot, paint); });
      slot.addEventListener('pointerleave', e => {
        if (e.pointerType !== 'touch' && !tip.contains(e.relatedTarget)) hide();
      });
      slot.addEventListener('focus', () => show(slot, paint));
      slot.addEventListener('blur', hide);
      slot.addEventListener('click', () => show(slot, paint));
    }
    return { hide, bind };
  }

  function mount(host, data, source) {
    const controller = new AbortController();
    const { signal } = controller;
    const root = node('section', 'oi-view');
    const catalog = { items: {}, skills: {} };
    const urls = new Map();
    const objects = [];
    const bubble = tooltip(root, signal);
    const model = node('div', 'oi-model');
    let unmount, activeBag, activePage;
    let pending = null, loading = false, signature;
    let balances;
    function showGold() {
      const money = root.querySelector('.oi-money');
      if (!money) return;
      const gold = balances[money.dataset.balance];
      money.hidden = gold == null;
      if (!money.hidden) money.textContent = Number(gold).toLocaleString('en-US') + ' Gold';
    }

    function image(cell, kind, id) {
      const key = kind + id;
      if (!urls.has(key)) {
        urls.set(key, source.icon(kind, id, signal).then(blob => {
          if (!blob || signal.aborted) return;
          const url = URL.createObjectURL(blob);
          objects.push(url);
          return url;
        }).catch(() => null));
      }
      urls.get(key).then(url => {
        if (!url || signal.aborted) return;
        const img = node('img', 'oi-' + kind);
        img.alt = '';
        img.onload = () => cell.classList.add('oi-has-' + kind);
        img.src = url;
        cell.append(img);
      });
    }

    // Repaint changed slots for this appearance, retaining the WebGL canvas
    // and decoded icon URLs across stack count, buff and currency updates.
    async function build(data) {
      const { character, items, storage, guild } = data;
      const gear = [...(items?.equipment || []), ...(items?.job_slot || [])];
      const avatar = items?.avatar || [];
      const bags = [];
      if (items?.inventory) bags.push({ label: 'Inventory', layout: inventory, rows: items.inventory, size: items.bag_size || 50, balance: 'character' });
      for (const pet of items?.pets || []) {
        bags.push({ label: pet.name || 'Pet ' + bags.length, layout: petBag, rows: pet.items || [], size: pet.bag_size,
          detail: 'Pet · Lv. ' + pet.level + (pet.alive === false ? ' · Dead' : pet.summoned ? ' · Summoned' : '') });
      }
      if (storage) bags.push({ label: guild ? 'Guild storage' : 'Storage', layout: warehouse, rows: storage.items, size: storage.size, balance: 'storage' });
      if (character?.skills?.length) bags.push({ label: 'Skills', rows: character.skills, skill: true });
      const buffs = character?.buffs || [];

      if (items && source.model && !character?.ref_obj_id) return;
      const ids = new Set(), skills = new Set();
      function item(row) {
        ids.add(row.ref_id);
        for (const hole of row.sockets || []) {
          if (hole.stone) ids.add(hole.stone);
          if (hole.option) skills.add(hole.option);
        }
      }
      buffs.forEach(buff => skills.add(buff.skill_id));
      gear.forEach(item);
      avatar.forEach(item);
      for (const bag of bags) {
        if (bag.skill) bag.rows.forEach(row => skills.add(row.skill_id));
        else bag.rows.forEach(item);
      }
      const itemIDs = [...ids].filter(id => !catalog.items[id]);
      const skillIDs = [...skills].filter(id => !catalog.skills[id]);
      // Even empty inventories need an availability check.
      let check = !root.parentNode;
      while (check || itemIDs.length || skillIDs.length) {
        check = false;
        const batch = itemIDs.splice(0, 256);
        const result = await source.assets({ items: batch, skills: skillIDs.splice(0, 256 - batch.length) }, signal);
        if (signal.aborted || !result) return;
        Object.assign(catalog.items, result.items);
        Object.assign(catalog.skills, result.skills);
      }
      if ((ids.size || skills.size) && !Object.values(catalog.items).concat(Object.values(catalog.skills)).some(r => r.icon)) return;
      let scene;
      if (!root.parentNode && items && character?.ref_obj_id && source.model && globalThis.TrueSROModel) {
        scene = await source.model(character.name, signal);
        if (signal.aborted || !scene) return;
      }
      bubble.hide();
      root.querySelector('.oi-sheet')?.remove();
      root.querySelector('.oi-panel')?.remove();
      function slot(row, label, backing, skill = false) {
        const id = skill ? row?.skill_id : row?.ref_id;
        const info = (skill ? catalog.skills : catalog.items)[id] || {};
        const plus = (row?.plus || 0) + (row?.adv_plus || 0);
        const name = row && (info.name || row.code || info.code || '#' + id) + (plus ? ' (+' + plus + ')' : '');
        const cell = node(row ? 'button' : 'div', 'oi-cell');
        if (backing != null) {
          cell.append(node('span', 'oi-label', label));
          if (source.backdrops) image(cell, 'slot', backing);
        }
        if (!row) {
          cell.title = label;
          return cell;
        }
        cell.type = 'button';
        cell.setAttribute('aria-label', label + ' · ' + name + (row.count > 1 ? ' × ' + row.count : ''));
        cell.append(node('span', 'oi-missing', '#' + id));
        if (info.icon) image(cell, skill ? 'skill' : 'item', id);
        if (info.seal) cell.classList.add('oi-seal');
        if (row.count > 1) cell.append(node('span', 'oi-count', row.count));
        bubble.bind(cell, tip => lines(tip, name, info, row, skill, character, catalog));
        return cell;
      }

      if (items) {
        const sheet = node('div', 'oi-sheet');
        const stage = node('div', 'oi-stage');
        const side = positions => {
          const rail = node('div', 'oi-rail');
          for (const pos of positions) rail.append(slot(gear.find(r => r.slot === pos), equipment[pos], pos));
          return rail;
        };
        stage.append(side([6, 0, 1, 4, 9, 11]), model, side([7, 2, 3, 5, 10, 12]));
        sheet.append(node('div', 'oi-title', data.accountView && character?.name || 'Equipment'), stage);
        const extra = node('div', 'oi-extra');
        const costume = node('div', 'oi-costume');
        // The server's avatar slot is a storage index. The client arranges
        // worn pieces by type, with the job suit kept in equipment slot 8.
        const byType = [];
        const other = [];
        for (const row of avatar) {
          const index = catalog.items[row.ref_id]?.avatar_slot;
          if (index == null || byType[index]) other.push(row);
          else byType[index] = row;
        }
        avatars.forEach((label, i) => costume.append(slot(byType[i] || other.shift(), label, i + 13)));
        extra.append(costume, slot(gear.find(r => r.slot === 8), equipment[8], 8));
        sheet.append(node('div', 'oi-title', 'Avatar & job'), extra);
        root.append(sheet);
        if (scene) {
          // Mount only after the stage has a layout box.
          host.append(root);
          unmount = TrueSROModel.mount(model, scene);
        }
        if (unmount) stage.append(node('div', 'oi-hint', '↔ Drag to rotate  ·  + / − to zoom'));
        else stage.classList.add('oi-flat');
      }
      if (bags.length || buffs.length) {
        const panel = node('div', 'oi-panel');
        const tabs = node('div', 'oi-tabs');
        const content = node('div', 'oi-content');
        const buttons = bags.map(b => control(b.label, 'oi-tab', () => select(b)));
        tabs.append(...buttons);
        if (bags.length > 1) panel.append(tabs);
        panel.append(content);
        root.append(panel);

        function select(bag, page = 0) {
          activeBag = bags.indexOf(bag);
          buttons.forEach((b, i) => b.setAttribute('aria-pressed', String(bags[i] === bag)));
          const rows = new Map(bag.rows.map((row, i) => [bag.skill ? i : row.slot, row]));
          const size = Math.max(bag.size || 0, ...Array.from(rows.keys(), i => i + 1));
          const layout = bag.layout;
          const perPage = layout ? layout.columns * layout.rows : 32;
          const pages = Math.ceil(size / perPage);
          page = Math.max(0, Math.min(page, pages - 1));
          activePage = page;
          const status = node('div', 'oi-status');
          status.append(node('span', '', bag.detail || bag.label),
            node('span', '', bag.skill ? size : rows.size + ' / ' + size));
          const grid = node('div', 'oi-grid');
          if (layout) {
            grid.classList.add('oi-slots');
            grid.style.setProperty('--oi-columns', layout.columns);
          }
          const first = page * perPage;
          const end = first + perPage;
          for (let i = first; i < Math.min(size, end); i++) {
            grid.append(slot(rows.get(i), bag.label + ' ' + (i + 1), null, bag.skill));
          }
          // Keep the last page's shape without advertising extra capacity.
          if (layout && size) {
            for (let i = size; i < end; i++) {
              const lock = node('div', 'oi-cell oi-locked');
              lock.title = 'Locked';
              grid.append(lock);
            }
          }
          content.replaceChildren(status, grid);
          if (!size) grid.append(node('span', 'oi-empty', bag.detail ? 'No bag' : 'Empty'));
          if (pages > 1) {
            const nav = node('div', 'oi-pages');
            for (let i = 0; i < pages; i++) {
              const button = control(i + 1, 'oi-page', () => {
                select(bag, i);
                content.querySelector('.oi-page[aria-pressed=true]').focus({ preventScroll: true });
              });
              button.setAttribute('aria-label', 'Page ' + (i + 1));
              button.setAttribute('aria-pressed', String(i === page));
              nav.append(button);
            }
            content.append(nav);
          }
          if (bag.balance) {
            const money = node('div', 'oi-money');
            money.dataset.balance = bag.balance;
            content.append(money);
            showGold();
          }
        }
        if (bags.length) select(bags[activeBag] || bags[0], bags[activeBag] ? activePage : 0);
        else tabs.hidden = true;
        if (buffs.length) {
          const strip = node('div', 'oi-buffs');
          strip.append(node('span', '', 'Buffs'));
          buffs.forEach(row => strip.append(slot(row, 'Buff', null, true)));
          panel.append(strip);
        }
      }
      if (!root.parentNode && !signal.aborted) host.append(root);
    }

    function dispose() {
      if (signal.aborted) return;
      controller.abort();
      unmount?.();
      root.remove();
      objects.forEach(url => URL.revokeObjectURL(url));
    }
    // Keep the newest snapshot if the initial model load spans several polls.
    // On missing packs the operator's existing tables remain available.
    async function update(next) {
      if (signal.aborted) return;
      // A gold pickup or ticking buff leaves the current tooltip and focus alone.
      balances = { character: next.character?.gold, storage: next.storage?.gold };
      const key = JSON.stringify(next, (k, v) => k === 'remaining_ms' || k === 'gold' ? undefined : v);
      if (signature === key) {
        showGold();
        return;
      }
      signature = key;
      pending = next;
      if (loading) return;
      loading = true;
      try {
        while (pending && !signal.aborted) {
          const snapshot = pending;
          pending = null;
          await build(snapshot);
        }
      } catch {
        dispose();
      } finally {
        loading = false;
      }
    }
    update(data);
    return { dispose, update };
  }

  return { mount };
})();

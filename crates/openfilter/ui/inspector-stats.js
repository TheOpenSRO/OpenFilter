// Shared with other inspectors. All output is plain text for textContent.
// Mirror ItemQuality's single-precision inputs and truncation rules. The
// decimal string preserves every five-bit field of the instance's roll.
function openSROItemStats(info, slot) {
  const f = Math.fround;
  const plus = Number(slot.plus || 0) + Number(slot.adv_plus || 0);
  const known = /^\d{1,20}$/.test(String(slot.variance));
  const variance = known ? BigInt(slot.variance) : 0n;
  const lines = [];
  for (const s of info.stats || []) {
    const [lo, hi] = s.range;
    if (s.format === 'distance') {
      lines.push(s.label + ' ' + (lo / 10).toFixed(1) + ' m');
      continue;
    }
    const q = Number((variance >> BigInt(s.group * 5)) & 31n);
    if (s.format === 'durability') {
      const base = Math.round(lo + Math.max(0, hi - lo) * (q / 31));
      let bonus = 0;
      for (const o of slot.magic_options || []) {
        if (o.code === 'MATTR_DUR' || o.code === 'MATTR_DUR_SET') bonus += Number(o.value);
        if (o.code === 'MATTR_DEC_MAXDUR') bonus -= Number(o.value);
        if (o.code === 'MATTR_NOT_REPARABLE') bonus += info.irreparable_bonus || 0;
      }
      const maximum = Math.max(1, base + Math.sign(bonus) * Math.round(base * Math.abs(bonus) / 100));
      const current = slot.durability == null ? (known ? maximum : '?') : slot.durability;
      lines.push(s.label + ' ' + current + '/' + (known ? maximum + ' (+' + Math.trunc(q / f(0.31)) + '%)' : '?'));
      continue;
    }

    const inc = f(s.inc || 0) * plus;
    const integer = s.format === 'int';
    const roll = ([a, b]) => integer
      ? Math.trunc((b - a) * (q / 31) + a + Math.trunc(inc))
      : f((f(b) - f(a)) * (q / 31) + f(a) + inc);
    const format = n => {
      if (s.format === 'reinforce') return (n / 10).toFixed(1) + ' %';
      return integer ? String(n) : n.toFixed(1);
    };
    const ratio = (n, [a, b]) => {
      if (f(a) === f(b)) return 1;
      if (s.high && integer) return f((f(n - Math.trunc(inc)) - a) / (b - a));
      const value = integer ? f(n) : f(n - inc);
      const fraction = (value - f(a)) / (f(b) - f(a));
      return s.high ? f(fraction) : fraction;
    };
    const min = roll(s.range);
    let text = s.label + ' ' + format(min);
    let quality = ratio(min, s.range);
    if (s.high) {
      const max = roll(s.high);
      text += ' ~ ' + format(max);
      quality = (quality + ratio(max, s.high)) / 2;
    }
    if (known) text += ' (+' + Math.trunc(quality * 100) + '%)';
    lines.push(text);
  }
  if (!lines.length && slot.durability != null && info.equipment) {
    lines.push('Durability ' + slot.durability);
  }
  return lines;
}

// A blue option is rated against its item's degree, even if the server
// stores the option ID for a different degree. Unknown mods retain their
// raw code and value so an operator can still identify them.
function openSROOption(o, info) {
  const code = o.code || '';
  const value = Number(o.value || 0);
  const key = code.replace(/^MATTR_/, '').replace(/_SET$/, '');
  const range = info?.magic_ranges?.[code];
  let percent = '';
  if (Array.isArray(range)) {
    const [a, b] = range;
    const quality = b === a ? 0 : Math.max(0, Math.trunc((value - a) / (b - a) * 100));
    percent = ' (+' + quality + '%)';
  }
  const counts = { LUCK: 'Lucky', SOLID: 'Steady', ATHANASIA: 'Immortal', ASTRAL: 'Astral', REPAIR: 'Repair' };
  if (Object.hasOwn(counts, key)) return counts[key] + '(' + value + ' Time/times)';
  if (key === 'DEC_MAXDUR') return 'Maximum durability ' + value + '% decrease';
  if (key === 'NOT_REPARABLE') return 'Cannot repair (Maximum durability ' + value + '% increase)';
  if (key === 'EVADE_BLOCK') return 'Ignore blocking ' + value + percent;
  if (key === 'EVADE_CRITICAL') return 'Critical parry ratio ' + value + percent;
  if (key.startsWith('RESIST_')) {
    const status = key.slice(7);
    const names = { FROSTBITE: 'Freezing, Frostbite', ESHOCK: 'Electric shock', BURN: 'Burn',
      POISON: 'Poisoning', ZOMBIE: 'Zombie', STUN: 'Stun', CSMP: 'Curse', DISEASE: 'Disease',
      SLEEP: 'Sleep', FEAR: 'Fear' };
    if (Object.hasOwn(names, status)) {
      const suffix = ['STUN', 'CSMP', 'DISEASE', 'SLEEP', 'FEAR'].includes(status) ? ' probability ' : ' duration ';
      return names[status] + suffix + value + '% decrease' + percent;
    }
  }
  const labels = { STR: 'Str', INT: 'Int', HP: 'HP', MP: 'MP', CRITICAL: 'Critical', BLOCKRATE: 'Blocking rate',
    HR: 'Attack rate', ER: 'Parry rate', DUR: 'Durability', REGENHPMP: 'HP/MP recovery', LUCK: 'Luck',
    NASRUN_HPNA: 'Max. HP', NASRUN_MPNA: 'Max. MP', NASRUN_BLOCKRATE: 'Blocking rate' };
  const attr = key.replace(/^AVATAR_/, '').replace(/_AVATAR$/, '').replace(/_[2-4]$/, '');
  const avatarLabel = info?.avatar_labels?.[attr];
  if (typeof avatarLabel === 'string') {
    return avatarLabel + ' ' + value + (attr === 'MDIA' ? '% Probability' : '% Increase');
  }
  if (Object.hasOwn(labels, attr)) {
    const pct = ['HR', 'ER', 'DUR', 'REGENHPMP', 'LUCK', 'NASRUN_HPNA', 'NASRUN_MPNA'].includes(attr);
    return labels[attr] + ' ' + value + (pct ? '%' : '') + ' Increase' + (key.includes('AVATAR') ? '' : percent);
  }
  return (code || 'Option ' + o.id) + ' ' + value;
}

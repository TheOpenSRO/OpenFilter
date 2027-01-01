// Synthetic references and instance rolls. Run with node tools/inspector_stats_test.cjs.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const context = vm.createContext({});
vm.runInContext(fs.readFileSync('crates/openfilter/ui/inspector-stats.js', 'utf8'), context);
const { trueSROItemStats: stats, trueSROOption: option } = context;
const weapon = { stats: [
  { label: 'Attack', group: 4, format: 'int', inc: 1.25, range: [100, 131], high: [200, 262] },
  { label: 'Durability', group: 0, format: 'durability', range: [60, 103] },
  { label: 'Distance', group: 0, format: 'distance', range: [25, 25] },
  { label: 'Critical', group: 6, format: 'int', range: [2, 2] },
  { label: 'Reinforce', group: 1, format: 'reinforce', range: [90, 121], high: [100, 162] },
] };

// A high bit lost by ordinary Number parsing would also round away the
// durability roll. Include a two-stage plus and both durability modifiers.
const equipped = {
  variance: String((1n << 62n) | (15n << 20n) | (31n << 5n) | 31n),
  plus: 3, adv_plus: 2, durability: 170,
  magic_options: [{ code: 'MATTR_DUR', value: 200 }, { code: 'MATTR_DEC_MAXDUR', value: 10 }],
};
assert.deepEqual(Array.from(stats(weapon, equipped)), [
  'Attack 121 ~ 236 (+48%)',
  'Durability 170/299 (+99%)',
  'Distance 2.5 m',
  'Critical 2 (+100%)',
  'Reinforce 12.1 % ~ 16.2 % (+100%)',
]);
assert.equal(stats(weapon, { durability: 50 })[1], 'Durability 50/?');
assert.equal(stats(weapon, { variance: 'bogus' })[0], 'Attack 100 ~ 200');
const armor = { stats: [{ label: 'Defense', group: 3, format: 'float', inc: 1.5, range: [34, 65] }] };
assert.equal(stats(armor, { variance: String(17 << 15), plus: 3 })[0], 'Defense 55.5 (+54%)');
assert.equal(option({ code: 'MATTR_ER', value: 25 }, { magic_ranges: { MATTR_ER: [5, 45] } }),
  'Parry rate 25% Increase (+50%)');
assert.equal(option({ code: 'MATTR_INT', value: 5 }, { magic_ranges: { MATTR_INT: [5, 5] } }),
  'Int 5 Increase (+0%)');
assert.equal(option({ code: 'MATTR_AVATAR_STR_3', value: 2 }), 'Str 2 Increase');
assert.equal(option({ code: 'CUSTOM_BONUS', value: 17 }), 'CUSTOM_BONUS 17');
assert.equal(option({ id: 5, value: 9 }), 'Option 5 9');
assert.equal(option({ code: 'MATTR_AVATAR_MDIA_4', value: 3 }, { avatar_labels: { MDIA: 'Effect' } }),
  'Effect 3% Probability');

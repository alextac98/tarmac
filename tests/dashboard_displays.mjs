import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {matches, modesOf, openDisplayLibrary, savedRadio, touchGridFor, validMode, visibleSize} from '../tooling/displays.mjs';

const {radios, standard} = JSON.parse(readFileSync(new URL('../tooling/radios.json', import.meta.url)));
const ids = query => matches(radios, query).map(({radio}) => radio.id);

test('one result per radio, regardless of the number of matching models', () => {
  assert.equal(new Set(ids('')).size, radios.length);
  assert.deepEqual(ids('2024 Subaru'), ['starlink-116']);
  assert.deepEqual(ids('outback'), ids('Impreza'));
  assert.deepEqual(ids('VP2'), ids('fiat tipo'));
  assert.deepEqual(ids('Kia EV6 2023'), ['s5w_m']);
  assert.deepEqual(ids('2025 Kia EV6'), ['ccnc']);
  assert.deepEqual(ids('2025 Hyundai IONIQ 5'), ['ccnc']);
  assert.deepEqual(ids('2024 Hyundai IONIQ 5'), ['s5w_m']);
  assert.deepEqual(ids('2024 Hyundai EV6'), []);
  assert.deepEqual(ids('Elantra 2022').sort(), ['d2v', 's5w_m']);
  assert.deepEqual(ids('2022 Hyundai Elantra N'), ['s5w_m']);
  assert.deepEqual(ids('2024 Hyundai Kona N'), []);
  assert.deepEqual(ids('2023 Hyundai Kona N'), ['s5w_m']);
  assert.deepEqual(ids('2023 Kia EV 6'), ids('2023 Kia EV6'));
  assert.deepEqual(ids('Kia K 5'), ids('Kia K5'));
  assert.deepEqual(ids('Genesis G 70'), ids('Genesis G70'));
});

test('an older tab cannot replace saved radios or overrides before it sees a 409', () => {
  const data = new Map();
  const storage = {getItem: key => data.get(key) ?? null, setItem: (key, value) => data.set(key, value)};
  const first = openDisplayLibrary(storage, 'first');
  const second = openDisplayLibrary(storage, 'second');
  const library = {
    saved: [savedRadio('local', 'My radio', 'Car', [800, 480, 0, 0])],
    id: 'local', overrides: {'starlink-116': [1024, 600, 0, 0]},
  };
  assert.equal(second.save(library), true);
  assert.equal(first.save({saved: [], id: 'generic', overrides: {}}), false);
  assert.deepEqual(openDisplayLibrary(storage, 'reload').data, library);
});

test('invalid saved JSON can be replaced by the next explicit save', () => {
  const key = 'tarmac.preview.displays.v1';
  const data = new Map([[key, '{broken']]);
  const storage = {getItem: k => data.get(k) ?? null, setItem: (k, value) => data.set(k, value)};
  const library = openDisplayLibrary(storage, 'tab');
  assert.equal(library.data, null);
  assert.equal(data.get(key), '{broken');
  assert.equal(library.save({id: 'generic'}), true);
  assert.deepEqual(openDisplayLibrary(storage, 'reload').data, {id: 'generic'});
});

test('same-size radios stay distinct and unknown geometries use marked samples', () => {
  for (const radio of radios) {
    assert.ok(radio.name && radio.id);
    const modes = modesOf(radio, standard);
    assert.ok(modes.every(validMode));
    assert.equal(modes.length, new Set(modes.map(String)).size);
    if (!radio.modes) assert.deepEqual(modes, standard);
    for (const [name, start, end] of radio.cars) {
      assert.ok(name);
      if (start) assert.ok(Number.isInteger(start) && Number.isInteger(end) && end >= start);
    }
  }
  const starlink = matches(radios, 'Impreza')[0].radio;
  assert.deepEqual(modesOf(starlink, standard).map(visibleSize),
    ['994 × 1080', '616 × 480', '1280 × 720', '800 × 480', '1920 × 1080']);
});

test('only the measured STARLINK mode supplies a touch grid', () => {
  const starlink = matches(radios, 'Impreza')[0].radio;
  assert.deepEqual(touchGridFor(starlink, [...starlink.modes[0]]), [800, 450]);
  assert.equal(touchGridFor(starlink, starlink.modes[1]), undefined);
  assert.equal(touchGridFor(starlink, [1920, 1080, 0, 0]), undefined);
  assert.equal(touchGridFor(radios.find(r => r.id === 'generic'), starlink.modes[0]), undefined);
});

test('named custom radios support aliases and bounded two-axis margins', () => {
  const mode = [1200, 800, 400, 320];
  const saved = savedRadio('id', ' My radio ', 'Example A, Example B, example-a, ', mode);
  assert.deepEqual(saved.cars, [['Example A'], ['Example B']]);
  assert.equal(matches([saved], 'Example').length, 1);
  assert.equal(visibleSize(modesOf(saved, standard)[0]), '800 × 480');
  assert.ok(validMode(mode));
  assert.ok(validMode([3840, 2160, 3520, 1920]));
  for (const invalid of [[800, 480], [800, 480, 0, 241], [800, 480, 481, 0],
    [1234, 560, -1, 0], [800, 480, 0, 0.1], [4000, 2200, 0, 0]]) {
    assert.equal(validMode(invalid), false);
  }
});

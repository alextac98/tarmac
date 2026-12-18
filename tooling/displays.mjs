// A mode is the same four numbers as video.sock.display. Margins are totals.
export function validMode(mode) {
  if (!Array.isArray(mode) || mode.length !== 4 || !mode.every(Number.isInteger)) return false;
  const [w, h, x, y] = mode;
  return w <= 3840 && h <= 2160 && x >= 0 && y >= 0 && w - x >= 320 && h - y >= 240;
}

// A grid measured at the default video size may differ at other resolutions.
export function touchGridFor(radio, mode) {
  return !radio.local && radio.modes?.[0]?.join() === mode.join() ? radio.defaultTouchGrid : undefined;
}

export function visibleSize([w, h, x, y]) {
  return (w - x) + ' × ' + (h - y);
}

export function modesOf(radio, standard) {
  // Keep the radio default first. Full-frame alternatives can have the
  // same video size but a different visible rectangle.
  const modes = [...(radio.modes ?? []), ...standard];
  return [...new Map(modes.map(mode => [mode.join(), mode])).values()];
}

export function normalized(text) {
  return text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
}

// The server replaces the previous session on load. Claim the library before
// reading it so an older tab can't overwrite it while waiting for its next frame.
export function openDisplayLibrary(storage, session) {
  const key = 'tarmac.preview.displays.v1';
  const owner = key + '.session';
  storage.setItem(owner, session);
  const raw = storage.getItem(key);
  let data = null;
  try { data = JSON.parse(raw); } catch { /* Leave invalid data alone until the next save. */ }
  return {
    data,
    save(data) {
      if (storage.getItem(owner) !== session) return false;
      storage.setItem(key, JSON.stringify(data));
      return true;
    },
  };
}

export function matches(radios, query) {
  const words = query.split(/\s+/).map(normalized).filter(Boolean);
  const results = [];
  for (const radio of radios) {
    const key = normalized(radio.name);
    // A model number such as the 5 in IONIQ 5 must not match the 5 in Gen5W.
    const radioWords = radio.name.split(/\s+/).map(normalized);
    const terms = words.filter(word =>
      word.length === 1 || /^\d+$/.test(word) ? !radioWords.includes(word) : !key.includes(word));
    // All terms must match the same vehicle, including the model year.
    const cars = radio.cars.filter(([name, start, end]) => terms.every(term => {
      if (start && /^\d{4}$/.test(term)) return start <= Number(term) && Number(term) <= end;
      // Keep "N" out of Hyundai, but let "EV 6" match EV6 and "K 5" match K5.
      if (term.length === 1) return name.toLowerCase().match(/\p{L}+|\p{N}+/gu)?.includes(term);
      return normalized(name).includes(term);
    }));
    if (!terms.length || cars.length) results.push({radio, cars});
  }
  return results;
}

export function vehicleLabel([name, start, end]) {
  if (!start) return name;
  return (start === end ? start : start + '–' + end) + ' ' + name;
}

export function savedRadio(id, name, aliases, mode) {
  const cars = new Map();
  for (const alias of aliases.split(',')) {
    const key = normalized(alias);
    if (key && !cars.has(key)) cars.set(key, [alias.trim()]);
  }
  return {id, name: name.trim(), cars: [...cars.values()], modes: [mode], local: true};
}

import {matches, modesOf, normalized, openDisplayLibrary, savedRadio, touchGridFor, validMode, vehicleLabel, visibleSize} from './displays.mjs';

const byId = id => document.getElementById(id);
const screen = byId('screen');
const message = byId('message');
const ctx = screen.getContext('2d', {alpha: false});
const session = crypto.randomUUID();
const chooser = byId('chooser');
const search = byId('search');
const editor = byId('editor');
const fields = [...editor.querySelectorAll('input[type=number]')];
const modes = byId('modes');
const save = byId('save');
const name = byId('name');
const aliases = byId('aliases');

byId('restart').onclick = () => location.reload();
let catalog, generic;
try {
  const response = await fetch('radios.json');
  if (!response.ok) throw new Error(response.statusText);
  catalog = await response.json();
  generic = catalog.radios.find(radio => radio.id === 'generic');
  if (!generic || !validMode(catalog.standard?.[0])) throw new Error('Missing default display');
} catch (error) {
  message.textContent = 'Could not load the radio catalog. Check the preview terminal, then restart.';
  throw error;
}
const storageWarning = 'Storage unavailable · changes last until reload';
let library;
try {
  library = openDisplayLibrary(localStorage, session);
} catch { byId('status').textContent = storageWarning; }
const stored = library?.data;
let saved = Array.isArray(stored?.saved) ? stored.saved.filter(radio =>
  radio?.local && typeof radio.id === 'string' && typeof radio.name === 'string' &&
  Array.isArray(radio.modes) && radio.modes.length === 1 && validMode(radio.modes[0]) &&
  Array.isArray(radio.cars) && radio.cars.every(car => Array.isArray(car) && typeof car[0] === 'string')) : [];
const radios = () => [...saved, ...catalog.radios];
const defaultMode = radio => radio.modes?.[0] ?? catalog.standard[0];
const overrides = new Map();
for (const {id} of radios()) {
  if (validMode(stored?.overrides?.[id])) overrides.set(id, stored.overrides[id]);
}
const activeMode = radio => overrides.get(radio.id) ?? defaultMode(radio);
const note = radio => radio.local ? 'Saved locally' : radio.note ?? 'Sample layout · projection size unmeasured';
const frameSize = ([w, h]) => w + ' × ' + h;
const same = (a, b) => a.join() === b.join();

let current, display, renderedDisplay;
let timer;
let pending = Promise.resolve();
let ended = false;

function endSession() {
  ended = true;
  clearTimeout(timer);
  chooser.close();
  editor.close();
  for (const id of ['choose', 'resize', 'lighting', 'obd']) byId(id).disabled = true;
  screen.hidden = true;
  message.hidden = false;
  message.textContent = 'This session ended. Reload to start a new preview here.';
}

function selectDisplay(radio, mode = activeMode(radio), start = false) {
  current = radio;
  display = mode;
  if (same(mode, defaultMode(radio))) overrides.delete(radio.id);
  else overrides.set(radio.id, mode);
  byId('current').textContent = radio.name;
  byId('size').textContent = visibleSize(mode);
  const source = radio.modes?.some(item => same(item, mode)) ? note(radio)
    : catalog.standard.some(item => same(item, mode)) ? 'Full-frame sample' : 'Custom layout';
  byId('info').value = source + ' · ' + frameSize(mode) + ' frame · ' + visibleSize(mode) + ' visible';
  if (!start && library) {
    try {
      if (!library.save({saved, id: radio.id, overrides: Object.fromEntries(overrides)})) return endSession();
    } catch { byId('status').textContent = storageWarning; }
  }
  update(undefined, start);
}

// Serialize input with telemetry. The worker needs geometry, never vehicle names.
let queuedScroll, gesture, scrollable = false;
function update(input = {}, start = false) {
  clearTimeout(timer);
  queuedScroll = input.scroll === undefined ? undefined : input;
  const selection = display;
  const obd = byId('obd').checked;
  const controls = {session, display, touchGrid: touchGridFor(current, display),
    night: byId('lighting').value === 'night', obd};
  const request = pending.then(async () => {
    if (ended) return;
    if (queuedScroll === input) queuedScroll = undefined;
    const body = JSON.stringify({...controls, ...input});
    const response = await fetch(start ? 'start' : 'frame', {
      method: 'POST', headers: {'Content-Type': 'application/json'}, body
    });
    if (response.status === 409) return endSession();
    if (!response.ok) throw new Error(response.statusText);
    const page = response.headers.get('X-Dashboard-Page');
    const frame = await createImageBitmap(await response.blob());
    if (ended) return frame.close();
    if (screen.width !== frame.width || screen.height !== frame.height) {
      screen.width = frame.width;
      screen.height = frame.height;
      screen.style.setProperty('--ratio', frame.width / frame.height);
    }
    ctx.drawImage(frame, 0, 0);
    frame.close();
    renderedDisplay = selection;
    scrollable = ['settings', 'display', 'touch', 'network', 'system', 'help'].includes(page);
    screen.setAttribute('aria-label', 'Tarmac touchscreen · ' + page);
    message.hidden = true;
    screen.hidden = false;
    const live = obd && (page === 'perf' || page === 'home');
    if (!document.hidden && request === pending) timer = setTimeout(() => update(), live ? 80 : 5000);
  }).catch(error => {
    if (ended) return;
    screen.hidden = true;
    message.hidden = false;
    message.textContent = error.message + '. Check the preview terminal, then reload this tab.';
  });
  pending = request;
}

// Coalesce movement behind the frame in flight. A tap or display change
// starts a new request so movement cannot spill into the next section.
function scrollByPixels(delta) {
  if (!scrollable || display !== renderedDisplay) return;
  const dy = Math.round(delta * screen.height / screen.getBoundingClientRect().height);
  if (!dy) return;
  const scroll = Math.max(-8192, Math.min(8192, (queuedScroll?.scroll ?? 0) + dy));
  if (queuedScroll) queuedScroll.scroll = scroll;
  else update({scroll});
}

screen.addEventListener('wheel', event => {
  if (!scrollable || event.ctrlKey) return;
  event.preventDefault();
  const unit = event.deltaMode === 1 ? 20 : event.deltaMode === 2 ? screen.clientHeight : 1;
  scrollByPixels(event.deltaY * unit);
}, {passive: false});

screen.addEventListener('pointerdown', event => {
  if (!event.isPrimary || event.button !== 0 || display !== renderedDisplay) return;
  screen.setPointerCapture(event.pointerId);
  gesture = {id: event.pointerId, x: event.clientX, y: event.clientY, display, dragged: false};
});
function drag(event) {
  if (gesture?.id !== event.pointerId || gesture.display !== display) return;
  const dy = gesture.y - event.clientY;
  if (!gesture.dragged && Math.hypot(gesture.x - event.clientX, dy) < 7) return;
  gesture.dragged = true;
  gesture.y = event.clientY;
  scrollByPixels(dy);
}
screen.addEventListener('pointermove', drag);
screen.addEventListener('lostpointercapture', event => {
  if (gesture?.id === event.pointerId) gesture = undefined;
});
screen.addEventListener('pointerup', event => {
  drag(event);
  if (gesture?.id !== event.pointerId || gesture.dragged || gesture.display !== display) return;
  const box = screen.getBoundingClientRect();
  const x = Math.floor((event.clientX - box.left) * screen.width / box.width);
  const y = Math.floor((event.clientY - box.top) * screen.height / box.height);
  if (x >= 0 && x < screen.width && y >= 0 && y < screen.height) update({tap: [x, y]});
});

function renderResults() {
  const results = byId('results');
  results.replaceChildren();
  const list = matches(radios(), search.value);
  for (const {radio, cars} of list) {
    const button = document.createElement('button');
    button.className = 'result';
    button.setAttribute('aria-pressed', current === radio);
    const heading = document.createElement('div');
    heading.className = 'row';
    heading.textContent = radio.name;
    const size = document.createElement('span');
    size.className = 'tag';
    size.textContent = radio.modes || overrides.has(radio.id) ? visibleSize(activeMode(radio)) : 'Sample';
    heading.append(size);
    const labels = cars.map(vehicleLabel);
    const description = document.createElement('small');
    description.textContent = labels.slice(0, 2).join(' · ') + (labels.length > 2 ? ' +' + (labels.length - 2) : '');
    const source = document.createElement('small');
    source.textContent = overrides.has(radio.id) ? 'Local override · ' + note(radio) : note(radio);
    button.title = labels.join(', ');
    button.append(heading, description, source);
    button.onclick = () => { chooser.close(); selectDisplay(radio); };
    results.append(button);
  }
  results.scrollTop = 0;
  byId('count').textContent = list.length ? list.length + (list.length === 1 ? ' display' : ' displays') : 'No matches';
}

byId('choose').onclick = () => {
  search.value = '';
  renderResults();
  chooser.showModal();
};
search.oninput = renderResults;
search.onkeydown = event => {
  if (event.key === 'Enter') byId('results').firstElementChild?.click();
};
for (const button of document.querySelectorAll('.close')) button.onclick = () => button.closest('dialog').close();

let editing, choices;
const readMode = () => fields.map(field => field.valueAsNumber);
function showSize() {
  const mode = readMode();
  const summary = byId('summary');
  const valid = validMode(mode);
  summary.value = valid ? visibleSize(mode) + ' visible' : 'Check frame and margins · minimum visible size 320 × 240';
  summary.classList.toggle('invalid', !valid);
  fields[2].max = mode[0] - 320;
  fields[3].max = mode[1] - 240;
  const index = choices.findIndex(choice => same(mode, choice));
  modes.value = index === -1 ? 'custom' : String(index);
}
function fill(mode) {
  fields.forEach((field, index) => { field.value = mode[index]; });
  showSize();
}

function editDisplay(radio, mode) {
  editing = radio;
  choices = modesOf(radio, catalog.standard);
  byId('source').textContent = radio.name + ' · ' + note(radio);
  modes.replaceChildren();
  choices.forEach((choice, index) => {
    const crop = choice[2] || choice[3] ? visibleSize(choice) + ' visible' : 'Full frame';
    modes.add(new Option(frameSize(choice) + ' · ' + crop + (index ? '' : ' (default)'), index));
  });
  modes.add(new Option('Custom visible size…', 'custom'));
  fill(mode);
  byId('forget').hidden = !radio.local;
  byId('save-label').textContent = radio.local ? 'Update this saved radio' : 'Save as a radio in this browser';
  name.value = radio.local ? radio.name : '';
  name.setCustomValidity('');
  aliases.value = radio.local ? radio.cars.map(vehicleLabel).join(', ') : '';
  save.checked = false;
  showSaveFields();
  editor.showModal();
}

byId('resize').onclick = () => editDisplay(current, display);
byId('custom').onclick = () => {
  chooser.close();
  editDisplay(generic, [display[0] - display[2], display[1] - display[3], 0, 0]);
  aliases.value = search.value.trim();
  fields[0].focus();
  fields[0].select();
};
modes.onchange = () => {
  if (modes.value === 'custom') {
    const [w, h, x, y] = readMode();
    fill([w - x, h - y, 0, 0]);
    modes.value = 'custom';
    fields[0].focus();
    fields[0].select();
  } else fill(choices[modes.value]);
};
for (const field of fields) {
  field.oninput = showSize;
  field.onpaste = event => {
    const pair = event.clipboardData.getData('text').match(/^\s*(\d+)\s*[x×]\s*(\d+)\s*$/i);
    if (!pair) return;
    event.preventDefault();
    const [w, h] = pair.slice(1).map(Number);
    if (field === fields[0] || field === fields[1]) fill([w, h, 0, 0]);
    else fill([...readMode().slice(0, 2), w, h]);
  };
}
byId('uncrop').onclick = () => fill([...readMode().slice(0, 2), 0, 0]);
byId('reset').onclick = () => fill(defaultMode(editing));
function showSaveFields() {
  byId('details').hidden = !save.checked;
  name.disabled = aliases.disabled = !save.checked;
  name.required = save.checked;
}
save.onchange = showSaveFields;
name.oninput = () => name.setCustomValidity('');
byId('dimensions').onsubmit = event => {
  event.preventDefault();
  const mode = readMode();
  if (!validMode(mode)) return;
  let radio = editing;
  if (save.checked) {
    const id = editing.local ? editing.id : crypto.randomUUID();
    const key = normalized(name.value);
    if (!key || radios().some(item => item.id !== id && normalized(item.name) === key)) {
      name.setCustomValidity('Enter a unique radio name.');
      name.reportValidity();
      return;
    }
    radio = savedRadio(id, name.value, aliases.value, mode);
    saved = [radio, ...saved.filter(item => item.id !== id)];
  }
  editor.close();
  selectDisplay(radio, mode);
};
byId('forget').onclick = () => {
  if (!confirm('Remove “' + editing.name + '” from this browser?')) return;
  saved = saved.filter(radio => radio.id !== editing.id);
  overrides.delete(editing.id);
  editor.close();
  selectDisplay(generic);
};

for (const id of ['lighting', 'obd']) byId(id).onchange = () => update();
document.addEventListener('visibilitychange', () => {
  clearTimeout(timer);
  if (!document.hidden && !screen.hidden) update();
});
const previous = radios().find(radio => radio.id === stored?.id);
selectDisplay(previous ?? generic, undefined, true);
byId('choose').disabled = byId('resize').disabled = false;

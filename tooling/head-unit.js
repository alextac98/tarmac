// SPDX-License-Identifier: GPL-3.0-or-later
const byId = id => document.getElementById(id);
const screen = byId('screen');
const ctx = screen.getContext('2d', {alpha: false});
const layout = byId('layout');
const lighting = byId('lighting');
const stage = document.querySelector('main');
const panel = document.querySelector('section');
const state = byId('state');
const connect = byId('connect');
const stop = byId('stop');
const expand = byId('expand');
let ws, decoder, config, mode, gesture, timer;
let layouts, usb;

function status(title, message, ready) {
  byId('title').textContent = title;
  byId('message').textContent = message;
  connect.hidden = !ready;
  panel.hidden = false;
}

function select() {
  mode = layouts[layout.selectedIndex].mode;
  const [w, h, x, y] = mode;
  screen.width = w - x;
  screen.height = h - y;
  screen.style.setProperty('--ratio', screen.width / screen.height);
  byId('geometry').textContent = screen.width + ' × ' + screen.height + ' visible · ' + w + ' × ' + h + ' frame';
}

function disconnect(message) {
  clearTimeout(timer);
  gesture = undefined;
  ws?.close();
  ws = undefined;
  if (decoder && decoder.state !== 'closed') decoder.close();
  decoder = config = undefined;
  ctx.clearRect(0, 0, screen.width, screen.height);
  screen.hidden = stop.hidden = expand.hidden = true;
  if (document.fullscreenElement) document.exitFullscreen();
  layout.disabled = false;
  layout.title = '';
  state.textContent = 'Offline';
  state.classList.remove('live');
  status(usb ? 'Connect your Tarmac board' : 'Try a head unit', message || (usb
    ? 'Use the USB data port on your board. Connecting lets this tab see and control the real dashboard and paired phone.'
    : 'Choose a display and start a temporary dashboard. The demo goes as far as the CarPlay pairing screen.'), true);
}

// Find a NAL header with either Annex-B start code (00 00 01 or 00 00 00 01).
function nal(bytes, type) {
  for (let i = 3; i < bytes.length; i++) {
    if (bytes[i - 1] === 1 && !bytes[i - 2] && !bytes[i - 3] && (bytes[i] & 31) === type) return i;
  }
  return -1;
}

function paint(frame) {
  try {
    const [w, h, x, y] = mode;
    if (frame.displayWidth !== w || frame.displayHeight !== h) {
      disconnect('The video size changed. Reconnect to negotiate the display again.');
      return;
    }
    ctx.drawImage(frame, Math.floor(x / 2), Math.floor(y / 2), screen.width, screen.height,
      0, 0, screen.width, screen.height);
    if (screen.hidden) {
      clearTimeout(timer);
      screen.hidden = false;
      panel.hidden = true;
      expand.hidden = !document.fullscreenEnabled;
      state.textContent = 'H.264';
      state.classList.add('live');
    }
  } finally {
    frame.close();
  }
}

function video(buffer) {
  const view = new DataView(buffer);
  if (view.getUint16(0) === 1) {
    config = new Uint8Array(buffer, 2);
    const sps = nal(config, 7);
    if (sps < 0 || nal(config, 8) < 0) throw new Error('Invalid H.264 configuration');
    const codec = 'avc1.' + [...config.slice(sps + 1, sps + 4)].map(n => n.toString(16).padStart(2, '0')).join('');
    decoder.configure({codec, optimizeForLatency: true});
    return;
  }
  const timestamp = Number(view.getBigUint64(2));
  let data = new Uint8Array(buffer, 10);
  const key = nal(data, 5) >= 0;
  // WebCodecs expects the parameter sets in-band with Annex-B keyframes.
  if (key) {
    const combined = new Uint8Array(config.length + data.length);
    combined.set(config);
    combined.set(data, config.length);
    data = combined;
  }
  decoder.decode(new EncodedVideoChunk({type: key ? 'key' : 'delta', timestamp, data}));
}

function start() {
  const socket = ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/project');
  socket.binaryType = 'arraybuffer';
  stop.hidden = false;
  layout.disabled = true;
  layout.title = 'Disconnect to change displays';
  state.textContent = 'Connecting';
  status(usb ? 'Connecting to Tarmac…' : 'Starting the dashboard…', 'Waiting for the first video frame.');
  timer = setTimeout(() => disconnect('No video received. Check the terminal and reconnect.'), 20000);
  const failed = () => {
    if (ws === socket) disconnect('H.264 playback failed. Try a browser with WebCodecs and H.264 support.');
  };
  decoder = new VideoDecoder({output: paint, error: failed});
  socket.onopen = () => {
    if (ws === socket) socket.send(JSON.stringify({
      layout: layout.selectedIndex, night: lighting.value === 'night', token: location.hash.slice(1)
    }));
  };
  socket.onmessage = event => {
    if (ws !== socket) return;
    try { video(event.data); } catch { failed(); }
  };
  socket.onclose = event => {
    if (ws === socket) disconnect(event.reason || 'Connection closed. Check the terminal and reconnect.');
  };
}

layout.onchange = select;
connect.onclick = start;
stop.onclick = () => disconnect();
expand.onclick = () => stage.requestFullscreen();
lighting.onchange = () => { if (ws?.readyState === WebSocket.OPEN) ws.send(lighting.value); };
window.addEventListener('pagehide', () => disconnect());

function touch(action, event) {
  if (gesture?.id !== event.pointerId || ws?.readyState !== WebSocket.OPEN) return;
  const box = screen.getBoundingClientRect();
  const pixel = (p, length, size) => Math.max(0, Math.min(size - 1, Math.floor(p * size / length)));
  const x = pixel(event.clientX - box.left, box.width, screen.width);
  const y = pixel(event.clientY - box.top, box.height, screen.height);
  gesture.x = x;
  gesture.y = y;
  ws.send(JSON.stringify([action, x, y]));
  if (action === 1) gesture = undefined;
}
screen.onpointerdown = event => {
  if (!event.isPrimary || event.button !== 0 || gesture) return;
  screen.setPointerCapture(event.pointerId);
  gesture = {id: event.pointerId};
  touch(0, event);
};
screen.onpointermove = event => touch(2, event);
screen.onpointerup = event => touch(1, event);
function release() {
  if (gesture && ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify([1, gesture.x, gesture.y]));
  gesture = undefined;
}
screen.onlostpointercapture = event => { if (gesture?.id === event.pointerId) release(); };
window.addEventListener('blur', release);
screen.oncontextmenu = event => event.preventDefault();

try {
  ({usb, layouts} = await (await fetch('layouts.json')).json());
  byId('source').textContent = usb ? 'USB device' : 'Local demo';
  byId('hint').textContent = usb ? 'Changes are saved on the board · No audio' : 'Temporary settings · No phone or audio';
  connect.textContent = usb ? 'Connect over USB' : 'Start demo';
  for (const {name, mode: [w, h, x, y]} of layouts) {
    layout.add(new Option(name + ' · ' + (w - x) + ' × ' + (h - y)));
  }
  select();
  if (!window.VideoDecoder) {
    status('Video playback unavailable', 'Open the loopback URL in a browser with WebCodecs and H.264 support.');
  } else if (usb) disconnect();
  else start();
} catch {
  status('Head unit unavailable', 'Check the terminal and reload this page.');
}

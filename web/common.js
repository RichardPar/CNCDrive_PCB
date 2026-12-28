'use strict';
// What every milling mode shares: helpers, the tool list, the machine column,
// the table view, status polling and the webcam. The page's own script, loaded
// after this one, provides render(), draw(), refresh(), stock() and `page`.

const $ = (id) => document.getElementById(id);

let state = null;      // /api/state
let job = null;        // /api/toolpaths
let machine = null;    // /api/machine status
let reconnecting = null; // set while a lost link is being reopened
let wasLinked = null;
let tab = 'board';
let view = '2d';
let jogStep = Number(localStorage.getItem('cncdrive.jogStep')) || 1;
let spindleSpeed = null; // chosen manual speed (S)
let jogFeed = Number(localStorage.getItem('cncdrive.jogFeed')) || 500;
let runs = {};         // what has been run on this board, by operation
let running = null;    // operation now running
let ports = [];
let port = 'simulator';
const hidden = new Set(JSON.parse(localStorage.getItem('cncdrive.hidden') || '[]'));
const cam = { x: 50, y: 35, scale: 6 };
const orbit = { yaw: -0.6, pitch: 0.9, zoom: 1 };

// ---------- Helpers ----------

function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'class') el.className = v;
    else if (k in el) el[k] = v;
    else el.setAttribute(k, v);
  }
  el.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}

let toastTimer;
function toast(message) {
  const t = $('toast');
  t.textContent = message;
  t.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.remove('show'), 7000);
}

async function api(path, method = 'GET', body) {
  const res = await fetch('/api/' + path, {
    method,
    headers: body ? { 'Content-Type': 'application/json' } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  let data = {};
  try { data = JSON.parse(text); } catch { data = { error: text }; }
  if (!res.ok) throw new Error(data.error || res.statusText);
  return data;
}

/** Run an action and show any failure to the user. */
const guard = (fn) => async (...args) => {
  try { await fn(...args); } catch (e) { toast(e.message); }
};

// ---------- Machine ----------

async function scanPorts() {
  ports = await api('ports');
  if (port !== 'simulator' && !ports.some((p) => p.path === port)) port = 'simulator';
  renderMachine();
}

const act = guard(async (action) => {
  await api('machine', 'POST', action);
  await poll();
});

// ---------- Form controls ----------

function number(label, key, step = 0.1) {
  return h('label', { class: 'field' }, label,
    h('input', {
      type: 'number', step, value: state.settings[key],
      onchange: (e) => saveSettings({ [key]: Number(e.target.value) }),
    }));
}

function select(label, value, options, onchange) {
  const el = h('select', { onchange: (e) => onchange(e.target.value) },
    options.map(([v, text]) => h('option', { value: v }, text)));
  el.value = value;
  return h('label', { class: 'field' }, label, el);
}

function check(label, checked, onchange) {
  return h('label', { class: 'field' }, label,
    h('input', { type: 'checkbox', checked, onchange: (e) => onchange(e.target.checked) }));
}

const setting = (label, key) => check(label, state.settings[key], (v) => saveSettings({ [key]: v }));
const warnings = (list) => (list || []).map((w) => h('div', { class: 'warn' }, w));
const note = (text) => h('p', { class: 'note' }, text);

// ---------- Machine profiles ----------

const machineProfileAction = guard(async (action, name) => {
  try { await api('machines', 'POST', { action, name }); } finally { await refresh(); }
  fit();
});

/** Which CNC this is, and its size, at the head of the machine column. Changes
 *  are kept with the chosen machine. */
function machineProfile() {
  const s = state.settings;
  const { names, active, presets } = state.machines;
  const unused = presets.filter((n) => !names.includes(n));
  const ask = (action, question, offered) => {
    const name = prompt(question, offered)?.trim();
    if (name) machineProfileAction(action, name);
  };
  const bed = (label, key, travel) => h('label', { class: 'field' }, label,
    h('input', {
      type: 'number', step: 1, min: 0, value: s[key] || s[travel],
      onchange: (e) => saveSettings({ [key]: Number(e.target.value) || 0 }),
    }));
  const picker = select('Machine', active, names.map((n) => [n, n]), (name) => machineProfileAction('select', name));
  picker.classList.add('pick');
  return h('details', {
    class: 'tools',
    open: localStorage.getItem('cncdrive.machineOpen') === 'yes',
    ontoggle: (e) => localStorage.setItem('cncdrive.machineOpen', e.target.open ? 'yes' : 'no'),
  },
    h('summary', {}, `Machine: ${active}`),
    picker,
    h('div', { class: 'row' },
      h('button', { onclick: () => ask('add', 'Name of the new machine (it starts with the sizes shown):', '') }, 'New…'),
      h('button', { onclick: () => ask('rename', 'Rename this machine to:', active) }, 'Rename…'),
      h('button', {
        disabled: names.length < 2,
        onclick: () => confirm(`Delete the machine “${active}”?`) && machineProfileAction('delete'),
      }, 'Delete')),
    unused.length > 0 && select('Add a preset', '', [['', 'Choose…'], ...unused.map((n) => [n, n])],
      (name) => name && machineProfileAction('preset', name)),
    number('Travel X mm', 'travel_x', 1),
    number('Travel Y mm', 'travel_y', 1),
    number('Travel Z mm', 'travel_z', 1),
    bed('Bed width mm', 'bed_width', 'travel_x'),
    bed('Bed depth mm', 'bed_height', 'travel_y'),
    number('Tool change lift mm', 'toolchange_z', 1),
    note('How far above the work the bit is left when a job ends. Lower it if Z runs into its top stop.'));
}

// ---------- Tool list ----------

const KINDS = { vbit: 'V carve', drill: 'Drill', endmill: 'End mill', ball: 'Ball nose', surface: 'Surfacing' };
const toolName = (t) => (t.kind === 'vbit' ? `V carve ${t.angle}° · ${t.dia} mm tip` : `${KINDS[t.kind]} ${t.dia} mm`);
const ofKind = (kind) => state.tools.filter((t) => t.kind === kind);
let newTool = { kind: 'drill', dia: 1.2, angle: 30 };
const openBits = new Set(); // bits whose settings are showing

/** Which settings each kind of bit carries, and where they sit in its entry. */
const BIT_FIELDS = {
  vbit: ['iso', [
    ['feed', 'Feed mm/min', 10],
    ['plunge', 'Plunge mm/min', 5],
    ['spindle', 'Spindle (S)', 500],
  ]],
  drill: ['drill', [
    ['plunge', 'Plunge mm/min', 5],
    ['peck', 'Step down mm', 0.1],
    ['spindle', 'Spindle (S)', 500],
  ]],
};

const bitKey = (t) => `${t.kind}|${t.angle}|${t.dia}`;

/** A bit in the list that opens to show the settings belonging to it. */
function bitEntry(tool, remove) {
  const [group, fields] = BIT_FIELDS[tool.kind];
  const inUse = page.toolInUse(tool);
  return h('li', { class: 'bit' },
    h('details', {
      open: openBits.has(bitKey(tool)),
      ontoggle: (e) => (e.target.open ? openBits.add(bitKey(tool)) : openBits.delete(bitKey(tool))),
    },
    h('summary', {}, toolName(tool), inUse && h('em', {}, ' · in use')),
    fields.map(([field, label, step]) => h('label', { class: 'field' }, label,
      h('input', {
        type: 'number', step, value: tool[group][field],
        onchange: (e) => saveTools(state.tools.map((t) => (t === tool
          ? { ...t, [group]: { ...t[group], [field]: Number(e.target.value) } }
          : t))),
      })))),
    remove);
}

const saveTools = guard(async (tools) => {
  try { await api('tools', 'PUT', tools); } finally { await refresh(); }
});

/** The bits you own: collapsible, with add and remove. */
function toolList() {
  const input = (key, step) => h('input', {
    type: 'number', step, min: 0, value: newTool[key], onchange: (e) => { newTool[key] = Number(e.target.value); },
  });
  const kind = select('Type', newTool.kind, Object.entries(KINDS), (v) => {
    newTool = { ...newTool, kind: v, dia: { vbit: 0.1, surface: 25 }[v] ?? 1.0 };
    render();
  });
  return h('details', {
    class: 'tools',
    open: localStorage.getItem('cncdrive.toolsOpen') !== 'no',
    ontoggle: (e) => localStorage.setItem('cncdrive.toolsOpen', e.target.open ? 'yes' : 'no'),
  },
  h('summary', {}, `Tool list (${state.tools.length})`),
  h('ul', {}, state.tools.map((t, i) => {
    const remove = h('button', {
      title: `Remove ${toolName(t)}`,
      onclick: () => confirm(`Remove ${toolName(t)} from the list?`) && saveTools(state.tools.filter((_, k) => k !== i)),
    }, '✕');
    return BIT_FIELDS[t.kind] ? bitEntry(t, remove) : h('li', {}, h('span', {}, toolName(t)), remove);
  })),
  kind,
  newTool.kind === 'vbit' && h('label', { class: 'field' }, 'Angle °', input('angle', 5)),
  h('label', { class: 'field' }, newTool.kind === 'vbit' ? 'Tip mm' : 'Diameter mm', input('dia', 0.1)),
  h('button', {
    onclick: () => {
      const vbit = newTool.kind === 'vbit';
      const added = { ...newTool, angle: vbit ? newTool.angle : 0 };
      if (state.tools.some((t) => t.kind === added.kind && t.dia === added.dia && t.angle === added.angle)) {
        return toast(`${toolName(added)} is already in the list.`);
      }
      // A new bit starts with the settings now in use; open it to adjust them.
      if (BIT_FIELDS[added.kind]) openBits.add(bitKey(added));
      return saveTools([...state.tools, added]);
    },
  }, 'Add to list'));
}

/** A dropdown of list entries. A value in use but no longer listed stays visible. */
function pick(label, current, choices, onchange) {
  const known = choices.some(([value]) => value === current.value);
  const field = select(label, current.value, known ? choices : [...choices, [current.value, `${current.text} (not in list)`]], onchange);
  field.classList.add('pick');
  return field;
}

/** The controls that stay on screen whichever tab is open. */
function machineControls() {
  const connected = machine?.connected;
  if (!connected) {
    return [
      machineProfile(),
      h('h2', {}, 'Connection'),
      select('Port', port,
        [['simulator', 'Simulator'], ...ports.map((p) => [p.path, `${p.path} · ${p.description}`])],
        (v) => { port = v; }),
      h('div', { class: 'row' },
        h('button', { class: 'primary', onclick: () => act({ action: 'connect', port }) }, 'Connect'),
        h('button', { onclick: guard(scanPorts) }, 'Rescan USB')),
      reconnecting && h('div', { class: 'warn' },
        `Connection to ${reconnecting.port} lost. Trying again until it returns… ${reconnecting.error}`,
        h('div', { class: 'row' }, h('button', { onclick: () => act({ action: 'disconnect' }) }, 'Stop trying'))),
      note('The simulator behaves like a GRBL machine with a slightly warped board. A Genmitsu appears as a USB serial port.'),
      machine?.message && h('div', { class: 'warn' }, machine.message),
    ];
  }
  const busy = !!machine.task;
  const idle = !busy && machine.state === 'Idle';
  const jog = (label, x, y, z) => h('button', {
    disabled: busy || machine.state === 'Alarm', onclick: () => act({ action: 'jog', x: x * jogStep, y: y * jogStep, z: z * jogStep, feed: jogFeed }),
  }, label);
  const gap = () => h('span');
  const button = (label, action, enabled = idle) => h('button', { disabled: !enabled, onclick: () => act(action) }, label);
  return [
    machineProfile(),
    h('h2', {}, `Connected: ${machine.port}`),
    h('button', { onclick: () => act({ action: 'disconnect' }) }, 'Disconnect'),
    positionReadout(),
    h('h2', {}, 'Jog'),
    select('Step mm', jogStep, [0.025, 0.1, 1, 10, 50].map((v) => [v, v]), (v) => { jogStep = Number(v); localStorage.setItem('cncdrive.jogStep', v); }),
    select('Feed mm/min', jogFeed, [50, 200, 500, 1000].map((v) => [v, v]), (v) => { jogFeed = Number(v); localStorage.setItem('cncdrive.jogFeed', v); }),
    // Z steps above 10 mm are refused by the server.
    h('div', { class: 'jog' },
      gap(), jog('Y+', 0, 1, 0), gap(), gap(), jog('Z+', 0, 0, 1),
      jog('X−', -1, 0, 0), h('button', { onclick: () => act({ action: 'jog_cancel' }) }, '■'), jog('X+', 1, 0, 0), gap(), gap(),
      gap(), jog('Y−', 0, -1, 0), gap(), gap(), jog('Z−', 0, 0, -1)),
    h('div', { class: 'row' },
      button('Set XY zero', { action: 'zero_xy' }),
      button('Set Z zero here', page.zeroZ()),
      button('Go to XY zero', { action: 'goto_zero' })),
    h('div', { class: 'row' },
      h('button', {
        disabled: !idle,
        onclick: () => confirm(page.probeQuestion()) && act(page.touchOff()),
      }, 'Probe Z zero'),
      button('Reset', { action: 'reset' }, true),
      button('Unlock ($X)', { action: 'unlock' }, !busy),
      button('Home ($H)', { action: 'home' }, !busy)),
    page.machineNote(),

    spindleControls(idle),

    h('h2', {}, 'Console'),
    h('pre', { id: 'log' }, machine.log.join('\n')),
  ];
}

/** A coordinate, or a dash until the controller has reported one. */
const shown = (value) => (machine.position_known ? value.toFixed(3) : '—');

/** X, Y and Z as the controller reports them, in both coordinate systems. */
function positionReadout() {
  const cell = (id, value) => h('td', { id }, shown(value));
  return [
    h('h2', {}, 'Position (mm)'),
    h('table', { class: 'position' },
      h('tr', {}, h('th'), h('th', {}, 'Work'), h('th', {}, 'Machine')),
      ['X', 'Y', 'Z'].map((axis, i) => h('tr', {},
        h('th', {}, axis), cell(`work-${i}`, machine.wpos[i]), cell(`machine-${i}`, machine.mpos[i])))),
    note('Work is measured from the zero you set; Machine from the controller’s own origin.'),
  ];
}

/** Keep the readout current without rebuilding the panel. */
function updatePosition() {
  for (let i = 0; i < 3; i++) {
    const work = $(`work-${i}`);
    if (work) work.textContent = shown(machine.wpos[i]);
    const own = $(`machine-${i}`);
    if (own) own.textContent = shown(machine.mpos[i]);
  }
}

/** Start, reverse and stop the spindle by hand. */
function spindleControls(idle) {
  const max = machine.max_speed || 1000;
  if (spindleSpeed === null) spindleSpeed = Math.min(state.settings.spindle, max);
  spindleSpeed = Math.max(0, Math.min(spindleSpeed, max));
  const on = machine.spindle !== 'off';
  const start = (dir) => {
    const way = dir === 'cw' ? 'clockwise' : 'in REVERSE';
    if (confirm(`Start the spindle ${way} at S${spindleSpeed}?`)) act({ action: 'spindle', dir, speed: spindleSpeed });
  };
  const button = (label, dir) => h('button', {
    class: machine.spindle === dir ? 'on' : '',
    disabled: !idle || spindleSpeed <= 0,
    onclick: () => start(dir),
  }, label);
  return [
    h('h2', {}, 'Spindle'),
    h('p', { class: 'note stat' }, on
      ? `Running ${machine.spindle === 'cw' ? 'clockwise' : 'in reverse'} at S${machine.speed}`
      : 'Off'),
    h('label', { class: 'field' }, `Speed S (max ${max})`,
      h('input', {
        type: 'number', min: 0, max, step: Math.max(1, Math.round(max / 20)), value: spindleSpeed, disabled: !idle,
        onchange: (e) => {
          spindleSpeed = Math.max(0, Math.min(Number(e.target.value) || 0, max));
          // A running spindle changes speed straight away.
          if (on) act({ action: 'spindle', dir: machine.spindle, speed: spindleSpeed });
          else render();
        },
      })),
    h('div', { class: 'row' },
      button('On (CW)', 'cw'),
      button('Reverse (CCW)', 'ccw'),
      h('button', { class: 'danger', disabled: !idle, onclick: () => act({ action: 'spindle', dir: 'off', speed: 0 }) }, 'Off')),
    machine.laser_mode && h('div', { class: 'warn' }, 'The controller is in laser mode ($32=1): the spindle may only turn during cutting moves.'),
    note('Drills and end mills cut clockwise. Reverse works only if your controller board has the direction output wired.'),
  ];
}

function renderMachine() {
  if (!state) return;
  const box = $('controls');
  const scroll = box.scrollTop;
  box.replaceChildren(...machineControls().flat(3).filter(Boolean));
  box.scrollTop = scroll;
  const log = $('log');
  if (log) log.scrollTop = log.scrollHeight;
}

/** Check boxes that show and hide parts of the board view. */
function layerToggles(layers) {
  $('layers').replaceChildren(...layers.map(([id, label]) => h('label', {},
    h('input', {
      type: 'checkbox', checked: !hidden.has(id),
      onchange: (e) => {
        e.target.checked ? hidden.delete(id) : hidden.add(id);
        localStorage.setItem('cncdrive.hidden', JSON.stringify([...hidden]));
        draw();
      },
    }), label)));
}

// ---------- Table view ----------

const canvas = $('canvas');
const ctx = canvas.getContext('2d');

const toScreen = (x, y) => [canvas.clientWidth / 2 + (x - cam.x) * cam.scale, canvas.clientHeight / 2 - (y - cam.y) * cam.scale];
const toWorld = (px, py) => [cam.x + (px - canvas.clientWidth / 2) / cam.scale, cam.y - (py - canvas.clientHeight / 2) / cam.scale];

/** The table in work coordinates: work zero is the blank's lower-left corner. */
function tableRect() {
  const s = state.settings;
  const { w, h: ht } = stock();
  const x = s.bed_center ? (s.travel_x - w) / 2 : s.bed_x;
  const y = s.bed_center ? (s.travel_y - ht) / 2 : s.bed_y;
  return { x: -x, y: -y, w: s.travel_x, h: s.travel_y };
}

function blankFits() {
  const { w, h: ht } = stock();
  const t = tableRect();
  return t.x <= 1e-6 && t.y <= 1e-6 && t.x + t.w >= w - 1e-6 && t.y + t.h >= ht - 1e-6;
}

function fitTo(x, y, w, ht, fill) {
  cam.x = x + w / 2;
  cam.y = y + ht / 2;
  cam.scale = fill * Math.min(canvas.clientWidth / w, canvas.clientHeight / ht);
  draw();
}

/** The bed, taken to be centred under the area the tool can reach. */
function bedRect() {
  const s = state.settings;
  const t = tableRect();
  const [w, ht] = [s.bed_width || t.w, s.bed_height || t.h];
  return { x: t.x + (t.w - w) / 2, y: t.y + (t.h - ht) / 2, w, h: ht };
}

/** Show the whole machine (and the blank, should it hang over). */
function fit() {
  if (!state) return;
  const { w, h: ht } = stock();
  const [reach, bed] = [tableRect(), bedRect()];
  const t = {
    x: Math.min(reach.x, bed.x), y: Math.min(reach.y, bed.y),
    w: Math.max(reach.w, bed.w), h: Math.max(reach.h, bed.h),
  };
  const x0 = Math.min(t.x, 0);
  const y0 = Math.min(t.y, 0);
  fitTo(x0, y0, Math.max(t.x + t.w, w) - x0, Math.max(t.y + t.h, ht) - y0, 0.88);
}

function fitBoard() {
  if (state) fitTo(0, 0, stock().w, stock().h, 0.82);
}

/** Size of a grid square. The grid is only a sense of scale, not a coordinate system. */
const GRID_MM = 10;

/** Grid lines over an area, spaced from the table's corner. */
function gridLines(x0, y0, x1, y1, color, px) {
  const t = tableRect();
  const first = (from, origin) => origin + Math.ceil((from - origin) / GRID_MM) * GRID_MM;
  ctx.strokeStyle = color;
  ctx.lineWidth = px;
  ctx.beginPath();
  for (let x = first(x0, t.x); x <= x1 + 1e-9; x += GRID_MM) trace([[x, y0], [x, y1]], false);
  for (let y = first(y0, t.y); y <= y1 + 1e-9; y += GRID_MM) trace([[x0, y], [x1, y]], false);
  ctx.stroke();
}

/** Bold X and Y lines through work zero, right across the table, and a 0,0 marker. */
function drawAxes(t) {
  const [ox, oy] = toScreen(0, 0);
  const [left, top] = toScreen(Math.min(t.x, 0), Math.max(t.y + t.h, 0));
  const [right, bottom] = toScreen(Math.max(t.x + t.w, 0), Math.min(t.y, 0));
  const line = (x0, y0, x1, y1, color) => {
    ctx.strokeStyle = color;
    ctx.lineWidth = 3;
    ctx.beginPath();
    trace([[x0, y0], [x1, y1]], false);
    ctx.stroke();
  };
  line(left, oy, right, oy, '#ef5350');
  line(ox, top, ox, bottom, '#66bb6a');

  ctx.font = 'bold 12px system-ui, sans-serif';
  ctx.textAlign = 'right';
  ctx.fillStyle = '#ef5350';
  ctx.fillText('X', right - 4, oy - 10);
  ctx.fillStyle = '#66bb6a';
  ctx.textAlign = 'left';
  ctx.fillText('Y', ox + 8, top + 10);

  ctx.strokeStyle = '#ffffff';
  ctx.lineWidth = 2;
  ctx.fillStyle = '#15181c';
  ctx.beginPath();
  ctx.arc(ox, oy, 8, 0, 2 * Math.PI);
  ctx.fill();
  ctx.stroke();
  ctx.fillStyle = '#ffffff';
  ctx.beginPath();
  ctx.arc(ox, oy, 2.5, 0, 2 * Math.PI);
  ctx.fill();
  ctx.textAlign = 'right';
  ctx.fillText('0,0', ox - 12, oy + 14);
  ctx.font = '11px system-ui, sans-serif';
}

/** Text and dimension lines, drawn in screen pixels so they stay legible. */
function drawLabels(dpr) {
  const s = state.settings;
  const size = stock();
  const t = tableRect();
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.font = '11px system-ui, sans-serif';
  ctx.textBaseline = 'middle';

  if (!hidden.has('table')) {
    const bed = bedRect();
    const [left, top] = toScreen(Math.min(t.x, bed.x), Math.max(t.y + t.h, bed.y + bed.h));
    ctx.fillStyle = '#8b949e';
    ctx.textAlign = 'left';
    const scale = hidden.has('grid') ? '' : ` · grid ${GRID_MM} mm`;
    const size = s.bed_width || s.bed_height ? ` · bed ${bed.w} × ${bed.h} mm` : '';
    ctx.fillText(`${state.machines.active} · travel ${s.travel_x} × ${s.travel_y} mm${size}${scale}`, left, top - 9);
  }

  if (!hidden.has('axes')) drawAxes(t);

  // Workpiece dimensions along its top and right edges.
  const [x0, y0] = toScreen(0, 0);
  const [x1, y1] = toScreen(size.w, size.h);
  const gap = 14;
  ctx.strokeStyle = '#ffffffcc';
  ctx.lineWidth = 1;
  ctx.beginPath();
  trace([[x0, y1 - gap], [x1, y1 - gap]], false);
  trace([[x1 + gap, y0], [x1 + gap, y1]], false);
  for (const x of [x0, x1]) trace([[x, y1 - gap - 5], [x, y1 - gap + 5]], false);
  for (const y of [y0, y1]) trace([[x1 + gap - 5, y], [x1 + gap + 5, y]], false);
  ctx.stroke();
  const tag = (text, x, y, angle) => {
    ctx.save();
    ctx.translate(x, y);
    ctx.rotate(angle);
    ctx.fillStyle = '#15181c';
    const w = ctx.measureText(text).width + 10;
    ctx.fillRect(-w / 2, -8, w, 16);
    ctx.fillStyle = '#ffffff';
    ctx.textAlign = 'center';
    ctx.fillText(text, 0, 0);
    ctx.restore();
  };
  tag(`${size.w} mm`, (x0 + x1) / 2, y1 - gap, 0);
  tag(`${size.h} mm`, x1 + gap, (y0 + y1) / 2, -Math.PI / 2);
}

function trace(points, close) {
  points.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
  if (close) ctx.closePath();
}

/** Draw the table, grid and stock, leaving the canvas in millimetres. Returns
 *  the width of a screen pixel in those units. */
function drawTable(dpr, fill, edge) {
  // World coordinates in millimetres, Y up.
  const [ox, oy] = toScreen(0, 0);
  ctx.setTransform(dpr * cam.scale, 0, 0, -dpr * cam.scale, dpr * ox, dpr * oy);
  const px = 1 / cam.scale;
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';

  const t = tableRect();
  if (!hidden.has('table')) {
    const bed = bedRect();
    ctx.fillStyle = '#1f242b';
    ctx.fillRect(bed.x, bed.y, bed.w, bed.h);
    ctx.strokeStyle = '#4a5260';
    ctx.lineWidth = px;
    ctx.strokeRect(bed.x, bed.y, bed.w, bed.h);
    ctx.fillStyle = '#272d35';
    ctx.fillRect(t.x, t.y, t.w, t.h);
    ctx.strokeStyle = '#6b7685';
    ctx.lineWidth = 2 * px;
    ctx.strokeRect(t.x, t.y, t.w, t.h);
  }
  if (!hidden.has('grid')) gridLines(t.x, t.y, t.x + t.w, t.y + t.h, '#ffffff1c', px);

  const { w, h: ht } = stock();
  ctx.fillStyle = fill;
  ctx.fillRect(0, 0, w, ht);
  if (!hidden.has('grid')) gridLines(0, 0, w, ht, '#ffffff26', px);
  ctx.strokeStyle = blankFits() ? edge : '#ff3b30';
  ctx.lineWidth = 1.5 * px;
  ctx.strokeRect(0, 0, w, ht);
  return px;
}

/** How far the drawing has been carried by a drag not yet saved. */
let carried = [0, 0];

/**
 * Drag the drawing about on the work, for a page's pick functions. `box` is
 * what can be taken hold of, [left, front, right, back] in mm, or null when
 * nothing can be moved; `drop` saves the distance it was moved.
 */
function draggable(box, drop, limit = (moved) => moved) {
  let from = null;
  let saving = false;
  const over = ([x, y]) => {
    const b = !saving && box();
    return !!b && x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3];
  };
  return {
    canGrab: over,
    pickStart(at) {
      if (!over(at)) return false;
      from = at;
      return true;
    },
    pickMove(at) {
      // A click that wobbles is not a move.
      const moved = [at[0] - from[0], at[1] - from[1]];
      carried = Math.hypot(...moved) * cam.scale < 3 ? [0, 0] : limit(moved);
      draw();
    },
    async pickEnd() {
      from = null;
      if (!carried[0] && !carried[1]) return;
      saving = true;
      // The drawing stays where it was let go until the saved place arrives.
      try { await drop(carried); } finally {
        saving = false;
        carried = [0, 0];
        draw();
      }
    },
  };
}

/** An offset after a drag, to the nearest half millimetre. */
const dropped = (offset, moved) => (moved ? Math.round((offset + moved) * 2) / 2 : offset);

let drag = null;
let picked = false; // the page is using this drag itself
canvas.addEventListener('pointerdown', (e) => {
  canvas.setPointerCapture(e.pointerId);
  // Other buttons always move the view.
  picked = view === '2d' && e.button === 0 && page.pickStart(toWorld(e.offsetX, e.offsetY));
  if (picked) return;
  drag = [e.clientX, e.clientY];
});
const release = () => {
  drag = null;
  if (!picked) return;
  picked = false;
  page.pickEnd();
};
canvas.addEventListener('pointerup', release);
canvas.addEventListener('pointercancel', release);
canvas.addEventListener('pointermove', (e) => {
  if (view === '2d') {
    const [x, y] = toWorld(e.offsetX, e.offsetY);
    $('cursor').textContent = `X ${x.toFixed(2)}  Y ${y.toFixed(2)}`;
  }
  if (picked) page.pickMove(toWorld(e.offsetX, e.offsetY));
  else if (!drag) canvas.style.cursor = view === '2d' && page.canGrab?.(toWorld(e.offsetX, e.offsetY)) ? 'move' : '';
  if (!drag) return;
  const [dx, dy] = [e.clientX - drag[0], e.clientY - drag[1]];
  drag = [e.clientX, e.clientY];
  if (view === '2d') {
    cam.x -= dx / cam.scale;
    cam.y += dy / cam.scale;
  } else {
    orbit.yaw += dx * 0.01;
    orbit.pitch = Math.max(0, Math.min(1.5, orbit.pitch + dy * 0.01));
  }
  draw();
});
canvas.addEventListener('wheel', (e) => {
  e.preventDefault();
  const f = Math.exp(-e.deltaY * 0.0015);
  if (view === '3d') {
    orbit.zoom *= f;
  } else {
    const before = toWorld(e.offsetX, e.offsetY);
    cam.scale = Math.max(0.5, Math.min(600, cam.scale * f));
    const after = toWorld(e.offsetX, e.offsetY);
    cam.x += before[0] - after[0];
    cam.y += before[1] - after[1];
  }
  draw();
}, { passive: false });

// ---------- Machine status ----------

let lastShape = '';
async function poll() {
  const reply = await api('machine');
  // List the ports once at the start, and again whenever the connection goes.
  // (The status is empty until something has been connected, so keep our own note.)
  const linked = !!reply.status?.connected;
  if (state && !linked && wasLinked !== false) guard(scanPorts)();
  wasLinked = linked;
  machine = reply.status;
  reconnecting = reply.reconnecting;
  runs = page.runs(reply);
  running = page.running(reply);
  // Something on the server changed that this page holds a copy of.
  const stale = !!state && await page.sync(reply);
  if (stale) lastShape = '';
  const connected = !!machine?.connected;
  const n = (v) => v.toFixed(3).padStart(8);
  $('dro').textContent = connected
    ? `${machine.state.padEnd(6)} X${n(machine.wpos[0])} Y${n(machine.wpos[1])} Z${n(machine.wpos[2])}`
    : reconnecting ? 'Reconnecting…' : 'Not connected';
  if (connected) updatePosition();
  const t = machine?.task;
  $('task').textContent = t ? `${t.name}: ${t.done} / ${t.total}` : machine?.message || '';
  $('stop').disabled = !connected;
  const alarmed = connected && machine.state === 'Alarm';
  $('alarm').hidden = !alarmed;
  if (alarmed) {
    $('alarm-text').textContent = (machine.alarm || 'The controller is locked')
      + '. Clear the cause, then Unlock (Reset first if Unlock has no effect).';
  }
  const restore = connected && machine.restore;
  $('restore').hidden = !restore;
  if (restore) {
    const xyz = (v) => ['X', 'Y', 'Z'].map((a, i) => `${a}${v[i].toFixed(3)}`).join(' ');
    // Where the head was, moved by any jogs made since reconnecting.
    const saved = restore.wpos.map((w, i) => w + machine.mpos[i] - restore.mpos[i]);
    $('restore-text').textContent = `The controller reads ${xyz(machine.wpos)}; `
      + `the position saved ${new Date(restore.at * 1000).toLocaleString()} puts the head at ${xyz(saved)}.`
      + (restore.lost ? ' An alarm had put the position in doubt.' : '')
      + (restore.moving ? ' The machine was moving when contact was lost, so this is only approximate.' : '');
  }
  $('pause').disabled = !t || machine.state.startsWith('Hold');
  $('resume').disabled = !machine?.state?.startsWith('Hold');

  // Rebuild the panel only when something that affects its controls changed.
  const shape = JSON.stringify([connected, machine?.state, !!t, machine?.message, page.shape(), runs, running, machine?.spindle, machine?.speed, machine?.max_speed, reconnecting]);
  if (shape !== lastShape) {
    lastShape = shape;
    if (page.liveTab() || stale) render();
    else renderMachine();
  }
  const bar = $('run-progress');
  if (bar && t) bar.value = t.done / Math.max(t.total, 1);
  const log = $('log');
  if (log && machine) {
    const text = machine.log.join('\n');
    if (log.textContent !== text) {
      log.textContent = text;
      log.scrollTop = log.scrollHeight;
    }
  }
  if (connected || stale) draw();
}

async function pollLoop() {
  try { await poll(); } catch { $('dro').textContent = 'Server not responding'; }
  setTimeout(pollLoop, machine?.connected ? 200 : 1000);
}

// ---------- Webcam ----------

let cameraName = null;
let cameraWanted = localStorage.getItem('cncdrive.camera') !== 'off';
let cameraFrame = 0;
let cameraUrl = null;

/** Is there a webcam on the computer that drives the machine? */
async function findCamera() {
  try { cameraName = (await api('camera'))?.name || null; } catch { cameraName = null; }
  showCamera();
  setTimeout(findCamera, 10000);
}

function showCamera() {
  $('camera-toggle').hidden = !cameraName;
  $('camera-toggle').classList.toggle('on', cameraWanted);
  $('camera').hidden = !cameraName || !cameraWanted;
}

/** Fetch pictures one after another, only while the view is on screen. */
async function cameraLoop() {
  let wait = 500;
  if (cameraName && cameraWanted && !document.hidden) {
    try {
      const res = await fetch(`/api/camera/frame?after=${cameraFrame}`);
      if (!res.ok) throw new Error((await res.json()).error);
      cameraFrame = Number(res.headers.get('x-frame'));
      const previous = cameraUrl;
      cameraUrl = URL.createObjectURL(await res.blob());
      $('camera-image').src = cameraUrl;
      if (previous) URL.revokeObjectURL(previous);
      $('camera-name').textContent = cameraName;
      wait = 100;
    } catch (e) {
      // Do not leave an old picture looking live.
      $('camera-image').removeAttribute('src');
      $('camera-name').textContent = e.message;
      wait = 3000;
    }
  }
  setTimeout(cameraLoop, wait);
}

$('camera-toggle').onclick = () => {
  cameraWanted = !cameraWanted;
  localStorage.setItem('cncdrive.camera', cameraWanted ? 'on' : 'off');
  showCamera();
};
$('camera').onclick = () => $('camera').classList.toggle('large');

// ---------- Start ----------

/** Wire up the shared controls and start following the machine. The page has
 *  loaded its data by now. */
function startShared() {
  $('alarm-reset').onclick = () => act({ action: 'reset' });
  $('alarm-unlock').onclick = () => act({ action: 'unlock' });
  $('restore-apply').onclick = () => confirm('Restore only if the head has not been moved by hand, bumped or powered down since. Afterwards, check with “Go to XY zero” (with the tool well clear) and probe Z again.') && act({ action: 'restore_zero' });
  $('restore-discard').onclick = () => confirm('Discard the saved position? You will have to set work zero again.') && act({ action: 'discard_zero' });
  $('stop').onclick = () => act({ action: 'abort' });
  $('pause').onclick = () => act({ action: 'pause' });
  $('resume').onclick = () => act({ action: 'resume' });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && machine?.connected) act({ action: 'abort' });
  });
  $('fit').onclick = () => { orbit.zoom = 1; fit(); };
  $('fit-board').onclick = () => { orbit.zoom = 1; fitBoard(); };
  new ResizeObserver(draw).observe(canvas);
  fit();
  pollLoop();
  findCamera();
  cameraLoop();
}

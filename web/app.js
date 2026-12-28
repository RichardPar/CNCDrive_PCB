'use strict';

const $ = (id) => document.getElementById(id);
const COLORS = { isolation: '#4fc3f7', clearing: '#9575cd', 'mill-holes': '#ffb74d', cutout: '#81c784', align: '#26c6da' };
const DRILL_COLOR = '#f06292';
const opColor = (op) => COLORS[op.id] || DRILL_COLOR;
const layerOf = (op) => (op.id.startsWith('drill-') ? 'drills' : op.id);

let state = null;      // /api/state
let preview = null;    // /api/preview
let job = null;        // /api/toolpaths
let machine = null;    // /api/machine status
let reconnecting = null; // set while a lost link is being reopened
let wasLinked = null;
let tab = 'board';
let view = '2d';
let jogStep = Number(localStorage.getItem('cncdrive.jogStep')) || 1;
let spindleSpeed = null; // chosen manual speed (S)
let jogFeed = Number(localStorage.getItem('cncdrive.jogFeed')) || 500;
let compensate = true;
let remillArea = null;   // [x0, y0, x1, y1] in work mm
let picking = false;     // the next drag on the board draws it
let remillOpen = false;
let remillExtra = Number(localStorage.getItem('cncdrive.extra')) || 0.03;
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
  el.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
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

// ---------- Data ----------

async function refresh() {
  state = await api('state');
  preview = await api('preview');
  job = await api('toolpaths');
  render();
}

const saveSettings = guard(async (patch) => {
  const settings = { ...state.settings, ...patch };
  try {
    await api('settings', 'PUT', settings);
  } finally {
    await refresh();
  }
});

/** Send a zip as it is; the server unpacks it. */
async function loadZip(file) {
  const res = await fetch('/api/archive', { method: 'POST', body: file });
  const text = await res.text();
  let data = {};
  try { data = JSON.parse(text); } catch { data = { error: text }; }
  if (!res.ok) throw new Error(data.error || res.statusText);
  return data;
}

const loadFiles = guard(async (list) => {
  const errors = [];
  // Zips first: one holding a board replaces the files already loaded.
  const zips = (f) => /\.zip$/i.test(f.name);
  for (const f of [...list].sort((a, b) => zips(b) - zips(a))) {
    try {
      if (zips(f)) errors.push(...(await loadZip(f)).problems);
      else await api('files', 'POST', { name: f.name, content: await f.text() });
    } catch (e) { errors.push(`${f.name}: ${e.message}`.replace(`${f.name}: ${f.name}: `, `${f.name}: `)); }
  }
  await refresh();
  fit();
  if (errors.length) toast(errors.join(' · '));
});

const generate = guard(async () => {
  $('task').textContent = 'Generating toolpaths…';
  try {
    job = await api('toolpaths', 'POST');
  } finally {
    $('task').textContent = '';
  }
  render();
});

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

// ---------- Panels ----------

const SIZES = [[50, 70], [70, 100], [100, 100], [100, 150], [100, 160], [150, 200], [200, 300]];

// ---------- Tool list ----------

const KINDS = { vbit: 'V carve', drill: 'Drill', endmill: 'End mill' };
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
  const s = state.settings;
  const [group, fields] = BIT_FIELDS[tool.kind];
  const inUse = tool.kind === 'vbit'
    ? tool.angle === s.vbit_angle && tool.dia === s.vbit_tip
    : s.drill_bits.length === 1 && s.drill_bits[0] === tool.dia;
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
    newTool = { ...newTool, kind: v, dia: v === 'vbit' ? 0.1 : 1.0 };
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

function pickVbit() {
  const s = state.settings;
  const current = { angle: s.vbit_angle, dia: s.vbit_tip, kind: 'vbit' };
  return pick('V bit', { value: `${s.vbit_angle}|${s.vbit_tip}`, text: toolName(current) },
    ofKind('vbit').map((t) => [`${t.angle}|${t.dia}`, toolName(t)]),
    (v) => {
      // The server brings in the rest of the bit's settings.
      const [angle, tip] = v.split('|').map(Number);
      saveSettings({ vbit_angle: angle, vbit_tip: tip });
    });
}

/** Choose a diameter for one setting from the drills or end mills listed. */
function pickSize(label, key, kind) {
  const dia = state.settings[key];
  return pick(label, { value: String(dia), text: toolName({ kind, dia }) },
    ofKind(kind).map((t) => [String(t.dia), toolName(t)]),
    (v) => saveSettings({ [key]: Number(v) }));
}

/** The one drill that makes the holes. */
function pickDrill() {
  const dia = state.settings.drill_bits[0];
  const current = dia === undefined ? { value: '', text: '' } : { value: String(dia), text: toolName({ kind: 'drill', dia }) };
  return pick('Drill', current,
    [...ofKind('drill').map((t) => [String(t.dia), toolName(t)]), ['', 'Each size in the files']],
    (v) => saveSettings({ drill_bits: v ? [Number(v)] : [] }));
}

/** How far the end mill goes down on each pass, and how many passes that makes. */
function pickStep() {
  const step = state.settings.mill_step;
  const depth = state.derived.board_thickness + state.settings.breakthrough;
  const passes = (v) => Math.max(1, Math.ceil(depth / v - 1e-9));
  const label = (v) => `${v} mm · ${passes(v)} pass${passes(v) > 1 ? 'es' : ''}`;
  const steps = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.8, 1.0];
  return pick('Depth step', { value: String(step), text: label(step) },
    steps.map((v) => [String(v), label(v)]),
    (v) => saveSettings({ mill_step: Number(v) }));
}

/** Save and load named sets of settings. */
function profileControls() {
  const { names, active, modified, problem } = state.profiles;
  const send = guard(async (action, name) => {
    try { await api('profiles', 'POST', { action, name }); } finally { await refresh(); }
    if (action === 'load') fit();
  });
  const picker = h('select', {
    onchange: (e) => {
      const name = e.target.value;
      if (name && (!modified || confirm(`Load “${name}”? Unsaved changes to “${active}” will be lost.`))) send('load', name);
      else e.target.value = active || '';
    },
  }, h('option', { value: '' }, names.length ? '— choose to load —' : 'none saved yet'),
    names.map((n) => h('option', { value: n }, n)));
  picker.value = active || '';
  const saveAs = () => {
    const name = prompt('Save these settings as:', active || '')?.trim();
    if (name && (name === active || !names.includes(name) || confirm(`Replace the profile “${name}”?`))) send('save', name);
  };
  return [
    h('h2', {}, 'Profile'),
    h('label', { class: 'field' }, 'Load profile', picker),
    h('div', { class: 'row' },
      h('button', { disabled: !active || !modified, onclick: () => send('save', active) }, 'Save'),
      h('button', { onclick: saveAs }, 'Save as…'),
      h('button', { disabled: !active, onclick: () => send('load', active), title: 'Go back to the saved profile' }, 'Reload'),
      h('button', { disabled: !active, onclick: () => confirm(`Delete the profile “${active}”?`) && send('delete', active) }, 'Delete')),
    active && note(modified ? `“${active}” has unsaved changes.` : `Using “${active}”.`),
    problem && h('div', { class: 'warn' }, problem),
  ];
}

const PANELS = {
  board() {
    const s = state.settings;
    const size = `${s.pcb_width}x${s.pcb_height}`;
    const known = SIZES.some(([w, ht]) => `${w}x${ht}` === size);
    return [
      ...profileControls(),
      h('h2', {}, 'PCB blank'),
      select('Size preset', known ? size : 'custom',
        [...SIZES.map(([w, ht]) => [`${w}x${ht}`, `${w} × ${ht} mm`]), ['custom', 'Custom']],
        (v) => {
          if (v === 'custom') return;
          const [w, ht] = v.split('x').map(Number);
          saveSettings({ pcb_width: w, pcb_height: ht }).then(fit);
        }),
      number('Width (X) mm', 'pcb_width', 1),
      number('Height (Y) mm', 'pcb_height', 1),
      select('Copper thickness', s.copper_um,
        state.options.copper.map(([oz, um]) => [um, `${oz} oz (${um} µm)`]),
        (v) => saveSettings({ copper_um: Number(v) })),
      select('Board thickness', s.substrate_mm,
        state.options.substrates.map((t) => [t, `${t} mm`]),
        (v) => saveSettings({ substrate_mm: Number(v) })),
      setting('Double-sided', 'double_sided'),
      s.double_sided && setting('Pin holes for flipping', 'align_holes'),
      s.double_sided && s.align_holes && [
        pickSize('Pin / drill', 'align_dia', 'drill'),
        number('Hole from board edge mm', 'align_offset', 0.5),
        number('Depth into spoilboard mm', 'align_depth', 0.5),
        note('Drill the pin holes before anything else and push pins in, no higher than the board. After the first side, turn the board over left-to-right onto the same pins, keep XY zero, probe again, and select the other side.'),
      ],

      h('h2', {}, 'Placement'),
      select('Side to mill', s.side, [['bottom', 'Bottom (mirrored)'], ['top', 'Top']], (v) => saveSettings({ side: v })),
      select('Rotation', s.rotation, [0, 90, 180, 270].map((r) => [r, `${r}°`]), (v) => saveSettings({ rotation: Number(v) })),
      setting('Centre on blank', 'center'),
      !s.center && number('Offset X mm', 'offset_x', 0.5),
      !s.center && number('Offset Y mm', 'offset_y', 0.5),
      h('h2', {}, 'CNC table'),
      number('Table X mm', 'travel_x', 1),
      number('Table Y mm', 'travel_y', 1),
      setting('Blank centred on table', 'bed_center'),
      !s.bed_center && number('Blank from left mm', 'bed_x', 1),
      !s.bed_center && number('Blank from front mm', 'bed_y', 1),
      !blankFits() && h('div', { class: 'warn' }, 'The blank does not fit on the table here.'),
      note('Work zero (X0 Y0) is the lower-left corner of the blank as it sits on the bed. For the bottom side, turn the board over left-to-right.'),
      warnings(preview.warnings),
    ];
  },

  files() {
    const input = h('input', {
      type: 'file', multiple: true, hidden: true,
      onchange: (e) => loadFiles([...e.target.files]),
    });
    const roles = [['top_copper', 'Top copper'], ['bottom_copper', 'Bottom copper'], ['outline', 'Board outline'], ['ignore', 'Ignore']];
    return [
      h('h2', {}, 'Design files'),
      h('div', { class: 'drop', onclick: () => input.click() }, 'Drop a zip of your plot files, or Gerber and Excellon drill files, here, or click to choose'),
      input,
      h('div', { class: 'row' }),
      state.files.map((f) => h('div', { class: 'card' },
        h('div', { class: 'title' }, f.name),
        h('div', { class: 'row' },
          (() => {
            const el = h('select', {
              style: 'flex:1;width:auto',
              onchange: guard(async (e) => { await api(`files/${f.id}`, 'PUT', { role: e.target.value }); await refresh(); }),
            }, (f.role === 'drill' ? [['drill', 'Drill'], ['ignore', 'Ignore']] : roles)
              .map(([v, t]) => h('option', { value: v }, t)));
            el.value = f.role;
            return el;
          })(),
          h('button', { onclick: guard(async () => { await api(`files/${f.id}`, 'DELETE'); await refresh(); }) }, 'Remove')),
        warnings(f.warnings))),
      note('A zip with copper in it replaces the files already loaded. Load the copper layer(s), board outline (Edge.Cuts) and both drill files (plated and non-plated). Use the same plot origin for all of them.'),
    ];
  },

  tools() {
    const s = state.settings;
    return [
      toolList(),
      h('h2', {}, 'V bit (isolation)'),
      pickVbit(),
      number('Depth past copper mm', 'extra_depth', 0.01),
      number('Gap left beside copper mm', 'iso_clearance', 0.01),
      select('Depth steps', s.iso_steps, [1, 2, 3, 4, 5].map((n) => [n, `${n} × ${(state.derived.iso_depth / n).toFixed(3)} mm`]),
        (v) => saveSettings({ iso_steps: Number(v) })),
      number('Passes', 'passes', 1),
      number('Pass overlap %', 'overlap', 5),
      h('p', { class: 'note stat' }, `Depth ${state.derived.iso_depth.toFixed(3)} mm → cut width ${state.derived.cut_width.toFixed(3)} mm`),
      note(`Feed ${s.iso_feed} · plunge ${s.iso_plunge} · S${s.iso_spindle}. Set these on the bit, in the tool list above.`),

      h('h2', {}, 'Copper clearing'),
      setting('Remove unused copper', 'clear_copper'),
      s.clear_copper && pickSize('End mill', 'clear_tool', 'endmill'),
      s.clear_copper && number('Feed mm/min', 'clear_feed', 10),

      h('h2', {}, 'Drilling'),
      pickDrill(),
      s.drill_bits.length === 1
        ? note(`Plunge ${s.drill_plunge} · steps of ${s.peck} mm · S${s.drill_spindle}. Set these on the bit, in the tool list above.`)
        : [number('Plunge mm/min', 'drill_plunge', 5), number('Step down mm', 'peck', 0.1), number('Spindle (S)', 'drill_spindle', 500)],
      number('Breakthrough mm', 'breakthrough', 0.05),

      h('h2', {}, 'End mill (holes, slots, cutout)'),
      pickSize('End mill', 'mill_tool', 'endmill'),
      number('Mill holes over mm', 'mill_holes_over', 0.1),
      number('Feed mm/min', 'mill_feed', 10),
      number('Plunge mm/min', 'mill_plunge', 5),
      pickStep(),
      number('Spindle (S)', 'spindle', 500),

      h('h2', {}, 'Cutout'),
      setting('Cut out the board', 'cutout'),
      s.cutout && setting('Ignore outline file', 'ignore_outline'),
      s.cutout && note(preview.generated_outline
        ? 'The board edge is being generated (dashed on the board view).'
        : state.files.some((f) => f.role === 'outline') && !s.ignore_outline
          ? 'Using the outline file. The settings below apply only to a generated edge.'
          : 'An edge is generated once design files are loaded.'),
      s.cutout && select('Auto shape', s.auto_shape,
        [['rectangle', 'Rectangle'], ['rounded', 'Rounded corners'], ['contour', 'Follow the design']],
        (v) => saveSettings({ auto_shape: v })),
      s.cutout && number('Auto margin mm', 'auto_margin', 0.5),
      s.cutout && s.auto_shape === 'rounded' && number('Corner radius mm', 'auto_radius', 0.5),
      number('Holding tabs', 'tabs', 1),
      number('Tab width mm', 'tab_width', 0.5),
      number('Tab height mm', 'tab_height', 0.1),

      h('h2', {}, 'Machine'),
      number('Safe Z mm', 'safe_z', 0.5),
      number('Travel Z mm', 'travel_z', 1),
      note('Drilling and cutout go right through the board. Fit a sacrificial layer under it.'),
    ];
  },

  paths() {
    const out = [
      h('h2', {}, 'Toolpaths'),
      h('button', { class: 'primary', disabled: !state.files.length, onclick: generate }, 'Generate toolpaths'),
    ];
    if (!job) return [...out, note(state.files.length ? 'Settings or files changed: generate again.' : 'Load design files first.')];
    const comp = compensate && !!state.heightmap;
    out.push(warnings(job.warnings));
    out.push(note(state.heightmap ? 'A heightmap is available.' : 'No heightmap yet: downloads assume a perfectly flat board.'));
    if (state.heightmap) out.push(check('Apply heightmap', compensate, (v) => { compensate = v; render(); }));
    for (const op of job.operations) {
      out.push(h('div', { class: 'card' },
        h('div', { class: 'title' }, h('span', { class: 'swatch', style: `background:${opColor(op)}` }), op.name),
        h('div', { class: 'note' }, op.tool),
        h('div', { class: 'note stat' }, `≈ ${op.minutes.toFixed(1)} min` + (op.cut_length ? ` · ${(op.cut_length / 1000).toFixed(2)} m` : '')),
        h('a', { href: `/api/gcode/${op.id}?comp=${comp}`, download: `${op.id}.nc` }, h('button', {}, 'Download G-code'))));
    }
    if (!job.operations.length) out.push(note('Nothing to machine for the selected side.'));
    return out;
  },

  probe() {
    const grid = preview.grid;
    const map = state.heightmap;
    const connected = machine?.connected;
    const idle = connected && machine.state === 'Idle' && !machine.task;
    const file = h('input', {
      type: 'file', hidden: true, accept: '.json',
      onchange: guard(async (e) => {
        await api('heightmap', 'PUT', JSON.parse(await e.target.files[0].text()));
        await refresh();
      }),
    });
    return [
      h('h2', {}, 'Probe grid'),
      number('Point spacing mm', 'probe_spacing', 1),
      number('Margin round design mm', 'probe_margin', 0.5),
      number('Probe feed mm/min', 'probe_feed', 5),
      number('Max depth below zero mm', 'probe_depth', 0.1),
      number('Clearance mm', 'probe_clearance', 0.1),
      number('Lift between points mm', 'probe_lift', 0.1),
      note('A smaller lift probes faster. It must be more than the board rises from one point to the next.'),
      h('p', { class: 'note stat' }, grid
        ? `${(grid.dx * (grid.nx - 1)).toFixed(0)} × ${(grid.dy * (grid.ny - 1)).toFixed(0)} mm area · ${grid.nx} × ${grid.ny} = ${grid.nx * grid.ny} points`
        : 'Load the design files: only the area being cut is probed.'),
      h('div', { class: 'warn' }, `Before probing: set XY zero at the blank's lower-left corner, jog Z to within 3 mm above the copper, and clip the probe lead to both the bit and the copper.`),
      h('button', {
        class: 'primary', disabled: !idle || !grid,
        onclick: () => confirm('Probe leads attached and XY zero set? The machine will start moving.') && act({ action: 'probe' }),
      }, connected ? 'Probe the surface' : 'Connect a machine to probe'),

      h('h2', {}, 'Heightmap'),
      map ? note(`${map.grid.nx} × ${map.grid.ny} points · range ${Math.min(...map.z).toFixed(3)} to ${Math.max(...map.z).toFixed(3)} mm`) : note('None.'),
      h('div', { class: 'row' },
        h('button', { onclick: () => file.click() }, 'Import'),
        map && h('a', {
          download: 'heightmap.json',
          href: 'data:application/json,' + encodeURIComponent(JSON.stringify(map)),
        }, h('button', {}, 'Export')),
        map && h('button', { onclick: guard(async () => { await api('heightmap', 'DELETE'); await refresh(); }) }, 'Clear')),
      file,
    ];
  },

  milling() {
    const connected = machine?.connected;
    const idle = !!connected && machine.state === 'Idle' && !machine.task;
    return [
      h('h2', {}, 'Milling'),
      state.heightmap
        ? check('Apply heightmap', compensate, (v) => { compensate = v; })
        : note('No heightmap: the board is assumed flat.'),
      !connected && note('Connect a machine, on the right, to run these.'),
      !job?.operations.length && note('Generate toolpaths to run them.'),
      runList(idle),
    ];
  },
};

/** The controls that stay on screen whichever tab is open. */
function machineControls() {
  const connected = machine?.connected;
  if (!connected) {
    return [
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
      button('Set Z zero here', { action: 'zero_z', compensate: compensate && !!state.heightmap }),
      button('Go to XY zero', { action: 'goto_zero' })),
    h('div', { class: 'row' },
      h('button', {
        disabled: !idle,
        onclick: () => confirm('Probe clip on the bit and the copper? Jog the bit 1–3 mm above the board first. Z lifts a little, then probes down until it touches.') && act({ action: 'touch_off' }),
      }, 'Probe Z zero'),
      button('Reset', { action: 'reset' }, true),
      button('Unlock ($X)', { action: 'unlock' }, !busy),
      button('Home ($H)', { action: 'home' }, !busy)),
    state.heightmap && note('After probing, both Z zero buttons keep the heightmap valid for a tool change: “Probe Z zero” goes back to its first point, and “Set Z zero here” allows for the surface height where the bit is.'),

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
    note('PCB drills and end mills cut clockwise. Reverse works only if your controller board has the direction output wired.'),
  ];
}

/** Whether a run of this operation will follow the probed surface. */
function heightNote(op) {
  if (op.id === 'align') return 'Pin holes do not use the heightmap.';
  if (!state.heightmap) return 'NO HEIGHTMAP: the board is assumed to be perfectly flat.';
  if (!compensate) return 'HEIGHTMAP SWITCHED OFF: the board is assumed to be perfectly flat.';
  const [, range] = mapRange(state.heightmap);
  return `The heightmap will be applied (the surface varies by ${range.toFixed(3)} mm).`;
}

/** Cutting again, a little deeper, a part of the isolation that did not go
 *  through: the settings that open on the isolation card. */
function remillControls(idle) {
  const depth = state.derived.iso_depth + remillExtra;
  const tip = state.settings.vbit_tip;
  const width = tip + 2 * depth * Math.tan((state.settings.vbit_angle * Math.PI) / 360);
  const size = remillArea && `${Math.abs(remillArea[2] - remillArea[0]).toFixed(1)} × ${Math.abs(remillArea[3] - remillArea[1]).toFixed(1)} mm`;
  return h('div', { class: 'remill' },
    h('div', { class: 'note' }, picking
      ? 'Drag a box on the board over the part that did not cut through.'
      : 'Keep the V bit and XY zero as they are.'),
    size && h('div', { class: 'note stat' }, `Area ${size}`),
    h('label', { class: 'field' }, 'Deeper by mm',
      h('input', {
        type: 'number', step: 0.01, min: 0.005, max: 0.2, value: remillExtra,
        onchange: (e) => {
          remillExtra = Math.max(0.005, Math.min(0.2, Number(e.target.value) || 0.03));
          localStorage.setItem('cncdrive.extra', remillExtra);
          render();
        },
      })),
    h('div', { class: 'note stat' }, `Depth ${depth.toFixed(3)} mm · cuts ${width.toFixed(3)} mm wide`),
    h('div', { class: 'row' },
      h('button', {
        class: 'primary',
        disabled: !idle || !remillArea || picking,
        onclick: () => confirm(`Re-mill the ${size} area at ${depth.toFixed(3)} mm deep?\n\n${heightNote({ id: 'remill' })}\n\n`
          + 'Is the same V bit fitted, with Z zeroed for it? The spindle will start.')
          && act({ action: 'remill', area: remillArea, extra: remillExtra, compensate: compensate && !!state.heightmap }),
      }, 'Cut this area'),
      h('button', { onclick: () => { picking = true; $('view2d').click(); render(); } }, 'Select again'),
      h('button', { onclick: () => { remillOpen = picking = false; remillArea = null; render(); } }, 'Close')));
}

/** The operations in machining order, each showing where it stands. */
function runList(idle) {
  const ops = job?.operations || [];
  if (!ops.length) return [];
  const finished = ops.filter((op) => runs[op.id]?.done).length;
  const next = !running && ops.find((op) => !runs[op.id]?.done);
  const time = (at) => new Date(at * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  const card = (op, i) => {
    const mark = runs[op.id];
    let [kind, label] = ['waiting', 'Not run'];
    const iso = op.id === 'isolation';
    const again = runs.remill;
    if (op.id === running || (iso && running === 'remill')) [kind, label] = ['running', 'Running…'];
    else if (mark?.done) [kind, label] = ['done', `✓ Done ${time(mark.at)}`];
    else if (mark) [kind, label] = ['stopped', `✗ Stopped at ${mark.percent}%`];
    else if (op === next) [kind, label] = ['next', '▶ Next'];
    let question = mark?.done ? `${op.name} has ALREADY been run. Run it again?` : op.name;
    if (op.id === 'cutout' && state.settings.double_sided) question += '\n\nHave BOTH sides been isolated? Once cut out, the board cannot be flipped.';
    return h('div', { class: `card run ${kind}${op === next ? ' upnext' : ''}` },
      h('div', { class: 'title' },
        h('span', { class: 'swatch', style: `background:${opColor(op)}` }),
        h('span', { class: 'name' }, `${i + 1}. ${op.name}`),
        h('span', { class: 'badge' }, label)),
      h('div', { class: 'note' }, `Fit: ${op.tool}`),
      iso && again && h('div', { class: 'note stat' }, again.done ? '✓ Area re-milled' : `✗ Re-mill stopped at ${again.percent}%`),
      (op.id === running || (iso && running === 'remill')) && h('progress', { id: 'run-progress', max: 1, value: 0 }),
      h('div', { class: 'row' },
        h('button', {
          disabled: !idle,
          onclick: () => confirm(`${question}\n\n${heightNote(op)}\n\nIs the ${op.tool} fitted and Z zeroed for it? The spindle will start.`)
            && act({ action: 'run', op: op.id, compensate: compensate && !!state.heightmap }),
        }, mark ? 'Run again' : 'Run'),
        iso && !remillOpen && h('button', {
          onclick: () => { remillOpen = picking = true; $('view2d').click(); render(); },
        }, 'Re-mill area')),
      iso && remillOpen && remillControls(idle));
  };
  return [
    h('p', { class: 'note stat' }, `${finished} of ${ops.length} done`),
    ...ops.map(card),
    h('button', {
      disabled: !!running || !Object.keys(runs).length,
      onclick: () => confirm('Clear all the Done marks, ready for a new blank?') && act({ action: 'clear_runs' }),
    }, 'New board'),
  ];
}

const TABS = [['board', '1 · Board'], ['files', '2 · Files'], ['tools', '3 · Tools'], ['probe', '4 · Probe'], ['paths', '5 · Paths'], ['milling', '6 · Milling']];

function render() {
  if (!state) return;
  $('tabs').replaceChildren(...TABS.map(([id, label]) =>
    h('button', {
      class: id === tab ? 'on' : '',
      onclick: () => { tab = id; picking = false; render(); },
    }, label)));
  const panel = $('panel');
  const scroll = panel.scrollTop;
  panel.replaceChildren(...PANELS[tab]().flat(3).filter(Boolean));
  panel.scrollTop = scroll;
  renderMachine();
  renderLayers();
  canvas.style.cursor = picking ? 'crosshair' : '';
  for (const side of ['top', 'bottom']) $(`side-${side}`).classList.toggle('on', state.settings.side === side);
  draw();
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

function renderLayers() {
  const layers = [['table', 'Table'], ['grid', 'Grid'], ['axes', '0,0 axes'], ['copper', 'Copper'], ['outline', 'Outline'], ['cutout', 'Cutout & tabs'], ['holes', 'Holes'], ['heights', 'Heightmap']];
  for (const op of job?.operations || []) {
    const id = layerOf(op);
    if (!layers.some((l) => l[0] === id)) layers.push([id, id === 'drills' ? 'Drilling' : op.name]);
  }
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

// ---------- Drawing ----------

const canvas = $('canvas');
const ctx = canvas.getContext('2d');

const toScreen = (x, y) => [canvas.clientWidth / 2 + (x - cam.x) * cam.scale, canvas.clientHeight / 2 - (y - cam.y) * cam.scale];
const toWorld = (px, py) => [cam.x + (px - canvas.clientWidth / 2) / cam.scale, cam.y - (py - canvas.clientHeight / 2) / cam.scale];

/** The table in work coordinates: work zero is the blank's lower-left corner. */
function tableRect() {
  const s = state.settings;
  const x = s.bed_center ? (s.travel_x - s.pcb_width) / 2 : s.bed_x;
  const y = s.bed_center ? (s.travel_y - s.pcb_height) / 2 : s.bed_y;
  return { x: -x, y: -y, w: s.travel_x, h: s.travel_y };
}

function blankFits() {
  const s = state.settings;
  const t = tableRect();
  return t.x <= 1e-6 && t.y <= 1e-6 && t.x + t.w >= s.pcb_width - 1e-6 && t.y + t.h >= s.pcb_height - 1e-6;
}

function fitTo(x, y, w, ht, fill) {
  cam.x = x + w / 2;
  cam.y = y + ht / 2;
  cam.scale = fill * Math.min(canvas.clientWidth / w, canvas.clientHeight / ht);
  draw();
}

/** Show the whole table (and the blank, should it hang over). */
function fit() {
  if (!state) return;
  const s = state.settings;
  const t = tableRect();
  const x0 = Math.min(t.x, 0);
  const y0 = Math.min(t.y, 0);
  fitTo(x0, y0, Math.max(t.x + t.w, s.pcb_width) - x0, Math.max(t.y + t.h, s.pcb_height) - y0, 0.88);
}

function fitBoard() {
  if (state) fitTo(0, 0, state.settings.pcb_width, state.settings.pcb_height, 0.82);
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
  const t = tableRect();
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.font = '11px system-ui, sans-serif';
  ctx.textBaseline = 'middle';

  if (!hidden.has('table')) {
    const [left, top] = toScreen(t.x, t.y + t.h);
    ctx.fillStyle = '#8b949e';
    ctx.textAlign = 'left';
    const scale = hidden.has('grid') ? '' : ` · grid ${GRID_MM} mm`;
    ctx.fillText(`CNC table ${s.travel_x} × ${s.travel_y} mm${scale}`, left, top - 9);
  }

  if (!hidden.has('axes')) drawAxes(t);

  // Workpiece dimensions along its top and right edges.
  const [x0, y0] = toScreen(0, 0);
  const [x1, y1] = toScreen(s.pcb_width, s.pcb_height);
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
  tag(`${s.pcb_width} mm`, (x0 + x1) / 2, y1 - gap, 0);
  tag(`${s.pcb_height} mm`, x1 + gap, (y0 + y1) / 2, -Math.PI / 2);
}

function trace(points, close) {
  points.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
  if (close) ctx.closePath();
}

// Low to high: dark blue, blue, cyan, green, yellow, orange, red.
const HEAT = [[48, 18, 110], [40, 90, 225], [30, 185, 215], [65, 195, 90], [240, 225, 60], [245, 140, 40], [200, 30, 35]];

/** The colour for a height, where 0 is the lowest on the board and 1 the highest. */
function heatRgb(t) {
  const at = Math.max(0, Math.min(1, t)) * (HEAT.length - 1);
  const i = Math.min(Math.floor(at), HEAT.length - 2);
  return HEAT[i].map((v, k) => Math.round(v + (HEAT[i + 1][k] - v) * (at - i)));
}
const heatColor = (t) => `rgb(${heatRgb(t).join(',')})`;

/** The height between probe points, given in grid cells. */
function heightAt(map, fx, fy) {
  const g = map.grid;
  const ix = Math.min(Math.floor(fx), g.nx - 2);
  const iy = Math.min(Math.floor(fy), g.ny - 2);
  const [tx, ty] = [fx - ix, fy - iy];
  const z = (x, y) => map.z[y * g.nx + x];
  return (z(ix, iy) * (1 - tx) + z(ix + 1, iy) * tx) * (1 - ty) + (z(ix, iy + 1) * (1 - tx) + z(ix + 1, iy + 1) * tx) * ty;
}

let heatCache = null;

/** A picture of the whole map, one colour per pixel. The first row is the front of the board. */
function heatImage(map) {
  if (heatCache?.map === map) return heatCache.image;
  const g = map.grid;
  const [lo, range] = mapRange(map);
  const scale = 256 / Math.max((g.nx - 1) * g.dx, (g.ny - 1) * g.dy);
  const image = document.createElement('canvas');
  image.width = Math.max(2, Math.round((g.nx - 1) * g.dx * scale));
  image.height = Math.max(2, Math.round((g.ny - 1) * g.dy * scale));
  const into = image.getContext('2d');
  const data = into.createImageData(image.width, image.height);
  for (let j = 0; j < image.height; j++) {
    for (let i = 0; i < image.width; i++) {
      const z = heightAt(map, (i / (image.width - 1)) * (g.nx - 1), (j / (image.height - 1)) * (g.ny - 1));
      data.data.set([...heatRgb((z - lo) / range), 255], (j * image.width + i) * 4);
    }
  }
  into.putImageData(data, 0, 0);
  heatCache = { map, image };
  return image;
}

/** The colour scale, in the bottom-left corner of the view. */
function heatLegend(map, ht) {
  const [lo, range] = mapRange(map);
  const [x, top, width, height] = [12, ht - 172, 14, 130];
  ctx.fillStyle = '#15181ccc';
  ctx.fillRect(x - 6, top - 28, 92, height + 38);
  for (let i = 0; i < height; i++) {
    ctx.fillStyle = heatColor(1 - i / (height - 1));
    ctx.fillRect(x, top + i, width, 1.5);
  }
  ctx.fillStyle = '#dfe3e8';
  ctx.font = '11px ui-monospace, monospace';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'middle';
  ctx.fillText('Height mm', x, top - 17);
  for (const t of [1, 0.5, 0]) {
    const z = lo + range * t;
    ctx.fillText(`${z > 0 ? '+' : ''}${z.toFixed(3)}`, x + width + 6, top + (1 - t) * (height - 1));
  }
  ctx.textBaseline = 'alphabetic';
}

function mapRange(map) {
  const lo = Math.min(...map.z);
  const hi = Math.max(...map.z);
  return [lo, Math.max(hi - lo, 0.001)];
}

function draw() {
  const dpr = window.devicePixelRatio || 1;
  const w = canvas.clientWidth;
  const ht = canvas.clientHeight;
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(ht * dpr)) {
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(ht * dpr);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, ht);
  if (!state || !preview) return;
  if (view === '3d') return draw3d(w, ht);
  draw2d(dpr);
  drawRemill(dpr);
  if (state.heightmap && !hidden.has('heights')) {
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    heatLegend(state.heightmap, ht);
  }
}

/** The area picked for re-milling, and the grooves in it that will be cut. */
function drawRemill(dpr) {
  if (tab !== 'milling' || !remillArea) return;
  const [ox, oy] = toScreen(0, 0);
  ctx.setTransform(dpr * cam.scale, 0, 0, -dpr * cam.scale, dpr * ox, dpr * oy);
  const [x0, y0, x1, y1] = remillArea;
  ctx.save();
  ctx.beginPath();
  ctx.rect(x0, y0, x1 - x0, y1 - y0);
  ctx.fillStyle = '#ffffff22';
  ctx.fill();
  ctx.strokeStyle = '#ffffff';
  ctx.lineWidth = 1.5 / cam.scale;
  ctx.stroke();
  ctx.clip();
  ctx.strokeStyle = '#ffee00';
  ctx.lineWidth = Math.max(state.derived.cut_width, 2 / cam.scale);
  for (const path of job?.operations.find((o) => o.id === 'isolation')?.paths || []) {
    ctx.beginPath();
    path.forEach(([x, y], i) => (i ? ctx.lineTo(x, y) : ctx.moveTo(x, y)));
    ctx.stroke();
  }
  ctx.restore();
}

function draw2d(dpr) {
  const s = state.settings;
  // World coordinates in millimetres, Y up.
  const [ox, oy] = toScreen(0, 0);
  ctx.setTransform(dpr * cam.scale, 0, 0, -dpr * cam.scale, dpr * ox, dpr * oy);
  const px = 1 / cam.scale;
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';

  const t = tableRect();
  if (!hidden.has('table')) {
    ctx.fillStyle = '#272d35';
    ctx.fillRect(t.x, t.y, t.w, t.h);
    ctx.strokeStyle = '#6b7685';
    ctx.lineWidth = 2 * px;
    ctx.strokeRect(t.x, t.y, t.w, t.h);
  }
  if (!hidden.has('grid')) gridLines(t.x, t.y, t.x + t.w, t.y + t.h, '#ffffff1c', px);

  ctx.fillStyle = '#4a3420';
  ctx.fillRect(0, 0, s.pcb_width, s.pcb_height);
  if (!hidden.has('grid')) gridLines(0, 0, s.pcb_width, s.pcb_height, '#ffffff26', px);
  ctx.strokeStyle = blankFits() ? '#c9a27a' : '#ff3b30';
  ctx.lineWidth = 1.5 * px;
  ctx.strokeRect(0, 0, s.pcb_width, s.pcb_height);

  if (!hidden.has('copper')) {
    ctx.fillStyle = '#b87333';
    for (const shape of preview.copper) {
      ctx.beginPath();
      shape.forEach((c) => trace(c, true));
      ctx.fill();
    }
  }

  const map = state.heightmap;
  if (map && !hidden.has('heights')) {
    const g = map.grid;
    // See-through enough for the copper underneath to show.
    ctx.globalAlpha = 0.7;
    ctx.drawImage(heatImage(map), g.x0, g.y0, (g.nx - 1) * g.dx, (g.ny - 1) * g.dy);
    ctx.globalAlpha = 1;
    // Where it was actually measured.
    ctx.fillStyle = '#000000a0';
    for (let y = 0; y < g.ny; y++) {
      for (let x = 0; x < g.nx; x++) ctx.fillRect(g.x0 + x * g.dx - 1.5 * px, g.y0 + y * g.dy - 1.5 * px, 3 * px, 3 * px);
    }
  } else if (tab === 'probe' && preview.grid) {
    const g = preview.grid;
    // The area that will be probed.
    ctx.strokeStyle = '#ffffff80';
    ctx.lineWidth = px;
    ctx.setLineDash([3 * px, 3 * px]);
    ctx.strokeRect(g.x0, g.y0, g.dx * (g.nx - 1), g.dy * (g.ny - 1));
    ctx.setLineDash([]);
    ctx.fillStyle = '#ffffff80';
    for (let y = 0; y < g.ny; y++) {
      for (let x = 0; x < g.nx; x++) ctx.fillRect(g.x0 + x * g.dx - 2 * px, g.y0 + y * g.dy - 2 * px, 4 * px, 4 * px);
    }
  }

  if (!hidden.has('outline')) {
    ctx.strokeStyle = '#ffee58';
    ctx.lineWidth = 1.2 * px;
    ctx.setLineDash(preview.generated_outline ? [6 * px, 4 * px] : []);
    for (const line of preview.outline) {
      ctx.beginPath();
      trace(line, false);
      ctx.stroke();
    }
    ctx.setLineDash([]);
  }

  if (!hidden.has('holes')) {
    ctx.fillStyle = ctx.strokeStyle = '#111';
    for (const hole of preview.holes) {
      ctx.beginPath();
      if (hole.to) {
        ctx.lineWidth = hole.dia;
        trace([hole.at, hole.to], false);
        ctx.stroke();
      } else {
        ctx.arc(hole.at[0], hole.at[1], hole.dia / 2, 0, 2 * Math.PI);
        ctx.fill();
      }
    }
  }

  if (!hidden.has('cutout')) drawCutout(px);
  if (!hidden.has('holes')) drawPins(px);

  for (const op of job?.operations || []) {
    // The cutout is drawn from its marks, which show the tabs.
    if (op.id === 'cutout' || hidden.has(layerOf(op))) continue;
    const color = opColor(op);
    // The groove at its true width, then the tool centre line.
    for (const [width, alpha] of [[op.tool_dia, '55'], [px, 'ff']]) {
      ctx.strokeStyle = color + alpha;
      ctx.lineWidth = width;
      ctx.beginPath();
      op.paths.forEach((p) => trace(p, false));
      ctx.stroke();
    }
    ctx.fillStyle = color + 'aa';
    for (const [x, y] of op.drills) {
      ctx.beginPath();
      ctx.arc(x, y, op.tool_dia / 2, 0, 2 * Math.PI);
      ctx.fill();
    }
  }

  ctx.strokeStyle = '#ff3b30';
  ctx.lineWidth = 2 * px;
  for (const p of job?.problems || []) {
    ctx.beginPath();
    ctx.arc(p.at[0], p.at[1], Math.max(9 * px, 0.6), 0, 2 * Math.PI);
    ctx.stroke();
  }

  // Work origin and tool position.
  const cross = (x, y, color, r) => {
    ctx.strokeStyle = color;
    ctx.lineWidth = 1.5 * px;
    ctx.beginPath();
    trace([[x - r, y], [x + r, y]], false);
    trace([[x, y - r], [x, y + r]], false);
    ctx.stroke();
  };
  if (machine?.connected) cross(machine.wpos[0], machine.wpos[1], '#ffffff', 16 * px);
  drawLabels(dpr);
}

/** Locating pin holes, and the line the board is turned over about. */
function drawPins(px) {
  if (!preview.align.length) return;
  const s = state.settings;
  ctx.strokeStyle = '#26c6da';
  ctx.lineWidth = px;
  ctx.setLineDash([8 * px, 5 * px]);
  ctx.beginPath();
  trace([[s.pcb_width / 2, 0], [s.pcb_width / 2, s.pcb_height]], false);
  ctx.stroke();
  ctx.setLineDash([]);
  ctx.lineWidth = 2 * px;
  for (const [x, y] of preview.align) {
    ctx.fillStyle = '#111';
    ctx.beginPath();
    ctx.arc(x, y, s.align_dia / 2, 0, 2 * Math.PI);
    ctx.fill();
    const r = Math.max(s.align_dia / 2, 6 * px);
    ctx.beginPath();
    ctx.arc(x, y, r, 0, 2 * Math.PI);
    trace([[x - r * 1.6, y], [x + r * 1.6, y]], false);
    trace([[x, y - r * 1.6], [x, y + r * 1.6]], false);
    ctx.stroke();
  }
}

/** The groove the end mill cuts, with the holding tabs picked out. */
function drawCutout(px) {
  const marks = preview.cutout;
  if (!marks.cuts.length && !marks.tabs.length) return;
  const stroke = (lines, color, width) => {
    ctx.strokeStyle = color;
    ctx.lineWidth = width;
    ctx.beginPath();
    lines.forEach((l) => trace(l, false));
    ctx.stroke();
  };
  // Tabs go down first: the cut's round ends then leave exactly the tab width.
  ctx.lineCap = 'butt';
  stroke(marks.tabs, '#ff7043', marks.tool_dia);
  ctx.lineCap = 'round';
  stroke(marks.cuts, '#81c784aa', marks.tool_dia);
  stroke(marks.cuts, '#c8e6c9', px);

  // A bar across each tab, visible at any zoom.
  const bar = Math.max(marks.tool_dia, 9 * px);
  ctx.lineCap = 'butt';
  ctx.strokeStyle = '#ff7043';
  ctx.lineWidth = 3 * px;
  ctx.beginPath();
  for (const tab of marks.tabs) {
    const lengths = tab.slice(1).map((p, i) => Math.hypot(p[0] - tab[i][0], p[1] - tab[i][1]));
    let left = lengths.reduce((a, b) => a + b, 0) / 2;
    let i = 0;
    while (i < lengths.length - 1 && left > lengths[i]) left -= lengths[i++];
    const [a, b] = [tab[i], tab[i + 1]];
    const [ux, uy] = [(b[0] - a[0]) / lengths[i], (b[1] - a[1]) / lengths[i]];
    const [x, y] = [a[0] + ux * left, a[1] + uy * left];
    trace([[x - uy * bar, y + ux * bar], [x + uy * bar, y - ux * bar]], false);
  }
  ctx.stroke();
  ctx.lineCap = 'round';
}

function draw3d(w, ht) {
  const map = state.heightmap;
  if (!map) {
    ctx.fillStyle = '#8b949e';
    ctx.textAlign = 'center';
    ctx.fillText('Probe the board (or import a heightmap) to see its surface.', w / 2, ht / 2);
    return;
  }
  const g = map.grid;
  const [lo, range] = mapRange(map);
  const spanX = g.dx * (g.nx - 1);
  const spanY = g.dy * (g.ny - 1);
  const size = Math.max(spanX, spanY);
  const scale = (0.7 * Math.min(w, ht) / size) * orbit.zoom;
  const lift = (size * 0.2) / Math.max(range, 0.1); // vertical exaggeration
  const [sy, cy] = [Math.sin(orbit.yaw), Math.cos(orbit.yaw)];
  const [sp, cp] = [Math.sin(orbit.pitch), Math.cos(orbit.pitch)];
  // fx and fy are in grid cells and may fall between probe points.
  const project = (fx, fy) => {
    const x = fx * g.dx - spanX / 2;
    const y = fy * g.dy - spanY / 2;
    const z = (heightAt(map, fx, fy) - lo - range / 2) * lift;
    const rx = x * cy - y * sy;
    const ry = x * sy + y * cy;
    return [w / 2 + rx * scale, ht / 2 - (ry * cp + z * sp) * scale, ry * sp - z * cp];
  };
  const quads = [];
  // Pieces per cell: enough to look smooth without drawing many thousands.
  const n = Math.max(1, Math.min(8, Math.round(48 / Math.max(g.nx - 1, g.ny - 1))));
  for (let j = 0; j < (g.ny - 1) * n; j++) {
    for (let i = 0; i < (g.nx - 1) * n; i++) {
      const [x0, x1, y0, y1] = [i / n, (i + 1) / n, j / n, (j + 1) / n];
      const pts = [project(x0, y0), project(x1, y0), project(x1, y1), project(x0, y1)];
      const z = heightAt(map, (i + 0.5) / n, (j + 0.5) / n);
      // The sides of this piece that lie along a row or column of probe points.
      const lines = [j % n === 0, (i + 1) % n === 0, (j + 1) % n === 0, i % n === 0];
      quads.push({ pts, lines, depth: pts.reduce((a, p) => a + p[2], 0), t: (z - lo) / range });
    }
  }
  quads.sort((a, b) => b.depth - a.depth);
  ctx.lineWidth = 1;
  for (const q of quads) {
    ctx.fillStyle = ctx.strokeStyle = heatColor(q.t);
    ctx.beginPath();
    trace(q.pts, true);
    ctx.fill();
    ctx.stroke(); // closes the hairline gaps between pieces
    ctx.strokeStyle = '#00000070';
    ctx.beginPath();
    q.lines.forEach((on, side) => on && trace([q.pts[side], q.pts[(side + 1) % 4]], false));
    ctx.stroke();
  }
  heatLegend(map, ht);
  ctx.fillStyle = '#dfe3e8';
  ctx.textAlign = 'left';
  ctx.fillText(`Height range ${(range * 1000).toFixed(0)} µm (vertical scale exaggerated) · drag to rotate`, 12, ht - 12);
}

// ---------- Canvas input ----------

let drag = null;
let corner = null; // where an area being drawn started
canvas.addEventListener('pointerdown', (e) => {
  canvas.setPointerCapture(e.pointerId);
  if (picking && view === '2d') {
    corner = toWorld(e.offsetX, e.offsetY);
    remillArea = [...corner, ...corner];
    return;
  }
  drag = [e.clientX, e.clientY];
});
const release = () => {
  drag = null;
  if (!corner) return;
  corner = null;
  // A click without a drag selects nothing.
  if (Math.abs(remillArea[2] - remillArea[0]) < 0.5 || Math.abs(remillArea[3] - remillArea[1]) < 0.5) remillArea = null;
  else picking = false;
  render();
};
canvas.addEventListener('pointerup', release);
canvas.addEventListener('pointercancel', release);
canvas.addEventListener('pointermove', (e) => {
  if (view === '2d') {
    const [x, y] = toWorld(e.offsetX, e.offsetY);
    $('cursor').textContent = `X ${x.toFixed(2)}  Y ${y.toFixed(2)}`;
  }
  if (corner) {
    remillArea = [...corner, ...toWorld(e.offsetX, e.offsetY)];
    draw();
  }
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
  runs = reply.runs;
  running = reply.running;
  // The server's heightmap differs from the one this page holds.
  const newMap = !!state && reply.map !== state.map;
  if (newMap) {
    state = await api('state');
    lastShape = '';
  }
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
  const shape = JSON.stringify([connected, machine?.state, !!t, machine?.message, !!state?.heightmap, runs, running, machine?.spindle, machine?.speed, machine?.max_speed, reconnecting]);
  if (shape !== lastShape) {
    lastShape = shape;
    if (tab === 'probe' || tab === 'milling' || newMap) render();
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
  if (connected || newMap) draw();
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
for (const [id, mode] of [['view2d', '2d'], ['view3d', '3d']]) {
  $(id).onclick = () => {
    view = mode;
    $('view2d').classList.toggle('on', mode === '2d');
    $('view3d').classList.toggle('on', mode === '3d');
    draw();
  };
}
for (const side of ['top', 'bottom']) $(`side-${side}`).onclick = () => saveSettings({ side });
$('fit').onclick = () => { orbit.zoom = 1; fit(); };
$('fit-board').onclick = () => { orbit.zoom = 1; fitBoard(); };

/** Turn the design a quarter turn, as seen on screen. */
function rotateDesign(clockwise) {
  if (!state) return;
  if ((state.heightmap || Object.keys(runs || {}).length)
    && !confirm('Rotating moves the tracks on the board. Do not do this to a partly milled board. '
      + 'The heightmap covers the area probed before, so probe again. Rotate?')) return;
  // The bottom side is mirrored after it is rotated, which reverses the sense.
  const step = clockwise === (state.settings.side === 'bottom') ? 90 : 270;
  saveSettings({ rotation: (state.settings.rotation + step) % 360 });
}
$('rotate-left').onclick = () => rotateDesign(false);
$('rotate-right').onclick = () => rotateDesign(true);
new ResizeObserver(draw).observe(canvas);
document.addEventListener('dragover', (e) => { e.preventDefault(); document.body.classList.add('dragging'); });
document.addEventListener('dragleave', (e) => { if (!e.relatedTarget) document.body.classList.remove('dragging'); });
document.addEventListener('drop', (e) => {
  e.preventDefault();
  document.body.classList.remove('dragging');
  if (e.dataTransfer.files.length) loadFiles([...e.dataTransfer.files]);
});

guard(async () => {
  state = await api('state');
  // Settings now live on the server. Hand over any an older version kept here.
  const old = localStorage.getItem('cncdrive.settings');
  if (old && state.fresh) {
    try { await api('settings', 'PUT', { ...state.settings, ...JSON.parse(old) }); } catch { /* out of date */ }
  }
  localStorage.removeItem('cncdrive.settings');
  await refresh();
  fit();
  pollLoop();
  findCamera();
  cameraLoop();
})();

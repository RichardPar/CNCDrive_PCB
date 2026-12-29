'use strict';
// The PCB milling page.

const COLORS = { isolation: '#4fc3f7', clearing: '#9575cd', 'mill-holes': '#ffb74d', cutout: '#81c784', align: '#26c6da' };
const DRILL_COLOR = '#f06292';
const opColor = (op) => COLORS[op.id] || DRILL_COLOR;
const layerOf = (op) => (op.id.startsWith('drill-') ? 'drills' : op.id);

let preview = null;    // /api/preview
let compensate = true;
let remillArea = null;   // [x0, y0, x1, y1] in work mm
let picking = false;     // the next drag on the board draws it
let remillOpen = false;
let remillExtra = Number(localStorage.getItem('cncdrive.extra')) || 0.03;

const stock = () => ({ w: state.settings.pcb_width, h: state.settings.pcb_height });

let corner = null; // where a re-mill area being drawn started

/** What the shared code needs to know about this page. */
const page = {
  toolInUse(tool) {
    const s = state.settings;
    return tool.kind === 'vbit'
      ? tool.angle === s.vbit_angle && tool.dia === s.vbit_tip
      : s.drill_bits.length === 1 && s.drill_bits[0] === tool.dia;
  },
  zeroZ: () => ({ action: 'zero_z', compensate: compensate && !!state.heightmap }),
  touchOff: () => ({ action: 'touch_off' }),
  probeQuestion: () => 'Probe clip on the bit and the copper? Jog the bit 1–3 mm above the board first. Z lifts a little, then probes down until it touches.',
  machineNote: () => state.heightmap && note('After probing, both Z zero buttons keep the heightmap valid for a tool change: “Probe Z zero” goes back to its first point, and “Set Z zero here” allows for the surface height where the bit is.'),
  runs: (reply) => reply.runs,
  running: (reply) => reply.running,
  shape: () => !!state?.heightmap,
  liveTab: () => tab === 'probe' || tab === 'milling',
  /** Fetch again if the server has a heightmap this page does not. */
  async sync(reply) {
    if (reply.map === state.map) return false;
    state = await api('state');
    return true;
  },
  pickStart(at) {
    if (!picking) return false;
    corner = at;
    remillArea = [...at, ...at];
    return true;
  },
  pickMove(at) {
    remillArea = [...corner, ...at];
    draw();
  },
  pickEnd() {
    // A click without a drag selects nothing.
    if (Math.abs(remillArea[2] - remillArea[0]) < 0.5 || Math.abs(remillArea[3] - remillArea[1]) < 0.5) remillArea = null;
    else picking = false;
    render();
  },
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

const SIZES = [[50, 70], [70, 100], [100, 100], [100, 150], [100, 160], [150, 200], [200, 300]];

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
function pickSize(label, key, ...kinds) {
  const dia = state.settings[key];
  return pick(label, { value: String(dia), text: toolName({ kind: kinds[0], dia }) },
    kinds.flatMap(ofKind).map((t) => [String(t.dia), toolName(t)]),
    (v) => saveSettings({ [key]: Number(v) }));
}

/** Whether the pins differ from the holes set up for the spoilboard. */
const pinsDiffer = () => state.settings.double_sided && state.settings.align_holes
  && Math.abs(state.settings.align_dia - state.spoil_hole) > 0.01;

/** Offer to bring the two into line, one way or the other. */
function pinMismatch() {
  if (!pinsDiffer()) return false;
  const [pin, hole] = [state.settings.align_dia, state.spoil_hole];
  return h('div', { class: 'warn' },
    `The pins are ${pin} mm but the spoilboard holes are ${hole} mm. Use pins that fit, or drill new spoilboard holes.`,
    h('div', { class: 'row' },
      h('button', { onclick: () => saveSettings({ align_dia: hole }) }, `Use ${hole} mm pins`),
      h('button', {
        onclick: guard(async () => {
          const spoil = (await api('spoil/state')).spoil;
          await api('spoil/settings', 'PUT', { ...spoil, hole: pin });
          location.href = '/spoilboard';
        }),
      }, `Drill new ${pin} mm holes…`)));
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
    h('h2', {}, 'Job profile'),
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
        pickSize('Pin / drill', 'align_dia', 'drill', 'endmill'),
        pinMismatch(),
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
      s.clear_copper && number('Depth past copper mm', 'clear_extra_depth', 0.01),
      s.clear_copper && h('p', { class: 'note stat' }, `Depth ${(s.copper_um / 1000 + s.clear_extra_depth).toFixed(3)} mm`),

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
    if (op.id === 'align' && pinsDiffer()) {
      question += `\n\nNEW HOLES: these are ${state.settings.align_dia} mm, the spoilboard holes are ${state.spoil_hole} mm. This drills new ones for this size of pin.`;
    }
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

function renderLayers() {
  const layers = [['table', 'Table'], ['grid', 'Grid'], ['axes', '0,0 axes'], ['copper', 'Copper'], ['outline', 'Outline'], ['cutout', 'Cutout & tabs'], ['holes', 'Holes'], ['heights', 'Heightmap']];
  for (const op of job?.operations || []) {
    const id = layerOf(op);
    if (!layers.some((l) => l[0] === id)) layers.push([id, id === 'drills' ? 'Drilling' : op.name]);
  }
  layerToggles(layers);
}

// ---------- Drawing ----------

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
  const px = drawTable(dpr, '#4a3420', '#c9a27a');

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

// ---------- Start ----------

for (const [id, mode] of [['view2d', '2d'], ['view3d', '3d']]) {
  $(id).onclick = () => {
    view = mode;
    $('view2d').classList.toggle('on', mode === '2d');
    $('view3d').classList.toggle('on', mode === '3d');
    draw();
  };
}
for (const side of ['top', 'bottom']) $(`side-${side}`).onclick = () => saveSettings({ side });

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
  startShared();
})();

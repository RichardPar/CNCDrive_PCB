'use strict';
// The spoilboard page, in two modes: cut a new board out of a sheet, or work on
// the mounted one (flatten it with a wide bit, and put a grid of holes in it).

BIT_FIELDS.endmill = BIT_FIELDS.ball = ['mill', [
  ['feed', 'Feed mm/min', 10],
  ['plunge', 'Plunge mm/min', 5],
  ['spindle', 'Spindle (S)', 500],
  ['reach', 'Cutting length mm', 1],
]];
// A surfacing bit has no use for a cutting length.
BIT_FIELDS.surface = ['mill', BIT_FIELDS.endmill[1].slice(0, 3)];

tab = 'surface';

const cutting = () => state.spoil.blank.cut; // the new-board mode

const stock = () => ({ w: state.spoil.width, h: state.spoil.height });
let marking = false; // clicks on the view mark bolts
const toolKey = (t) => `${t.kind}|${t.angle}|${t.dia}`;

/** What the shared code needs to know about this page. */
const page = {
  toolInUse: (tool) => [state.spoil.tool, state.spoil.surface_tool, state.spoil.blank.tool].some((t) => t && toolKey(t) === toolKey(tool)),
  zeroZ: () => ({ action: 'spoil_zero_z' }),
  touchOff: () => ({ action: 'spoil_touch_off' }),
  probeQuestion() {
    const plate = state.spoil.plate;
    return (plate > 0
      ? `Is the ${plate} mm touch plate on the spoilboard, under the bit, with the probe leads on the plate and the bit?`
      : 'Probe clip on the bit and the surface (wood does not conduct: set a touch plate thickness)?')
      + ' This sets Z zero on the top of the spoilboard. Jog the bit 1–3 mm above first. Z probes straight down until it touches.';
  },
  machineNote: () => [
    note('Z zero is the top of the spoilboard. ' + (state.spoil.plate > 0 ? `Probing allows for the ${state.spoil.plate} mm touch plate.` : '')),
  ],
  runs: (reply) => reply.spoil_runs,
  running: (reply) => reply.spoil_running,
  shape: () => state?.revision,
  liveTab: () => tab === 'milling',
  async sync(reply) {
    if (reply.spoil_revision === state.revision) return false;
    state = await api('spoil/state');
    job = state.job;
    return true;
  },
  /** While marking, a click puts a bolt there, or takes one away. */
  pickStart(at) {
    if (!marking || tab !== 'grid') return false;
    toggleBolt(at);
    return true;
  },
  pickMove() {},
  pickEnd() {},
};

// ---------- Data ----------

async function refresh() {
  state = await api('spoil/state');
  job = state.job;
  render();
}

/** Machine and table settings, which the other modes use too. */
const saveSettings = guard(async (patch) => {
  try { await api('settings', 'PUT', { ...state.settings, ...patch }); } finally { await refresh(); }
});

const saveSpoil = guard(async (patch) => {
  try { await api('spoil/settings', 'PUT', { ...state.spoil, ...patch }); } finally { await refresh(); }
});

const near = (a, b, within) => Math.hypot(a[0] - b[0], a[1] - b[1]) <= within;
const tenth = (v) => Math.round(v * 10) / 10;

function toggleBolt(at) {
  const { bolts, bolt_dia, hole } = state.spoil;
  const there = bolts.findIndex((b) => near(at, b, Math.max(bolt_dia / 2, 3)));
  if (there >= 0) return saveSpoil({ bolts: bolts.filter((_, i) => i !== there) });
  // A click on a hole means that hole's own centre.
  const on = [...job.holes, ...job.skipped].find((h) => near(at, h, hole / 2 + 3));
  return saveSpoil({ bolts: [...bolts, (on || at).map(tenth)] });
}

function boltControls() {
  const { bolts } = state.spoil;
  return [
    h('h2', {}, 'Bolts to miss'),
    h('button', {
      class: marking ? 'primary' : '',
      onclick: () => { marking = !marking; render(); },
    }, marking ? 'Done marking' : 'Mark bolts on the view'),
    marking && note('Click where each bolt is. Click a bolt again to take it away.'),
    machine?.connected && h('button', {
      disabled: !!machine.task,
      title: 'Jog the bit over a bolt first',
      onclick: () => saveSpoil({ bolts: [...bolts, [tenth(machine.wpos[0]), tenth(machine.wpos[1])]] }),
    }, 'Bolt is under the bit'),
    spoilNumber('Keep clear diameter mm', 'bolt_dia', 1),
    h('label', { class: 'field' }, 'Miss the four mounting screws',
      h('input', { type: 'checkbox', checked: state.spoil.miss_mounting, onchange: (e) => saveSpoil({ miss_mounting: e.target.checked }) })),
    bolts.map(([x, y], i) => h('div', { class: 'row' },
      h('span', { class: 'note stat' }, `Bolt ${i + 1}: X ${x} Y ${y}`),
      h('button', { title: 'Remove', onclick: () => saveSpoil({ bolts: bolts.filter((_, k) => k !== i) }) }, '✕'))),
    bolts.length > 0 && [
      h('button', { onclick: () => confirm('Remove all the marked bolts?') && saveSpoil({ bolts: [] }) }, 'Remove all'),
      note('Bolt heads must be below the surface. If any stand proud, raise Safe Z above them: the bit crosses between holes at that height.'),
    ],
  ];
}

// ---------- Panels ----------

function field(label, value, step, onchange) {
  return h('label', { class: 'field' }, label,
    h('input', { type: 'number', step, min: 0, value, onchange: (e) => onchange(Number(e.target.value)) }));
}

const spoilNumber = (label, key, step) => field(label, state.spoil[key], step, (v) => saveSpoil({ [key]: v }));

/** The verdict on the holes, or on the surfacing. */
function checks(of = job) {
  const warned = of.checks.some((c) => c.verdict === 'warn');
  return [
    h('div', { class: of.millable ? 'verdict' : 'verdict no' },
      !of.millable ? '✗ Cannot be cut as set up'
        : warned ? '✓ Can be cut on this machine — read the notes below' : '✓ Can be cut on this machine'),
    h('ul', { class: 'checks' }, of.checks.map((c) => h('li', { class: `${c.verdict}-check` }, c.name, h('small', {}, c.detail)))),
  ];
}

const saveBlank = (patch) => saveSpoil({ blank: { ...state.spoil.blank, ...patch } });
const blankNumber = (label, key, step) => field(label, state.spoil.blank[key], step, (v) => saveBlank({ [key]: v }));

/** Choose a bit of the given kinds for one of the jobs. */
function toolChoice(label, key, kinds, current = state.spoil[key], save = saveSpoil) {
  const tools = kinds.flatMap(ofKind);
  return pick(label, current ? { value: toolKey(current), text: toolName(current) } : { value: '', text: 'none' },
    [['', '— none —'], ...tools.map((t) => [toolKey(t), toolName(t)])],
    (v) => {
      const t = tools.find((x) => toolKey(x) === v);
      save({ [key]: t ? { kind: t.kind, dia: t.dia, angle: t.angle } : null });
    });
}

const board = () => [
  h('h2', {}, 'Board'),
  spoilNumber('Width (X) mm', 'width', 5),
  spoilNumber('Height (Y) mm', 'height', 5),
  spoilNumber('Thickness mm', 'thickness', 1),
];

/** Choose between the two modes; each starts on its first tab. */
function setMode(cut) {
  if (cut === cutting()) return;
  tab = cut ? 'newboard' : 'surface';
  marking = false;
  saveBlank({ cut });
}

const modeSwitch = () => h('div', { class: 'row' },
  [[true, 'New board'], [false, 'Mounted board']].map(([cut, label]) =>
    h('button', { class: cut === cutting() ? 'primary' : '', onclick: () => setMode(cut) }, label)));

/** The grid of holes is an extra on the mounted board. */
const gridChoice = () => h('label', { class: 'field' }, 'Drill a grid of holes too',
  h('input', { type: 'checkbox', checked: state.spoil.grid, onchange: (e) => saveSpoil({ grid: e.target.checked }) }));

const probing = () => [
  h('h2', {}, 'Probing'),
  spoilNumber('Touch plate thickness mm', 'plate', 0.05),
  number('Safe Z mm', 'safe_z', 0.5),
];

const PANELS = {
  newboard() {
    const { blank } = state.spoil;
    return [
      note('Cuts a new spoilboard out of a sheet lying on the old one: its outline and four mounting holes for the T-slots, nothing else.'),
      toolList(),
      board(),
      note('X0 Y0 is the lower-left corner of the new board, and Z zero the top of the sheet. The sheet must reach past it on every side.'),
      h('h2', {}, 'Mounting holes'),
      field('Apart in X mm', blank.apart_x || job.blank.apart[0], 1, (v) => saveBlank({ apart_x: v })),
      field('Apart in Y mm', blank.apart_y || job.blank.apart[1], 1, (v) => saveBlank({ apart_y: v })),
      (blank.apart_x > 0 || blank.apart_y > 0) && h('button', { onclick: () => saveBlank({ apart_x: 0, apart_y: 0 }) }, 'Work them out'),
      note('Centre to centre, and centred on the board. The T-slots run left to right, 45 mm apart: keep Y to a multiple of that, and centre the board on the bed front to back.'),
      blankNumber('Hole diameter mm', 'hole', 0.5),
      blankNumber('Head recess diameter mm', 'head', 0.5),
      field('Recess depth mm', blank.head_depth ?? state.spoil.thickness / 2, 0.5, (v) => saveBlank({ head_depth: v })),
      blank.head_depth !== null && h('button', { onclick: () => saveBlank({ head_depth: null }) }, 'Half the thickness'),
      h('h2', {}, 'Cut'),
      toolChoice('End mill', 'tool', ['endmill'], blank.tool, saveBlank),
      blankNumber('Depth per pass mm', 'step', 0.25),
      blankNumber('Into what is underneath mm', 'breakthrough', 0.1),
      field('Holding tabs', blank.tabs, 1, (v) => saveBlank({ tabs: Math.round(v) })),
      blankNumber('Tab width mm', 'tab_width', 1),
      blankNumber('Tab height mm', 'tab_height', 0.5),
      checks(job.blank),
      probing(),
    ];
  },

  surface() {
    return [
      toolList(),
      h('h2', {}, 'Surfacing'),
      toolChoice('Bit', 'surface_tool', ['surface', 'endmill']),
      note(state.tools.some((t) => t.kind === 'surface')
        ? 'Open the bit in the list above to set its feed and spindle speed.'
        : 'Add your wide bit to the tool list above: type “Surfacing”, and its cutting width.'),
      board(),
      state.spoil.surface_tool && [
        h('h2', {}, 'Cut'),
        spoilNumber('Skim off mm', 'surface_depth', 0.1),
        spoilNumber('Depth per pass mm', 'surface_step', 0.1),
        spoilNumber('Stepover % of bit', 'stepover', 5),
        job.surfacing && checks(job.surfacing),
      ],
      note('The centre of the bit goes right to the edges of the area, so the bit reaches half its width beyond them: keep clamps and frame clear.'),
      probing(),
    ];
  },

  grid() {
    const count = (label, key, fitted) => field(label, state.spoil[key] || fitted, 1, (v) => saveSpoil({ [key]: Math.round(v) }));
    return [
      board(),
      note('X0 Y0 is the lower-left corner of the area.'),
      h('h2', {}, 'Holes'),
      spoilNumber('Diameter mm', 'hole', 0.5),
      state.pin_dia !== null && Math.abs(state.pin_dia - state.spoil.hole) > 0.01 && h('div', { class: 'warn' },
        `The PCB locating pins are ${state.pin_dia} mm, so these holes will not take them. Drill new holes of that size, or change the pins on the PCB page.`,
        h('div', { class: 'row' }, h('button', { onclick: () => saveSpoil({ hole: state.pin_dia }) }, `Make these ${state.pin_dia} mm`))),
      spoilNumber('Depth mm', 'depth', 0.5),
      h('h2', {}, 'Grid'),
      spoilNumber('First hole X mm', 'first_x', 1),
      spoilNumber('First hole Y mm', 'first_y', 1),
      spoilNumber('Spacing X mm', 'spacing_x', 1),
      spoilNumber('Spacing Y mm', 'spacing_y', 1),
      count('Columns', 'columns', job.columns),
      count('Rows', 'rows', job.rows),
      h('button', {
        disabled: !state.spoil.columns && !state.spoil.rows,
        onclick: () => saveSpoil({ columns: 0, rows: 0 }),
      }, 'As many as fit'),
      boltControls(),
      number('Safe Z mm', 'safe_z', 0.5),
      checks(),
    ];
  },

  cutter() {
    return [
      toolList(),
      h('h2', {}, 'Cutter for the holes'),
      toolChoice('Tool', 'tool', ['endmill', 'drill']),
      spoilNumber('Depth per pass mm', 'step', 0.25),
      note('An end mill spirals out holes wider than itself and leaves a flat floor. A drill, or an end mill the size of the hole, goes straight down in pecks.'),
      checks(),
    ];
  },

  milling() {
    const connected = machine?.connected;
    const idle = !!connected && machine.state === 'Idle' && !machine.task;
    return [
      h('h2', {}, 'Milling'),
      !connected && note('Connect a machine, on the right, to run these.'),
      job.surfacing && !job.surfacing.millable && checks(job.surfacing),
      !cutting() && state.spoil.grid && state.spoil.tool && !job.millable && checks(),
      job.blank && !job.blank.millable && checks(job.blank),
      !job.operations.length && note(cutting() ? 'Nothing to run until the new board passes its checks.' : state.spoil.grid ? 'Choose a bit for surfacing, or a cutter for the holes.' : 'Choose a bit for surfacing.'),
      job.operations.map((op) => {
        const mark = runs[op.id];
        // The first job not yet done is the next one.
        let [kind, label] = op === job.operations.find((o) => !runs[o.id]?.done) ? ['next', '▶ Next'] : ['waiting', 'Not run'];
        if (op.id === running) [kind, label] = ['running', 'Running…'];
        else if (mark?.done) [kind, label] = ['done', '✓ Done'];
        else if (mark) [kind, label] = ['stopped', `✗ Stopped at ${mark.percent}%`];
        return h('div', { class: `card run ${kind}` },
          h('div', { class: 'title' }, h('span', { class: 'name' }, op.name), h('span', { class: 'badge' }, label)),
          h('div', { class: 'note' }, `Fit: ${op.tool} · ≈ ${op.minutes.toFixed(0)} min`),
          op.id === running && h('progress', { id: 'run-progress', max: 1, value: 0 }),
          h('div', { class: 'row' },
            h('button', {
              disabled: !idle,
              onclick: () => confirm(`${mark?.done ? `${op.name} has ALREADY been run. Run it again?` : op.name}\n\n`
                + runQuestion(op))
                && act({ action: 'spoil_run', op: op.id }),
            }, mark ? 'Run again' : 'Run'),
            h('a', { href: `/api/spoil/gcode/${op.id}`, download: `${op.id}.nc` }, h('button', {}, 'Download G-code'))));
      }),
      cutting() && [
        note('Once it is cut, mount the board. Surfacing it is the other mode, with XY and Z zero set again on the mounted board.'),
        h('button', { disabled: !!running, onclick: () => setMode(false) }, 'Board is mounted: go on to surface it'),
      ],
      job.operations.some((o) => o.id === 'surface') && note('After surfacing, change the bit and set Z zero again on the new surface; XY zero stays.'),
      Object.keys(runs).length > 0 && h('button', {
        disabled: !!running,
        onclick: () => confirm('Clear the Done marks?') && act({ action: 'spoil_clear_runs' }),
      }, 'Clear marks'),
    ];
  },
};

/** What must be true before a job is started. */
function runQuestion(op) {
  const check = {
    blank: `Z zero must be on the TOP of the new sheet, and XY zero where the new board's lower-left corner is to be, with sheet and travel for the cutter beyond every side. Is the sheet held down clear of the outline, `,
    surface: 'Z zero must be on the HIGHEST point of the spoilboard, and XY zero at the lower-left corner of the area. Are the clamps and screws below the surface or out of the way, ',
    holes: `Z zero must be on the TOP of the spoilboard${runs.surface?.done ? ', set again on the NEW surface' : ''}. Is the spoilboard fixed down, its screws clear of the holes, `,
  }[op.id];
  return `${check}and the ${op.tool} fitted? The spindle will start.`;
}

const TABS = {
  newboard: [['newboard', 'Board'], ['milling', 'Milling']],
  mounted: [['surface', 'Surface'], ['grid', 'Grid'], ['cutter', 'Cutter'], ['milling', 'Milling']],
};

function render() {
  if (!state) return;
  const tabs = TABS[cutting() ? 'newboard' : 'mounted']
    .filter(([id]) => state.spoil.grid || (id !== 'grid' && id !== 'cutter'))
    // Numbered as shown.
    .map(([id, label], i) => [id, `${i + 1} · ${label}`]);
  if (!tabs.some(([id]) => id === tab)) tab = tabs[0][0];
  $('tabs').replaceChildren(...tabs.map(([id, label]) =>
    h('button', { class: id === tab ? 'on' : '', onclick: () => { tab = id; render(); } }, label)));
  const panel = $('panel');
  const scroll = panel.scrollTop;
  panel.replaceChildren(...[modeSwitch(), !cutting() && gridChoice(), PANELS[tab]()].flat(4).filter(Boolean));
  panel.scrollTop = scroll;
  renderMachine();
  layerToggles([['table', 'Table'], ['grid', 'Grid'], ['axes', '0,0 axes']]);
  draw();
}

// ---------- Drawing ----------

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
  if (!state) return;
  const px = drawTable(dpr, '#6d5233', '#c9a27a');

  // The surfacing passes, while they are being set up.
  const passes = tab === 'surface' && job.operations.find((o) => o.id === 'surface');
  if (passes) {
    for (const [width, style] of [[passes.tool_dia, '#4fc3f720'], [px, '#4fc3f7b0']]) {
      ctx.strokeStyle = style;
      ctx.lineWidth = width;
      ctx.beginPath();
      passes.paths.forEach((p) => trace(p, false));
      ctx.stroke();
    }
  }

  // The new board: its outline and its mounting holes.
  if (job.blank) {
    const { blank } = state.spoil;
    const cut = job.operations.find((o) => o.id === 'blank');
    if (cut) {
      ctx.strokeStyle = '#4fc3f7';
      ctx.lineWidth = cut.tool_dia;
      ctx.beginPath();
      trace(cut.paths[cut.paths.length - 1], false);
      ctx.stroke();
    }
    ctx.strokeStyle = job.blank.millable ? '#e3cba8' : '#ff3b30';
    ctx.lineWidth = 1.5 * px;
    for (const [x, y] of job.blank.screws) {
      for (const [dia, fill] of [[blank.head, '#4a361f'], [blank.hole, '#2a1f12']]) {
        ctx.fillStyle = fill;
        ctx.beginPath();
        ctx.arc(x, y, dia / 2, 0, 2 * Math.PI);
        ctx.fill();
        ctx.stroke();
      }
    }
    finishDrawing(dpr, px);
    return;
  }

  // Red when the grid cannot be cut.
  ctx.fillStyle = '#2a1f12';
  ctx.strokeStyle = job.millable ? '#e3cba8' : '#ff3b30';
  ctx.lineWidth = 1.5 * px;
  for (const [x, y] of passes ? [] : job.holes) {
    ctx.beginPath();
    ctx.arc(x, y, state.spoil.hole / 2, 0, 2 * Math.PI);
    ctx.fill();
    ctx.stroke();
  }

  // Bolts and mounting screws, with the room kept round them, and the holes
  // given up for them.
  const { bolts, bolt_dia, miss_mounting, blank } = state.spoil;
  const screws = state.spoil.grid && miss_mounting ? job.mounting : [];
  ctx.strokeStyle = '#ff6b5e';
  ctx.fillStyle = '#ff6b5e40';
  for (const [x, y, dia] of [
    ...screws.map(([x, y]) => [x, y, Math.max(bolt_dia, blank.head + 2)]),
    ...bolts.map(([x, y]) => [x, y, bolt_dia]),
  ]) {
    ctx.beginPath();
    ctx.arc(x, y, dia / 2, 0, 2 * Math.PI);
    ctx.fill();
    ctx.stroke();
    ctx.beginPath();
    trace([[x - 3 * px, y - 3 * px], [x + 3 * px, y + 3 * px]], false);
    trace([[x - 3 * px, y + 3 * px], [x + 3 * px, y - 3 * px]], false);
    ctx.stroke();
  }
  ctx.strokeStyle = '#ffffff50';
  ctx.setLineDash([3 * px, 3 * px]);
  for (const [x, y] of job.skipped) {
    ctx.beginPath();
    ctx.arc(x, y, state.spoil.hole / 2, 0, 2 * Math.PI);
    ctx.stroke();
  }
  ctx.setLineDash([]);

  finishDrawing(dpr, px);
}

/** Where the tool is, and the labels over everything. */
function finishDrawing(dpr, px) {
  if (machine?.connected) {
    const [x, y] = machine.wpos;
    ctx.strokeStyle = '#ffffff';
    ctx.lineWidth = 1.5 * px;
    ctx.beginPath();
    trace([[x - 16 * px, y], [x + 16 * px, y]], false);
    trace([[x, y - 16 * px], [x, y + 16 * px]], false);
    ctx.stroke();
  }
  drawLabels(dpr);
}

// ---------- Start ----------

guard(async () => {
  await refresh();
  startShared();
})();

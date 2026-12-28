'use strict';
// The spoilboard page: flatten it with a wide bit, and put a grid of holes in it.

BIT_FIELDS.endmill = BIT_FIELDS.ball = ['mill', [
  ['feed', 'Feed mm/min', 10],
  ['plunge', 'Plunge mm/min', 5],
  ['spindle', 'Spindle (S)', 500],
  ['reach', 'Cutting length mm', 1],
]];
// A surfacing bit has no use for a cutting length.
BIT_FIELDS.surface = ['mill', BIT_FIELDS.endmill[1].slice(0, 3)];

tab = 'surface';

const stock = () => ({ w: state.spoil.width, h: state.spoil.height });
const toolKey = (t) => `${t.kind}|${t.angle}|${t.dia}`;

/** What the shared code needs to know about this page. */
const page = {
  toolInUse: (tool) => [state.spoil.tool, state.spoil.surface_tool].some((t) => t && toolKey(t) === toolKey(tool)),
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
  pickStart: () => false,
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

/** Choose a bit of the given kinds for one of the jobs. */
function toolChoice(label, key, kinds) {
  const current = state.spoil[key];
  const tools = kinds.flatMap(ofKind);
  return pick(label, current ? { value: toolKey(current), text: toolName(current) } : { value: '', text: 'none' },
    [['', '— none —'], ...tools.map((t) => [toolKey(t), toolName(t)])],
    (v) => {
      const t = tools.find((x) => toolKey(x) === v);
      saveSpoil({ [key]: t ? { kind: t.kind, dia: t.dia, angle: t.angle } : null });
    });
}

const board = () => [
  h('h2', {}, 'Board'),
  spoilNumber('Width (X) mm', 'width', 5),
  spoilNumber('Height (Y) mm', 'height', 5),
  spoilNumber('Thickness mm', 'thickness', 1),
];

const PANELS = {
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
      h('h2', {}, 'Probing'),
      spoilNumber('Touch plate thickness mm', 'plate', 0.05),
      number('Safe Z mm', 'safe_z', 0.5),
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
      state.spoil.tool && !job.millable && checks(),
      !job.operations.length && note('Choose a bit for surfacing, or a cutter for the holes.'),
      job.operations.map((op) => {
        const mark = runs[op.id];
        const surface = op.id === 'surface';
        let [kind, label] = ['next', '▶ Next'];
        if (!surface && job.operations.some((o) => o.id === 'surface') && !runs.surface?.done) [kind, label] = ['waiting', 'Not run'];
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
                + (surface
                  ? 'Z zero must be on the HIGHEST point of the spoilboard, and XY zero at the lower-left corner of the area. Are the clamps and screws below the surface or out of the way, '
                  : `Z zero must be on the TOP of the spoilboard${runs.surface?.done ? ', set again on the NEW surface' : ''}. Is the spoilboard fixed down, its screws clear of the holes, `)
                + `and the ${op.tool} fitted? The spindle will start.`)
                && act({ action: 'spoil_run', op: op.id }),
            }, mark ? 'Run again' : 'Run'),
            h('a', { href: `/api/spoil/gcode/${op.id}`, download: `${op.id}.nc` }, h('button', {}, 'Download G-code'))));
      }),
      job.operations.length > 1 && note('After surfacing, change the bit and set Z zero again on the new surface; XY zero stays.'),
      Object.keys(runs).length > 0 && h('button', {
        disabled: !!running,
        onclick: () => confirm('Clear the Done marks?') && act({ action: 'spoil_clear_runs' }),
      }, 'Clear marks'),
    ];
  },
};

const TABS = [['surface', '1 · Surface'], ['grid', '2 · Grid'], ['cutter', '3 · Cutter'], ['milling', '4 · Milling']];

function render() {
  if (!state) return;
  $('tabs').replaceChildren(...TABS.map(([id, label]) =>
    h('button', { class: id === tab ? 'on' : '', onclick: () => { tab = id; render(); } }, label)));
  const panel = $('panel');
  const scroll = panel.scrollTop;
  panel.replaceChildren(...PANELS[tab]().flat(4).filter(Boolean));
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

  if (machine?.connected) {
    const [x, y] = machine.wpos;
    ctx.strokeStyle = '#ffffff';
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

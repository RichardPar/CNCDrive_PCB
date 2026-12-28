'use strict';
// The spoilboard page: a grid of holes, cut with a drill or an end mill.

BIT_FIELDS.endmill = BIT_FIELDS.ball = ['mill', [
  ['feed', 'Feed mm/min', 10],
  ['plunge', 'Plunge mm/min', 5],
  ['spindle', 'Spindle (S)', 500],
  ['reach', 'Cutting length mm', 1],
]];

tab = 'grid';

const stock = () => ({ w: state.spoil.width, h: state.spoil.height });
const toolKey = (t) => `${t.kind}|${t.angle}|${t.dia}`;

/** What the shared code needs to know about this page. */
const page = {
  toolInUse: (tool) => !!state.spoil.tool && toolKey(state.spoil.tool) === toolKey(tool),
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

function checks() {
  const warned = job.checks.some((c) => c.verdict === 'warn');
  return [
    h('div', { class: job.millable ? 'verdict' : 'verdict no' },
      !job.millable ? '✗ Cannot be cut as set up'
        : warned ? '✓ Can be cut on this machine — read the notes below' : '✓ Can be cut on this machine'),
    h('ul', { class: 'checks' }, job.checks.map((c) => h('li', { class: `${c.verdict}-check` }, c.name, h('small', {}, c.detail)))),
  ];
}

const PANELS = {
  grid() {
    const count = (label, key, fitted) => field(label, state.spoil[key] || fitted, 1, (v) => saveSpoil({ [key]: Math.round(v) }));
    return [
      h('h2', {}, 'Board'),
      spoilNumber('Width (X) mm', 'width', 5),
      spoilNumber('Height (Y) mm', 'height', 5),
      spoilNumber('Thickness mm', 'thickness', 1),
      note('X0 Y0 is the lower-left corner of the area to be drilled.'),
      h('h2', {}, 'Holes'),
      spoilNumber('Diameter mm', 'hole', 0.5),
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
    const current = state.spoil.tool;
    const tools = [...ofKind('endmill'), ...ofKind('drill')];
    return [
      toolList(),
      h('h2', {}, 'Cutter'),
      pick('Tool', current ? { value: toolKey(current), text: toolName(current) } : { value: '', text: 'none' },
        [['', '— choose —'], ...tools.map((t) => [toolKey(t), toolName(t)])],
        (v) => {
          const t = tools.find((x) => toolKey(x) === v);
          saveSpoil({ tool: t ? { kind: t.kind, dia: t.dia, angle: t.angle } : null });
        }),
      spoilNumber('Depth per pass mm', 'step', 0.25),
      note('An end mill spirals out holes wider than itself and leaves a flat floor. A drill, or an end mill the size of the hole, goes straight down in pecks.'),
      h('h2', {}, 'Probing'),
      spoilNumber('Touch plate thickness mm', 'plate', 0.05),
      number('Safe Z mm', 'safe_z', 0.5),
      checks(),
    ];
  },

  milling() {
    const connected = machine?.connected;
    const idle = !!connected && machine.state === 'Idle' && !machine.task;
    return [
      h('h2', {}, 'Milling'),
      !connected && note('Connect a machine, on the right, to run this.'),
      !job.millable && checks(),
      job.operations.map((op) => {
        const mark = runs[op.id];
        let [kind, label] = ['next', '▶ Next'];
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
              onclick: () => confirm(`${mark?.done ? 'These holes have ALREADY been cut. Cut them again?' : op.name}\n\n`
                + `Z zero must be on the TOP of the spoilboard, and the board at least ${state.spoil.depth} mm thick.\n\n`
                + `Is the spoilboard fixed down, its screws clear of the holes, and the ${op.tool} fitted? The spindle will start.`)
                && act({ action: 'spoil_run', op: op.id }),
            }, mark ? 'Run again' : 'Run'),
            h('a', { href: `/api/spoil/gcode/${op.id}`, download: 'spoilboard.nc' }, h('button', {}, 'Download G-code'))));
      }),
      Object.keys(runs).length > 0 && h('button', {
        disabled: !!running,
        onclick: () => confirm('Clear the Done mark?') && act({ action: 'spoil_clear_runs' }),
      }, 'Clear mark'),
    ];
  },
};

const TABS = [['grid', '1 · Grid'], ['cutter', '2 · Cutter'], ['milling', '3 · Milling']];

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

  // Red when the grid cannot be cut.
  ctx.fillStyle = '#2a1f12';
  ctx.strokeStyle = job.millable ? '#e3cba8' : '#ff3b30';
  ctx.lineWidth = 1.5 * px;
  for (const [x, y] of job.holes) {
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

'use strict';
// The flat milling page: shapes from an SVG, cut into a sheet of material.

// Flat work runs an end mill from its entry in the tool list.
BIT_FIELDS.endmill = ['mill', [
  ['feed', 'Feed mm/min', 10],
  ['plunge', 'Plunge mm/min', 5],
  ['spindle', 'Spindle (S)', 500],
]];

const CUTS = [
  ['ignore', 'Ignore'],
  ['outside', 'Cut out (outside the line)'],
  ['inside', 'Cut inside the line'],
  ['online', 'Cut on the line'],
  ['pocket', 'Pocket'],
  ['engrave', 'Engrave'],
  ['drill', 'Drill circles'],
];
// Which kinds of bit can do each cut.
const SUITS = {
  outside: ['endmill'], inside: ['endmill'], pocket: ['endmill'],
  online: ['endmill', 'vbit'], engrave: ['vbit', 'endmill'], drill: ['drill', 'endmill'],
};
const PALETTE = ['#4fc3f7', '#ffb74d', '#81c784', '#f06292', '#ba68c8', '#fff176', '#4db6ac', '#ff8a65', '#90caf9', '#aed581'];
const colorOf = (i) => PALETTE[i % PALETTE.length];

tab = 'stock';

const stock = () => ({ w: state.flat.width, h: state.flat.height });
const layers = () => state.design?.layers || [];
const toolKey = (t) => `${t.kind}|${t.angle}|${t.dia}`;

/** What the shared code needs to know about this page. */
const page = {
  toolInUse: (tool) => layers().some((l) => l.settings.cut !== 'ignore' && l.settings.tool && toolKey(l.settings.tool) === toolKey(tool)),
  zeroZ: () => ({ action: 'flat_zero_z' }),
  touchOff: () => ({ action: 'flat_touch_off' }),
  probeQuestion() {
    const plate = state.flat.plate;
    return (plate > 0
      ? `Is the ${plate} mm touch plate on the material, under the bit, with the probe leads on the plate and the bit?`
      : 'Probe clip on the bit and the material (it must conduct; otherwise set a touch plate thickness)?')
      + ' Jog the bit 1–3 mm above first. Z probes straight down from where it is until it touches.';
  },
  machineNote: () => note(`Z zero is the top of the material.${state.flat.plate > 0 ? ` “Probe Z zero” allows for the ${state.flat.plate} mm touch plate.` : ''}`),
  runs: (reply) => reply.flat_runs,
  running: (reply) => reply.flat_running,
  shape: () => false,
  liveTab: () => tab === 'milling',
  sync: async () => false,
  pickStart: () => false,
  pickMove() {},
  pickEnd() {},
};

// ---------- Data ----------

async function refresh() {
  state = await api('flat/state');
  job = await api('flat/toolpaths');
  render();
}

/** Machine and table settings, which PCB milling uses too. */
const saveSettings = guard(async (patch) => {
  try { await api('settings', 'PUT', { ...state.settings, ...patch }); } finally { await refresh(); }
});

const saveFlat = guard(async (patch) => {
  try { await api('flat/settings', 'PUT', { ...state.flat, ...patch }); } finally { await refresh(); }
});

const saveLayer = (layer, patch) => saveFlat({ layers: { ...state.flat.layers, [layer.name]: { ...layer.settings, ...patch } } });

const loadDrawing = guard(async (file) => {
  if (!/\.svg$/i.test(file.name)) throw new Error('Choose an SVG file. Other formats can be saved as SVG from a drawing program.');
  await api('flat/files', 'POST', { name: file.name, content: await file.text() });
  await refresh();
  fit();
});

const generate = guard(async () => {
  $('task').textContent = 'Generating toolpaths…';
  try {
    job = await api('flat/toolpaths', 'POST');
  } finally {
    $('task').textContent = '';
  }
  render();
});

// ---------- Panels ----------

function field(label, value, step, onchange) {
  return h('label', { class: 'field' }, label,
    h('input', { type: 'number', step, value, onchange: (e) => onchange(Number(e.target.value)) }));
}

const flatNumber = (label, key, step) => field(label, state.flat[key], step, (v) => saveFlat({ [key]: v }));

/** The bits that can do a cut, in list order, best kind first. */
const toolsFor = (cut) => (SUITS[cut] || []).flatMap(ofKind);

function layerCard(layer, i) {
  const s = layer.settings;
  const tools = toolsFor(s.cut);
  const count = [
    layer.closed && `${layer.closed} closed`,
    layer.open && `${layer.open} open`,
    layer.circles && `${layer.circles} circle${layer.circles > 1 ? 's' : ''}`,
  ].filter(Boolean).join(' · ');
  const chooseCut = (cut) => {
    // Keep the bit if it can do this too, otherwise take the first that can.
    const fits = toolsFor(cut);
    const keep = s.tool && fits.some((t) => toolKey(t) === toolKey(s.tool));
    const first = fits[0] && { kind: fits[0].kind, dia: fits[0].dia, angle: fits[0].angle };
    const patch = { cut, tool: keep ? s.tool : first || null };
    // A sensible depth for marking, not the depth of a cut-out.
    if (cut === 'engrave' && s.cut === 'ignore') patch.depth = 0.5;
    saveLayer(layer, patch);
  };
  const profile = ['outside', 'inside', 'online'].includes(s.cut);
  return h('div', { class: 'card' },
    h('div', { class: 'title' }, h('span', { class: 'swatch', style: `background:${colorOf(i)}` }), layer.name),
    h('div', { class: 'note' }, count + (layer.hidden ? ' · hidden in the drawing' : '')),
    select('Cut', s.cut, CUTS, chooseCut),
    s.cut !== 'ignore' && [
      pick('Tool', s.tool ? { value: toolKey(s.tool), text: toolName(s.tool) } : { value: '', text: 'none' },
        [['', '— choose —'], ...tools.map((t) => [toolKey(t), toolName(t)])],
        (v) => {
          const t = tools.find((x) => toolKey(x) === v);
          saveLayer(layer, { tool: t ? { kind: t.kind, dia: t.dia, angle: t.angle } : null });
        }),
      field('Depth mm', s.depth, 0.1, (depth) => saveLayer(layer, { depth })),
      field('Depth per pass mm', s.step, 0.1, (step) => saveLayer(layer, { step })),
      s.cut === 'pocket' && field('Stepover % of tool', s.stepover, 5, (stepover) => saveLayer(layer, { stepover })),
      profile && [
        field('Holding tabs', s.tabs, 1, (tabs) => saveLayer(layer, { tabs })),
        field('Tab width mm', s.tab_width, 0.5, (tab_width) => saveLayer(layer, { tab_width })),
        field('Tab height mm', s.tab_height, 0.1, (tab_height) => saveLayer(layer, { tab_height })),
      ],
    ]);
}

const PANELS = {
  stock() {
    const s = state.settings;
    return [
      h('h2', {}, 'Material'),
      flatNumber('Width (X) mm', 'width', 1),
      flatNumber('Height (Y) mm', 'height', 1),
      flatNumber('Thickness mm', 'thickness', 0.5),
      note('Work zero is the lower-left corner of the material, on its top face. Clamp it down, with something under it that may be cut into.'),
      h('h2', {}, 'Probing'),
      flatNumber('Touch plate thickness mm', 'plate', 0.05),
      note('Wood and plastic do not conduct: stand a metal plate on the material and give its thickness here. Leave 0 to probe metal directly.'),
      h('h2', {}, 'CNC table'),
      number('Table X mm', 'travel_x', 1),
      number('Table Y mm', 'travel_y', 1),
      number('Travel Z mm', 'travel_z', 1),
      number('Safe Z mm', 'safe_z', 0.5),
      setting('Material centred on table', 'bed_center'),
      !s.bed_center && number('Material from left mm', 'bed_x', 1),
      !s.bed_center && number('Material from front mm', 'bed_y', 1),
      !blankFits() && h('div', { class: 'warn' }, 'The material does not fit on the table here.'),
    ];
  },

  design() {
    const input = h('input', {
      type: 'file', hidden: true, accept: '.svg,image/svg+xml',
      onchange: (e) => e.target.files[0] && loadDrawing(e.target.files[0]),
    });
    const d = state.design;
    const b = d?.bounds;
    return [
      h('h2', {}, 'Drawing'),
      h('div', { class: 'drop', onclick: () => input.click() }, 'Drop an SVG drawing here, or click to choose'),
      input,
      d && h('div', { class: 'card' },
        h('div', { class: 'title' }, d.name),
        h('div', { class: 'note stat' }, `Page ${d.width.toFixed(1)} × ${d.height.toFixed(1)} mm`),
        b && h('div', { class: 'note stat' }, `Shapes ${(b.max[0] - b.min[0]).toFixed(1)} × ${(b.max[1] - b.min[1]).toFixed(1)} mm`),
        h('div', { class: 'note' }, `${d.layers.length} layer${d.layers.length > 1 ? 's' : ''}: ${d.layers.map((l) => l.name).join(', ')}`),
        warnings(d.warnings),
        h('button', { onclick: guard(async () => { await api('flat/files', 'DELETE'); await refresh(); }) }, 'Remove')),
      h('h2', {}, 'Placement'),
      flatNumber('From left edge mm', 'offset_x', 0.5),
      flatNumber('From front edge mm', 'offset_y', 0.5),
      select('Rotation', state.flat.rotation, [0, 90, 180, 270].map((r) => [r, `${r}°`]), (v) => saveFlat({ rotation: Number(v) })),
      note('Check the size above against what you drew. Layers are the named layers or top-level groups of the drawing; a drawing with neither is split by colour.'),
    ];
  },

  layers() {
    return [
      toolList(),
      h('h2', {}, 'Layers'),
      !state.design && note('Load a drawing first.'),
      state.design && note(`To cut right through ${state.flat.thickness} mm, set the depth a little over it, say ${+(state.flat.thickness + 0.3).toFixed(2)} mm. Tabs then hold the part.`),
      layers().map(layerCard),
    ];
  },

  paths() {
    const wanted = layers().some((l) => l.settings.cut !== 'ignore');
    const out = [
      h('h2', {}, 'Toolpaths'),
      h('button', { class: 'primary', disabled: !wanted, onclick: generate }, 'Generate toolpaths'),
    ];
    if (!job) {
      return [...out, note(wanted ? 'Settings or drawing changed: generate again.'
        : state.design ? 'Give at least one layer something to do.' : 'Load a drawing first.')];
    }
    out.push(warnings(job.warnings));
    job.operations.forEach((op, i) => out.push(h('div', { class: 'card' },
      h('div', { class: 'title' }, h('span', { class: 'swatch', style: `background:${colorOf(job.layers[i])}` }), op.name),
      h('div', { class: 'note' }, op.tool),
      h('div', { class: 'note stat' }, `≈ ${op.minutes.toFixed(1)} min` + (op.cut_length ? ` · ${(op.cut_length / 1000).toFixed(2)} m` : '')),
      h('a', { href: `/api/flat/gcode/${op.id}`, download: `${op.id}.nc` }, h('button', {}, 'Download G-code')))));
    return out;
  },

  milling() {
    const connected = machine?.connected;
    const idle = !!connected && machine.state === 'Idle' && !machine.task;
    return [
      h('h2', {}, 'Milling'),
      !connected && note('Connect a machine, on the right, to run these.'),
      !job?.operations.length && note('Generate toolpaths to run them.'),
      runList(idle),
    ];
  },
};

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
    if (op.id === running) [kind, label] = ['running', 'Running…'];
    else if (mark?.done) [kind, label] = ['done', `✓ Done ${time(mark.at)}`];
    else if (mark) [kind, label] = ['stopped', `✗ Stopped at ${mark.percent}%`];
    else if (op === next) [kind, label] = ['next', '▶ Next'];
    const question = mark?.done ? `${op.name} has ALREADY been run. Run it again?` : op.name;
    return h('div', { class: `card run ${kind}${op === next ? ' upnext' : ''}` },
      h('div', { class: 'title' },
        h('span', { class: 'swatch', style: `background:${colorOf(job.layers[i])}` }),
        h('span', { class: 'name' }, `${i + 1}. ${op.name}`),
        h('span', { class: 'badge' }, label)),
      h('div', { class: 'note' }, `Fit: ${op.tool}`),
      op.id === running && h('progress', { id: 'run-progress', max: 1, value: 0 }),
      h('div', { class: 'row' },
        h('button', {
          disabled: !idle,
          onclick: () => confirm(`${question}\n\nIs the material clamped, the ${op.tool} fitted and Z zeroed for it on top of the material? The spindle will start.`)
            && act({ action: 'flat_run', op: op.id }),
        }, mark ? 'Run again' : 'Run')));
  };
  return [
    h('p', { class: 'note stat' }, `${finished} of ${ops.length} done`),
    ...ops.map(card),
    h('button', {
      disabled: !!running || !Object.keys(runs).length,
      onclick: () => confirm('Clear all the Done marks, ready for new material?') && act({ action: 'flat_clear_runs' }),
    }, 'New piece'),
  ];
}

const TABS = [['stock', '1 · Stock'], ['design', '2 · Design'], ['layers', '3 · Layers'], ['paths', '4 · Paths'], ['milling', '5 · Milling']];

function render() {
  if (!state) return;
  $('tabs').replaceChildren(...TABS.map(([id, label]) =>
    h('button', { class: id === tab ? 'on' : '', onclick: () => { tab = id; render(); } }, label)));
  const panel = $('panel');
  const scroll = panel.scrollTop;
  panel.replaceChildren(...PANELS[tab]().flat(4).filter(Boolean));
  panel.scrollTop = scroll;
  renderMachine();
  layerToggles([['table', 'Table'], ['grid', 'Grid'], ['axes', '0,0 axes'], ['toolpaths', 'Toolpaths'],
    ...layers().map((l) => [`layer:${l.name}`, l.name])]);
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
  const px = drawTable(dpr, '#54412c', '#c9a27a');

  layers().forEach((layer, i) => {
    if (hidden.has(`layer:${layer.name}`)) return;
    const unused = layer.settings.cut === 'ignore';
    ctx.strokeStyle = colorOf(i) + (unused ? '70' : 'ff');
    ctx.lineWidth = 1.2 * px;
    ctx.setLineDash(unused ? [5 * px, 4 * px] : []);
    for (const path of layer.paths) {
      ctx.beginPath();
      trace(path.points, path.closed);
      ctx.stroke();
    }
    ctx.setLineDash([]);
  });

  if (!hidden.has('toolpaths')) {
    (job?.operations || []).forEach((op, i) => {
      const layer = layers()[job.layers[i]];
      if (!layer || hidden.has(`layer:${layer.name}`)) return;
      const color = colorOf(job.layers[i]);
      // The groove at its true width, then the tool centre line.
      for (const [width, alpha] of [[op.tool_dia, '40'], [px, 'b0']]) {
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
    });
  }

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

$('rotate-left').onclick = () => state && saveFlat({ rotation: (state.flat.rotation + 90) % 360 });
$('rotate-right').onclick = () => state && saveFlat({ rotation: (state.flat.rotation + 270) % 360 });
document.addEventListener('dragover', (e) => { e.preventDefault(); document.body.classList.add('dragging'); });
document.addEventListener('dragleave', (e) => { if (!e.relatedTarget) document.body.classList.remove('dragging'); });
document.addEventListener('drop', (e) => {
  e.preventDefault();
  document.body.classList.remove('dragging');
  if (e.dataTransfer.files.length) loadDrawing(e.dataTransfer.files[0]);
});

guard(async () => {
  await refresh();
  startShared();
})();

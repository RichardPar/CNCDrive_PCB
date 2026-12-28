'use strict';
// The 3D milling page: an STL or STEP model carved from a block, from above.

// 3D work runs end mills and ball noses from their entries in the tool list,
// and needs to know how far each can reach.
BIT_FIELDS.endmill = BIT_FIELDS.ball = ['mill', [
  ['feed', 'Feed mm/min', 10],
  ['plunge', 'Plunge mm/min', 5],
  ['spindle', 'Spindle (S)', 500],
  ['reach', 'Cutting length mm', 1],
]];

tab = 'stock';

// Toolpaths over a surface are dense enough to hide it, so they start off.
if (!localStorage.getItem('cncdrive.solidSeen')) {
  hidden.add('cuts');
  localStorage.setItem('cncdrive.solidSeen', 'yes');
}

const onBed = () => state.solid.zero === 'spoilboard';
const stock = () => ({ w: state.solid.width, h: state.solid.height });
const toolKey = (t) => `${t.kind}|${t.angle}|${t.dia}`;
/** The surface to show: the job's once there is one, else the model alone. */
const surface = () => job?.surface || state.model?.surface;

/** What the shared code needs to know about this page. */
const page = {
  toolInUse: (tool) => [state.solid.rough_tool, state.solid.finish_tool].some((t) => t && toolKey(t) === toolKey(tool)),
  zeroZ: () => ({ action: 'solid_zero_z' }),
  touchOff: () => ({ action: 'solid_touch_off' }),
  probeQuestion() {
    const plate = state.solid.plate;
    return (plate > 0
      ? `Is the ${plate} mm touch plate under the bit, with the probe leads on the plate and the bit?`
      : 'Probe clip on the bit and the surface (it must conduct; otherwise set a touch plate thickness)?')
      + (onBed() ? ' This sets Z zero, so the bit must be over the bare SPOILBOARD.' : ' This sets Z zero on the top of the block.')
      + ' Jog the bit 1–3 mm above first. Z probes straight down from where it is until it touches.';
  },
  machineNote: () => [
    note((onBed() ? '1. Set Z zero on the bare spoilboard. ' : 'Z zero is the top of the block. ')
      + (state.solid.plate > 0 ? `Probing allows for the ${state.solid.plate} mm touch plate.` : '')),
    onBed() && [
      note(`2. Lift Z clear, jog over the highest point of the block, come down to within 3 mm of it and probe. Now ${state.solid.thickness} mm.`),
      h('div', { class: 'row' }, h('button', {
        disabled: !!machine.task || machine.state !== 'Idle',
        onclick: () => confirm(`Is Z zero already set on the spoilboard, the bit over the highest point of the block${state.solid.plate > 0 ? ' with the touch plate under it' : ''}, and within 3 mm of it?`)
          && act({ action: 'solid_probe_top' }),
      }, 'Probe block top')),
    ],
  ],
  runs: (reply) => reply.solid_runs,
  running: (reply) => reply.solid_running,
  shape: () => state?.revision,
  liveTab: () => tab === 'milling',
  /** Fetch again if the server's project has moved on: a probed thickness. */
  async sync(reply) {
    if (reply.solid_revision === state.revision) return false;
    [state, job] = [await api('solid/state'), await api('solid/toolpaths')];
    return true;
  },
  // The model can be carried about the block while it is being placed; like
  // the typed distances, it cannot start off the block's left or front.
  ...draggable(
    () => {
      const size = tab === 'model' && state.model?.size;
      const { offset_x: x, offset_y: y } = state.solid;
      return size ? [x, y, x + size[0], y + size[1]] : null;
    },
    ([dx, dy]) => saveSolid({ offset_x: dropped(state.solid.offset_x, dx), offset_y: dropped(state.solid.offset_y, dy) }),
    ([dx, dy]) => [Math.max(dx, -state.solid.offset_x), Math.max(dy, -state.solid.offset_y)],
  ),
};

// ---------- Data ----------

async function refresh() {
  state = await api('solid/state');
  job = await api('solid/toolpaths');
  render();
}

/** Machine and table settings, which the other modes use too. */
const saveSettings = guard(async (patch) => {
  try { await api('settings', 'PUT', { ...state.settings, ...patch }); } finally { await refresh(); }
});

const saveSolid = guard(async (patch) => {
  try { await api('solid/settings', 'PUT', { ...state.solid, ...patch }); } finally { await refresh(); }
});

const loadModel = guard(async (file) => {
  if (!/\.(stl|step|stp)$/i.test(file.name)) throw new Error('Choose an STL or STEP file.');
  $('task').textContent = 'Reading the model…';
  try {
    const res = await fetch(`/api/solid/files?name=${encodeURIComponent(file.name)}`, { method: 'POST', body: file });
    if (!res.ok) {
      const reply = await res.json().catch(() => null);
      throw new Error(reply?.error || (res.status === 413 ? 'The file is too big.' : res.statusText));
    }
  } finally {
    $('task').textContent = '';
  }
  await refresh();
  fitBoard();
});

const generate = guard(async () => {
  $('task').textContent = 'Checking and generating toolpaths…';
  try {
    job = await api('solid/toolpaths', 'POST');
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

const solidNumber = (label, key, step) => field(label, state.solid[key], step, (v) => saveSolid({ [key]: v }));

function toolChoice(label, key) {
  const current = state.solid[key];
  const tools = [...ofKind('endmill'), ...ofKind('ball')];
  return pick(label, current ? { value: toolKey(current), text: toolName(current) } : { value: '', text: 'none' },
    [['', '— none —'], ...tools.map((t) => [toolKey(t), toolName(t)])],
    (v) => {
      const t = tools.find((x) => toolKey(x) === v);
      saveSolid({ [key]: t ? { kind: t.kind, dia: t.dia, angle: t.angle } : null });
    });
}

/** Turn the model a further quarter about one axis. */
const turnBy = (axis, degrees) => saveSolid({ turn: state.solid.turn.map((t, i) => (i === axis ? (t + degrees) % 360 : t)) });

function modelControls(m) {
  const s = state.solid;
  const [w, d, ht] = m.size;
  const to = (factor) => Number.isFinite(factor) && factor > 0 && saveSolid({ scale: factor });
  const size = (label, value) => value > 0 && field(label, +value.toFixed(3), 1, (v) => to(s.scale * v / value));
  return [
    h('h2', {}, 'Which way up'),
    h('div', { class: 'row' }, ['X', 'Y', 'Z'].map((axis, i) => h('button', {
      title: `Turn a quarter about ${axis}`, onclick: () => turnBy(i, 90),
    }, `⟳ ${axis}`))),
    ['X', 'Y', 'Z'].map((axis, i) => field(`Turn about ${axis} °`, s.turn[i], 1,
      (v) => saveSolid({ turn: s.turn.map((t, k) => (k === i ? ((v % 360) + 360) % 360 : t)) }))),
    note('The tool comes from above: Z is up. Turn the model until the side that matters faces up and nothing hangs over.'),
    h('h2', {}, 'Size'),
    h('p', { class: 'note stat' }, `${w.toFixed(2)} × ${d.toFixed(2)} × ${ht.toFixed(2)} mm`),
    field('Scale %', +(s.scale * 100).toFixed(3), 1, (v) => to(v / 100)),
    size('Width (X) mm', w),
    size('Depth (Y) mm', d),
    size('Height (Z) mm', ht),
    note('The three sizes change together.'),
  ];
}

/** What the server found when it last checked the model against the machine. */
function checks() {
  if (!job) return null;
  const worst = job.checks.some((c) => c.verdict === 'warn');
  return [
    h('div', { class: job.millable ? 'verdict' : 'verdict no' },
      !job.millable ? '✗ Cannot be milled as set up'
        : worst ? '✓ Can be milled on this machine — read the notes below' : '✓ Can be milled on this machine'),
    h('ul', { class: 'checks' }, job.checks.map((c) => h('li', { class: `${c.verdict}-check` }, c.name, h('small', {}, c.detail)))),
  ];
}

const PANELS = {
  stock() {
    const s = state.settings;
    return [
      h('h2', {}, 'Block'),
      solidNumber('Width (X) mm', 'width', 1),
      solidNumber('Height (Y) mm', 'height', 1),
      solidNumber('Thickness mm', 'thickness', 0.5),
      select('Z zero is on', state.solid.zero, [['top', 'Top of block'], ['spoilboard', 'The spoilboard']], (zero) => saveSolid({ zero })),
      note(onBed()
        ? 'Set Z zero on the spoilboard, then probe the highest point of the block: that fills in the thickness.'
        : 'Set Z zero on the highest point of the block and give its thickness.'),
      note('X0 Y0 is the lower-left corner of the block. Clamp it down, with the clamps clear of the model.'),
      h('h2', {}, 'Probing'),
      solidNumber('Touch plate thickness mm', 'plate', 0.05),
      note('Wood and plastic do not conduct: stand a metal plate on the block and give its thickness here.'),
      number('Safe Z mm', 'safe_z', 0.5),
      setting('Block centred on table', 'bed_center'),
      !s.bed_center && number('Block from left mm', 'bed_x', 1),
      !s.bed_center && number('Block from front mm', 'bed_y', 1),
      !blankFits() && h('div', { class: 'warn' }, 'The block does not fit on the table here.'),
    ];
  },

  model() {
    const input = h('input', {
      type: 'file', hidden: true, accept: '.stl,.step,.stp',
      onchange: (e) => e.target.files[0] && loadModel(e.target.files[0]),
    });
    const m = state.model;
    return [
      h('h2', {}, 'Model'),
      h('div', { class: 'drop', onclick: () => input.click() }, 'Drop an STL or STEP file here, or click to choose'),
      input,
      m && h('div', { class: 'card' },
        h('div', { class: 'title' }, m.name),
        warnings(m.warnings),
        h('button', { onclick: guard(async () => { await api('solid/files', 'DELETE'); await refresh(); }) }, 'Remove')),
      m && modelControls(m),
      h('h2', {}, 'Place in the block'),
      m && note('Drag the model on the top view, or type where it goes.'),
      solidNumber('From left edge mm', 'offset_x', 0.5),
      solidNumber('From front edge mm', 'offset_y', 0.5),
      solidNumber('Top below block top mm', 'sink', 0.5),
      solidNumber('Keep underneath mm', 'base', 0.5),
      note('Material kept under the model holds it in the block; cut it free by hand afterwards. Leave room beside the model for the bit.'),
    ];
  },

  cutting() {
    const around = state.solid.direction === 'around';
    return [
      toolList(),
      note('Add end mills or ball noses above, and give each its cutting length.'),
      h('h2', {}, 'Roughing'),
      toolChoice('Tool', 'rough_tool'),
      state.solid.rough_tool && [
        solidNumber('Depth per level mm', 'stepdown', 0.25),
        solidNumber('Stepover % of tool', 'rough_stepover', 5),
        state.solid.finish_tool && !around && solidNumber('Leave for finishing mm', 'allowance', 0.1),
      ],
      h('h2', {}, 'Finishing'),
      toolChoice('Tool', 'finish_tool'),
      state.solid.finish_tool && [
        solidNumber(around ? 'Step up slopes mm' : 'Stepover mm', 'finish_stepover', 0.05),
        select('Passes run', state.solid.direction, [['x', 'Along X'], ['y', 'Along Y'], ['both', 'Both ways'], ['around', 'Around shapes']], (direction) => saveSolid({ direction })),
      ],
      note(around
        ? 'For raised lettering and flat-topped shapes, with an end mill. Roughing clears the floor; the finishing bit then follows each outline from the floor upwards. Both can be the same bit.'
        : 'A ball nose gives the smoothest slopes and curves; an end mill gives sharp feet to upright walls. A smaller stepover is smoother and slower.'),
    ];
  },

  paths() {
    const out = [
      h('h2', {}, 'Check and generate'),
      h('button', { class: 'primary', disabled: !state.model, onclick: generate }, 'Check and generate toolpaths'),
    ];
    if (!job) return [...out, note(state.model ? 'Checks the model against the block, the bits and the machine.' : 'Load a model first.')];
    out.push(checks());
    for (const op of job.operations) {
      out.push(h('div', { class: 'card' },
        h('div', { class: 'title' }, op.name),
        h('div', { class: 'note' }, op.tool),
        h('div', { class: 'note stat' }, `≈ ${op.minutes.toFixed(0)} min · ${(op.cut_length / 1000).toFixed(1)} m`),
        h('a', { href: `/api/solid/gcode/${op.id}`, download: `${op.id}.nc` }, h('button', {}, 'Download G-code'))));
    }
    return out;
  },

  milling() {
    const connected = machine?.connected;
    const idle = !!connected && machine.state === 'Idle' && !machine.task;
    return [
      h('h2', {}, 'Milling'),
      !connected && note('Connect a machine, on the right, to run these.'),
      !job?.operations.length && note('Generate toolpaths to run them.'),
      job && !job.millable && checks(),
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
      h('div', { class: 'title' }, h('span', { class: 'name' }, `${i + 1}. ${op.name}`), h('span', { class: 'badge' }, label)),
      h('div', { class: 'note' }, `Fit: ${op.tool} · ≈ ${op.minutes.toFixed(0)} min`),
      op.id === running && h('progress', { id: 'run-progress', max: 1, value: 0 }),
      h('div', { class: 'row' },
        h('button', {
          disabled: !idle,
          onclick: () => confirm(`${question}\n\n`
            + (onBed()
              ? `Z zero must be on the SPOILBOARD, and the highest point of the block ${state.solid.thickness} mm above it.`
              : 'Z zero must be on the TOP of the block.')
            + `\n\nIs the block clamped and the ${op.tool} fitted? The spindle will start.`)
            && act({ action: 'solid_run', op: op.id }),
        }, mark ? 'Run again' : 'Run')));
  };
  return [
    h('p', { class: 'note stat' }, `${finished} of ${ops.length} done`),
    ...ops.map(card),
    ops.length > 1 && note('After changing the bit, set Z zero again: XY stays.'),
    h('button', {
      disabled: !!running || !Object.keys(runs).length,
      onclick: () => confirm('Clear all the Done marks, ready for a new block?') && act({ action: 'solid_clear_runs' }),
    }, 'New piece'),
  ];
}

const TABS = [['stock', '1 · Block'], ['model', '2 · Model'], ['cutting', '3 · Cutting'], ['paths', '4 · Paths'], ['milling', '5 · Milling']];

function render() {
  if (!state) return;
  $('tabs').replaceChildren(...TABS.map(([id, label]) =>
    h('button', { class: id === tab ? 'on' : '', onclick: () => { tab = id; render(); } }, label)));
  const panel = $('panel');
  const scroll = panel.scrollTop;
  panel.replaceChildren(...PANELS[tab]().flat(4).filter(Boolean));
  panel.scrollTop = scroll;
  renderMachine();
  $('view-top').classList.toggle('on', view === '2d');
  $('view-3d').classList.toggle('on', view === '3d');
  layerToggles([['table', 'Table'], ['grid', 'Grid'], ['axes', '0,0 axes'], ['model', 'Model'], ['cuts', 'Toolpaths']]);
  draw();
}

// ---------- Drawing ----------

const WOOD = [201, 162, 114];
const UNREACHED = [230, 70, 60];
const PATH_COLORS = { rough: '#4fc3f7', finish: '#81c784' };

let image = null; // the surface as a picture, for the top view
let imageOf = null;

/** Lit from the upper left, and darker the deeper it lies. */
function shade(s, x, y, floor) {
  const at = (i, k) => s.z[Math.max(0, Math.min(s.ny - 1, k)) * s.nx + Math.max(0, Math.min(s.nx - 1, i))];
  const dx = (at(x + 1, y) - at(x - 1, y)) / (2 * s.step);
  const dy = (at(x, y + 1) - at(x, y - 1)) / (2 * s.step);
  const lit = Math.max(0, (dx * 0.5 - dy * 0.5 + 0.7) / Math.hypot(dx, dy, 1));
  const deep = floor < 0 ? at(x, y) / floor : 0;
  const k = (0.35 + 0.75 * lit) * (1 - 0.35 * deep);
  const base = s.left[y * s.nx + x] ? UNREACHED : WOOD;
  return base.map((v) => Math.min(255, Math.round(v * k)));
}

function picture(s) {
  if (imageOf === s) return image;
  imageOf = s;
  image = document.createElement('canvas');
  [image.width, image.height] = [s.nx, s.ny];
  const g = image.getContext('2d');
  const data = g.createImageData(s.nx, s.ny);
  const floor = s.z.reduce((a, b) => Math.min(a, b), 0);
  for (let y = 0; y < s.ny; y++) {
    for (let x = 0; x < s.nx; x++) data.data.set([...shade(s, x, y, floor), 255], (y * s.nx + x) * 4);
  }
  g.putImageData(data, 0, 0);
  return image;
}

// ---------- The model itself ----------

// Drawn by the graphics hardware, which sorts out what hides what, then copied
// onto the board view. Where that is not to be had, or the model has too many
// triangles to send, the grid of heights is drawn instead.
const solids = (() => {
  const target = document.createElement('canvas');
  const gl = target.getContext('webgl', { antialias: true });
  if (!gl) return null;
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, 'attribute vec3 at; attribute vec3 color; uniform mat4 view; varying vec3 c;'
      + 'void main() { c = color; gl_Position = view * vec4(at, 1.0); }'],
    [gl.FRAGMENT_SHADER, 'precision mediump float; varying vec3 c; void main() { gl_FragColor = vec4(c, 1.0); }'],
  ]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  const view3 = gl.getUniformLocation(program, 'view');
  const slots = ['at', 'color'].map((name) => gl.getAttribLocation(program, name));
  slots.forEach((slot) => gl.enableVertexAttribArray(slot));
  gl.enable(gl.DEPTH_TEST);

  /** Triangles as nine numbers each, lit from the upper left and darker the
   *  deeper they lie, as the grid of heights is. */
  function build(points, floor, base) {
    const data = new Float32Array(points.length * 2);
    for (let i = 0; i < points.length; i += 9) {
      const [ax, ay, az, bx, by, bz, cx, cy, cz] = points.slice(i, i + 9);
      let n = [(by - ay) * (cz - az) - (bz - az) * (cy - ay), (bz - az) * (cx - ax) - (bx - ax) * (cz - az),
        (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)];
      const length = Math.hypot(...n) || 1;
      n = n.map((v) => v / length);
      const lit = Math.max(0, -n[0] * 0.5 + n[1] * 0.5 + n[2] * 0.7);
      for (let k = 0; k < 9; k += 3) {
        const deep = floor < 0 ? Math.min(1, points[i + k + 2] / floor) : 0;
        const shade = (0.35 + 0.75 * lit) * (1 - 0.5 * deep);
        data.set([points[i + k], points[i + k + 1], points[i + k + 2], ...base.map((v) => Math.min(1, v * shade / 255))],
          (i + k) * 2);
      }
    }
    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
    return { buffer, count: points.length / 3 };
  }

  return {
    build,
    drop: (part) => part && gl.deleteBuffer(part.buffer),
    /** Draw `parts`, each with where `project` puts it: x and y as parts of
     *  the view from its middle, and depth, more being farther. */
    draw(width, height, parts) {
      [target.width, target.height] = [width, height];
      gl.viewport(0, 0, width, height);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      for (const [part, project] of parts) {
        // The views are all straight-line ones, so four points give the matrix.
        const o = project(0, 0, 0);
        const axes = [project(1, 0, 0), project(0, 1, 0), project(0, 0, 1)].map((p) => p.map((v, i) => v - o[i]));
        gl.uniformMatrix4fv(view3, false, [...axes.flatMap((a) => [...a, 0]), ...o, 1]);
        gl.bindBuffer(gl.ARRAY_BUFFER, part.buffer);
        slots.forEach((slot, i) => gl.vertexAttribPointer(slot, 3, gl.FLOAT, false, 24, i * 12));
        gl.drawArrays(gl.TRIANGLES, 0, part.count);
      }
      return target;
    },
  };
})();

let built = null; // the parts last made, and what they were made from

/** The floor of the block, the model, and marks where the bit cannot reach. */
function parts() {
  const mesh = state.model?.mesh;
  if (!solids || !mesh) return null;
  const { width: w, height: ht } = state.solid;
  const marks = job?.surface;
  const from = [mesh, marks, w, ht];
  if (!built || built.from.some((v, i) => v !== from[i])) {
    [built?.floor, built?.model, built?.left].forEach((p) => solids.drop(p));
    const floor = mesh.reduce((low, v, i) => (i % 3 === 2 && v < low ? v : low), 0);
    // A hair under the model's foot, so that the two do not flicker.
    const z = floor - 0.01;
    const red = [];
    marks?.left.forEach((left, i) => {
      if (!left) return;
      const [x, y] = [marks.x0 + (i % marks.nx - 0.5) * marks.step, marks.y0 + (Math.floor(i / marks.nx) - 0.5) * marks.step];
      const [x1, y1, top] = [x + marks.step, y + marks.step, marks.z[i] + 0.05];
      red.push(x, y, top, x1, y, top, x1, y1, top, x, y, top, x1, y1, top, x, y1, top);
    });
    built = {
      from,
      floor: solids.build([0, 0, z, w, 0, z, w, ht, z, 0, 0, z, w, ht, z, 0, ht, z], floor, WOOD),
      model: solids.build(mesh, floor, WOOD),
      left: red.length ? solids.build(red, 0, UNREACHED) : null,
    };
  }
  return built;
}

/** Copy what the hardware drew over the whole board view. */
function paste(list) {
  const picture3 = solids.draw(canvas.width, canvas.height, list);
  ctx.save();
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.drawImage(picture3, 0, 0);
  ctx.restore();
}

function drawTop(dpr) {
  const px = drawTable(dpr, '#6d5233', '#c9a27a');
  const s = surface();
  const made = !hidden.has('model') && parts();
  if (made) {
    const seen = ([dx, dy]) => (x, y, z) => {
      const [u, v] = toScreen(x + dx, y + dy);
      return [2 * u / canvas.clientWidth - 1, 1 - 2 * v / canvas.clientHeight, -z / 1000];
    };
    paste([[made.floor, seen([0, 0])], [made.model, seen(carried)], made.left && [made.left, seen(carried)]].filter(Boolean));
  }
  ctx.save();
  ctx.translate(...carried);
  if (s && !made && !hidden.has('model')) {
    ctx.imageSmoothingEnabled = false;
    ctx.drawImage(picture(s), s.x0 - s.step / 2, s.y0 - s.step / 2, s.nx * s.step, s.ny * s.step);
  }
  const size = tab === 'model' && state.model?.size;
  if (size) {
    ctx.strokeStyle = '#ffffff90';
    ctx.lineWidth = px;
    ctx.setLineDash([6 * px, 4 * px]);
    ctx.strokeRect(state.solid.offset_x, state.solid.offset_y, size[0], size[1]);
    ctx.setLineDash([]);
  }
  if (!hidden.has('cuts')) {
    for (const op of job?.operations || []) {
      ctx.strokeStyle = PATH_COLORS[op.id] + '90';
      ctx.lineWidth = px;
      ctx.beginPath();
      op.paths.forEach((p) => trace(p, false));
      ctx.stroke();
    }
  }
  ctx.restore();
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

/** The block seen from any side: far things drawn first. */
function draw3d(dpr, w, ht) {
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  const { width, height, thickness } = state.solid;
  const [cy, sy] = [Math.cos(orbit.yaw), Math.sin(orbit.yaw)];
  const [cp, sp] = [Math.cos(orbit.pitch), Math.sin(orbit.pitch)];
  const scale = 0.8 * orbit.zoom * Math.min(w, ht) / Math.hypot(width, height, thickness);
  /** Screen position, and how far away. */
  const project = (x, y, z) => {
    const [a, b, c] = [x - width / 2, y - height / 2, z + thickness / 2];
    const [u, v] = [a * cy - b * sy, a * sy + b * cy];
    return [w / 2 + u * scale, ht / 2 - (v * sp + c * cp) * scale, v * cp - c * sp];
  };
  const line = (points, color, lineWidth) => {
    ctx.strokeStyle = color;
    ctx.lineWidth = lineWidth;
    ctx.beginPath();
    trace(points.map((p) => project(...p)), false);
    ctx.stroke();
  };
  const ring = (z) => [[0, 0, z], [width, 0, z], [width, height, z], [0, height, z], [0, 0, z]];
  line(ring(-thickness), '#c9a27a80', 1);
  for (const [x, y] of [[0, 0], [width, 0], [width, height], [0, height]]) line([[x, y, -thickness], [x, y, 0]], '#c9a27a80', 1);

  const s = surface();
  const made = !hidden.has('model') && parts();
  if (made) {
    const far = 2 * Math.hypot(width, height, thickness);
    const seen = (x, y, z) => {
      const [u, v, depth] = project(x, y, z);
      return [2 * u / w - 1, 1 - 2 * v / ht, depth / far];
    };
    paste([made.floor, made.model, made.left].filter(Boolean).map((p) => [p, seen]));
  } else if (s && !hidden.has('model')) {
    // Coarser than the top view, to keep turning it smooth.
    const k = Math.max(1, Math.ceil(Math.max(s.nx, s.ny) / 150));
    const floor = s.z.reduce((a, b) => Math.min(a, b), 0);
    const faces = [];
    // Each corner takes the highest point around it, so thin walls stay whole.
    const corner = (i, j) => {
      const [x, y] = [Math.min(i, s.nx - 1), Math.min(j, s.ny - 1)];
      let z = floor;
      for (let b = y; b < Math.min(y + k, s.ny); b++) {
        for (let a = x; a < Math.min(x + k, s.nx); a++) z = Math.max(z, s.z[b * s.nx + a]);
      }
      return project(s.x0 + x * s.step, s.y0 + y * s.step, z);
    };
    for (let j = 0; j < s.ny - 1; j += k) {
      for (let i = 0; i < s.nx - 1; i += k) {
        const c = [corner(i, j), corner(i + k, j), corner(i + k, j + k), corner(i, j + k)];
        faces.push([(c[0][2] + c[1][2] + c[2][2] + c[3][2]) / 4, c, shade(s, i, j, floor)]);
      }
    }
    faces.sort((a, b) => b[0] - a[0]);
    for (const [, c, rgb] of faces) {
      ctx.fillStyle = ctx.strokeStyle = `rgb(${rgb})`;
      ctx.lineWidth = 0.7;
      ctx.beginPath();
      trace(c, true);
      ctx.fill();
      ctx.stroke();
    }
  }
  line(ring(0), '#c9a27a', 1.5);
  if (!hidden.has('cuts')) {
    for (const op of job?.operations || []) op.paths.forEach((p) => line(p, PATH_COLORS[op.id] + '60', 0.7));
  }
  line([[0, 0, 0], [width / 4, 0, 0]], '#ef5350', 3);
  line([[0, 0, 0], [0, height / 4, 0]], '#66bb6a', 3);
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
  if (!state) return;
  if (view === '3d') draw3d(dpr, w, ht);
  else drawTop(dpr);
}

// ---------- Start ----------

const show = (which) => { view = which; $('cursor').textContent = ''; render(); };
$('view-top').onclick = () => show('2d');
$('view-3d').onclick = () => show('3d');
document.addEventListener('dragover', (e) => { e.preventDefault(); document.body.classList.add('dragging'); });
document.addEventListener('dragleave', (e) => { if (!e.relatedTarget) document.body.classList.remove('dragging'); });
document.addEventListener('drop', (e) => {
  e.preventDefault();
  document.body.classList.remove('dragging');
  if (e.dataTransfer.files.length) loadModel(e.dataTransfer.files[0]);
});

guard(async () => {
  await refresh();
  startShared();
  fitBoard();
})();

const byId = id => document.getElementById(id);
const send = (action, data = {}) => window.ipc.postMessage(JSON.stringify({action, ...data}));
const axes = ["x", "y"];
for (const axis of axes) {
  const name = axis.toUpperCase();
  byId("ranges").insertAdjacentHTML("beforeend", `<div class="axis">
    <div class="axis-title"><strong>Диапазон ${name}</strong>
      <label class="check"><input type="checkbox" id="${axis}_auto" aria-label="Авто ${name}">Авто</label></div>
    <div id="${axis}-range"><div class="pair">
      <label>От<input type="text" id="${axis}_from" aria-label="${name} от"></label>
      <label>До<input type="text" id="${axis}_to" aria-label="${name} до"></label></div></div>
    <label class="check"><input id="log_${axis}" type="checkbox">Логарифм ${name}</label></div>`);
}
const controls = [...byId("editor").querySelectorAll("input, select")];
const numeric = ["width", "height", "dpi", "font_pt", "line_pt"];
const hex = rgb => "#" + rgb.map(c => c.toString(16).padStart(2, "0")).join("");
let presets, draft, doc = 0, revision = 0, url = "", timer;
let history = [], position = 0, group = "";
let temporal = false, hints = {};

let name = "Replot", checkpoint = "", saveRequest = null, guarded = false, invalid = false;
function defaults(chart, xBounds, yBounds) {
  const color = hex(chart.color);
  const palette = [...byId("palette").options].some(o => o.value === color) ? color : "custom";
  const preset = Object.keys(presets).find(k => ["width","height","dpi"].every(f => presets[k][f] === chart[f])) || "custom";
  const [x_from, x_to] = xBounds || ["",""], [y_from,y_to] = yBounds || ["",""];
  return {...chart, color, palette, preset, multiplier: chart.y_multiplier ? (chart.multiplier_in_label ? "label" : "end") : "off",
    x_auto: !chart.x_range, y_auto: !chart.y_range, x_from, x_to, y_from, y_to};
}

function dirty() { return doc && JSON.stringify(draft) !== checkpoint; }

function controlsState() {
  document.title = name + (dirty() ? " *" : "");
  byId("graph").disabled = byId("saveas").disabled = !doc;
  byId("remember").disabled = !url;
  byId("undo").disabled = position === 0;
  byId("redo").disabled = position + 1 >= history.length;
  byId("save").disabled = byId("copy").disabled = !url;
}

function visibility() {
  for (const axis of axes) byId(axis + "-range").hidden = draft[axis + "_auto"];
  byId("custom-size").hidden = draft.preset !== "custom";
  byId("custom-color").hidden = draft.palette !== "custom";
  byId("time_x").disabled = !temporal && draft.time_x === "clock";
}

function autoX() {
  return draft.time_x === "minutes" ? "t, мин" : draft.time_x === "seconds" ? "t, с" : temporal ? "Время" : "X";
}

function fill() {
  for (const el of controls) {
    if (el.type === "checkbox") el.checked = draft[el.id];
    else if (el.id === "x_label") el.value = draft.x_label ?? autoX();
    else if (numeric.includes(el.id) && typeof draft[el.id] === "number") {
      el.value = String(Number(draft[el.id].toPrecision(7))).replace(".", ",");
    } else el.value = draft[el.id];
  }
  visibility();
  controlsState();
}

function clearErrors() {
  byId("error").hidden = true;
  for (const error of document.querySelectorAll(".field-error")) error.remove();
  for (const el of controls) { el.removeAttribute("aria-invalid"); el.removeAttribute("aria-describedby"); }
}

function showError(id, text) {
  if (saveRequest) finishSave(false);
  const el = byId(id);
  if (!el || !byId("editor").contains(el)) {
    byId("error").textContent = text;
    byId("error").hidden = false;
    return;
  }
  const fields = el.matches("input, select") ? [el] : [...el.querySelectorAll("input")];
  const note = document.createElement("p");
  note.className = "field-error";
  note.id = id + "-error";
  note.textContent = text;
  (el.closest("label") || el).append(note);
  for (const field of fields) {
    field.setAttribute("aria-invalid", "true");
    field.setAttribute("aria-describedby", note.id);
  }
  el.closest("details").open = true;
}

function request(field, delay = 0) {
  invalid = false;
  clearTimeout(timer);
  const current = ++revision;
  url = "";
  byId("status").textContent = "";
  clearErrors();
  controlsState();
  const chart = {...presets.report};
  for (const key of ["title","y_label","font","time_x","log_x","log_y","frame","grid","decimal_comma"]) chart[key] = draft[key];
  chart.x_label = draft.x_label;
  chart.color = [1, 3, 5].map(i => parseInt(draft.color.slice(i, i + 2), 16));
  chart.y_multiplier = draft.multiplier !== "off";
  chart.multiplier_in_label = draft.multiplier_in_label;
  for (const key of numeric) {
    const value = Number(String(draft[key]).trim().replace(",", "."));
    const integer = key === "width" || key === "height";
    if (!(value > 0 && Number.isFinite(value)) || (integer && (!Number.isInteger(value) || value > 64000000))) {
      invalid = true;
      showError(key, integer ? "Введите целое положительное число пикселей." : "Введите положительное число.");
      return;
    }
    chart[key] = value;
  }
  if (chart.width * chart.height > 64000000) {
    invalid = true;
    showError("width", "Площадь изображения должна быть не больше 64 миллионов пикселей.");
    return;
  }
  const bounds = axis => {
    if (draft[axis + "_auto"]) return null;
    chart[axis + "_range"] = draft[axis + "_range"];
    return chart[axis + "_range"] ? null : [draft[axis + "_from"], draft[axis + "_to"]];
  };
  const edit = {document: doc, revision: current, field, chart, x_bounds: bounds("x"), y_bounds: bounds("y")};
  timer = setTimeout(() => send("edit", edit), delay);
}

function changed(el) {
  const id = el.id, value = el.type === "checkbox" ? el.checked : el.value;
  if (String(draft[id]) === String(value)) return;
  draft = {...draft, [id]: value};
  if (id === "multiplier") draft.multiplier_in_label = value === "label";
  if (id === "x_label" && value === autoX()) draft.x_label = null;
  if (id === "preset" && value !== "custom") {
    for (const key of numeric) draft[key] = presets[value][key];
  }
  if (id === "palette" && value !== "custom") draft.color = value;
  if (id === "time_x") {
    draft.x_auto = true;
    draft.x_range = null;
    draft.x_from = draft.x_to = "";
  }
  for (const axis of axes) {
    if (id === axis + "_from" || id === axis + "_to") draft[axis + "_range"] = null;
    if (id === axis + "_auto" && !value && !draft[axis + "_from"]) {
      const pair = axis === "x" && draft.time_x !== "clock" ? ["", ""] : hints[axis];
      [draft[axis + "_from"], draft[axis + "_to"]] = pair;
    }
  }
  const typing = el.type === "text" || el.type === "color";
  if (typing && group === id) history[position] = draft;
  else {
    history.splice(position + 1);
    history.push(draft);
    position++;
  }
  group = typing ? id : "";
  if (typing) visibility(); else fill();
  request(id, typing ? 30 : 0);
}

for (const el of controls) {
  el.addEventListener("input", () => changed(el));
  el.addEventListener("change", () => changed(el));
  el.addEventListener("blur", () => { group = ""; });
}

function moveHistory(delta) {
  const next = position + delta;
  if (next < 0 || next >= history.length) return;
  draft = history[position = next];
  group = "";
  fill();
  request("");
}

function finishSave(ok) {
  saveRequest = null;
  if (guarded) send(ok ? "proceed" : "cancel");
  guarded = false;
}

function saveGraph(saveAs) {
  if (!doc || invalid) { finishSave(false); return; }
  saveRequest = {saveAs};
  if (url) submitSave();
}

function submitSave() {
  send("save", {url, save_as: saveRequest.saveAs});
  saveRequest.state = JSON.stringify(draft);
  saveRequest.sent = true;
}

const unsaved = byId("unsaved");
unsaved.onclose = () => {
  if (unsaved.returnValue === "save") saveGraph(false);
  else finishSave(unsaved.returnValue === "discard");
};

byId("remember").onclick = () => send("style", {url, reset: false});
byId("reset-style").onclick = () => send("style", {url, reset: true});

function command(id) {
  if (unsaved.open || saveRequest) return;
  if (byId(id).disabled) return;
  if (id === "undo" || id === "redo") moveHistory(id === "undo" ? -1 : 1);
  else if (id === "graph" || id === "saveas") saveGraph(id === "saveas");
  else if (id === "save" || id === "copy") send("export", {url, copy: id === "copy"});
  else send(id);
}
const keys = {open: "O", paste: "V", graph: "S", saveas: window.isMac ? "⇧⌘S" : "Ctrl+Shift+S", undo: "Z", redo: window.isMac ? "⇧⌘Z" : "Ctrl+Y", save: "E", copy: "C"};
for (const [id, key] of Object.entries(keys)) {
  const button = byId(id);
  const label = button.getAttribute("aria-label") || button.textContent;
  button.title = label + " (" + (["saveas","redo"].includes(id) ? key : (window.isMac ? "⌘" : "Ctrl+") + key) + ")";
  button.onclick = () => command(id);
}

const inText = target => target.closest('input[type="text"], textarea, [contenteditable=true]');
window.addEventListener("keydown", event => {
  if (event.isComposing || event.altKey || !(window.isMac ? event.metaKey : event.ctrlKey)) return;
  const text = inText(event.target);
  if (text && !["KeyO", "KeyE", "KeyS"].includes(event.code)) {
    if (window.isMac && event.code === "KeyZ") {
      event.preventDefault(); document.execCommand(event.shiftKey ? "redo" : "undo");
    }
    return;
  }
  let id = {KeyO:"open", KeyS:"graph", KeyE:"save", KeyC:"copy", KeyV:"paste", KeyZ:"undo"}[event.code];
  if (event.shiftKey) id = event.code === "KeyS" ? "saveas" : window.isMac && event.code === "KeyZ" ? "redo" : null;
  if (!window.isMac && event.code === "KeyY" && !event.shiftKey) id = "redo";
  if (id) { event.preventDefault(); if (!event.repeat) command(id); }
});
document.addEventListener("paste", event => {
  if (inText(event.target)) return;
  event.preventDefault();
  send("paste", {text: event.clipboardData?.getData("text/plain") || null});
});
document.addEventListener("copy", event => {
  if (!inText(event.target) && url) { event.preventDefault(); command("copy"); }
});

function opened(message) {
  clearTimeout(timer);
  doc = message.opened;
  revision = 0;
  url = "";
  temporal = message.temporal;
  name = message.name;
  draft = defaults(message.chart,message.xBounds,message.yBounds);
  checkpoint = message.temporary ? "" : JSON.stringify(draft);
  history = [draft]; position = 0; group = "";
  byId("editor").disabled = false;
  byId("source").textContent = message.name;
  byId("prompt").hidden = true;
  const summary = byId("summary");
  summary.replaceChildren();
  for (const [label, value] of message.rows) {
    const dt = document.createElement("dt"), dd = document.createElement("dd");
    dt.textContent = label; dd.textContent = value;
    summary.append(dt, dd);
    if (label === "Диапазон X" || label === "Диапазон Y") {
      hints[label.endsWith("X") ? "x" : "y"] = value.split(" – ").map(v => v.replace(/ \([+-]\d+ сут\.\)$/, ""));
    }
  }
  fill();
  request("");
}

function pixelScale() {
  const plot = byId("plot");
  plot.style.maxWidth = plot.naturalWidth / window.devicePixelRatio + "px";
  plot.style.maxHeight = plot.naturalHeight / window.devicePixelRatio + "px";
}
function watchDensity() {
  matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`).addEventListener("change", () => { pixelScale(); watchDensity(); }, {once:true});
}
watchDensity();

async function receive(m) {
  if (m.presets) { presets = m.presets; draft = defaults(presets.report); fill(); send("startup"); return; }
  if (m.opened) { opened(m); return; }
  if ("hover" in m) { byId("stage").classList.toggle("hover", m.hover); return; }
  if (m.guard) {
    if (!dirty()) send("proceed");
    else { guarded = true; unsaved.returnValue = "cancel"; unsaved.showModal(); }
    return;
  }
  if ("saved" in m) {
    if (m.saved && saveRequest) {
      checkpoint = saveRequest.state;
      name = m.name;
      byId("source").textContent = name;
      byId("status").textContent = "Файл графика сохранён";
      group = "";
      controlsState();
    }
    finishSave(m.saved && !dirty());
    return;
  }
  if (m.resetStyle) {
    const builtin = defaults(presets.report);
    const next = {...draft};
    for (const key of [...numeric,"font","color","palette","preset","grid","frame","decimal_comma","multiplier","multiplier_in_label","time_x"]) next[key] = builtin[key];
    if (next.time_x !== draft.time_x) { next.x_auto = true; next.x_range = null; next.x_from = next.x_to = ""; }
    if (JSON.stringify(next) !== JSON.stringify(draft)) {
      draft = next;
      history.splice(++position); history.push(draft); group = "";
      fill(); request("");
    }
  }
  if (m.status) { byId("status").textContent = m.status; return; }
  const current = () => m.document === doc && m.revision === revision;
  if (m.document && !current()) return;
  if (m.error) {
    if (m.document) invalid = true;
    showError(m.field, m.error);
    if (m.document && !byId("plot").hidden) byId("status").textContent = "Показан предыдущий график";
    return;
  }
  const image = new Image();
  image.src = m.plot;
  try { await image.decode(); }
  catch { if (current()) { invalid = true; showError("", "Не удалось открыть изображение графика."); } return; }
  if (!current()) return;
  image.id = "plot"; image.alt = "График по таблице";
  byId("plot").replaceWith(image);
  pixelScale();
  const cm = n => (n / m.dpi * 2.54).toLocaleString("ru-RU", {minimumFractionDigits:1, maximumFractionDigits:1});
  byId("dimensions").textContent = `${m.width} × ${m.height} пкс · ${m.dpi.toLocaleString("ru-RU")} dpi · ${cm(m.width)} × ${cm(m.height)} см`;
  url = m.plot;
  controlsState();
  if (saveRequest && !saveRequest.sent) submitSave();
}
send("ready");

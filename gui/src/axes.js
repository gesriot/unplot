"use strict";

const overlay = byId("overlay"), ink = overlay.getContext("2d");
const markNames = ["O", "Xmax", "Ymax"];
const fieldMarks = [0, 0, 1, 2], firstField = [0, 2, 3];
const fieldNames = ["O · x₀", "O · y₀", "Xmax · x", "Ymax · y"];
let inputs = [];

function makeField(title, i) {
  const row = document.createElement("label");
  row.className = "field";
  row.innerHTML = '<span class="field-heading"><span></span><span class="kind"></span></span>' +
    '<input type="text" autocomplete="off" spellcheck="false"><span class="field-error"></span>';
  row.querySelector("span span").textContent = title;
  const input = row.querySelector("input");
  input.setAttribute("aria-label", title);
  input.setAttribute("aria-describedby", "error-" + i);
  row.lastChild.id = "error-" + i;
  const previous = inputs[i];
  if (previous?.isConnected) {
    previous.oninput = previous.onblur = previous.onkeydown = null;
    previous.parentNode.replaceWith(row);
  } else byId("fields").append(row);
  let edited = false;
  input.oninput = () => { edited = true; model.values[i] = input.value; changed(); };
  input.onblur = () => {
    if (!edited) return;
    if (fieldMarks[i] < model.step) record("edit");
    else if (entries[entry].action === "place") record("place", true);
    // Committed edits belong to calibration history. Start the next text session at this value.
    inputs[i] = makeField(title, i);
    panel();
  };
  input.onkeydown = event => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    confirmField = i;
    submitWhenChecked();
  };
  return input;
}
const logBoxes = [byId("log-x"), byId("log-y")];
logBoxes.forEach((box, i) => {
  box.onchange = () => {
    model.scales[i] = box.checked ? "log" : "linear";
    record("scale");
    changed();
  };
});

function blankAxes() {
  return {points: [null, null, null], values: ["", "", "", ""], scales: ["linear", "linear"], step: 0, area: null, preset: "auto", color: null, settings: {}, erase: []};
}

let model = blankAxes(), entries = [], entry = 0, paused = false;
let moving = null, frameRequest = 0, revision = 0, checked = null, inFlight = false;
let confirmField = null, requiredFields = [], lastPoint = null;

function resetAxes(state) {
  // Give the new image fresh native text editors, including their undo state.
  inputs = fieldNames.map(makeField);
  moving = null;
  cursor = drag = null;
  paused = false;
  model = blankAxes();
  resetTrace();
  adjustedArea = false;
  if (state) {
    Object.assign(model, {points: state.points, values: state.values, scales: state.scales, step: 3});
    model.preset = state.preset;
    model.color = state.color;
    model.settings = state.settings;
    model.erase = state.erase;
    if (state.quad) adjustedArea = restoreArea(state.quad);
  }
  checkpoint = adjustedArea ? null : JSON.stringify(model);
  entries = [{snapshot: JSON.stringify(model), action: "open"}];
  entry = 0;
  byId("fields").hidden = byId("axis-controls").hidden = false;
  requiredFields = [];
  changed();
}

function record(action, amend = false) {
  const snapshot = JSON.stringify(model);
  if (snapshot === entries[entry].snapshot) return;
  entries.length = entry + 1;
  if (!amend) entry++;
  entries[entry] = {snapshot, action};
  updateHistoryButtons();
}

function changeHistory(delta) {
  if (!picture) return;
  brushStroke = null;
  cancelMarkDrag();
  const next = entry + delta;
  if (!entries[next]) return;
  entry = next;
  model = JSON.parse(entries[entry].snapshot);
  requiredFields = [];
  paused = false;
  changed();
  canvas.focus({preventScroll: true});
}

byId("undo").onclick = () => changeHistory(-1);
byId("redo").onclick = () => changeHistory(1);
byId("undo").title = window.isMac ? "⌘Z" : "Ctrl+Z";
byId("redo").title = window.isMac ? "⇧⌘Z" : "Ctrl+Y";
byId("resume").onclick = () => { paused = false; panel(); canvas.focus(); requestOverlay(); };

function updateHistoryButtons() {
  byId("undo").disabled = entry === 0;
  byId("redo").disabled = entry + 1 === entries.length;
}

function panel() {
  updateTitle();
  const ready = model.step === 3 && (checked?.ready || (!checked && moving?.preview));
  byId("area-controls").hidden = !ready;
  byId("area-status").textContent = model.area ? "Область изменена" : "Область по рамке графика";
  byId("reset-area").disabled = !model.area;
  byId("area-note").textContent = adjustedArea && model.area
    ? "Область проекта приведена к прямоугольнику вдоль осей."
    : (!model.area && checked?.areaError || "");
  const k = model.step;
  const phrases = ["начало отсчёта O", "отметку Xmax на оси X", "отметку Ymax на пунктирной прямой"];
  byId("progress").textContent = k === 3 && checked?.ready ? "Готово" : k + " из 3";
  byId("instruction").textContent = k === 3
    ? (checked && !checked.ready ? "Проверьте значения осей." : "Метки можно перетаскивать, значения – редактировать.")
    : paused ? "Установка приостановлена."
    : model.points[k] ? ["Введите x₀ и y₀. Подтвердите клавишей Enter.", "Введите значение Xmax и нажмите Enter.", "Введите значение Ymax и нажмите Enter."][k]
    : "Укажите " + phrases[k] + ".";
  byId("resume").hidden = !paused;
  updateHistoryButtons();
  inputs.forEach((input, i) => {
    input.disabled = !model.points[fieldMarks[i]];
    if (input.value !== model.values[i]) input.value = model.values[i];
    input.parentNode.querySelector(".kind").textContent = checked?.kinds[i] || "";
    const showError = !input.disabled && (model.values[i] || requiredFields.includes(i) || fieldMarks[i] < k);
    const error = showError && checked?.errors[i] || "";
    input.nextElementSibling.textContent = error;
    input.setAttribute("aria-invalid", String(Boolean(error)));
  });
  logBoxes.forEach((box, i) => { box.checked = model.scales[i] === "log"; });
}

function changed() {
  traceChanged();
  revision++;
  checked = null;
  lastPoint = null;
  confirmField = null;
  if (model.step === 3) byId("position").textContent = "x –　 y –";
  panel();
  coordinates();
}

function submitWhenChecked() {
  if (!checked || confirmField === null) return;
  const i = confirmField;
  confirmField = null;
  const k = fieldMarks[i];
  const fields = k === 0 && i === 1 ? [0, 1] : [i];
  requiredFields = fields;
  const invalid = fields.find(j => checked.errors[j]);
  if (invalid !== undefined) { panel(); inputs[invalid].focus(); return; }
  if (k < model.step) { record("edit"); canvas.focus(); panel(); return; }
  if (i === 0) { inputs[1].focus(); return; }
  model.step++;
  traceChanged();
  record("confirm", entries[entry].action === "place");
  requiredFields = [];
  panel();
  canvas.focus();
  coordinates();
}

// Coalesce cursor positions and draft revisions in one request/response stream.
function axesReply(message) {
  inFlight = false;
  if (message.checked === revision) {
    checked = message;
    panel();
    submitWhenChecked();
  } else if (message.cursor === revision && model.step === 3 && checked?.ready && imagePoint()) {
    byId("position").textContent = message.values
      ? "x " + message.values[0] + "　 y " + message.values[1] : (message.errorText || "x –　 y –");
  }
  requestOverlay();
}

function scheduleAxes() {
  requestOverlay();
  if (model.step !== 3 || !checked?.ready) return false;
  if (!imagePoint()) {
    lastPoint = null;
    byId("position").textContent = "x –　 y –";
  }
  return true;
}

function requestOverlay() {
  if (!frameRequest) frameRequest = requestAnimationFrame(() => {
    frameRequest = 0;
    submitTrace();
    drawOverlay();
    if (!picture || inFlight) return;
    if (!checked) {
      inFlight = true;
      const {points, values, scales} = model;
      send({cmd: "calibrate", revision, draft: {points, values, scales}});
    } else {
      const point = imagePoint();
      if (point && model.step === 3 && checked.ready &&
          (!lastPoint || point[0] !== lastPoint[0] || point[1] !== lastPoint[1])) {
        inFlight = true;
        lastPoint = point;
        send({cmd: "cursor", revision, point});
      }
    }
  });
}

function rawPoint() {
  return [(cursor.x - left) / scale, (cursor.y - topOffset) / scale];
}

function imagePoint(clamp = false) {
  if (!cursor || !picture) return null;
  const [x, y] = rawPoint();
  const w = picture.naturalWidth, h = picture.naturalHeight;
  if (clamp) return [Math.min(w, Math.max(0, x)), Math.min(h, Math.max(0, y))];
  return x >= 0 && x < w && y >= 0 && y < h ? [x, y] : null;
}

function normal() {
  const [o, x] = model.points;
  if (!o || !x) return null;
  const dx = x[0] - o[0], dy = x[1] - o[1], len = Math.hypot(dx, dy);
  return len ? [-dy / len, dx / len] : null;
}

// Clip the perpendicular to the image, including for marks near an edge.
function projectY(p) {
  const n = normal(), o = model.points[0];
  if (!n) return o;
  let t = (p[0] - o[0]) * n[0] + (p[1] - o[1]) * n[1];
  [picture.naturalWidth, picture.naturalHeight].forEach((limit, i) => {
    if (!n[i]) return;
    const a = -o[i] / n[i], b = (limit - o[i]) / n[i];
    t = Math.max(Math.min(a, b), Math.min(Math.max(a, b), t));
  });
  return [o[0] + t * n[0], o[1] + t * n[1]];
}

function markDown(event) {
  const p = rawPoint();
  let hit = -1, nearest = 9;
  model.points.forEach((q, i) => {
    if (!q) return;
    const distance = Math.hypot(p[0] - q[0], p[1] - q[1]) * scale;
    if (distance <= nearest) { hit = i; nearest = distance; }
  });
  event.preventDefault();
  canvas.focus({preventScroll: true});
  if (hit >= 0) {
    const quad = currentQuad();
    const preview = quad && boundsOf(quad, areaFrame());
    moving = {index: hit, start: p, before: model.points.slice(), preview, moved: false};
    canvas.setPointerCapture(event.pointerId);
  } else if ((moving = sideAt(p))) {
    canvas.setPointerCapture(event.pointerId);
  } else if (imagePoint() && !paused && model.step < 3 && !model.points[model.step]) {
    const k = model.step;
    model.points[k] = k === 2 ? projectY(p) : p;
    record("place");
    changed();
    inputs[firstField[k]].focus({preventScroll: true});
  }
  requestOverlay();
}

function markMove() {
  if (!moving) return;
  if ("side" in moving) { moveSide(rawPoint()); return; }
  const p = imagePoint(true);
  if (!p) return;
  const {index: i, before, start} = moving;
  if (!moving.moved && Math.hypot(p[0] - start[0], p[1] - start[1]) * scale < 1) return;
  moving.moved = true;
  const q = before[i].map((v, j) => Math.max(0, Math.min(
    j ? picture.naturalHeight : picture.naturalWidth, v + p[j] - start[j])));
  const next = i === 2 ? projectY(q) : q;
  if (model.points[i].every((v, j) => v === next[j])) return;
  model.points[i] = next;
  if (i !== 2 && before[2]) model.points[2] = projectY(before[2]);
  changed();
}

function markUp(event) {
  if (!moving || event.pointerId !== activePointer) return;
  cursor = position(event);
  markMove();
  const {moved, index} = moving;
  moving = null;
  if (moved) record("move");
  else if (index !== undefined) inputs[firstField[index]].focus({preventScroll: true});
  panel();
  coordinates();
}

function cancelMarkDrag() {
  if (!moving) return false;
  if ("side" in moving) model.area = moving.before;
  else model.points = moving.before;
  moving = null;
  changed();
  return true;
}

function escapeAxes() {
  if (cancelMarkDrag()) return;
  const k = model.step;
  if (k < 3 && model.points[k]) {
    model.points[k] = null;
    fieldMarks.forEach((m, i) => { if (m === k) model.values[i] = ""; });
    if (entries[entry].action === "place") {
      entry--;
      entries.length = entry + 1;
    } else record("cancel");
  } else if (inputs.includes(document.activeElement)) {
    const i = inputs.indexOf(document.activeElement);
    model.values[i] = JSON.parse(entries[entry].snapshot).values[i];
  } else if (k < 3) paused = true;
  requiredFields = [];
  changed();
  canvas.focus({preventScroll: true});
}

function screenPoint(p) { return [left + p[0] * scale, topOffset + p[1] * scale]; }

function drawOverlay() {
  const w = canvas.clientWidth, h = canvas.clientHeight;
  if (!w || !h) return;
  if (overlay.width !== canvas.width || overlay.height !== canvas.height) {
    overlay.width = canvas.width;
    overlay.height = canvas.height;
  }
  ink.setTransform(overlay.width / w, 0, 0, overlay.height / h, 0, 0);
  ink.clearRect(0, 0, w, h);
  if (!picture) return;
  const accent = getComputedStyle(overlay).getPropertyValue("--accent-2").trim();
  drawEvidence();
  drawArea(accent);
  drawTrace();
  drawErasure();
  const [o, , y] = model.points, n = normal();
  if (n) {
    ink.save();
    ink.beginPath();
    ink.rect(left, topOffset, picture.naturalWidth * scale, picture.naturalHeight * scale);
    ink.clip();
    const a = screenPoint(o), reach = Math.hypot(picture.naturalWidth, picture.naturalHeight) * scale;
    const line = (dx, dy, guide) => {
      ink.beginPath();
      ink.moveTo(a[0] - (guide ? reach * dx : 0), a[1] - (guide ? reach * dy : 0));
      ink.lineTo(a[0] + reach * dx, a[1] + reach * dy);
      ink.setLineDash(guide ? [6, 5] : []);
      ink.strokeStyle = "white"; ink.lineWidth = 3; ink.stroke();
      ink.strokeStyle = accent; ink.lineWidth = 1.5; ink.stroke();
    };
    line(n[1], -n[0], false);
    const side = y && (y[0] - o[0]) * n[0] + (y[1] - o[1]) * n[1] < 0 ? -1 : 1;
    line(n[0] * side, n[1] * side, model.step < 3);
    ink.restore();
  }
  model.points.forEach((p, i) => {
    if (!p) return;
    const [px, py] = screenPoint(p);
    if (px < 0 || py < 0 || px > w || py > h) return;
    ink.beginPath(); ink.arc(px, py, 4.5, 0, Math.PI * 2);
    ink.fillStyle = accent; ink.fill(); ink.lineWidth = 2; ink.strokeStyle = "white"; ink.stroke();
    const values = i === 0 ? (checked?.labels.slice(0, 2) || []) : [checked?.labels[i + 1]];
    const text = [markNames[i], ...values.filter(Boolean)].join("  ");
    ink.font = "600 12px system-ui";
    const width = Math.min(w - 8, ink.measureText(text).width + 12);
    const lx = Math.max(4, Math.min(w - width - 4, px + 9)), ly = Math.max(4, py - 24);
    ink.fillStyle = "rgba(25,39,46,.90)"; ink.fillRect(lx, ly, width, 20);
    ink.fillStyle = "white"; ink.fillText(text, lx + 6, ly + 14, width - 12);
  });
  const p = imagePoint();
  if (p && n && model.step === 2 && !y && !paused && !drag && !spaceDown) {
    const [x, y] = screenPoint(projectY(p));
    ink.beginPath(); ink.arc(x, y, 5, 0, Math.PI * 2);
    ink.strokeStyle = "white"; ink.lineWidth = 3; ink.stroke();
    ink.strokeStyle = accent; ink.lineWidth = 1.5; ink.stroke();
  }
  const focus = moving && cursor ? rawPoint() : p;
  if (focus && !erasing && !drag && !spaceDown && (picking || scale < 8) &&
      (picking || moving || (!paused && model.step < 3 && !model.points[model.step]))) drawLoupe(focus, w, h);
}

function drawLoupe(p, w, h) {
  const r = 48, gap = r + 17, magnification = 8;
  const cx = Math.max(r + 3, Math.min(w - r - 3, cursor.x + (cursor.x + gap + r < w ? gap : -gap)));
  const cy = Math.max(r + 3, Math.min(h - r - 3, cursor.y + (cursor.y - gap - r > 0 ? -gap : gap)));
  ink.save();
  ink.beginPath(); ink.arc(cx, cy, r, 0, Math.PI * 2);
  ink.fillStyle = "#e3e6ec"; ink.fill(); ink.clip();
  ink.imageSmoothingEnabled = false;
  ink.drawImage(picture, p[0] - r / magnification, p[1] - r / magnification,
    2 * r / magnification, 2 * r / magnification, cx - r, cy - r, 2 * r, 2 * r);
  ink.beginPath();
  ink.moveTo(cx - r, cy); ink.lineTo(cx + r, cy);
  ink.moveTo(cx, cy - r); ink.lineTo(cx, cy + r);
  ink.strokeStyle = "white"; ink.lineWidth = 2.5; ink.stroke();
  ink.strokeStyle = "#075f55"; ink.lineWidth = 1; ink.stroke();
  ink.restore();
  ink.beginPath(); ink.arc(cx, cy, r, 0, Math.PI * 2);
  ink.strokeStyle = "white"; ink.lineWidth = 4; ink.stroke();
  ink.strokeStyle = "#405a59"; ink.lineWidth = 1.5; ink.stroke();
}

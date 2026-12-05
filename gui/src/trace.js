"use strict";

const modes = {steps: "Ступени", envelope: "Огибающая min/max", columns: "Столбцы", simplified: "Упрощённая линия"};
const metric = new Intl.NumberFormat("ru", {maximumFractionDigits: 2});
let traceRevision = 0, submitted = 0, result = null, paths = null;
let pendingTrace = false, waitingTable = null, picking = false, sampledBackground = false;
let traceNote = "";

function resetTrace() {
  setErasing(false);
  picking = sampledBackground = false;
  waitingTable = null;
}

function traceChanged() {
  traceRevision++;
  clearEvidence();
  pendingTrace = model.step === 3;
  result = paths = null;
  traceNote = "";
  if (!pendingTrace) waitingTable = null;
  tracePanel();
  requestOverlay();
}

function submitTrace() {
  if (submitted === traceRevision || !picture) return;
  submitted = traceRevision;
  const frame = model.area && areaFrame();
  send({cmd: "trace", revision: traceRevision, draft: pendingTrace ? model : null,
    area: frame ? corners(model.area, frame) : null});
}

function tracePanel() {
  tunePanel();
  brushPanel();
  byId("preset").disabled = !picture;
  byId("preset").value = model.preset;
  byId("pick").disabled = !sampledBackground;
  byId("pick").setAttribute("aria-pressed", String(picking));
  byId("pick-help").hidden = !picking;
  byId("auto-color").disabled = !model.color;
  const rgb = result?.color || model.color;
  const hex = rgb && "#" + rgb.map(v => v.toString(16).padStart(2, "0")).join("").toUpperCase();
  byId("swatch").style.backgroundColor = hex || "transparent";
  byId("line-color").textContent = hex || "–";
  byId("line-width").textContent = result ? metric.format(result.width) + " пкс" : "";
  byId("result-mode").textContent = result ? modes[result.mode] : "";
  byId("trace-time").textContent = result ? metric.format(result.ms) + " мс" : "";
  byId("trace-status").textContent = traceNote || (pendingTrace ? "Идёт расчёт…" :
    result ? "" : "Для трассировки задайте три метки и значения осей.");
  byId("clipped").hidden = !result?.clipped.some(Boolean);
  byId("doubtful").hidden = !result?.doubtful;
  byId("metrics").hidden = !result;
  byId("levels-label").hidden = result?.mode !== "steps";
  if (result) {
    byId("coverage").textContent = metric.format(result.coverage) + " %";
    byId("hit").textContent = metric.format(result.hit) + " %";
    byId("parts").textContent = result.partCount;
    byId("fills").textContent = result.fills;
    byId("count-label").textContent = result.mode === "steps" ? "Ступеней" : "Точек";
    byId("point-count").textContent = result.count;
  }
  byId("replot").disabled = !result;
  byId("copy-table").disabled = byId("export-csv").disabled = !pendingTrace && !result;
}

function traceReply(message) {
  if ("traced" in message) {
    if (message.traced !== traceRevision) return true;
    pendingTrace = false;
    result = message.result || null;
    paths = result && tracePaths(result);
    traceNote = message.reason || "";
    if (result) { sampledBackground = true; requestEvidence(); }
    if (result && waitingTable) exportReady();
    else waitingTable = null;
    tracePanel();
    requestOverlay();
  } else if ("maskRevision" in message) {
    receiveEvidence(message);
  } else if ("picked" in message) {
    if (message.picked === traceRevision && picking) {
      setPicking(false);
      if (message.color) changeLine("color", message.color);
    }
  } else if ("exported" in message) {
    if (message.exported === traceRevision) {
      traceNote = message.reason || message.note || "";
      tracePanel();
    }
  } else return false;
  return true;
}

function changeLine(key, value) {
  model[key] = value;
  record(key);
  updateTitle();
  traceChanged();
}

function setPicking(on) {
  if (on) setErasing(false);
  picking = on;
  tracePanel();
  requestOverlay();
}

function pickAtCursor() {
  const point = imagePoint();
  if (point) send({cmd: "pick", revision: traceRevision, point: point.map(Math.floor)});
}

byId("pick").onclick = () => { setPicking(!picking); canvas.focus({preventScroll:true}); };
byId("auto-color").onclick = () => { setPicking(false); changeLine("color", null); };
byId("preset").onchange = event => changeLine("preset", event.target.value);
byId("show-trace").onchange = requestOverlay;
byId("copy-table").onclick = () => requestTable(true);
byId("export-csv").onclick = () => requestTable(false);

byId("replot").onclick = () => requestTable(true, true);

function requestTable(tsv, replot = false) {
  if (!result && !pendingTrace) return;
  waitingTable = {tsv, replot, comma:!replot && byId("comma").checked, levels:byId("levels").checked};
  if (result) exportReady();
  else { traceNote = "Подготовка таблицы…"; tracePanel(); }
}

function exportReady() {
  send({cmd:"export", revision:traceRevision, ...waitingTable, levels:waitingTable.levels && result.mode === "steps"});
  waitingTable = null;
}

// Split the displayed edges at gap boundaries, even when one simplified edge spans several gaps.
function tracePaths({parts, spans, verticals, axis, origin}) {
  const solid = new Path2D(), dashed = new Path2D();
  const project = p => (p[0] - origin[0]) * axis[0] + (p[1] - origin[1]) * axis[1];
  const height = p => (p[1] - origin[1]) * axis[0] - (p[0] - origin[0]) * axis[1];
  for (const part of parts) {
    let previousPen = null;
    for (let i = 1; i < part.length; i++) {
      const a = part[i - 1], b = part[i];
      const x = project(a), dx = project(b) - x;
      const low = Math.min(x, x + dx), high = Math.max(x, x + dx);
      let lo = 0, hi = spans.length;
      while (lo < hi) {
        const mid = Math.floor((lo + hi) / 2);
        if (spans[mid][1] <= low) lo = mid + 1;
        else hi = mid;
      }
      const intervals = [];
      function clip(start, delta, min, max) {
        if (!delta) return;
        const from = (min - start) / delta, to = (max - start) / delta;
        const left = Math.max(0, Math.min(from, to)), right = Math.min(1, Math.max(from, to));
        if (left < right) intervals.push([left, right]);
      }
      if (Math.abs(dx) < 1e-8) {
        if (lo < spans.length && spans[lo][0] < x && x < spans[lo][1]) intervals.push([0, 1]);
        else {
          for (const [column, min, max] of verticals) {
            if (Math.abs(x - column) < 1e-8) clip(height(a), height(b) - height(a), min, max);
          }
        }
      } else {
        for (let j = lo; j < spans.length && spans[j][0] < high; j++) clip(x, dx, ...spans[j]);
      }
      intervals.sort((u, v) => u[0] - v[0]);
      let t = 0;
      function segment(end, pen) {
        if (end <= t) return;
        const at = v => [a[0] + v * (b[0] - a[0]), a[1] + v * (b[1] - a[1])];
        if (pen !== previousPen) pen.moveTo(...at(t));
        pen.lineTo(...at(end));
        previousPen = pen;
        t = end;
      }
      for (const [start, end] of intervals) {
        segment(start, solid);
        segment(end, dashed);
      }
      segment(1, solid);
    }
  }
  return {solid, dashed};
}

function drawTrace() {
  if (!paths || !byId("show-trace").checked) return;
  ink.save();
  ink.translate(left, topOffset);
  ink.scale(scale, scale);
  ink.lineJoin = "round";
  const pens = viewMode === "result" ? [["white", 3.5], ["#a01968", 1.7]] : [["#272338", Math.min(0.8, scale * 0.5)]];
  for (const [color, width] of pens) {
    ink.strokeStyle = color;
    ink.lineWidth = width / scale;
    ink.stroke(paths.solid);
    ink.setLineDash([5 / scale, 4 / scale]);
    ink.stroke(paths.dashed);
    ink.setLineDash([]);
  }
  for (const part of result.parts) {
    if (viewMode !== "result" || (scale < 4 && part.length !== 1)) continue;
    ink.beginPath();
    const radius = 2.2 / scale;
    for (const [x,y] of part) {
      ink.moveTo(x + radius, y);
      ink.arc(x, y, radius, 0, Math.PI * 2);
    }
    ink.fillStyle = "#a01968"; ink.fill();
    ink.strokeStyle = "white"; ink.lineWidth = 0.8 / scale; ink.stroke();
  }
  ink.restore();
}

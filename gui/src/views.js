"use strict";

let viewMode = window.preferences.view;
const evidence = new Map();
const viewButtons = document.querySelectorAll("[data-view]");

function clearEvidence() { evidence.clear(); }

function selectView(mode) {
  viewMode = mode;
  remember("view", mode);
  for (const b of viewButtons) b.setAttribute("aria-pressed", String(b.dataset.view === mode));
  requestEvidence();
  requestOverlay();
}
selectView(viewMode);
for (const button of viewButtons) button.onclick = () => {
  selectView(button.dataset.view);
  canvas.focus({preventScroll:true});
};

function requestEvidence() {
  if (!result || viewMode === "result" || evidence.has(viewMode)) return;
  evidence.set(viewMode, null);
  send({cmd:"mask", revision:traceRevision, missed:viewMode === "missed"});
}

function receiveEvidence({maskRevision, missed, basis, runs}) {
  if (maskRevision !== traceRevision) return;
  const [o, x, y] = basis;
  const path = new Path2D();
  for (const [column, low, high] of runs) path.rect(column - 0.5, low - 0.5, 1, high - low + 1);
  evidence.set(missed ? "missed" : "mask", {path, matrix:[x[0]-o[0], x[1]-o[1], y[0]-o[0], y[1]-o[1], ...o]});
  requestOverlay();
}

function drawEvidence() {
  if (viewMode === "result") return;
  ink.save();
  ink.translate(left, topOffset);
  ink.scale(scale, scale);
  ink.fillStyle = "rgba(245,246,247,.75)";
  ink.fillRect(0, 0, picture.naturalWidth, picture.naturalHeight);
  const mask = evidence.get(viewMode);
  if (mask) {
    ink.transform(...mask.matrix);
    ink.fillStyle = viewMode === "mask" ? "#007a86" : "#d31a30";
    ink.fill(mask.path);
  }
  ink.restore();
}

let erasing = false, brushStroke = null;
let brushSize = window.preferences.brushSize;
byId("brush-size").value = brushSize;
const strokes = new WeakMap();
const tile = document.createElement("canvas");
tile.width = tile.height = 8;
const hatch = tile.getContext("2d");
hatch.fillStyle = "rgba(244,193,88,.24)";
hatch.fillRect(0, 0, 8, 8);
hatch.strokeStyle = "rgba(99,57,10,.65)";
hatch.beginPath();
hatch.moveTo(-1, 1); hatch.lineTo(1, -1);
hatch.moveTo(-1, 9); hatch.lineTo(9, -1);
hatch.moveTo(7, 9); hatch.lineTo(9, 7);
hatch.stroke();
const stripe = ink.createPattern(tile, "repeat");

function brushPanel() {
  byId("eraser").disabled = !picture;
  byId("eraser").setAttribute("aria-pressed", String(erasing));
  byId("brush-controls").hidden = !erasing;
  byId("clear-erase").hidden = !model.erase.length;
  byId("clear-erase").textContent = "Очистить ластик (" + model.erase.length + ")";
}

function setErasing(on) {
  erasing = on;
  if (on) picking = false;
  brushStroke = null;
  canvas.classList.toggle("brush", on);
  tracePanel();
  requestOverlay();
}
byId("eraser").onclick = () => { setErasing(!erasing); canvas.focus({preventScroll:true}); };
byId("clear-erase").onclick = () => changeLine("erase", []);

function resizeBrush(delta) {
  brushSize = Math.max(1, Math.min(512, brushSize + delta * (brushSize < 16 ? 1 : 4)));
  byId("brush-size").value = brushSize;
  remember("brushSize", brushSize);
  requestOverlay();
}
byId("brush-size").oninput = e => {
  if (e.target.validity.valid && e.target.valueAsNumber > 0) {
    brushSize = e.target.valueAsNumber;
    remember("brushSize", brushSize);
    requestOverlay();
  }
};
byId("brush-size").onblur = e => { e.target.value = brushSize; };

function startBrush(event) {
  const p = imagePoint();
  if (!p) return;
  event.preventDefault();
  canvas.focus({preventScroll:true});
  canvas.setPointerCapture(event.pointerId);
  brushStroke = {radius:brushSize / (2 * scale), points:[p]};
  requestOverlay();
}

function extendBrush(event) {
  if (activePointer !== event.pointerId) return;
  const p = rawPoint(), last = brushStroke.points.at(-1);
  if (p[0] !== last[0] || p[1] !== last[1]) brushStroke.points.push(p);
  requestOverlay();
}

function finishBrush(event) {
  if (activePointer !== event.pointerId) return;
  cursor = position(event);
  extendBrush(event);
  const stroke = brushStroke;
  brushStroke = null;
  changeLine("erase", [...model.erase, stroke]);
}

function brushPath(stroke) {
  const path = new Path2D();
  path.moveTo(...stroke.points[0]);
  for (let i = 1; i < stroke.points.length; i++) path.lineTo(...stroke.points[i]);
  return path;
}

function drawErasure() {
  if (!erasing && !model.erase.length) return;
  ink.save();
  ink.translate(left, topOffset);
  ink.scale(scale, scale);
  ink.beginPath();
  ink.rect(0, 0, picture.naturalWidth, picture.naturalHeight); ink.clip();
  stripe.setTransform(new DOMMatrix().scale(1 / scale));
  ink.lineCap = ink.lineJoin = "round";
  ink.strokeStyle = ink.fillStyle = stripe;
  for (const stroke of brushStroke ? [...model.erase, brushStroke] : model.erase) {
    if (stroke.points.length === 1) {
      ink.beginPath(); ink.arc(...stroke.points[0], stroke.radius, 0, 2 * Math.PI); ink.fill();
    } else {
      let path = strokes.get(stroke);
      if (!path) {
        path = brushPath(stroke);
        if (stroke !== brushStroke) strokes.set(stroke, path);
      }
      ink.lineWidth = 2 * stroke.radius;
      ink.stroke(path);
    }
  }
  ink.restore();
  if (erasing && cursor && !drag && !spaceDown) {
    ink.save(); ink.beginPath(); ink.arc(cursor.x, cursor.y, brushSize / 2, 0, 2 * Math.PI);
    ink.lineWidth = 3; ink.strokeStyle = "white"; ink.stroke();
    ink.lineWidth = 1; ink.strokeStyle = "#4a371a"; ink.stroke(); ink.restore();
  }
}

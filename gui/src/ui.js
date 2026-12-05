"use strict";

const byId = id => document.getElementById(id);
const canvas = document.querySelector("canvas");
const ctx = canvas.getContext("2d");
const decimal = new Intl.NumberFormat("ru", { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const percent = new Intl.NumberFormat("ru", { maximumFractionDigits: 1 });
let picture = null;
let latest = 0;
let scale = 1, left = 0, topOffset = 0;
let cursor = null, drag = null, gestureScale = null;
let activePointer = -1;
let spaceDown = false, fitted = false;

function send(command) {
  window.ipc.postMessage(JSON.stringify(typeof command === "string" ? {cmd: command} : command));
}

function remember(key, value) {
  if (window.preferences[key] === value) return;
  window.preferences[key] = value;
  send({cmd: "preferences", settings: window.preferences});
}

for (const [id, key] of [["comma", "comma"], ["levels", "levels"], ["show-trace", "showTrace"]]) {
  const box = byId(id);
  box.checked = key === "comma" ? window.decimalComma : window.preferences[key];
  box.addEventListener("change", () => remember(key, box.checked));
}

byId("paste-key").textContent = window.isMac ? "⌘V" : "Ctrl+V";
byId("wheel-key").textContent = window.isMac ? "⌘" : "Ctrl";
for (const button of document.querySelectorAll("[data-command]")) {
  button.onclick = () => send(button.dataset.command);
}
byId("dismiss").onclick = () => { byId("error").hidden = true; };
byId("fit").onclick = fit;
byId("actual").onclick = () => zoom(1, center());

function receive(message) {
  if (traceReply(message) || projectReply(message)) return;
  if ("checked" in message || "cursor" in message) {
    axesReply(message);
  } else if ("hover" in message) {
    byId("stage").classList.toggle("hover", message.hover);
  } else if ("loading" in message) {
    setBusy(true);
    latest = message.loading;
    byId("loading").hidden = false;
    byId("error").hidden = true;
  } else if (message.error) {
    stopOperation();
    byId("message").textContent = message.error;
    byId("loading").hidden = true;
    byId("error").hidden = false;
  } else if (message.id === latest) {
    const next = new Image();
    next.onload = () => {
      if (message.id !== latest) return;
      picture = next;
      documentName = message.title;
      resetAxes(message.state);
      send({cmd: "displayed", ok: true});
      setBusy(false);
      byId("filename").textContent = documentName;
      byId("name").textContent = message.name;
      byId("size").textContent = next.naturalWidth + " × " + next.naturalHeight + " пкс";
      byId("loading").hidden = byId("empty").hidden = true;
      byId("fit").disabled = byId("actual").disabled = false;
      fit();
      canvas.focus({ preventScroll: true });
    };
    next.onerror = () => {
      if (message.id === latest) {
        send({cmd: "displayed", ok: false});
        receive({ error: "Не удалось показать изображение" });
      }
    };
    next.src = message.path;
  }
}

function position(event) {
  const rect = canvas.getBoundingClientRect();
  return { x: event.clientX - rect.left, y: event.clientY - rect.top };
}

function center() {
  return { x: canvas.clientWidth / 2, y: canvas.clientHeight / 2 };
}

function coordinates() {
  if (scheduleAxes()) return;
  let label = "X –　 Y –";
  if (picture && cursor) {
    const x = (cursor.x - left) / scale, y = (cursor.y - topOffset) / scale;
    if (x >= 0 && x < picture.naturalWidth && y >= 0 && y < picture.naturalHeight) {
      label = "X " + decimal.format(x) + "　 Y " + decimal.format(y) + " пкс";
    }
  }
  byId("position").textContent = label;
}

function draw() {
  const { width, height } = canvas.getBoundingClientRect();
  if (!width || !height) return;
  const w = Math.round(width * devicePixelRatio), h = Math.round(height * devicePixelRatio);
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
  }
  ctx.setTransform(w / width, 0, 0, h / height, 0, 0);
  ctx.clearRect(0, 0, width, height);
  if (!picture) return;
  ctx.imageSmoothingEnabled = scale < 2;
  ctx.drawImage(picture, left, topOffset, picture.naturalWidth * scale, picture.naturalHeight * scale);
  byId("scale").textContent = byId("status-scale").textContent = percent.format(scale * 100) + " %";
  coordinates();
}

function bounded(value) { return Math.min(64, Math.max(0.1, value)); }

function fit() {
  if (!picture) return;
  fitted = true;
  scale = bounded(Math.min(canvas.clientWidth / picture.naturalWidth, canvas.clientHeight / picture.naturalHeight));
  left = (canvas.clientWidth - picture.naturalWidth * scale) / 2;
  topOffset = (canvas.clientHeight - picture.naturalHeight * scale) / 2;
  draw();
}

function zoom(value, anchor = cursor || center()) {
  if (!picture) return;
  fitted = false;
  const next = bounded(value);
  left = anchor.x - (anchor.x - left) * (next / scale);
  topOffset = anchor.y - (anchor.y - topOffset) * (next / scale);
  scale = next;
  draw();
}

function pan(dx, dy) {
  fitted = false;
  left += dx;
  topOffset += dy;
  draw();
}

new ResizeObserver(() => fitted ? fit() : draw()).observe(canvas);
function watchDensity() {
  matchMedia("(resolution: " + devicePixelRatio + "dppx)").addEventListener("change", () => {
    draw();
    watchDensity();
  }, { once: true });
}
watchDensity();

canvas.addEventListener("wheel", event => {
  event.preventDefault();
  if (!picture || gestureScale !== null) return;
  cursor = position(event);
  const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? canvas.clientHeight : 1;
  if (event.ctrlKey || (window.isMac && event.metaKey)) {
    zoom(scale * Math.exp(-event.deltaY * unit * 0.01));
  } else {
    pan(-event.deltaX * unit, -event.deltaY * unit);
  }
}, { passive: false });

// WebKit reports trackpad pinches as cumulative gesture scales.
canvas.addEventListener("gesturestart", event => {
  event.preventDefault();
  gestureScale = scale;
});
canvas.addEventListener("gesturechange", event => {
  event.preventDefault();
  if (gestureScale !== null) zoom(gestureScale * event.scale, position(event));
});
canvas.addEventListener("gestureend", event => {
  event.preventDefault();
  gestureScale = null;
});

canvas.onpointerdown = event => {
  if (!event.isPrimary) return;
  activePointer = event.pointerId;
  cursor = position(event);
  coordinates();
  if (!picture) return;
  if (!(event.button === 1 || (event.button === 0 && spaceDown))) {
    if (event.button === 0) {
      if (erasing) startBrush(event);
      else if (picking) pickAtCursor();
      else markDown(event);
    }
    return;
  }
  event.preventDefault();
  drag = cursor;
  canvas.setPointerCapture(event.pointerId);
  canvas.classList.add("dragging");
};
canvas.onpointermove = event => {
  cursor = position(event);
  if (drag) {
    pan(cursor.x - drag.x, cursor.y - drag.y);
    drag = cursor;
  } else {
    if (brushStroke) extendBrush(event);
    else markMove();
    coordinates();
  }
};
canvas.onpointerup = event => { if (brushStroke) finishBrush(event); else markUp(event); };
canvas.onlostpointercapture = () => {
  brushStroke = null;
  drag = null;
  cancelMarkDrag();
  requestOverlay();
  canvas.classList.remove("dragging");
};
canvas.onpointerleave = () => { if (!canvas.hasPointerCapture(activePointer)) { cursor = null; coordinates(); } };
canvas.onauxclick = event => { if (event.button === 1) event.preventDefault(); };

function setSpace(down) {
  spaceDown = down;
  canvas.classList.toggle("pan", down);
  requestOverlay();
}
window.addEventListener("blur", () => {
  brushStroke = null;
  setSpace(false);
  cancelMarkDrag();
  gestureScale = null;
});
window.addEventListener("keyup", event => { if (event.code === "Space") setSpace(false); });
window.addEventListener("keydown", event => {
  if (event.isComposing || busy || byId("unsaved").open) return;
  const modifier = window.isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  const plain = !event.ctrlKey && !event.metaKey && !event.altKey;
  if (helpKey(event, modifier, plain)) return;
  if (event.target.matches("select") && event.key === "Escape") return;
  if (event.key === "Escape" && plain && picture && !event.target.matches('input[type="number"],input[type="range"]')) { event.preventDefault(); if (erasing) setErasing(false); else if (picking) setPicking(false); else escapeAxes(); return; }
  if (modifier && !event.altKey && event.code === "KeyS") {
    event.preventDefault();
    if (!event.repeat) startSave(event.shiftKey);
    return;
  }
  if (event.target.matches('input[type="text"],input[type="number"]') && !(modifier && event.code === "KeyO")) {
    // Text edits have their own undo manager.
    if (window.isMac && modifier && !event.altKey && event.code === "KeyZ") {
      event.preventDefault();
      document.execCommand(event.shiftKey ? "redo" : "undo");
    }
    return;
  }
  if (picture && modifier && !event.altKey && !event.shiftKey && event.code === "Digit1") {
    event.preventDefault(); zoom(1); return;
  }
  if (modifier && !event.altKey && !event.shiftKey && event.code === "KeyC") {
    event.preventDefault();
    if (!event.repeat) requestTable(true);
    return;
  }
  if (modifier && !event.altKey && (event.code === "KeyZ" || (!window.isMac && !event.shiftKey && event.code === "KeyY"))) {
    event.preventDefault();
    changeHistory(event.shiftKey || event.code === "KeyY" ? 1 : -1);
    return;
  }
  if (modifier && !event.altKey && !event.shiftKey && ["KeyO", "KeyV"].includes(event.code)) {
    event.preventDefault();
    if (!event.repeat) send(event.code === "KeyO" ? "open" : "paste");
    return;
  }
  if (!picture || event.altKey || event.metaKey || event.ctrlKey) return;
  if (event.target.matches("select")) return;
  if (!event.shiftKey && ["Digit1", "Digit2", "Digit3"].includes(event.code)) {
    event.preventDefault(); selectView(["result","mask","missed"][Number(event.code.slice(-1))-1]); return;
  }
  if (erasing && !event.shiftKey && ["BracketLeft", "BracketRight"].includes(event.code)) {
    event.preventDefault(); resizeBrush(event.code === "BracketRight" ? 1 : -1); return;
  }
  if (!event.shiftKey && ["KeyI", "KeyR", "KeyE"].includes(event.code)) {
    event.preventDefault();
    if (!event.repeat) byId({KeyI:"pick", KeyR:"show-trace", KeyE:"eraser"}[event.code]).click();
    return;
  }
  switch (event.key) {
    case "+": case "=": zoom(scale * Math.SQRT2); break;
    case "-": case "−": zoom(scale / Math.SQRT2); break;
    case "0": fit(); break;
    case " ":
      if (event.target.closest("button, input, summary")) return;
      setSpace(true); break;
    default: return;
  }
  event.preventDefault();
});

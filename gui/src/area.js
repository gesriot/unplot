"use strict";

// Bounds are distances from O along the two unit axes, in image pixels.
function areaFrame() {
  const [o, , y] = model.points;
  const n = normal();
  if (!n || !y) return null;
  const u = [n[1], -n[0]], side = Math.sign((y[0] - o[0]) * n[0] + (y[1] - o[1]) * n[1]);
  if (!side) return null;
  const v = [side * n[0], side * n[1]];
  return {
    axes: ([px, py]) => [u, v].map(a => (px - o[0]) * a[0] + (py - o[1]) * a[1]),
    pixel: ([s, t]) => o.map((q, i) => q + s * u[i] + t * v[i])
  };
}

function boundsOf(quad, frame) {
  const points = quad.map(frame.axes), x = points.map(p => p[0]), y = points.map(p => p[1]);
  return [Math.min(...x), Math.max(...x), Math.min(...y), Math.max(...y)];
}

function corners(bounds, frame) {
  const [xmin, xmax, ymin, ymax] = bounds;
  return [[xmin, ymin], [xmax, ymin], [xmax, ymax], [xmin, ymax]].map(frame.pixel);
}

function restoreArea(quad) {
  const frame = areaFrame();
  model.area = boundsOf(quad, frame);
  const rectangle = corners(model.area, frame);
  return !rectangle.every(p => quad.some(q => Math.hypot(p[0] - q[0], p[1] - q[1]) < 1e-6));
}

function currentQuad() {
  if (model.step !== 3 || !(checked?.ready || (!checked && moving?.preview))) return null;
  const frame = areaFrame();
  if (!frame) return null;
  if (model.area) return corners(model.area, frame);
  if (checked) return checked.defaultArea;
  return corners(moving.preview, frame);
}

function drawArea(accent) {
  const quad = currentQuad();
  if (!quad) return;
  const points = quad.map(screenPoint), outline = new Path2D();
  outline.moveTo(...points[0]);
  points.slice(1).forEach(p => outline.lineTo(...p));
  outline.closePath();
  ink.save();
  ink.beginPath();
  ink.rect(left, topOffset, picture.naturalWidth * scale, picture.naturalHeight * scale);
  ink.clip();
  const shade = new Path2D(outline);
  shade.rect(left, topOffset, picture.naturalWidth * scale, picture.naturalHeight * scale);
  ink.fillStyle = "rgba(18,27,38,.32)";
  ink.fill(shade, "evenodd");
  ink.restore();
  ink.strokeStyle = "white"; ink.lineWidth = 3; ink.stroke(outline);
  ink.strokeStyle = accent; ink.lineWidth = 1.5; ink.stroke(outline);
  points.forEach(([x, y], i) => {
    const next = points[(i + 1) % 4];
    if (result?.clipped[i]) {
      ink.save();
      ink.strokeStyle = getComputedStyle(canvas).getPropertyValue("--warn").trim();
      ink.lineWidth = 3;
      ink.beginPath(); ink.moveTo(x, y); ink.lineTo(...next); ink.stroke();
      ink.restore();
    }
    const cx = (x + next[0]) / 2, cy = (y + next[1]) / 2;
    ink.fillStyle = "white"; ink.fillRect(cx - 4, cy - 4, 8, 8);
    ink.strokeRect(cx - 4, cy - 4, 8, 8);
  });
}

function sideAt(point) {
  const quad = currentQuad();
  if (!quad) return null;
  const frame = areaFrame(), [x, y] = frame.axes(point);
  const bounds = model.area || boundsOf(quad, frame);
  const [xmin, xmax, ymin, ymax] = bounds;
  const dx = Math.max(0, xmin - x, x - xmax), dy = Math.max(0, ymin - y, y - ymax);
  const distances = [
    Math.hypot(x - xmin, dy), Math.hypot(x - xmax, dy),
    Math.hypot(y - ymin, dx), Math.hypot(y - ymax, dx)
  ];
  const nearest = Math.min(...distances);
  if (nearest * scale > 7) return null;
  const side = distances.indexOf(nearest);
  const axis = side < 2 ? 0 : 1;
  return {side, axis, frame, bounds, start: axis === 0 ? x : y, before: model.area};
}

function moveSide(p) {
  const {side, axis, frame, bounds, start} = moving;
  const delta = frame.axes(p)[axis] - start;
  if (!moving.moved && Math.abs(delta) * scale < 1) return;
  moving.moved = true;
  const q = bounds.slice();
  const minSpan = Math.min(4, bounds[2 * axis + 1] - bounds[2 * axis]);
  q[side] = side % 2 ? Math.max(q[side] + delta, q[side - 1] + minSpan)
                     : Math.min(q[side] + delta, q[side + 1] - minSpan);
  if (model.area?.every((v, i) => v === q[i])) return;
  model.area = q;
  traceChanged();
  panel();
  requestOverlay();
}

byId("reset-area").onclick = () => {
  model.area = null;
  record("area");
  traceChanged();
  panel();
  requestOverlay();
};

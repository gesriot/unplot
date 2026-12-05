"use strict";

const controls = new Map();
const baseSettings = () => window.presets[model.preset];

function effective(key) {
  return Object.hasOwn(model.settings, key) ? model.settings[key] : baseSettings()[key];
}

function sameSetting(key, a, b) {
  if (["strong_threshold","weak_threshold","color_tolerance"].includes(key)
      && typeof a === "number" && typeof b === "number") return Math.fround(a) === Math.fround(b);
  return JSON.stringify(a) === JSON.stringify(b);
}

function override(key, value) {
  if (sameSetting(key, value, baseSettings()[key])) delete model.settings[key];
  else model.settings[key] = value;
}

function tune(key, value) {
  if (key === "tolerance") { key = "output"; value = {simplified:value}; }
  if (key === "strong_threshold") {
    const base = baseSettings();
    override("weak_threshold", typeof value === "number"
      ? value * base.weak_threshold / base.strong_threshold : value);
  }
  override(key, value);
  traceChanged();
  updateTitle();
}

function commitTune() { record("tuning"); }

function resetSetting(key) {
  if (key === "tolerance") {
    tune(key, baseSettings().output?.simplified ?? window.defaultTolerance);
    commitTune(); return;
  }
  delete model.settings[key];
  if (key === "strong_threshold") delete model.settings.weak_threshold;
  commitTune(); traceChanged(); updateTitle();
}

function row(key, title) {
  const box = document.createElement("div");
  box.className = "tune-row";
  box.innerHTML = '<div class="tune-heading"><label></label><button type="button">Сбросить</button></div><div class="tune-inputs"></div>';
  const label = box.querySelector("label"), reset = box.querySelector("button");
  label.textContent = title;
  label.htmlFor = "tune-" + key;
  reset.setAttribute("aria-label", "Вернуть настройку «" + title + "» к пресету");
  reset.onclick = () => resetSetting(key);
  byId("tuning-fields").append(box);
  return {box, reset, inputs:box.lastElementChild};
}

function addNumber(key, title, min, max, step) {
  const field = row(key, title);
  const slider = document.createElement("input"), number = document.createElement("input");
  slider.type = "range"; slider.min = min; slider.max = max; slider.step = step;
  slider.setAttribute("aria-label", title);
  number.type = "number"; number.step = key === "smooth_window" ? 1 : "any";
  number.id = "tune-" + key;
  field.inputs.append(slider, number);
  if (key === "line_width") {
    const label = document.createElement("label");
    const auto = document.createElement("input"); auto.type = "checkbox";
    label.append(auto, " Авто"); field.box.append(label);
    field.auto = auto;
    auto.onchange = () => {
      tune(key, auto.checked ? null : Number((result?.width || 1).toFixed(2)));
      commitTune();
    };
  }
  number.oninput = () => tune(key, Number.isFinite(number.valueAsNumber) ? number.valueAsNumber : "");
  number.onchange = commitTune;
  let dragging = false;
  slider.onpointerdown = () => { dragging = true; };
  slider.oninput = () => {
    const n = slider.valueAsNumber;
    tune(key, key === "smooth_window" && n > 0 ? 2 * n + 1 : n);
  };
  slider.onchange = () => { if (!dragging) commitTune(); };
  const finish = () => { if (dragging) { dragging = false; commitTune(); } };
  slider.onpointerup = slider.onpointercancel = slider.onlostpointercapture = finish;
  controls.set(key, {...field, number, slider});
}

addNumber("color_tolerance", "Допуск цвета", 36, 128, 1);
addNumber("strong_threshold", "Порог линии", 0.30, 0.65, 0.01);
const weakLabel = document.createElement("small");
controls.get("strong_threshold").box.append(weakLabel);
addNumber("line_width", "Толщина линии, пкс", 0.5, 8, 0.25);
addNumber("speck_radius", "Наименьшее пятно, пкс", 0, 8, 0.5);
addNumber("max_gap_px", "Наибольший разрыв, пкс", 0, 24, 1);

const outputField = row("output", "Вид результата");
const outputSelect = document.createElement("select");
outputSelect.id = "tune-output";
for (const [key, label] of Object.entries({auto:"Авто", columns:"Столбцы", simplified:"Упрощение", steps:"Ступени", envelope:"Огибающая"})) {
  outputSelect.add(new Option(label, key));
}
outputSelect.onchange = () => {
  tune("output", outputSelect.value === "simplified" ? {simplified:window.defaultTolerance} : outputSelect.value);
  commitTune();
};
outputField.inputs.append(outputSelect);
controls.set("output", outputField);
addNumber("tolerance", "Допуск упрощения, пкс", 0.08, 0.64, 0.01);
addNumber("smooth_window", "Сглаживание (0 – выкл.)", 0, 8, 1);

byId("reset-tuning").onclick = () => { model.settings = {}; commitTune(); traceChanged(); updateTitle(); };

function tunePanel() {
  const weak = effective("weak_threshold");
  weakLabel.textContent = "Слабый порог " + (typeof weak === "number" ? metric.format(weak) : "–");
  const output = effective("output");
  const simplified = typeof output === "object" && output !== null;
  let any = false;
  for (const [key, field] of controls) {
    const value = key === "tolerance" ? output?.simplified : effective(key);
    let modified = !sameSetting(key, value, baseSettings()[key]);
    if (key === "strong_threshold") modified ||= !sameSetting("weak_threshold", effective("weak_threshold"), baseSettings().weak_threshold);
    if (key === "tolerance") {
      field.box.hidden = !simplified;
      modified = simplified && value !== (baseSettings().output?.simplified ?? window.defaultTolerance);
    }
    any ||= modified;
    field.box.classList.toggle("modified", modified);
    field.reset.disabled = !picture || !modified;
    if (key === "output") {
      outputSelect.value = simplified ? "simplified" : output;
      outputSelect.disabled = !picture;
      continue;
    }
    if (field.auto) {
      field.auto.checked = value === null;
      field.auto.disabled = !picture;
    }
    const disabled = !picture || (field.auto && value === null);
    field.slider.disabled = field.number.disabled = Boolean(disabled);
    const number = value == null ? "" : String(value);
    if (field.number.value !== number && field.number.valueAsNumber !== value) field.number.value = number;
    field.slider.value = key === "smooth_window" && value > 0 ? (value - 1) / 2 : value ?? 1;
  }
  byId("reset-tuning").disabled = !picture || !any;
}
tunePanel();

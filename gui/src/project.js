"use strict";

let documentName = "", checkpoint = null, adjustedArea = false;
let busy = false, guarded = false, savingSnapshot = null;

function dirty() {
  return Boolean(picture) && JSON.stringify(model) !== checkpoint;
}

function updateTitle() {
  const title = documentName ? "Unplot – " + documentName + (dirty() ? " *" : "") : "Unplot";
  if (document.title !== title) document.title = title;
}

function setBusy(on) {
  busy = on;
  for (const el of document.querySelectorAll("header, main, aside")) el.inert = on;
}

function stopOperation() {
  savingSnapshot = null;
  if (guarded) send("cancel");
  guarded = false;
  setBusy(false);
}

function proceed() {
  guarded = false;
  setBusy(true);
  send("proceed");
}

function guard() {
  cancelMarkDrag();
  if (!dirty()) { proceed(); return; }
  const dialog = byId("unsaved");
  dialog.returnValue = "cancel";
  dialog.showModal();
}

byId("unsaved").onclose = () => {
  switch (byId("unsaved").returnValue) {
    case "save": startSave(false); break;
    case "discard": proceed(); break;
    default: stopOperation();
  }
};

async function startSave(saveAs) {
  if (busy) return;
  setBusy(true);
  // A shortcut can arrive between the last input event and its validation reply.
  while (model.step === 3 && !checked) {
    await new Promise(resolve => requestAnimationFrame(resolve));
  }
  if (model.step !== 3 || !checked.ready || !currentQuad()) {
    receive({error: checked?.areaError || "Для сохранения установите три метки и проверьте значения осей."});
    return;
  }
  savingSnapshot = JSON.stringify(model);
  send({cmd: "save", save_as: saveAs, draft: model, area: model.area && currentQuad()});
}

byId("save").onclick = () => startSave(false);
byId("save-as").onclick = () => startSave(true);
byId("save").title = window.isMac ? "⌘S" : "Ctrl+S";
byId("save-as").title = window.isMac ? "⇧⌘S" : "Ctrl+Shift+S";

function projectReply(message) {
  if (message.guard) {
    guarded = true;
    if (!busy) guard();
  } else if (message.saved) {
    documentName = message.saved;
    byId("filename").textContent = documentName;
    byId("name").textContent = message.name;
    checkpoint = savingSnapshot;
    savingSnapshot = null;
    adjustedArea = false;
    byId("error").hidden = true;
    setBusy(false);
    panel();
    if (guarded) guard();
  } else if (message.saveCancelled) {
    stopOperation();
  } else return false;
  return true;
}

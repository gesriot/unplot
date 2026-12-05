const byId = id => document.getElementById(id);
const send = command => window.ipc.postMessage(command);
for (const [id, key] of [["open", "O"], ["paste", "V"]]) {
  const button = byId(id);
  button.title = button.textContent + " (" + (window.isMac ? "⌘" : "Ctrl+") + key + ")";
  button.onclick = () => send(id);
}

window.addEventListener("keydown", event => {
  const modifier = window.isMac ? event.metaKey : event.ctrlKey;
  if (!modifier || event.altKey || event.shiftKey || event.isComposing) return;
  if (event.code !== "KeyO" && event.code !== "KeyV") return;
  if (event.code === "KeyV" && event.target.closest("input, textarea, [contenteditable=true]")) return;
  event.preventDefault();
  if (!event.repeat) send(event.code === "KeyO" ? "open" : "paste");
});

function receive(message) {
  if ("hover" in message) {
    byId("stage").classList.toggle("hover", message.hover);
    return;
  }
  const error = byId("error");
  error.textContent = message.error || "";
  error.hidden = !message.error;
  if (message.error) return;
  byId("source").textContent = message.name;
  byId("prompt").hidden = true;
  const summary = byId("summary");
  summary.replaceChildren();
  for (const [label, value] of message.rows) {
    const dt = document.createElement("dt");
    const dd = document.createElement("dd");
    dt.textContent = label;
    dd.textContent = value;
    summary.append(dt, dd);
  }
}

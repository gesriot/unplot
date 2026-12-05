const help = byId("help");
const modKey = window.isMac ? "Cmd" : "Ctrl";
const bindings = new Map();
function addRow(keys, action) {
  const row = byId("help-keys").insertRow();
  row.insertCell().textContent = keys;
  row.insertCell().textContent = action;
}

for (const [id, key, label] of [
  ["open", "O", "Открыть таблицу или график"],
  ["paste", "V", "Вставить таблицу, в поле – текст"],
  ["graph", "S", "Сохранить график"],
  ["saveas", "Shift+S", "Сохранить график как…"],
  ["save", "E", "Сохранить PNG"],
  ["copy", "C", "Копировать картинку, в поле – текст"],
  ["undo", "Z", "Отменить правку графика или текста"],
  ["redo", window.isMac ? "Shift+Z" : "Y", "Повторить правку графика или текста"],
]) {
  const shortcut = modKey + "+" + key;
  addRow(shortcut, label);
  bindings.set(key, id);
  const button = byId(id);
  button.title = label + " (" + shortcut + ")";
  button.onclick = () => command(id);
}
addRow(modKey + "+X / " + modKey + "+A", "В поле – вырезать / выбрать всё");
const helpKeys = window.isMac ? "F1 / Cmd+?" : "F1";
addRow(helpKeys, "Открыть справку");
addRow("Esc", "Закрыть справку или отменить диалог");
if (window.isMac) addRow("Cmd+H / Cmd+Alt+H", "Скрыть Replot / остальные приложения");
addRow(window.isMac ? "Cmd+Q" : "Alt+F4", "Завершить работу");
byId("help-button").title = "Справка (" + helpKeys + ")";
byId("help-button").onclick = () => help.showModal();
byId("close-help").onclick = () => help.close();

const inText = target => target.closest('input[type="text"], textarea, [contenteditable=true]');
window.addEventListener("keydown", event => {
  if (event.isComposing || event.altKey || unsaved.open) return;
  const modifier = window.isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  const plain = !event.ctrlKey && !event.metaKey && !event.shiftKey;
  if ((plain && event.key === "F1") || (window.isMac && modifier &&
      (event.key === "?" || (event.shiftKey && event.code === "Slash")))) {
    event.preventDefault();
    if (!event.repeat && !help.open) help.showModal();
    return;
  }
  if (help.open || !modifier || !event.code.startsWith("Key")) return;
  const key = (event.shiftKey ? "Shift+" : "") + event.code.slice(3);
  const id = bindings.get(key);
  if (!id) return;
  if (inText(event.target) && !["open", "graph", "saveas", "save"].includes(id)) {
    if (window.isMac && (id === "undo" || id === "redo")) {
      event.preventDefault();
      document.execCommand(id);
    }
    return;
  }
  event.preventDefault();
  if (!event.repeat) command(id);
});

document.addEventListener("paste", event => {
  if (help.open || unsaved.open || inText(event.target)) return;
  event.preventDefault();
  send("paste", {text: event.clipboardData?.getData("text/plain") || null});
});
document.addEventListener("copy", event => {
  if (!help.open && !unsaved.open && !inText(event.target) && url) {
    event.preventDefault();
    command("copy");
  }
});

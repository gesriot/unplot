"use strict";

const help = document.getElementById("help");
const command = window.isMac ? "Cmd" : "Ctrl";
document.getElementById("help-button").onclick = () => help.showModal();
document.getElementById("close-help").onclick = () => help.close();
document.getElementById("help-version").textContent = "Unplot · Версия " + window.appVersion;

function keyRows(id, rows) {
  const body = document.getElementById(id).tBodies[0];
  for (const [key, action] of rows) {
    const row = body.insertRow();
    row.insertCell().textContent = key;
    row.insertCell().textContent = action;
  }
}

keyRows("file-keys", [
  [command + "+O", "Открыть картинку или проект"],
  [command + "+V", "Вставить картинку, в поле – текст"],
  [command + "+S", "Сохранить проект"],
  [command + "+Shift+S", "Сохранить проект как…"],
  [command + "+C", "Копировать таблицу, в поле – текст"],
  [command + "+X / " + command + "+A", "В поле – вырезать / выбрать всё"],
  [command + "+Z", "Отменить действие, в поле – правку"],
  [window.isMac ? "Cmd+Shift+Z" : "Ctrl+Y / Ctrl+Shift+Z", "Повторить действие"],
  [window.isMac ? "F1 / Cmd+?" : "F1", "Открыть справку"],
  ...(window.isMac ? [["Cmd+H / Cmd+Alt+H", "Скрыть окно / остальные приложения"]] : []),
  [window.isMac ? "Cmd+Q" : "Alt+F4", "Закрыть приложение"],
]);
keyRows("view-keys", [
  ["Enter", "Подтвердить значение метки"],
  ["1 / 2 / 3", "Результат / маска / пропуски"],
  ["R / I / E", "Наложение / пипетка / ластик"],
  ["[ / ]", "Уменьшить / увеличить кисть"],
  ["+ или = / −", "Увеличить / уменьшить масштаб"],
  ["0 / " + command + "+1", "Вписать / показать в 100 %"],
  [(window.isMac ? "Cmd или Ctrl" : "Ctrl") + " + колесо", "Масштаб под курсором"],
  ["Пробел + мышь", "Сдвинуть картинку"],
  ["Esc", "Закрыть справку, выйти из инструмента или отменить установку метки"],
]);

function helpKey(event, modifier, plain) {
  const shortcut = (plain && !event.shiftKey && event.key === "F1") ||
    (window.isMac && modifier && !event.altKey &&
      (event.key === "?" || (event.shiftKey && event.code === "Slash")));
  if (shortcut) {
    event.preventDefault();
    if (!event.repeat && !help.open) help.showModal();
    return true;
  }
  if (help.open && plain && event.key === "Escape") {
    event.preventDefault();
    help.close();
    return true;
  }
  return help.open;
}

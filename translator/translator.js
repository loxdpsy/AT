"use strict";
// The translator page: type text, see the translation (like Google Translate), keep a History and Saved items, and listen
// to the text at a reading speed. Text goes through the same "translateText" message as the rest of the extension, with the
// text service chosen in Settings. The PDF tab is in pdf-translate.mjs. Everything is kept on this computer.
(function () {
  const $ = id => document.getElementById(id);
  const LIMIT = 5000;
  const HISTORY_MAX = 100;
  const HISTORY_KEY = "translatorHistory";
  const LANG_KEY = "translatorLanguages";
  const SPEED_KEY = "translatorSpeed";
  const DEV_KEY = "translatorDev";
  const SPEEDS = { normal: 1, slow: 0.75, slowest: 0.5 };
  const SAMPLE = "This is how this reading speed sounds.";

  let history = [];
  let shown = null; // { text, translation, source, target } for the text on screen
  let latest = 0; // the id of the newest request. Older answers are ignored.
  let timer = null;
  let speed = "normal";

  function t(key, fallback) {
    return twpI18n.getMessage(key) || fallback;
  }

  function status(message, isError) {
    const el = $("status");
    el.textContent = message || "";
    el.classList.toggle("error", Boolean(isError));
  }

  function langName(code) {
    if (code === "auto") return t("lblDetectLanguage", "Detect language");
    return twpLang.codeToLanguage(code) || code;
  }

  function fillLanguages(select, withDetect) {
    select.replaceChildren();
    if (withDetect) select.append(new Option(t("lblDetectLanguage", "Detect language"), "auto"));
    for (const code of twpLang.TargetLanguages.slice().sort((a, b) => langName(a).localeCompare(langName(b)))) {
      select.append(new Option(langName(code), code));
    }
  }

  function hasOption(select, code) {
    return Array.from(select.options).some(o => o.value === code);
  }

  function setLanguages(source, target) {
    $("sourceLang").value = hasOption($("sourceLang"), source) ? source : "auto";
    $("targetLang").value = hasOption($("targetLang"), target) ? target : "en";
    TwpLangPicker.refresh();
  }

  function persist() {
    chrome.storage.local.set({ [HISTORY_KEY]: history });
  }

  function record(entry) {
    history = TwpHistory.add(history, entry, HISTORY_MAX);
    persist();
  }

  function currentEntry() {
    if (!shown) return null;
    return history.find(e => e.text === shown.text && e.source === shown.source && e.target === shown.target) || null;
  }

  function updateButtons() {
    const save = $("btnSave");
    const entry = currentEntry();
    save.disabled = !shown;
    $("btnCopy").disabled = !shown;
    $("btnListenOutput").disabled = !shown;
    save.setAttribute("aria-pressed", String(Boolean(entry && entry.saved)));
    save.textContent = entry && entry.saved ? t("btnSaved", "Saved") : t("btnSave", "Save");
  }

  // ---- Reading aloud. The Atlas Helper's installed voice is used when it speaks the language (helper.js). Otherwise the
  // voices of this computer are used (speechSynthesis). The speed is one of SPEEDS.
  function voicesReady() {
    return new Promise(resolve => {
      const voices = speechSynthesis.getVoices();
      if (voices.length) return resolve(voices);
      const timeout = setTimeout(() => resolve(speechSynthesis.getVoices()), 1500);
      speechSynthesis.addEventListener("voiceschanged", () => {
        clearTimeout(timeout);
        resolve(speechSynthesis.getVoices());
      }, { once: true });
    });
  }

  async function speak(text, code, rate) {
    if (!text || !text.trim()) return;
    if (await TwpHelper.speakWithHelper(text, code, rate)) return;
    if (!("speechSynthesis" in window)) {
      status(t("msgNoSpeech", "Reading aloud is not available in this browser."), true);
      return;
    }
    const voices = await voicesReady();
    const utterance = new SpeechSynthesisUtterance(text);
    utterance.rate = SPEEDS[rate] || 1;
    if (code && code !== "auto") {
      const base = code.split("-")[0].toLowerCase();
      const voice = voices.find(v => v.lang.toLowerCase() === code.toLowerCase())
        || voices.find(v => v.lang.toLowerCase().split("-")[0] === base);
      if (!voice) {
        status(t("msgNoVoice", "No speech voice for this language is installed on this computer."), true);
        return;
      }
      utterance.voice = voice;
      utterance.lang = voice.lang;
    }
    speechSynthesis.cancel();
    speechSynthesis.speak(utterance);
  }

  function setSpeed(value) {
    speed = SPEEDS[value] ? value : "normal";
    for (const row of document.querySelectorAll(".speedRow")) {
      const selected = row.dataset.speed === speed;
      row.setAttribute("aria-checked", String(selected));
    }
    chrome.storage.local.set({ [SPEED_KEY]: speed });
  }

  function toggleSpeedMenu(force) {
    const menu = $("speedMenu");
    const open = typeof force === "boolean" ? force : menu.hidden;
    menu.hidden = !open;
    $("btnSpeed").setAttribute("aria-expanded", String(open));
  }

  function renderList(list, items, emptyNote) {
    list.replaceChildren();
    emptyNote.hidden = items.length > 0;
    for (const entry of items) {
      const row = document.createElement("li");
      row.className = "item";

      const open = document.createElement("button");
      open.type = "button";
      open.className = "itemText";
      const source = document.createElement("span");
      source.className = "itemSource";
      source.textContent = entry.text;
      const translation = document.createElement("span");
      translation.className = "itemTranslation";
      translation.textContent = entry.translation;
      const meta = document.createElement("span");
      meta.className = "muted small";
      const arrow = document.createElement("span");
      arrow.className = "metaArrow";
      arrow.innerHTML = TwpIcons.svg("forward");
      meta.append(langName(entry.source), " ", arrow, " ", langName(entry.target));
      open.append(source, translation, meta);
      open.addEventListener("click", () => showEntry(entry));

      const star = document.createElement("button");
      star.type = "button";
      star.className = "iconButton";
      star.innerHTML = TwpIcons.svg(entry.saved ? "starFilled" : "star");
      star.title = entry.saved ? t("btnRemoveSaved", "Remove from saved") : t("btnSaveItem", "Save");
      star.setAttribute("aria-label", star.title);
      star.addEventListener("click", () => {
        history = TwpHistory.toggleSaved(history, entry.id);
        persist();
        renderHistory();
        updateButtons();
      });

      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "iconButton";
      remove.innerHTML = TwpIcons.svg("close");
      remove.title = t("btnDelete", "Delete");
      remove.setAttribute("aria-label", remove.title);
      remove.addEventListener("click", () => {
        history = TwpHistory.remove(history, entry.id);
        persist();
        renderHistory();
        updateButtons();
      });

      row.append(open, star, remove);
      list.append(row);
    }
  }

  function renderHistory() {
    renderList($("savedList"), history.filter(e => e.saved), $("savedEmpty"));
    const query = $("historySearch").value.trim().toLowerCase();
    const matches = query ? history.filter(e => `${e.text} ${e.translation}`.toLowerCase().includes(query)) : history;
    renderList($("historyList"), matches, $("historyEmpty"));
  }

  function showEntry(entry) {
    $("input").value = entry.text;
    setLanguages(entry.source, entry.target);
    shown = { text: entry.text, translation: entry.translation, source: entry.source, target: entry.target };
    $("output").textContent = entry.translation;
    updateCount(entry.text);
    status("");
    setTab("text");
    updateButtons();
  }

  // "36 / 5000 · 6 words" under the input.
  function updateCount(raw) {
    const words = raw.trim() ? raw.trim().split(/\s+/).length : 0;
    $("count").textContent = `${raw.length} / ${LIMIT} · ${words} ${words === 1 ? "word" : "words"}`;
  }

  // Saves a text file through a temporary link (the same way the PDF tab does).
  function downloadFile(name, mime, text) {
    const url = URL.createObjectURL(new Blob([text], { type: `${mime};charset=utf-8` }));
    const link = document.createElement("a");
    link.href = url;
    link.download = name;
    document.body.appendChild(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  // A CSV cell: quoted, with quotes doubled. A cell that starts with = + - @ is prefixed so a spreadsheet does not run it.
  function csvCell(value) {
    let text = String(value == null ? "" : value);
    if (/^[=+\-@\t\r]/.test(text)) text = "'" + text;
    return `"${text.replace(/"/g, '""')}"`;
  }

  function exportHistory(kind) {
    if (!history.length) {
      status(t("msgNothingToExport", "There is nothing in the history to export yet."), true);
      return;
    }
    if (kind === "json") {
      const rows = history.map(e => ({ time: new Date(e.time).toISOString(), saved: !!e.saved, source: e.source, target: e.target, text: e.text, translation: e.translation }));
      downloadFile("translator-history.json", "application/json", JSON.stringify(rows, null, 2));
      return;
    }
    const lines = ["time,saved,source,target,text,translation"];
    for (const e of history) {
      lines.push([new Date(e.time).toISOString(), e.saved ? "yes" : "no", e.source, e.target, e.text, e.translation].map(csvCell).join(","));
    }
    downloadFile("translator-history.csv", "text/csv", lines.join("\r\n") + "\r\n");
  }

  // The dark-mode button writes the same preference as the settings page (lib/theme.js).
  function syncTheme() {
    const dark = document.documentElement.classList.contains("dark");
    $("btnTheme").setAttribute("aria-pressed", String(dark));
  }

  // Developer options: keep placeholders, and translate line by line. They are kept on this computer.
  const dev = { keep: true, lines: false };

  function applyDev() {
    $("optKeep").checked = dev.keep;
    $("optLines").checked = dev.lines;
  }

  function translate() {
    const raw = $("input").value;
    const text = raw.trim();
    const source = $("sourceLang").value;
    const target = $("targetLang").value;
    updateCount(raw);
    chrome.storage.local.set({ [LANG_KEY]: { source, target } });
    // JSON is found by itself; otherwise the text goes as one item, or line by line when that option is on.
    const mode = !text ? null : (TwpDevText.detectMode(raw) || (dev.lines ? "lines" : "text"));
    const batch = mode ? TwpDevText.makeBatch(mode === "json" ? raw : text, mode, { keepPlaceholders: dev.keep }) : null;
    if (!batch || batch.items.length === 0) {
      shown = null;
      $("output").textContent = "";
      status(mode ? t("msgNothingToTranslate", "Nothing to translate.") : "");
      updateButtons();
      return;
    }
    const id = ++latest;
    status(t("msgTranslating", "Translating..."));
    chrome.runtime.sendMessage({
      action: "translateText",
      translationService: twpConfig.get("textTranslatorService") || "google",
      sourceLanguage: source,
      targetLanguage: target,
      sourceArray: batch.items
    }, results => {
      void chrome.runtime.lastError;
      if (id !== latest) return;
      const done = Array.isArray(results) && results.length === batch.items.length ? batch.rebuild(results) : null;
      if (!done || !done.text.trim()) {
        shown = null;
        $("output").textContent = "";
        status(t("msgTranslationFailed", "The translation failed. Try again, or choose another text service in Settings."), true);
        updateButtons();
        return;
      }
      const translation = done.text;
      shown = { text, translation, source, target };
      $("output").textContent = translation;
      if (done.failed > 0) {
        status(t("msgPlaceholderKept", "Some text could not keep its placeholders, so that part stays in the source language. Try again."), true);
      } else if (mode === "json") {
        status(t("msgJsonDone", "JSON: the string values are translated, the keys are kept."));
      } else {
        status("");
      }
      record(shown);
      renderHistory();
      updateButtons();
    });
  }

  function scheduleTranslate() {
    clearTimeout(timer);
    timer = setTimeout(translate, 700);
  }

  function setTab(name) {
    const tabs = { text: "tabText", pdf: "tabPdf", history: "tabHistory" };
    for (const [key, id] of Object.entries(tabs)) {
      const selected = key === name;
      $(id).classList.toggle("selected", selected);
      $(id).setAttribute("aria-selected", String(selected));
      $(`panel${key[0].toUpperCase()}${key.slice(1)}`).hidden = !selected;
    }
  }

  function swap() {
    const source = $("sourceLang").value;
    const target = $("targetLang").value;
    const translation = shown ? shown.translation : "";
    const text = shown ? shown.text : $("input").value;
    // Auto-detect cannot become a target, so the target falls back to English then.
    setLanguages(target, source === "auto" ? "en" : source);
    $("input").value = translation || text;
    translate();
  }

  twpConfig.onReady().then(() => {
    twpI18n.updateUiMessages();
    fillLanguages($("sourceLang"), true);
    fillLanguages($("targetLang"), false);
    TwpLangPicker.init({
      sourceSelect: $("sourceLang"),
      targetSelect: $("targetLang"),
      sourceChips: $("sourceChips"),
      targetChips: $("targetChips"),
      sourceMore: $("sourceMore"),
      targetMore: $("targetMore"),
      panel: $("langPanel"),
      search: $("langSearch"),
      grid: $("langGrid"),
      title: $("langTitle"),
      back: $("langBack")
    });
    const defaultTarget = twpConfig.get("targetLanguage") || "en";
    chrome.storage.local.get([HISTORY_KEY, LANG_KEY, SPEED_KEY, DEV_KEY], result => {
      void chrome.runtime.lastError;
      history = result && Array.isArray(result[HISTORY_KEY]) ? result[HISTORY_KEY] : [];
      if (result && result[DEV_KEY]) Object.assign(dev, { keep: result[DEV_KEY].keep !== false, lines: result[DEV_KEY].lines === true });
      applyDev();
      const langs = (result && result[LANG_KEY]) || {};
      setLanguages(langs.source || "auto", langs.target || defaultTarget);
      setSpeed(result && result[SPEED_KEY] ? result[SPEED_KEY] : "normal");
      renderHistory();
      updateButtons();
    });
  });

  $("input").addEventListener("input", () => {
    updateCount($("input").value);
    scheduleTranslate();
  });
  $("input").addEventListener("keydown", event => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      clearTimeout(timer);
      translate();
    }
  });
  $("sourceLang").addEventListener("change", translate);
  $("targetLang").addEventListener("change", translate);
  $("btnSwap").addEventListener("click", swap);
  $("btnClearInput").addEventListener("click", () => {
    clearTimeout(timer);
    $("input").value = "";
    translate();
    $("input").focus();
  });
  $("btnListenInput").addEventListener("click", () => {
    const text = $("input").value;
    speak(text, $("sourceLang").value, speed);
  });
  $("btnListenOutput").addEventListener("click", () => {
    if (shown) speak(shown.translation, shown.target, speed);
  });
  $("btnSpeed").addEventListener("click", () => toggleSpeedMenu());
  for (const row of document.querySelectorAll(".speedRow")) {
    const choose = () => setSpeed(row.dataset.speed);
    row.addEventListener("click", choose);
    row.addEventListener("keydown", event => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        choose();
      }
    });
  }
  for (const button of document.querySelectorAll(".testSpeed")) {
    button.addEventListener("click", event => {
      event.stopPropagation();
      speak(SAMPLE, "en", button.dataset.speed);
    });
  }
  document.addEventListener("click", event => {
    if (!$("speedMenu").hidden && !event.target.closest(".speedWrap")) toggleSpeedMenu(false);
  });
  $("btnCopy").addEventListener("click", () => {
    if (shown && navigator.clipboard) navigator.clipboard.writeText(shown.translation).catch(() => {});
  });
  $("btnCopyCode").addEventListener("click", () => {
    if (shown && navigator.clipboard) navigator.clipboard.writeText(TwpDevText.copyAs(shown.translation, "json")).catch(() => {});
  });
  for (const id of ["optKeep", "optLines"]) {
    $(id).addEventListener("change", () => {
      dev.keep = $("optKeep").checked;
      dev.lines = $("optLines").checked;
      chrome.storage.local.set({ [DEV_KEY]: { keep: dev.keep, lines: dev.lines } });
      translate();
    });
  }
  $("btnSave").addEventListener("click", () => {
    if (!shown) return;
    let entry = currentEntry();
    if (!entry) {
      record(shown);
      entry = currentEntry();
    }
    history = TwpHistory.toggleSaved(history, entry.id);
    persist();
    renderHistory();
    updateButtons();
  });
  $("btnClearHistory").addEventListener("click", () => {
    history = TwpHistory.clearUnsaved(history);
    persist();
    renderHistory();
    updateButtons();
  });
  $("btnDownload").addEventListener("click", () => {
    if (shown) downloadFile(`translation-${shown.target}.txt`, "text/plain", shown.translation);
  });
  $("btnTheme").addEventListener("click", () => {
    const dark = document.documentElement.classList.contains("dark");
    if (window.twpTheme) twpTheme.set(dark ? "no" : "yes");
    else document.documentElement.classList.toggle("dark", !dark);
    syncTheme();
  });
  $("historySearch").addEventListener("input", renderHistory);
  $("btnExportJson").addEventListener("click", () => exportHistory("json"));
  $("btnExportCsv").addEventListener("click", () => exportHistory("csv"));
  // Alt plus a letter, matched by the physical key, so it works on every keyboard layout.
  document.addEventListener("keydown", event => {
    if (!event.altKey || event.ctrlKey || event.metaKey) return;
    const actions = {
      KeyS: () => $("btnSave").click(),
      KeyC: () => $("btnCopy").click(),
      KeyX: () => $("btnSwap").click(),
      KeyL: () => $("btnListenOutput").click()
    };
    const run = actions[event.code];
    if (run) {
      event.preventDefault();
      run();
    }
  });
  syncTheme();
  $("tabText").addEventListener("click", () => setTab("text"));
  $("tabPdf").addEventListener("click", () => setTab("pdf"));
  $("tabHistory").addEventListener("click", () => setTab("history"));
  if (location.hash === "#pdf") setTab("pdf");
  if (location.hash === "#history") setTab("history");
})();

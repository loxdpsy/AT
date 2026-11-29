// Inline SVG icons for the Translator page. They replace Unicode symbols such as arrows, stars and check marks,
// which some fonts do not have, so the buttons looked empty. Each icon is a 24 by 24 outline drawn with
// currentColor. Elements with a data-icon attribute are filled in when this script loads.
(function (global) {
  "use strict";

  const PATHS = {
    swap: '<path d="M7 4L3 8l4 4M3 8h13M17 20l4-4-4-4M21 16H8"/>',
    back: '<path d="M19 12H5M11 6l-6 6 6 6"/>',
    forward: '<path d="M5 12h14M13 6l6 6-6 6"/>',
    down: '<path d="M6 9l6 6 6-6"/>',
    speaker: '<path d="M4 9v6h4l5 4V5L8 9H4zM16 9a4 4 0 0 1 0 6"/>',
    copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/>',
    download: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
    moon: '<path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z"/>',
    star: '<path d="M12 3l2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3l-5.6 2.9 1.1-6.2-4.5-4.4 6.2-.9z"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
    text: '<path d="M4 6h16M12 6v12M8 18h8"/>',
    doc: '<path d="M7 3h7l5 5v13H7zM14 3v5h5"/>',
    clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
    star: '<path d="M12 3.5l2.6 5.3 5.8.8-4.2 4.1 1 5.8L12 16.9l-5.2 2.6 1-5.8-4.2-4.1 5.8-.8z"/>',
    starFilled: '<path fill="currentColor" d="M12 3.5l2.6 5.3 5.8.8-4.2 4.1 1 5.8L12 16.9l-5.2 2.6 1-5.8-4.2-4.1 5.8-.8z"/>',
    close: '<path d="M6 6l12 12M18 6L6 18"/>',
    check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>'
  };

  function svg(name) {
    const body = PATHS[name];
    if (!body) return "";
    return '<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" ' +
      'stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">' + body + "</svg>";
  }

  // Puts the icon into an element without innerHTML: the markup is parsed as SVG and the node is appended.
  function setIcon(el, name) {
    el.replaceChildren();
    const markup = svg(name);
    if (!markup) return;
    const doc = new DOMParser().parseFromString(markup, "image/svg+xml");
    const node = doc.documentElement;
    if (!node || node.nodeName === "parsererror" || doc.getElementsByTagName("parsererror").length) return;
    el.appendChild(el.ownerDocument.importNode(node, true));
  }

  function fill(root) {
    (root || document).querySelectorAll("[data-icon]").forEach(el => {
      setIcon(el, el.getAttribute("data-icon"));
    });
  }

  global.TwpIcons = { svg, setIcon, fill };
  if (typeof document !== "undefined") fill();
})(typeof self !== "undefined" ? self : window);

// Links com `download`: o Servo 0.8 os abre como navegação comum. Este
// script, injetado em cada página ao terminar de carregar, os transforma em
// pedidos de download para o navegador (arara://downloads/start).
// blob: é lido aqui mesmo (só a página tem acesso a ele) e vira data:.
(function () {
  "use strict";
  if (window.__araraDownloads) return;
  window.__araraDownloads = true;
  const MAX_BLOB = 50 * 1024 * 1024;
  function start(url, name) {
    location.href =
      "arara://downloads/start?url=" + encodeURIComponent(url) + "&name=" + encodeURIComponent(name || "");
  }
  document.addEventListener("click", function (e) {
    if (e.defaultPrevented || e.button !== 0) return;
    const a = e.target && e.target.closest && e.target.closest("a[download]");
    if (!a || !a.href) return;
    const href = a.href;
    const name = a.getAttribute("download") || "";
    if (/^https?:|^data:/i.test(href)) {
      e.preventDefault();
      start(href, name);
    } else if (/^blob:/i.test(href)) {
      e.preventDefault();
      fetch(href)
        .then(function (r) { return r.blob(); })
        .then(function (b) {
          if (b.size > MAX_BLOB) throw new Error("grande demais");
          const reader = new FileReader();
          reader.onload = function () { start(reader.result, name); };
          reader.readAsDataURL(b);
        })
        .catch(function (err) { console.warn("Arara: download de blob falhou:", err); });
    }
  }, false);
})();

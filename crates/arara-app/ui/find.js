// Localizar na página. Executado na página pelo navegador com
// `__ARARA_FIND(consulta, direção)`; devolve "atual/total".
// consulta === null limpa os destaques. O Servo 0.8 não tem busca nativa,
// então os trechos encontrados são envolvidos em <mark data-arara-find>
// e restaurados ao fechar.
(function (query, dir) {
  "use strict";
  const LIMIT = 1000;
  const S = window.__araraFindState || (window.__araraFindState = { marks: [], i: -1, q: null });

  function paint(mark, current) {
    mark.style.cssText = current
      ? "background:#ff9632;color:#000;border-radius:2px"
      : "background:#ffe066;color:#000;border-radius:2px";
  }

  function clear() {
    for (const m of S.marks) {
      const parent = m.parentNode;
      if (!parent) continue;
      parent.replaceChild(document.createTextNode(m.textContent), m);
      parent.normalize();
    }
    S.marks = [];
    S.i = -1;
    S.q = null;
  }

  if (query === null) {
    clear();
    return "0/0";
  }

  if (query !== S.q) {
    clear();
    S.q = query;
    if (!query || !document.body) return "0/0";
    const needle = query.toLowerCase();
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        const p = node.parentElement;
        if (!p || /^(SCRIPT|STYLE|NOSCRIPT|TEXTAREA|SELECT|OPTION)$/.test(p.tagName)) {
          return NodeFilter.FILTER_REJECT;
        }
        return node.nodeValue.toLowerCase().includes(needle)
          ? NodeFilter.FILTER_ACCEPT
          : NodeFilter.FILTER_REJECT;
      },
    });
    const nodes = [];
    while (walker.nextNode()) nodes.push(walker.currentNode);
    for (const node of nodes) {
      const text = node.nodeValue;
      const lower = text.toLowerCase();
      // `toLowerCase` pode mudar o tamanho de alguns caracteres; nesse caso
      // os índices não batem com o texto original e o nó é ignorado.
      if (lower.length !== text.length) continue;
      const frag = document.createDocumentFragment();
      let last = 0;
      let pos;
      while ((pos = lower.indexOf(needle, last)) !== -1 && S.marks.length < LIMIT) {
        frag.append(text.slice(last, pos));
        const mark = document.createElement("mark");
        mark.setAttribute("data-arara-find", "");
        mark.textContent = text.slice(pos, pos + needle.length);
        paint(mark, false);
        frag.append(mark);
        S.marks.push(mark);
        last = pos + needle.length;
      }
      frag.append(text.slice(last));
      node.parentNode.replaceChild(frag, node);
      if (S.marks.length >= LIMIT) break;
    }
    S.i = -1;
  }

  const n = S.marks.length;
  if (!n) return "0/0";
  if (S.i >= 0) paint(S.marks[S.i], false);
  S.i = S.i < 0 ? (dir < 0 ? n - 1 : 0) : (S.i + (dir < 0 ? -1 : 1) + n) % n;
  const current = S.marks[S.i];
  paint(current, true);
  current.scrollIntoView({ block: "center", inline: "nearest" });
  return S.i + 1 + "/" + n + (n >= LIMIT ? "+" : "");
})

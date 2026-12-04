#!/usr/bin/env python3
"""Executa um subconjunto do web-platform-tests (WPT) no Arara.

Uso:
  source ./env.sh
  git clone --depth 1 --filter=blob:none --sparse \\
      https://github.com/web-platform-tests/wpt.git .toolchain/wpt
  (cd .toolchain/wpt && git sparse-checkout set resources $(cat ../../tests/wpt/dirs.txt))
  python3 -I tools/wpt/run.py [--wpt .toolchain/wpt] [--bin target/release/arara]
      [--out target/wpt] [--compare tests/wpt/baseline.json] [--update-baseline] [dir ...]

O WPT é tratado só como dados: nenhum código do repositório roda na máquina.
Este servidor serve os arquivos estáticos, gera os invólucros de `.any.js` e
`.window.js` e entrega um `testharnessreport.js` próprio, que envia o resultado
de cada teste para cá. Um único navegador abre a página de execução, que carrega
um teste por vez num iframe.

Ficam de fora os testes que dependem do servidor do WPT (`wptserve`):
`.sub.` (substituição de texto), `.https.`, `.h2.`, `.www.`, manuais,
os de workers (só o escopo de janela roda) e os que usam `testdriver.js`
(entrada simulada via WebDriver, que o Arara ainda não tem).
"""

import argparse
import html
import json
import os
import re
import signal
import subprocess
import sys
import threading
import time
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlparse

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
DEFAULT_DIRS = (ROOT / "tests" / "wpt" / "dirs.txt")

HARNESS_STATUS = {0: "OK", 1: "ERROR", 2: "TIMEOUT", 3: "PRECONDITION_FAILED"}
TEST_STATUS = {0: "PASS", 1: "FAIL", 2: "TIMEOUT", 3: "NOTRUN", 4: "PRECONDITION_FAILED"}
SKIP_NAME = re.compile(r"\.(sub|https|h2|www|serviceworker|sharedworker|worker)\.|-manual\.|/(resources|support|tools)/")

REPORT_JS = r"""
// testharnessreport.js do Arara: envia o resultado ao executor.
(function () {
  var sent = false;
  add_completion_callback(function (tests, status) {
    if (sent) return;
    sent = true;
    var data = {
      test: location.pathname,
      status: status.status,
      message: status.message || null,
      subtests: tests.map(function (t) { return { name: t.name, status: t.status, message: t.message || null }; })
    };
    var done = function () { try { parent.postMessage({ araraWpt: location.pathname }, "*"); } catch (e) {} };
    // Absoluto: alguns testes trocam o <base href> da página.
    fetch(location.origin + "/__results", { method: "POST", body: JSON.stringify(data) }).then(done, done);
  });
})();
"""

RUNNER_HTML = r"""<!doctype html><meta charset="utf-8"><title>WPT</title>
<style>body{margin:0;font:13px sans-serif}#s{padding:6px}iframe{border:0;width:100%;height:90vh}</style>
<div id="s">iniciando…</div><iframe id="f"></iframe>
<script>
const TIMEOUT_MS = __TIMEOUT__;
let current = null, timer = null;
async function next() {
  clearTimeout(timer);
  const r = await fetch("/__next", { method: "POST" });
  const t = await r.text();
  if (!t) { document.getElementById("s").textContent = "fim"; return; }
  current = t;
  document.getElementById("s").textContent = t;
  timer = setTimeout(async () => {
    await fetch("/__results", { method: "POST", body: JSON.stringify({ test: current, status: 2, message: "tempo esgotado no executor", subtests: [] }) });
    next();
  }, TIMEOUT_MS);
  document.getElementById("f").src = t;
}
addEventListener("message", e => { if (e.data && e.data.araraWpt === current) next(); });
next();
</script>"""


def parse_meta(source):
    """Linhas `// META: chave=valor` do início de um `.any.js`."""
    metas = []
    for line in source.splitlines():
        m = re.match(r"//\s*META:\s*(\w+)=(.*)", line)
        if m:
            metas.append((m.group(1), m.group(2).strip()))
        elif line.strip() and not line.startswith("//"):
            break
    return metas


def any_wrapper(js_path: Path, url_path: str):
    source = js_path.read_text(encoding="utf-8", errors="replace")
    metas = parse_meta(source)
    base = url_path.rsplit("/", 1)[0] + "/"
    scripts, title, timeout = [], url_path, ""
    for key, value in metas:
        if key == "script":
            src = value if value.startswith("/") else base + value
            scripts.append(f'<script src="{html.escape(src)}"></script>')
        elif key == "title":
            title = value
        elif key == "timeout" and value == "long":
            timeout = '<meta name="timeout" content="long">'
    return f"""<!doctype html><meta charset="utf-8">{timeout}<title>{html.escape(title)}</title>
<script>self.GLOBAL = {{ isWindow: () => true, isWorker: () => false, isShadowRealm: () => false }};</script>
<script src="/resources/testharness.js"></script>
<script src="/resources/testharnessreport.js"></script>
{"".join(scripts)}
<script src="{html.escape(url_path.rsplit('.', 1)[0] + '.js')}"></script>
"""


def window_scope(js_path: Path):
    """Um `.any.js` roda no escopo de janela? (`global=` sem `window` = não)."""
    globals_ = [v for k, v in parse_meta(js_path.read_text(encoding="utf-8", errors="replace")) if k == "global"]
    if not globals_:
        return True
    return any("window" in g.split(",") for g in globals_)


def discover(wpt: Path, dirs):
    tests = []
    for d in dirs:
        root = wpt / d
        if not root.exists():
            print(f"aviso: {d} não está no checkout (sparse-checkout?)", file=sys.stderr)
            continue
        for path in sorted(root.rglob("*")):
            rel = "/" + path.relative_to(wpt).as_posix()
            if not path.is_file() or SKIP_NAME.search(rel):
                continue
            if path.name.endswith((".any.js", ".window.js")) and "testdriver" in path.read_text(
                encoding="utf-8", errors="replace"
            ):
                continue
            if path.name.endswith(".any.js"):
                if window_scope(path):
                    tests.append(rel[: -len(".js")] + ".html")
            elif path.name.endswith(".window.js"):
                tests.append(rel[: -len(".js")] + ".html")
            elif path.suffix in (".html", ".htm", ".xhtml"):
                try:
                    text = path.read_text(encoding="utf-8", errors="replace")
                except OSError:
                    continue
                # testdriver.js simula entrada do usuário via WebDriver, que o
                # Arara ainda não tem: esses testes só esgotariam o tempo.
                if "/resources/testharness.js" in text and "testdriver.js" not in text:
                    tests.append(rel)
    return tests


class State:
    def __init__(self, tests):
        self.queue = list(tests)
        self.results = {}
        self.lock = threading.Lock()
        self.finished = threading.Event()
        self.total = len(tests)
        self.dispatched = {}

    def done(self, grace):
        """Fila vazia e todo teste enviado tem resultado ou passou do prazo."""
        now = time.monotonic()
        with self.lock:
            return not self.queue and all(
                t in self.results or now - at > grace for t, at in self.dispatched.items())


def make_handler(wpt: Path, state: State, timeout_ms: int):
    class Handler(SimpleHTTPRequestHandler):
        def __init__(self, *a, **kw):
            super().__init__(*a, directory=str(wpt), **kw)

        def log_message(self, *args):
            pass

        def send_text(self, body, ctype="text/html; charset=utf-8", code=200):
            data = body.encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            path = urlparse(self.path).path
            if path == "/__runner":
                return self.send_text(RUNNER_HTML.replace("__TIMEOUT__", str(timeout_ms)))
            if path == "/resources/testharnessreport.js":
                return self.send_text(REPORT_JS, "text/javascript; charset=utf-8")
            for suffix in (".any.html", ".window.html"):
                if path.endswith(suffix):
                    js = wpt / (path[1:-len(".html")] + ".js")
                    if js.is_file() and js.resolve().is_relative_to(wpt.resolve()):
                        return self.send_text(any_wrapper(js, path))
            return super().do_GET()

        def do_POST(self):
            path = urlparse(self.path).path
            length = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(length) if length else b""
            if path == "/__next":
                with state.lock:
                    nxt = state.queue.pop(0) if state.queue else ""
                    if nxt:
                        state.dispatched[nxt] = time.monotonic()
                        if os.environ.get("ARARA_WPT_DEBUG"): print("-> " + nxt, file=sys.stderr, flush=True)
                return self.send_text(nxt, "text/plain; charset=utf-8")
            if path == "/__results":
                try:
                    data = json.loads(body or b"{}")
                except ValueError:
                    if os.environ.get("ARARA_WPT_DEBUG"): print("400: " + repr(body[:200]), file=sys.stderr, flush=True)
                    return self.send_text("", code=400)
                with state.lock:
                    test = data.get("test")
                    if test and test not in state.results:
                        state.results[test] = data
                        n = len(state.results)
                        subs = data.get("subtests") or []
                        passed = sum(s.get("status") == 0 for s in subs)
                        print(f"[{n}/{state.total}] {HARNESS_STATUS.get(data.get('status'), '?'):<8} "
                              f"{passed}/{len(subs)}  {test}", flush=True)
                        if n >= state.total:
                            state.finished.set()
                return self.send_text("ok", "text/plain")
            return self.send_text("", code=404)

    return Handler


def summarize(results):
    """Por diretório de primeiro e segundo nível: subtestes aprovados/total."""
    dirs = {}
    for test, data in results.items():
        key = "/".join(test.strip("/").split("/")[:-1][:2])
        d = dirs.setdefault(key, {"tests": 0, "harness_ok": 0, "pass": 0, "total": 0})
        d["tests"] += 1
        d["harness_ok"] += data.get("status") == 0
        subs = data.get("subtests") or []
        d["pass"] += sum(s.get("status") == 0 for s in subs)
        d["total"] += len(subs)
    return dict(sorted(dirs.items()))


def render(results, summary, out: Path, regressions):
    p = sum(d["pass"] for d in summary.values())
    t = sum(d["total"] for d in summary.values())
    rows = "".join(
        f"<tr><td>{html.escape(k)}</td><td>{d['tests']}</td><td>{d['harness_ok']}</td>"
        f"<td>{d['pass']}/{d['total']}</td><td>{100 * d['pass'] // max(1, d['total'])}%</td></tr>"
        for k, d in summary.items()
    )
    fails = []
    for test, data in sorted(results.items()):
        bad = [s for s in data.get("subtests") or [] if s.get("status") != 0]
        if data.get("status") != 0 or bad:
            items = "".join(
                f"<li>{html.escape(TEST_STATUS.get(s.get('status'), '?'))}: {html.escape(str(s.get('name')))}"
                f"<div class=m>{html.escape(str(s.get('message') or ''))[:300]}</div></li>" for s in bad[:20])
            more = f"<li>… e mais {len(bad) - 20}</li>" if len(bad) > 20 else ""
            fails.append(
                f"<details><summary>{html.escape(test)} — {HARNESS_STATUS.get(data.get('status'), '?')}, "
                f"{len(bad)} falha(s)</summary><div class=m>{html.escape(str(data.get('message') or ''))}</div>"
                f"<ul>{items}{more}</ul></details>")
    reg = ""
    if regressions:
        reg = "<h2>Regressões</h2><ul>" + "".join(
            f"<li>{html.escape(k)}: {a} → {b} subtestes aprovados</li>" for k, a, b in regressions) + "</ul>"
    page = f"""<!doctype html><html lang="pt-BR"><meta charset="utf-8"><title>WPT no Arara</title>
<style>body{{font:14px system-ui,sans-serif;margin:24px;color:#1d2129}}table{{border-collapse:collapse}}
td,th{{border-bottom:1px solid #e1e4ea;padding:4px 12px;text-align:left}}.m{{color:#5d6573;font-size:12px}}
details{{margin:4px 0}}</style><h1>WPT no Arara</h1>
<p>{p} de {t} subtestes aprovados ({100 * p // max(1, t)}%) em {len(results)} arquivos de teste.
Gerado em {time.strftime("%d/%m/%Y %H:%M")}.</p>{reg}
<table><tr><th>Diretório</th><th>Arquivos</th><th>Harness ok</th><th>Subtestes</th><th>%</th></tr>{rows}</table>
<h2>Falhas</h2>{"".join(fails)}</html>"""
    (out / "index.html").write_text(page, encoding="utf-8")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dirs", nargs="*")
    ap.add_argument("--wpt", default=str(ROOT / ".toolchain" / "wpt"))
    ap.add_argument("--bin", default=str(ROOT / "target" / "release" / "arara"))
    ap.add_argument("--out", default=str(ROOT / "target" / "wpt"))
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--test-timeout", type=float, default=30, help="segundos por arquivo de teste")
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--compare", help="baseline.json (aprovados por diretório)")
    ap.add_argument("--update-baseline", action="store_true")
    args = ap.parse_args()

    wpt = Path(args.wpt).resolve()
    if not (wpt / "resources" / "testharness.js").is_file():
        sys.exit(f"WPT não encontrado em {wpt} (veja o uso no início do arquivo)")
    dirs = args.dirs or [l.strip() for l in DEFAULT_DIRS.read_text().splitlines()
                         if l.strip() and not l.startswith("#")]
    tests = discover(wpt, dirs)
    if args.limit:
        tests = tests[: args.limit]
    print(f"{len(tests)} arquivos de teste em {len(dirs)} diretórios", flush=True)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    state = State(tests)
    server = ThreadingHTTPServer(("127.0.0.1", args.port), make_handler(wpt, state, int(args.test_timeout * 1000)))
    threading.Thread(target=server.serve_forever, daemon=True).start()

    # O WPT usa "localhost"; o navegador fica num perfil privativo e descartável.
    url = f"http://localhost:{args.port}/__runner"
    browser = subprocess.Popen([args.bin, "--private", "--no-restore", url],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               start_new_session=True)
    deadline = time.monotonic() + max(120, len(tests) * (args.test_timeout + 5))
    try:
        # Quem decide o fim é o servidor: fila vazia e cada teste enviado com
        # resultado ou além do prazo (um teste que trava não prende a rodada).
        grace = args.test_timeout + 15
        while not state.finished.wait(2):
            if state.done(grace):
                break
            if browser.poll() is not None:
                print(f"o navegador encerrou (código {browser.returncode}) antes do fim", file=sys.stderr)
                break
            if time.monotonic() > deadline:
                print("tempo total esgotado", file=sys.stderr)
                break
    finally:
        if browser.poll() is None:
            os.killpg(browser.pid, signal.SIGTERM)
            try:
                browser.wait(15)
            except subprocess.TimeoutExpired:
                os.killpg(browser.pid, signal.SIGKILL)
        server.shutdown()

    with state.lock:
        results = dict(state.results)
        for missing in tests:
            if missing not in results:
                results[missing] = {"test": missing, "status": 2, "message": "sem resultado", "subtests": []}
    summary = summarize(results)
    regressions = []
    if args.compare and Path(args.compare).exists():
        base = json.loads(Path(args.compare).read_text())
        for k, d in summary.items():
            if k in base and d["pass"] < base[k]["pass"]:
                regressions.append((k, base[k]["pass"], d["pass"]))
    (out / "results.json").write_text(json.dumps(results, indent=1, ensure_ascii=False))
    (out / "summary.json").write_text(json.dumps(summary, indent=1, ensure_ascii=False))
    render(results, summary, out, regressions)
    p = sum(d["pass"] for d in summary.values())
    t = sum(d["total"] for d in summary.values())
    print(f"{p}/{t} subtestes aprovados ({100 * p // max(1, t)}%) — relatório: {out / 'index.html'}")
    for k, d in summary.items():
        print(f"  {k:<40} {d['pass']:>6}/{d['total']:<6} {100 * d['pass'] // max(1, d['total']):>3}%")
    if args.update_baseline:
        Path(args.compare or ROOT / "tests" / "wpt" / "baseline.json").write_text(
            json.dumps({k: {"pass": d["pass"], "total": d["total"]} for k, d in summary.items()}, indent=1) + "\n")
    if regressions:
        print("Regressões:")
        for k, a, b in regressions:
            print(f"  {k}: {a} -> {b}")
        sys.exit(1)


if __name__ == "__main__":
    main()

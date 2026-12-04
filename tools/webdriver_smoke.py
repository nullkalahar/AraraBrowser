#!/usr/bin/env python3
"""Teste de fumaça do WebDriver: abre sessão, navega, lê título e URL, roda
script, clica num elemento, tira captura e fecha. Só biblioteca padrão.

Uso (com o navegador já rodando com `--webdriver 4444`):
    python3 -I tools/webdriver_smoke.py [--port 4444]
No CI roda sob xvfb (Linux); no Mac abriria uma janela.
"""
import argparse
import base64
import json
import sys
import time
import urllib.error
import urllib.request

PAGE = ("data:text/html;charset=utf-8,"
        "<title>Arara WebDriver</title><button id=b onclick=\"document.title='clicado'\">ok</button>")


def call(base, method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + path, data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return json.loads(r.read() or b"{}").get("value")
    except urllib.error.HTTPError as e:
        raise SystemExit(f"{method} {path} -> {e.code}: {e.read()[:300]!r}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=4444)
    args = ap.parse_args()
    base = f"http://127.0.0.1:{args.port}"
    # Espera o servidor subir.
    for _ in range(60):
        try:
            urllib.request.urlopen(base + "/status", timeout=2)
            break
        except OSError:
            time.sleep(1)
    else:
        sys.exit("servidor WebDriver não respondeu")

    session = call(base, "POST", "/session", {"capabilities": {}})["sessionId"]
    s = f"/session/{session}"
    call(base, "POST", s + "/url", {"url": PAGE})
    title = call(base, "GET", s + "/title")
    assert title == "Arara WebDriver", title
    assert call(base, "GET", s + "/url").startswith("data:text/html")
    assert call(base, "POST", s + "/execute/sync", {"script": "return 6 * 7", "args": []}) == 42
    elem = call(base, "POST", s + "/element", {"using": "css selector", "value": "#b"})
    elem_id = next(iter(elem.values()))
    call(base, "POST", f"{s}/element/{elem_id}/click", {})
    for _ in range(20):
        if call(base, "GET", s + "/title") == "clicado":
            break
        time.sleep(0.25)
    else:
        sys.exit("o clique não chegou à página")
    png = base64.b64decode(call(base, "GET", s + "/screenshot"))
    assert png[:8] == b"\x89PNG\r\n\x1a\n", "captura não é PNG"
    handles = call(base, "GET", s + "/window/handles")
    assert len(handles) >= 1, handles
    call(base, "DELETE", s)
    print(f"webdriver ok (título, script, clique, captura de {len(png)} bytes, {len(handles)} aba(s))")


if __name__ == "__main__":
    main()

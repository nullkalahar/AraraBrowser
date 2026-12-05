#!/usr/bin/env python3
"""E2E de mídia pelo WebDriver (ADR 0023). Abre a página de tests/pages/media,
dá play nos dois vídeos e exige, para cada um: sem erro, dimensões do vídeo
conhecidas e `currentTime` avançando. Também confere `canPlayType` dos
codecs da beta. Só biblioteca padrão.

Uso (com o navegador rodando com `--webdriver <porta>`):
    python3 -I tools/media_e2e.py --port 4445 --url http://127.0.0.1:8767/index.html
"""
import argparse
import base64
import json
import sys
import time
import urllib.error
import urllib.request

CODECS = [
    'video/mp4; codecs="avc1.42E01E, mp4a.40.2"',
    'video/webm; codecs="vp9, opus"',
    'video/webm; codecs="vp8, vorbis"',
    'audio/mpeg',
    'audio/ogg; codecs="opus"',
]

STATE_JS = """
return Array.from(document.querySelectorAll('video')).map(v => ({
  id: v.id, t: v.currentTime, ready: v.readyState, w: v.videoWidth, h: v.videoHeight,
  paused: v.paused, err: v.error ? v.error.code + ' ' + (v.error.message || '') : null,
}));
"""

PLAY_JS = """
const done = arguments[arguments.length - 1];
Promise.all(Array.from(document.querySelectorAll('video')).map(
  v => v.play().then(() => 'ok', e => String(e)))).then(done);
"""


def call(base, method, path, body=None, timeout=60):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + path, data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return json.loads(r.read() or b"{}").get("value")
    except urllib.error.HTTPError as e:
        raise SystemExit(f"{method} {path} -> {e.code}: {e.read()[:300]!r}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=4445)
    ap.add_argument("--url", required=True)
    ap.add_argument("--shot", help="salva uma captura PNG aqui")
    ap.add_argument("--timeout", type=float, default=30)
    args = ap.parse_args()
    base = f"http://127.0.0.1:{args.port}"
    for _ in range(90):
        try:
            urllib.request.urlopen(base + "/status", timeout=2)
            break
        except OSError:
            time.sleep(1)
    else:
        sys.exit("servidor WebDriver não respondeu")

    s = "/session/" + call(base, "POST", "/session", {"capabilities": {}})["sessionId"]
    try:
        call(base, "POST", s + "/url", {"url": args.url})
        support = call(base, "POST", s + "/execute/sync", {
            "script": "const v = document.createElement('video');"
                      "return arguments[0].map(t => [t, v.canPlayType(t)]);",
            "args": [CODECS]})
        for mime, answer in support:
            print(f"canPlayType({mime}) = {answer!r}")
        unsupported = [m for m, a in support[:2] if a == ""]
        if unsupported:
            sys.exit(f"codecs da beta sem suporte: {unsupported}")

        played = call(base, "POST", s + "/execute/async", {"script": PLAY_JS, "args": []})
        print(f"play(): {played}")
        deadline = time.time() + args.timeout
        first = None
        while True:
            state = call(base, "POST", s + "/execute/sync", {"script": STATE_JS, "args": []})
            if first is None:
                first = {v["id"]: v["t"] for v in state}
            errors = [f"{v['id']}: {v['err']}" for v in state if v["err"]]
            if errors:
                sys.exit(f"erro de mídia: {errors}")
            ok = [v for v in state if v["t"] > 1.0 and v["w"] > 0 and v["h"] > 0]
            if len(ok) == len(state) and state:
                break
            if time.time() > deadline:
                sys.exit(f"vídeos não tocaram em {args.timeout:.0f} s: {state}")
            time.sleep(0.5)
        for v in state:
            print(f"{v['id']}: {v['w']}x{v['h']}, t={v['t']:.2f} s, readyState={v['ready']}")
        if args.shot:
            png = base64.b64decode(call(base, "GET", s + "/screenshot"))
            with open(args.shot, "wb") as fh:
                fh.write(png)
    finally:
        call(base, "DELETE", s)
    print("mídia ok")


if __name__ == "__main__":
    main()

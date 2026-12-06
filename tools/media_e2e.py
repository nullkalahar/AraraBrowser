#!/usr/bin/env python3
"""E2E de mídia pelo WebDriver (ADR 0023). Abre a página de tests/pages/media,
dá play nos dois vídeos e exige, para cada um: sem erro, dimensões do vídeo
conhecidas e `currentTime` avançando. Também confere `canPlayType` dos
codecs da beta. Só biblioteca padrão.

Com `--mse` (ADR 0024), a página é a tests/pages/media/mse.html: espera os
segmentos entrarem pelos SourceBuffer, confere `MediaSource.isTypeSupported`
e `buffered`, dá play, exige `currentTime` avançando e, depois de um seek
para 2,5 s, que os vídeos cheguem ao fim (`ended`).

Uso (com o navegador rodando com `--webdriver <porta>`):
    python3 -I tools/media_e2e.py --port 4445 --url http://127.0.0.1:8767/index.html
    python3 -I tools/media_e2e.py --port 4445 --url http://127.0.0.1:8767/mse.html --mse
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
  paused: v.paused, ended: v.ended, d: v.duration,
  buffered: Array.from({length: v.buffered.length},
                       (_, i) => [v.buffered.start(i), v.buffered.end(i)]),
  err: v.error ? v.error.code + ' ' + (v.error.message || '') : null,
}));
"""

MSE_JS = "return window.mse || null;"

SEEK_JS = """
document.querySelectorAll('video').forEach(v => { v.currentTime = arguments[0]; });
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
    ap.add_argument("--mse", action="store_true",
                    help="página de Media Source Extensions (mse.html)")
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
        if args.mse:
            wait_mse(base, s, args.timeout)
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
        if args.mse:
            seek_to_end(base, s, args.timeout)
        if args.shot:
            png = base64.b64decode(call(base, "GET", s + "/screenshot"))
            with open(args.shot, "wb") as fh:
                fh.write(png)
    finally:
        call(base, "DELETE", s)
    print("mídia ok")


def wait_mse(base, s, timeout):
    """Espera os segmentos entrarem pelos SourceBuffer (ADR 0024)."""
    deadline = time.time() + timeout
    while True:
        mse = call(base, "POST", s + "/execute/sync", {"script": MSE_JS, "args": []})
        if mse and mse["errors"]:
            sys.exit(f"erro no MSE: {mse['errors']} (log: {mse['log']})")
        if mse and len(mse["ready"]) == 2:
            break
        if time.time() > deadline:
            sys.exit(f"segmentos não entraram em {timeout:.0f} s: {mse}")
        time.sleep(0.5)
    for mime, ok in mse["supported"]:
        print(f"MediaSource.isTypeSupported({mime}) = {ok}")
    if not all(ok for _, ok in mse["supported"]):
        sys.exit("tipos da beta sem suporte no MediaSource")
    for line in mse["log"]:
        print(f"mse: {line}")
    state = call(base, "POST", s + "/execute/sync", {"script": STATE_JS, "args": []})
    for v in state:
        print(f"{v['id']}: duration={v['d']}, buffered={v['buffered']}")
        if not v["buffered"] or v["buffered"][-1][1] < 3.5:
            sys.exit(f"{v['id']}: buffered incompleto: {v['buffered']}")


def seek_to_end(base, s, timeout):
    """Seek para 2,5 s e espera `ended` nos dois vídeos."""
    call(base, "POST", s + "/execute/sync", {"script": SEEK_JS, "args": [2.5]})
    deadline = time.time() + timeout
    while True:
        state = call(base, "POST", s + "/execute/sync", {"script": STATE_JS, "args": []})
        errors = [f"{v['id']}: {v['err']}" for v in state if v["err"]]
        if errors:
            sys.exit(f"erro de mídia depois do seek: {errors}")
        if all(v["ended"] for v in state):
            break
        if time.time() > deadline:
            sys.exit(f"vídeos não terminaram depois do seek: {state}")
        time.sleep(0.5)
    print("seek e fim ok: " + ", ".join(f"{v['id']} t={v['t']:.2f}" for v in state))


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Noturno (ADR 0024): os players de vídeo de sites reais tocam?

Abre cada página pelo WebDriver, dá play (mudo) no primeiro `<video>` e
registra se o `currentTime` passou de 2 s. Só informa: sites mudam sem aviso,
então o resultado vai para o relatório e não derruba o noturno. Só biblioteca
padrão.

Uso:
    python3 -I tools/video_sites.py --bin target/release/arara --out target/video-sites
"""
import argparse
import json
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

SITES = [
    # Vídeos públicos e estáveis; a Twitch toca uma transmissão ao vivo na
    # página inicial.
    ("YouTube", "https://www.youtube.com/watch?v=aqz-KE-bpKQ"),
    ("Twitch", "https://www.twitch.tv/"),
    ("Vimeo", "https://vimeo.com/76979871"),
]

STATE_JS = """
const v = document.querySelector('video');
if (!v) return null;
if (v.paused) { v.muted = true; v.play().catch(() => {}); }
return {
  t: v.currentTime, ready: v.readyState, w: v.videoWidth, h: v.videoHeight,
  mse: v.src.startsWith('blob:'), paused: v.paused,
  err: v.error ? v.error.code + ' ' + (v.error.message || '') : null,
};
"""


def call(base, method, path, body=None, timeout=60):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + path, data=data, method=method,
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read() or b"{}").get("value")


def check(base, name, url, timeout):
    s = "/session/" + call(base, "POST", "/session", {"capabilities": {}})["sessionId"]
    state = None
    try:
        call(base, "POST", s + "/url", {"url": url}, timeout=timeout)
        deadline = time.time() + timeout
        while time.time() < deadline:
            state = call(base, "POST", s + "/execute/sync", {"script": STATE_JS, "args": []})
            if state and (state["err"] or state["t"] > 2.0):
                break
            time.sleep(1)
    except (urllib.error.URLError, OSError) as e:
        return {"site": name, "url": url, "toca": False, "erro": str(e)}
    finally:
        try:
            call(base, "DELETE", s)
        except (urllib.error.URLError, OSError):
            pass
    plays = bool(state and not state["err"] and state["t"] > 2.0)
    return {"site": name, "url": url, "toca": plays, "estado": state}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default="target/release/arara")
    ap.add_argument("--port", type=int, default=4446)
    ap.add_argument("--timeout", type=float, default=60)
    ap.add_argument("--out", default="target/video-sites")
    args = ap.parse_args()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    log = open(out / "arara.log", "wb")
    app = subprocess.Popen([args.bin, "--private", "--no-restore", "--webdriver", str(args.port)],
                           stdout=log, stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{args.port}"
    try:
        for _ in range(90):
            try:
                urllib.request.urlopen(base + "/status", timeout=2)
                break
            except OSError:
                time.sleep(1)
        else:
            sys.exit("servidor WebDriver não respondeu")
        results = [check(base, name, url, args.timeout) for name, url in SITES]
    finally:
        app.terminate()
        try:
            app.wait(timeout=10)
        except subprocess.TimeoutExpired:
            app.kill()
    (out / "results.json").write_text(json.dumps(results, indent=2, ensure_ascii=False))
    for r in results:
        print(f"{r['site']}: {'toca' if r['toca'] else 'NÃO toca'} {r.get('estado') or r.get('erro')}")


if __name__ == "__main__":
    main()

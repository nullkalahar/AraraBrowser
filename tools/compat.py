#!/usr/bin/env python3
"""Painel de compatibilidade: carrega cada site, mede e gera um relatório HTML.

Uso: source ./env.sh && python3 tools/compat.py [lista.txt] [--bin target/release/arara]
     [--delay 12] [--timeout 60] [--out target/compat]

Para cada site: um processo novo do navegador com `--screenshot`, perfil
dedicado (as listas de bloqueio baixadas são reaproveitadas entre sites),
e registro de:
  - estado: ok, travou (processo de conteúdo), falhou (navegador), tempo esgotado,
    em branco (captura quase uniforme);
  - tempo até a carga completa (`carga_ms` em arara::metrics);
  - itens bloqueados pela proteção;
  - relatórios de travamento gerados.
Saída: <out>/index.html, <out>/results.json e <out>/shots/*.png.
"""

import argparse
import html
import json
import os
import re
import shutil
import subprocess
import time
import zlib
import struct
from pathlib import Path

ANSI = re.compile(r"\x1b\[[0-9;]*m")


def png_is_blank(path: Path) -> bool:
    """Captura quase uniforme (página em branco). Lê o PNG sem bibliotecas."""
    try:
        data = path.read_bytes()
        pos, idat, width, height, ctype = 8, b"", 0, 0, 0
        while pos < len(data):
            length, kind = struct.unpack(">I4s", data[pos:pos + 8])
            chunk = data[pos + 8:pos + 8 + length]
            if kind == b"IHDR":
                width, height, _, ctype = struct.unpack(">IIBB", chunk[:10])
            elif kind == b"IDAT":
                idat += chunk
            pos += 12 + length
        raw = zlib.decompress(idat)
        bpp = 4 if ctype == 6 else 3
        stride = width * bpp + 1
        # Amostra a área de conteúdo (abaixo da barra de ferramentas), sem desfazer
        # filtros PNG: linhas filtradas de uma área uniforme também são uniformes.
        top = int(height * 0.15)
        sample = set()
        for y in range(top, height, max(1, height // 40)):
            row = raw[y * stride + 1:(y + 1) * stride]
            sample.update(row[i:i + bpp] for i in range(0, len(row), bpp * 37))
            if len(sample) > 8:
                return False
        return True
    except Exception:
        return False


def run_site(url, args, profile, shots, index):
    shot = shots / f"{index:04d}.png"
    crashes = profile / "Default" / "crashes"
    shutil.rmtree(crashes, ignore_errors=True)
    for f in ("session.json",):
        (profile / "Default" / f).unlink(missing_ok=True)
    env = dict(os.environ, ARARA_PROFILE_DIR=str(profile), ARARA_LOG="warn,arara=info")
    cmd = [args.bin, "--no-restore", "--screenshot", str(shot), "--screenshot-delay", str(args.delay), url]
    start = time.monotonic()
    try:
        proc = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=args.timeout)
        log, code, timed_out = proc.stdout + proc.stderr, proc.returncode, False
    except subprocess.TimeoutExpired as e:
        log = (e.stdout or b"").decode(errors="replace") + (e.stderr or b"").decode(errors="replace")
        code, timed_out = None, True
        subprocess.run(["pkill", "-f", str(shot)], check=False)
    elapsed = time.monotonic() - start
    log = ANSI.sub("", log)
    loads = [int(m) for m in re.findall(r"carga_ms=(\d+)", log)]
    blocked = [int(m) for m in re.findall(r"carga_ms=\d+ bloqueados=(\d+)", log)]
    report_files = sorted(crashes.glob("*.json")) if crashes.is_dir() else []
    reports = len(report_files)
    reasons = []
    real_crashes = []
    for f in report_files:
        try:
            r = json.loads(f.read_text())
            when = "ao fechar" if r.get("during_shutdown") else r.get("kind")
            if not r.get("during_shutdown"):
                real_crashes.append(f)
            reasons.append(f'{when}: {r.get("reason", "").splitlines()[0][:300]}')
        except Exception:
            pass
    if timed_out:
        status = "tempo esgotado"
    elif code not in (0, None) and not shot.exists():
        status = "falhou"
    elif real_crashes or "a aba travou" in log:
        status = "travou"
    elif not shot.exists():
        status = "sem captura"
    elif png_is_blank(shot):
        status = "em branco"
    else:
        status = "ok"
    return {
        "url": url,
        "status": status,
        "load_ms": loads[-1] if loads else None,
        "blocked": max(blocked) if blocked else 0,
        "crash_reports": reports,
        "crash_reasons": reasons,
        "wall_s": round(elapsed, 1),
        "shot": shot.name if shot.exists() else None,
    }


def render(results, out: Path):
    ok = sum(r["status"] == "ok" for r in results)
    rows = []
    for r in results:
        cls = "ok" if r["status"] == "ok" else "bad"
        img = f'<a href="shots/{r["shot"]}"><img src="shots/{r["shot"]}"></a>' if r["shot"] else ""
        load = f'{r["load_ms"]} ms' if r["load_ms"] is not None else "—"
        rows.append(
            f'<tr><td><a href="{html.escape(r["url"])}">{html.escape(r["url"])}</a></td>'
            f'<td class="{cls}">{html.escape(r["status"])}</td><td>{load}</td>'
            f'<td>{r["blocked"]}</td><td>{r["crash_reports"]}'
            f'<div class="why">{html.escape(" | ".join(r.get("crash_reasons", [])))}</div></td><td>{img}</td></tr>'
        )
    page = f"""<!DOCTYPE html><html lang="pt-BR"><meta charset="utf-8"><title>Compatibilidade do Arara</title>
<style>body{{font:14px system-ui,sans-serif;margin:24px;color:#1d2129}}table{{border-collapse:collapse;width:100%}}
td,th{{border-bottom:1px solid #e1e4ea;padding:6px 10px;text-align:left;vertical-align:middle}}
.why{{color:#5d6573;font-size:12px;max-width:420px}}.ok{{color:#16803c;font-weight:600}}.bad{{color:#c0262d;font-weight:600}}img{{width:240px;border:1px solid #ddd}}</style>
<h1>Compatibilidade do Arara</h1>
<p>{ok} de {len(results)} sites ok ({100 * ok // max(1, len(results))}%). Gerado em {time.strftime("%d/%m/%Y %H:%M")}.</p>
<table><tr><th>Site</th><th>Estado</th><th>Carga</th><th>Bloqueados</th><th>Travamentos</th><th>Captura</th></tr>
{"".join(rows)}</table></html>"""
    (out / "index.html").write_text(page, encoding="utf-8")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("list", nargs="?", default="tests/compat/top-sites.txt")
    p.add_argument("--bin", default="target/release/arara")
    p.add_argument("--delay", type=float, default=12)
    p.add_argument("--timeout", type=float, default=60)
    p.add_argument("--out", default="target/compat")
    p.add_argument("--limit", type=int, default=0)
    args = p.parse_args()
    out = Path(args.out)
    shots = out / "shots"
    shutil.rmtree(shots, ignore_errors=True)
    shots.mkdir(parents=True)
    profile = out / "profile"
    sites = [l.strip() for l in Path(args.list).read_text().splitlines() if l.strip() and not l.startswith("#")]
    if args.limit:
        sites = sites[: args.limit]
    results = []
    for i, url in enumerate(sites):
        r = run_site(url, args, profile, shots, i)
        print(f"[{i + 1}/{len(sites)}] {r['status']:<15} {str(r['load_ms']) + ' ms':>9}  {url}", flush=True)
        results.append(r)
        (out / "results.json").write_text(json.dumps(results, indent=2, ensure_ascii=False))
        render(results, out)
    ok = sum(r["status"] == "ok" for r in results)
    print(f"{ok}/{len(results)} ok — relatório: {out / 'index.html'}")


if __name__ == "__main__":
    main()

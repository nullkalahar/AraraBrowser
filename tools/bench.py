#!/usr/bin/env python3
"""Bancada de desempenho: início a frio e carga de páginas locais.

Uso: source ./env.sh && python3 tools/bench.py [--bin target/release/arara] [--runs 7]
     [--baseline tests/bench/baseline.json] [--tolerance 0.15] [--save-baseline]

Mede, a partir das métricas `arara::metrics` do próprio navegador:
  - interface_pronta_ms: do início do processo até a interface pronta;
  - carga_ms: do início até a carga completa de cada página de tests/bench/ e
    tests/pages/ (local, sem rede, para resultados estáveis).
Relata mediana e p90. Com --baseline, falha (código 1) se alguma mediana
piorar mais que a tolerância. Resultados em target/bench/results.json.
"""

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
from pathlib import Path

ANSI = re.compile(r"\x1b\[[0-9;]*m")


def run_once(binary, url, delay):
    env = dict(os.environ, ARARA_LOG="warn,arara::metrics=info")
    shot = Path("target/bench/shot.png")
    cmd = [binary, "--no-restore", "--private", "--screenshot", str(shot), "--screenshot-delay", str(delay), url]
    out = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=120)
    log = ANSI.sub("", out.stdout + out.stderr)
    ui = re.search(r"interface_pronta_ms=(\d+)", log)
    load = re.search(r"carga_ms=(\d+)", log)
    return (int(ui.group(1)) if ui else None, int(load.group(1)) if load else None)


def summary(values):
    values = sorted(v for v in values if v is not None)
    if not values:
        return None
    p90 = values[min(len(values) - 1, int(round(0.9 * (len(values) - 1))))]
    return {"median": statistics.median(values), "p90": p90, "n": len(values)}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--bin", default="target/release/arara")
    p.add_argument("--runs", type=int, default=7)
    p.add_argument("--delay", type=float, default=3)
    p.add_argument("--baseline", default="tests/bench/baseline.json")
    p.add_argument("--tolerance", type=float, default=0.15)
    p.add_argument("--save-baseline", action="store_true")
    args = p.parse_args()
    Path("target/bench").mkdir(parents=True, exist_ok=True)
    pages = sorted(Path("tests/bench").glob("*.html")) + sorted(Path("tests/pages").glob("*.html"))
    results = {}
    startup = []
    for page in pages:
        url = page.resolve().as_uri()
        loads = []
        for _ in range(args.runs):
            ui, load = run_once(args.bin, url, args.delay)
            startup.append(ui)
            loads.append(load)
        results[f"carga_ms:{page}"] = summary(loads)
        print(f"{page}: {results[f'carga_ms:{page}']}", flush=True)
    results["interface_pronta_ms"] = summary(startup)
    print(f"interface_pronta_ms: {results['interface_pronta_ms']}")
    Path("target/bench/results.json").write_text(json.dumps(results, indent=2))

    baseline = Path(args.baseline)
    if args.save_baseline:
        baseline.write_text(json.dumps(results, indent=2) + "\n")
        print(f"linha de base salva em {baseline}")
        return 0
    if not baseline.exists():
        return 0
    base = json.loads(baseline.read_text())
    failed = False
    for key, cur in results.items():
        old = base.get(key)
        if not cur or not old:
            continue
        # Folga absoluta de 20 ms: medições muito curtas oscilam mais que 15%.
        limit = old["median"] * (1 + args.tolerance) + 20
        flag = "PIOROU" if cur["median"] > limit else "ok"
        failed |= flag != "ok"
        print(f"{flag:7} {key}: {old['median']} → {cur['median']} ms (limite {limit:.0f})")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

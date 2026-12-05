#!/usr/bin/env python3
"""Gera THIRD_PARTY_NOTICES: as licenças dos componentes do binário `arara`.

Uso: python3 -I tools/third_party_notices.py [--output ARQUIVO] [--check]

Lê `cargo metadata` (todas as plataformas, só dependências normais de
`arara-app`, que é o que vai no executável) e junta os arquivos de licença
de cada crate (LICENSE*, COPYING*, NOTICE*, `license-file`). Textos iguais
aparecem uma vez, com a lista de crates que os usam, como faz o cargo-about.

O arquivo vai para a raiz do repositório; o build.rs do arara-app o embute
em `arara://about/licencas` e os scripts de pacote o copiam. `--check` falha
se algum crate não tiver licença declarada.
"""

import argparse
import json
import os
import subprocess
import sys
from collections import defaultdict

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BINARY_PACKAGE = "arara-app"
PREFIXES = ("license", "licence", "copying", "notice", "unlicense", "copyright")
MAX_FILE = 256 * 1024


def metadata():
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked"],
        cwd=ROOT,
        check=True,
        capture_output=True,
    ).stdout
    return json.loads(out)


def shipped_packages(meta):
    """Pacotes alcançáveis de arara-app por dependências normais."""
    by_id = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    start = next(p["id"] for p in meta["packages"] if p["name"] == BINARY_PACKAGE)
    workspace = set(meta["workspace_members"])
    seen, stack = set(), [start]
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    return sorted(
        (by_id[p] for p in seen if p not in workspace),
        key=lambda p: (p["name"], p["version"]),
    )


def license_files(pkg):
    root = os.path.dirname(pkg["manifest_path"])
    found = []
    if pkg.get("license_file"):
        found.append(os.path.normpath(os.path.join(root, pkg["license_file"])))
    try:
        names = sorted(os.listdir(root))
    except OSError:
        names = []
    for name in names:
        path = os.path.join(root, name)
        if name.lower().startswith(PREFIXES) and os.path.isfile(path) and path not in found:
            found.append(path)
    texts = []
    for path in found:
        try:
            with open(path, "rb") as f:
                data = f.read(MAX_FILE)
        except OSError:
            continue
        text = data.decode("utf-8", "replace").replace("\r\n", "\n").strip()
        if text:
            texts.append((os.path.basename(path), text))
    return texts


def render(packages):
    users = defaultdict(list)  # texto -> [crate]
    titles = {}
    missing = []
    undeclared = []
    for pkg in packages:
        label = f"{pkg['name']} {pkg['version']}"
        expr = pkg.get("license") or ""
        if not expr and not pkg.get("license_file"):
            undeclared.append(label)
        texts = license_files(pkg)
        if not texts:
            missing.append(f"{label} — {expr or 'sem licença declarada'}")
        for name, text in texts:
            users[text].append(f"{label} ({expr or name})")
            titles.setdefault(text, name)

    lines = [
        "Arara — avisos de terceiros / third-party notices",
        "=" * 50,
        "",
        "O Arara é distribuído sob a Mozilla Public License 2.0 (arquivo LICENSE).",
        "Ele inclui os componentes abaixo, cada um sob a sua licença.",
        "Arara is distributed under the Mozilla Public License 2.0 (LICENSE file).",
        "It includes the components below, each under its own license.",
        "",
        f"Componentes / components: {len(packages)}",
        "",
    ]
    for text, crates in sorted(users.items(), key=lambda kv: kv[1][0].lower()):
        lines.append("-" * 78)
        lines.append(f"{titles[text]} — usado por / used by:")
        lines.extend(f"  {c}" for c in sorted(set(crates)))
        lines.append("")
        lines.append(text)
        lines.append("")
    if missing:
        lines.append("-" * 78)
        lines.append(
            "Sem arquivo de licença no pacote; vale o texto padrão SPDX da licença indicada "
            "(https://spdx.org/licenses/) / No license file in the package; the standard SPDX "
            "text of the stated license applies:"
        )
        lines.extend(f"  {m}" for m in missing)
        lines.append("")
    return "\n".join(lines), undeclared


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", default=os.path.join(ROOT, "THIRD_PARTY_NOTICES"))
    parser.add_argument("--check", action="store_true", help="falha se algum crate não declarar licença")
    args = parser.parse_args()
    packages = shipped_packages(metadata())
    text, undeclared = render(packages)
    with open(args.output, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    size = os.path.getsize(args.output)
    print(f"{args.output}: {len(packages)} componentes, {size // 1024} KB")
    if undeclared:
        print("sem licença declarada:", ", ".join(undeclared), file=sys.stderr)
        if args.check:
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

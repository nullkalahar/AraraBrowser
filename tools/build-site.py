#!/usr/bin/env python3
"""Gera a página de download a partir de um lançamento baixado.

    python3 -I tools/build-site.py <pasta-do-lançamento> <versão> <url-downloads> <saída.html>

A pasta precisa ter os pacotes e o SHA256SUMS do release.yml. Falha se faltar
algum pacote: a página nunca aponta para arquivo que não existe.
"""
import html
import sys
from pathlib import Path

TEMPLATE = Path(__file__).resolve().parent.parent / "packaging" / "site" / "index.html"


def main():
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    dist, version, base, out = Path(sys.argv[1]), sys.argv[2], sys.argv[3].rstrip("/"), Path(sys.argv[4])
    if not base.startswith("https://"):
        sys.exit("a url de downloads precisa ser https")
    sums = {}
    for line in (dist / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split(maxsplit=1)
        sums[name.lstrip("*")] = digest
    files = {
        "MAC_DMG": f"Arara-{version}-macos-aarch64.dmg",
        "WIN_ZIP": f"arara-{version}-windows-x64.zip",
        "LINUX_DEB": f"arara_{version}_amd64.deb",
        "LINUX_TGZ": f"arara-{version}-linux-x86_64.tar.gz",
    }
    page = TEMPLATE.read_text()
    for key, name in files.items():
        if name not in sums or not (dist / name).is_file():
            sys.exit(f"pacote ausente no lançamento: {name}")
        page = page.replace("{{%s}}" % key, html.escape(name))
        page = page.replace("{{%s_SHA}}" % key, sums[name])
    page = page.replace("{{VERSION}}", html.escape(version)).replace("{{BASE}}", html.escape(base))
    if "{{" in page:
        sys.exit("modelo com marcador sem valor")
    out.write_text(page)
    print(f"página: {out}")


if __name__ == "__main__":
    main()

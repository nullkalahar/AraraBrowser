#!/usr/bin/env python3
"""Copia o ícone do Arara no tamanho pedido, sem dependências externas.

O desenho é packaging/icons/arara.svg (estilo do ecossistema Arara); os PNGs
de cada tamanho são gerados por tools/render_icons.sh e ficam no repositório.
Uso: python3 tools/make_icon.py saida.png [tamanho]   (padrão: 1024)
"""
import os
import shutil
import sys

ICONS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "packaging", "icons")


def main(out, size):
    src = os.path.join(ICONS, f"arara-{size}.png")
    if not os.path.exists(src):
        have = sorted(int(n[6:-4]) for n in os.listdir(ICONS) if n.startswith("arara-") and n.endswith(".png"))
        raise SystemExit(f"sem ícone de {size} px (há: {have}); acrescente em tools/render_icons.sh")
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    shutil.copyfile(src, out)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "icon.png", int(sys.argv[2]) if len(sys.argv) > 2 else 1024)

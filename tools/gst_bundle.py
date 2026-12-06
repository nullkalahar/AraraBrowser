#!/usr/bin/env python3
"""Copia um GStreamer mínimo para dentro do pacote do Arara (ADR 0023).

Copia os plugins que o Servo carrega explicitamente (mesma lista do
`servo/gstreamer_plugin_lists`, abaixo) e o fecho das bibliotecas de que eles
e o binário dependem. Nada além disso: sem ferramentas, sem headers, sem os
plugins que o Servo não usa.

  macOS:   Arara.app/Contents/MacOS/lib/  (o Servo procura os plugins aí)
  Windows: ao lado do arara.exe           (idem)

Uso:
  python3 -I tools/gst_bundle.py --gst <prefixo do GStreamer> --bin <binário> --out <pasta>

<prefixo> é `.../GStreamer.framework/Versions/1.0` no macOS e a pasta que
contém bin/ e lib/ no Windows. Só biblioteca padrão; no macOS usa otool e
install_name_tool do Xcode.
"""
import argparse
import os
import shutil
import struct
import subprocess
import sys

# servo-0.8.0/gstreamer_plugin_lists/common.rs.in (+ macos/windows abaixo).
# Ao atualizar o Servo, conferir se a lista mudou.
COMMON = [
    "gstcoreelements", "gstnice",
    "gstapp", "gstaudioconvert", "gstaudioresample", "gstgio", "gstogg", "gstopengl",
    "gstopus", "gstplayback", "gsttheora", "gsttypefindfunctions", "gstvideoconvertscale",
    "gstvolume", "gstvorbis",
    "gstaudiofx", "gstaudioparsers", "gstautodetect", "gstdeinterlace", "gstid3demux",
    "gstinterleave", "gstisomp4", "gstmatroska", "gstrtp", "gstrtpmanager", "gstvideofilter",
    "gstvpx", "gstwavparse",
    "gstaudiobuffersplit", "gstdtls", "gstid3tag", "gstproxy", "gstvideoparsersbad",
    "gstwebrtc",
    "gstlibav",
]
MACOS = ["gstosxaudio", "gstosxvideo", "gstapplemedia"]
WINDOWS = ["gstwasapi"]


def log(msg):
    print(msg, file=sys.stderr)


# ---------------------------------------------------------------- macOS

def macho_deps(path):
    """Nomes das dependências @rpath/<nome> de um Mach-O (via otool -L)."""
    out = subprocess.run(["otool", "-L", path], check=True, capture_output=True, text=True).stdout
    deps = []
    for line in out.splitlines()[1:]:
        name = line.strip().split(" (", 1)[0]
        if name.startswith("@rpath/"):
            deps.append(name[len("@rpath/"):])
    return deps


def macho_rpaths(path):
    out = subprocess.run(["otool", "-l", path], check=True, capture_output=True, text=True).stdout
    rpaths, grab = [], False
    for line in out.splitlines():
        line = line.strip()
        if line == "cmd LC_RPATH":
            grab = True
        elif grab and line.startswith("path "):
            rpaths.append(line.split(" ", 1)[1].rsplit(" (offset", 1)[0])
            grab = False
    return rpaths


def macho_archs(path):
    out = subprocess.run(["lipo", "-archs", path], check=True, capture_output=True, text=True).stdout
    return out.split()


def copy_thin(src, dst, archs):
    """Copia `src` para `dst` só com as arquiteturas do binário do Arara."""
    have = macho_archs(src)
    if len(archs) == 1 and len(have) > 1 and archs[0] in have:
        subprocess.run(["lipo", src, "-thin", archs[0], "-output", dst], check=True)
    else:
        shutil.copy2(src, dst)
    os.chmod(dst, 0o755)


def bundle_macos(gst, binary, out):
    os.makedirs(out, exist_ok=True)
    archs = macho_archs(binary)
    libdir = os.path.join(gst, "lib")
    plugdir = os.path.join(libdir, "gstreamer-1.0")
    missing, queue = [], [binary]
    for p in COMMON + MACOS:
        src = os.path.join(plugdir, f"lib{p}.dylib")
        if os.path.exists(src):
            dst = os.path.join(out, os.path.basename(src))
            copy_thin(src, dst, archs)
            queue.append(dst)
        else:
            missing.append(p)
    # Fecho: os nomes de instalação são @rpath/<nome>; tudo que existir em
    # <gst>/lib vai para <out>, uma pasta só.
    seen = set()
    while queue:
        for name in macho_deps(queue.pop()):
            if name in seen:
                continue
            seen.add(name)
            src = os.path.join(libdir, name)
            dst = os.path.join(out, name)
            if os.path.exists(src) and not os.path.exists(dst):
                copy_thin(os.path.realpath(src), dst, archs)
                queue.append(dst)
    # Bibliotecas e plugins na mesma pasta: rpath = a própria pasta.
    for f in sorted(os.listdir(out)):
        path = os.path.join(out, f)
        if not f.endswith(".dylib"):
            continue
        for rp in macho_rpaths(path):
            subprocess.run(["install_name_tool", "-delete_rpath", rp, path], check=True,
                           stderr=subprocess.DEVNULL)
        subprocess.run(["install_name_tool", "-add_rpath", "@loader_path", path], check=True,
                       stderr=subprocess.DEVNULL)
    # Binário: tira rpaths absolutos da máquina de build e aponta para MacOS/lib.
    rel = os.path.relpath(out, os.path.dirname(binary))
    want = "@executable_path" if rel == "." else f"@executable_path/{rel}"
    for rp in macho_rpaths(binary):
        if rp.startswith("/"):
            subprocess.run(["install_name_tool", "-delete_rpath", rp, binary], check=True)
    if want not in macho_rpaths(binary):
        subprocess.run(["install_name_tool", "-add_rpath", want, binary], check=True)
    return missing


# ---------------------------------------------------------------- Windows

def pe_imports(path):
    """DLLs importadas por um PE (tabela de imports e de imports atrasados)."""
    with open(path, "rb") as fh:
        data = fh.read()
    if len(data) < 0x40:
        return []
    (pe,) = struct.unpack_from("<I", data, 0x3C)
    if data[pe:pe + 4] != b"PE\0\0":
        return []
    nsec, opt_size = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    opt = pe + 24
    magic = struct.unpack_from("<H", data, opt)[0]
    if magic == 0x20B:
        (image_base,) = struct.unpack_from("<Q", data, opt + 24)
    else:
        (image_base,) = struct.unpack_from("<I", data, opt + 28)
    dd = opt + (112 if magic == 0x20B else 96)
    sections = []
    sec = opt + opt_size
    for i in range(nsec):
        # Cabeçalho de seção: VirtualSize, VirtualAddress, SizeOfRawData, PointerToRawData.
        vsize, va, raw_size, raw = struct.unpack_from("<IIII", data, sec + i * 40 + 8)
        sections.append((va, vsize, raw_size, raw))

    def off(rva):
        # Só o que está no arquivo: a parte virtual além de SizeOfRawData
        # (zeros na memória) não tem bytes para ler.
        for va, vsize, raw_size, raw in sections:
            if va <= rva < va + max(vsize, raw_size) and rva - va < raw_size:
                return rva - va + raw
        return None

    def cstr(o):
        end = data.find(b"\0", o)
        if end < 0:
            return None
        return data[o:end].decode("ascii", "replace")

    names = []
    # (diretório, tamanho do descritor, posição do nome, é de imports atrasados)
    for index, stride, name_at, delayed in ((1, 20, 12, False), (13, 32, 4, True)):
        rva, size = struct.unpack_from("<II", data, dd + index * 8)
        o = off(rva) if rva else None
        while o is not None and o + stride <= len(data):
            name_rva = struct.unpack_from("<I", data, o + name_at)[0]
            if name_rva == 0:
                break
            # Descritor de imports atrasados no formato antigo (atributo 0):
            # o nome vem como endereço virtual, não RVA.
            if delayed and not struct.unpack_from("<I", data, o)[0] & 1:
                name_rva -= image_base
            no = off(name_rva) if name_rva > 0 else None
            if no is not None:
                name = cstr(no)
                if name:
                    names.append(name)
            o += stride
    return names


def bundle_windows(gst, binary, out):
    if not any(d.lower().startswith("gstreamer-1.0") for d in pe_imports(binary)):
        print("binário sem mídia (não importa o GStreamer): nada a empacotar")
        sys.exit(0)
    os.makedirs(out, exist_ok=True)
    bindir = os.path.join(gst, "bin")
    plugdir = os.path.join(gst, "lib", "gstreamer-1.0")
    available = {f.lower(): os.path.join(bindir, f) for f in os.listdir(bindir) if f.lower().endswith(".dll")}
    missing, queue = [], [binary]
    for p in COMMON + WINDOWS:
        src = os.path.join(plugdir, f"{p}.dll")
        if os.path.exists(src):
            dst = os.path.join(out, f"{p}.dll")
            shutil.copy2(src, dst)
            queue.append(dst)
        else:
            missing.append(p)
    seen = set()
    while queue:
        for dll in pe_imports(queue.pop()):
            key = dll.lower()
            if key in seen or key not in available:
                continue  # DLL do sistema (kernel32, ucrt...) ou já copiada.
            seen.add(key)
            dst = os.path.join(out, os.path.basename(available[key]))
            shutil.copy2(available[key], dst)
            queue.append(dst)
    return missing


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--gst", required=True, help="prefixo do GStreamer")
    ap.add_argument("--bin", required=True, help="binário do Arara já copiado para o pacote")
    ap.add_argument("--out", required=True, help="pasta de destino das bibliotecas")
    args = ap.parse_args()
    if sys.platform == "darwin":
        missing = bundle_macos(args.gst, args.bin, args.out)
    elif sys.platform == "win32":
        missing = bundle_windows(args.gst, args.bin, args.out)
    else:
        sys.exit("Linux usa o GStreamer do sistema; nada a empacotar")
    if missing:
        # O Servo cai no registro padrão do GStreamer se algum faltar; avisar
        # basta, mas os decodificadores essenciais têm de estar lá.
        log("aviso: plugins ausentes no GStreamer de origem: " + ", ".join(missing))
        essential = {"gstcoreelements", "gstplayback", "gstisomp4", "gstmatroska", "gstvpx",
                     "gstopus", "gstlibav", "gsttypefindfunctions", "gstapp"}
        if essential & set(missing):
            sys.exit("faltam plugins essenciais: " + ", ".join(sorted(essential & set(missing))))
    total = sum(os.path.getsize(os.path.join(args.out, f)) for f in os.listdir(args.out)
                if os.path.isfile(os.path.join(args.out, f)))
    print(f"GStreamer empacotado: {len(os.listdir(args.out))} arquivos, {total / 1e6:.1f} MB em {args.out}")


if __name__ == "__main__":
    main()

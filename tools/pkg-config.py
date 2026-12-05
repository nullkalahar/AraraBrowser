#!/usr/bin/env -S python3 -I
"""pkg-config mínimo para compilar com o GStreamer extraído no macOS (ADR 0017).

O framework oficial do GStreamer não traz pkg-config, e o ambiente do Arara
não usa Homebrew. Isto cobre só o que as crates `pkg-config`/`system-deps`
pedem: `--libs`, `--cflags`, `--modversion`, `--variable=X`, `--exists`,
restrições de versão (`nome >= 1.2`) e `Requires` (recursivo). Ligação
dinâmica apenas: `--static` e `Requires.private`/`Libs.private` são ignorados.
`tools/gstreamer.sh --env` aponta PKG_CONFIG para cá quando não há outro.
"""
import os
import re
import sys

VAR = re.compile(r"\$\{([A-Za-z0-9_.]+)\}")


def find_pc(name):
    for d in os.environ.get("PKG_CONFIG_PATH", "").split(os.pathsep) + \
            os.environ.get("PKG_CONFIG_LIBDIR", "").split(os.pathsep):
        if d and os.path.isfile(os.path.join(d, name + ".pc")):
            return os.path.join(d, name + ".pc")
    return None


def parse(name, cache={}):
    if name in cache:
        return cache[name]
    path = find_pc(name)
    if path is None:
        raise LookupError(f"Package {name} was not found in the pkg-config search path.")
    variables = {"pcfiledir": os.path.dirname(path)}
    fields = {}

    def expand(value):
        for _ in range(20):
            new = VAR.sub(lambda m: variables.get(m.group(1), ""), value)
            if new == value:
                break
            value = new
        return value

    with open(path, encoding="utf-8") as fh:
        for raw in fh:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            m = re.match(r"^([A-Za-z0-9_.]+)\s*=\s*(.*)$", line)
            if m and ":" not in line.split("=", 1)[0]:
                variables[m.group(1)] = expand(m.group(2).strip())
                continue
            m = re.match(r"^([A-Za-z0-9_.]+)\s*:\s*(.*)$", line)
            if m:
                fields[m.group(1)] = expand(m.group(2).strip())
    cache[name] = (variables, fields)
    return cache[name]


def vkey(v):
    return [int(p) if p.isdigit() else p for p in re.split(r"[.\-]", v)]


def check(version, op, want):
    a, b = vkey(version), vkey(want)
    return {">=": a >= b, ">": a > b, "<=": a <= b, "<": a < b, "=": a == b, "!=": a != b}[op]


def requires(spec):
    """'a >= 1, b' -> [('a', '>=', '1'), ('b', None, None)]"""
    out, toks = [], spec.replace(",", " ").split()
    i = 0
    while i < len(toks):
        name = toks[i]
        if i + 2 < len(toks) and toks[i + 1] in (">=", ">", "<=", "<", "=", "!="):
            out.append((name, toks[i + 1], toks[i + 2]))
            i += 3
        else:
            out.append((name, None, None))
            i += 1
    return out


def collect(name, field, seen):
    if name in seen:
        return []
    seen.add(name)
    _, fields = parse(name)
    flags = []
    for dep, _, _ in requires(fields.get("Requires", "")):
        flags += collect(dep, field, seen)
    return fields.get(field, "").split() + flags


def dedup(flags):
    """Tira -I, -L e -l repetidos; o resto (ex.: pares -framework X) fica."""
    out = []
    for f in flags:
        if f[:2] in ("-I", "-L", "-l") and f in out:
            continue
        out.append(f)
    return out


def main(argv):
    opts = [a for a in argv if a.startswith("--")]
    rest = [a for a in argv if not a.startswith("--")]
    if "--version" in opts:
        print("0.29.2")
        return 0
    # Pacotes e restrições: "nome" ou "nome >= versão" (em um só argumento).
    pkgs = []
    for arg in rest:
        pkgs += requires(arg)
    names = []
    try:
        for name, op, want in pkgs:
            variables, fields = parse(name)
            if op and not check(fields.get("Version", "0"), op, want):
                raise LookupError(f"Requested '{name} {op} {want}' but version of {name} is "
                                  f"{fields.get('Version')}")
            if name not in names:
                names.append(name)
    except LookupError as e:
        if "--print-errors" in opts or "--exists" not in opts:
            print(e, file=sys.stderr)
        return 1
    if "--exists" in opts:
        return 0
    for o in opts:
        if o.startswith("--variable="):
            print(parse(names[0])[0].get(o.split("=", 1)[1], ""))
            return 0
    if "--modversion" in opts:
        for n in names:
            print(parse(n)[1].get("Version", ""))
        return 0
    flags = []
    if "--cflags" in opts:
        seen = set()
        for n in names:
            flags += collect(n, "Cflags", seen)
    if "--libs" in opts:
        seen = set()
        for n in names:
            flags += collect(n, "Libs", seen)
    print(" ".join(dedup(flags)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

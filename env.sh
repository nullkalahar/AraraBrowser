# Arara Browser — ambiente de desenvolvimento.
# Uso: source ./env.sh
# Mantém toolchain, caches, temporários e builds dentro deste volume,
# sem ocupar espaço no disco do sistema.
ARARA_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-${(%):-%x}}")" && pwd)"
export ARARA_ROOT
export RUSTUP_HOME="$ARARA_ROOT/.toolchain/rustup"
export CARGO_HOME="$ARARA_ROOT/.toolchain/cargo"
export CARGO_TARGET_DIR="$ARARA_ROOT/target"
export TMPDIR="$ARARA_ROOT/.toolchain/tmp/"
export XDG_CACHE_HOME="$ARARA_ROOT/.toolchain/cache"
export UV_CACHE_DIR="$ARARA_ROOT/.toolchain/cache/uv"
export PIP_CACHE_DIR="$ARARA_ROOT/.toolchain/cache/pip"
export SCCACHE_DIR="$ARARA_ROOT/.toolchain/cache/sccache"
export HOMEBREW_CACHE="$ARARA_ROOT/.toolchain/cache/homebrew"
export PATH="$CARGO_HOME/bin:$ARARA_ROOT/.toolchain/bin:$PATH"
# Perfis de desenvolvimento ficam no volume do projeto.
export ARARA_PROFILE_DIR="$ARARA_ROOT/.toolchain/profiles"

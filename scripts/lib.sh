# Shared setup for the shell scripts: `source "$(dirname -- "${BASH_SOURCE[0]}")/lib.sh"`.
# Sets `repository_root`, puts Cargo's binaries on PATH, and loads the pinned
# tool versions. It does not change the working directory.

repository_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ -d "$HOME/.cargo/bin" ]]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi
# shellcheck source=../.config/tool-versions.env
source "$repository_root/.config/tool-versions.env"

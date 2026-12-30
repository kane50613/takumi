#!/usr/bin/env bash
# build-profiled.sh <target> [cargo arguments]: replaces the ordinary binding in takumi-napi with
# one that is optimized for a render profile of this checkout. A failure leaves the ordinary one.
# Run it in takumi-napi. The profile lives as long as the build, so no stale one can exist.
set -euo pipefail

target=$1
shift
case "$target" in
  # The suffix is the glibc version zig links against.
  *-linux-gnu) build=(--target "$target.2.17" -x) ;;
  *-linux-musl) build=(--target "$target" -x) ;;
  *) build=(--target "$target") ;;
esac

# rustc and link.exe cannot read the paths of Git Bash.
native() {
  if command -v cygpath >/dev/null; then
    cygpath -m "$1"
  else
    echo "$1"
  fi
}
rustlib="$(native "$(rustc --print sysroot)")/lib/rustlib"
host=$(rustc -vV | sed -n 's/^host: //p')
runtime=("$rustlib/$target/lib"/libprofiler_builtins-*.rlib)
profile=$(native "$(mktemp -d)")
trap 'rm -rf "$profile"' EXIT
# Node writes the profile's counters when it exits, Bun does not.
draw() (
  cd ..
  case "$target" in
    *-linux-musl)
      docker run --rm -e LLVM_PROFILE_FILE -v "$PWD:$PWD:ro" -v "$profile:$profile" -w "$PWD" \
        node:24-alpine node .github/scripts/train-native.cjs "$@"
      ;;
    *) node .github/scripts/train-native.cjs "$@" ;;
  esac
)

# Outside the cached target directory, since the profile's path changes the hash of every crate.
export CARGO_TARGET_DIR="$profile/target"
svg='profile.release.package.takumi-svg.opt-level="s"'

# zigbuild runs zig as a Python module. rustc asks for the runtime with a separate `-u`, which zig cannot parse.
cat >"$profile/python" <<'ZIG'
#!/usr/bin/env bash
args=()
for arg; do
  case "$arg" in
    -u) ;;
    __llvm_profile_runtime) args+=("-Wl,-u,$arg") ;;
    *) args+=("$arg") ;;
  esac
done
exec python3 "${args[@]}"
ZIG
chmod +x "$profile/python"

# Linking the runtime directly keeps rustc from injecting a second copy of core.
CARGO_ZIGBUILD_PYTHON_PATH="$profile/python" \
  RUSTFLAGS="$RUSTFLAGS -Cprofile-generate=$profile -Zno-profiler-runtime -Clink-arg=${runtime[0]}" \
  bun run build "${build[@]}" --output-dir "$profile" "$@" --config "$svg"

LLVM_PROFILE_FILE="$profile/%p.profraw" draw "$profile"/core.*.node
"$rustlib/$host/bin/llvm-profdata" merge "$profile"/*.profraw -o "$profile/train.profdata"

# Code that runs often is still inlined at these limits, and the rest is shared.
RUSTFLAGS="$RUSTFLAGS -Cprofile-use=$profile/train.profdata -Cllvm-args=--inline-threshold=75 -Cllvm-args=--inlinehint-threshold=100" \
  bun run build "${build[@]}" --output-dir "$profile/out" "$@" --config "$svg"

# Both bindings have to draw the training scenes to the same bytes.
ordinary=("$PWD"/core.*.node)
draw "$profile"/out/core.*.node "$(native "${ordinary[0]}")"
mv "$profile"/out/core.*.node .

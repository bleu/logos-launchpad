#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"

check_rejected() {
  local output
  if output="$(bash "$root/verify/demo-standalone.sh" 2>&1)"; then
    printf 'invalid LEZ source accepted\n' >&2
    exit 1
  fi
  [[ "$output" == *"$1"* ]] || { printf '%s\n' "$output" >&2; exit 1; }
}

unset LEZ_SRC LEZ_STANDALONE_CACHE_HIT
check_rejected 'set LEZ_SRC to a checkout at'
export LEZ_SRC="$root"
check_rejected 'LEZ_SRC must be at'

fixture="$(mktemp -d "${TMPDIR:-/tmp}/standalone-test.XXXXXXXX")"
trap 'rm -rf -- "$fixture"' EXIT
binaries="$fixture/target/standalone/lez/debug"
mkdir -p "$fixture/verify" "$fixture/bin" "$fixture/lez/lez/sequencer/service/networks" "$binaries"
cp "$root/verify/demo-standalone.sh" "$root/verify/actor-tools.env" "$fixture/verify/"
source "$fixture/verify/actor-tools.env"
export ACTOR_LEZ_REV
printf '{}\n' > "$fixture/lez/lez/sequencer/service/networks/local.json"

cat > "$fixture/bin/git" <<'EOF'
#!/usr/bin/env bash
case "${3:-}" in
  rev-parse) printf '%s\n' "${FIXTURE_LEZ_REV:-$ACTOR_LEZ_REV}" ;;
  diff) exit 0 ;;
  *) printf 'fixture revision\n' ;;
esac
EOF
cat > "$fixture/verify/check-builds.sh" <<'EOF'
#!/usr/bin/env bash
printf 'Fixture preflight\n'
exit "${FIXTURE_PREFLIGHT_STATUS:-0}"
EOF
cat > "$fixture/bin/cargo" <<'EOF'
#!/usr/bin/env bash
printf 'Fixture Cargo: %s\n' "$*"
exit 71
EOF
for tool in curl jq python3; do
  printf '#!/usr/bin/env bash\nprintf "12345\\n"\n' > "$fixture/bin/$tool"
done
cat > "$binaries/sequencer_service" <<'EOF'
#!/usr/bin/env bash
printf 'Fixture sequencer: %s\n' "$1"
exit 72
EOF
cp "$binaries/sequencer_service" "$binaries/wallet"
chmod +x "$fixture/bin/"* "$binaries/"*

check_path() {
  local expected_status="$1" expected_output="$2" output status=0
  shift 2
  output="$(env PATH="$fixture/bin:$PATH" LEZ_SRC="$fixture/lez" RISC0_SERVER_PATH=/dev/null \
    "$@" bash "$fixture/verify/demo-standalone.sh" 2>&1)" || status=$?
  if [[ "$status" != "$expected_status" || "$output" != *"$expected_output"* ]]; then
    printf 'Expected status %s and %s, got status %s:\n%s\n' "$expected_status" "$expected_output" "$status" "$output" >&2
    exit 1
  fi
}

check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=false LEZ_STANDALONE_CACHE_HIT=true
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=false
check_path 72 'Fixture sequencer: setup' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true
check_path 73 'Fixture preflight' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true FIXTURE_PREFLIGHT_STATUS=73
check_path 1 'LEZ_SRC must be at' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true FIXTURE_LEZ_REV=wrong
rm "$binaries/wallet"
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true
ln -s sequencer_service "$binaries/wallet"
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true

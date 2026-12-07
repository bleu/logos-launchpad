#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
repo="$scratch/repo"
state="$repo/.local/launchpad"
config="$state/public-deploy.json"
export network="$scratch/network"
export PATH="$scratch/bin:$PATH"
mkdir -p "$repo/scripts" "$repo/verify/fixtures" "$repo/crates/curve-core/tests/fixtures" "$state" "$network" "$scratch/bin"
cp "$root/scripts/public-deploy.sh" "$repo/scripts/"
cp "$root/verify/"{actor-tools.env,token-ata-guests.env} "$repo/verify/"
cp "$root/verify/fixtures/"*-program-account.hex "$repo/verify/fixtures/"
cp "$root/crates/curve-core/tests/fixtures/emergency-authority.hex" "$repo/crates/curve-core/tests/fixtures/"
printf '#!/bin/bash\n[[ "$#" = 0 || "$*" = --tools ]]\n' > "$repo/verify/check-pins.sh"

python3 - "$config" "$network" <<'PY'
import json
import pathlib
import sys

alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
def encode(n):
    encoded = ""
    while n:
        n, remainder = divmod(n, 58)
        encoded = alphabet[remainder] + encoded
    return encoded

network = pathlib.Path(sys.argv[2])
config = dict(endpoint="https://rpc.example.test", zone="ab" * 32,
              wallet_home=str(network / "no-wallet"))
for i, name in enumerate(("payer", "token", "ata", "authority", "emergency_authority", "factory", "curve", "lbp"), 1):
    config[name] = encode(i << 248)
(network / "target.json").write_text(json.dumps(config))
pathlib.Path(sys.argv[1]).write_text(json.dumps(config))
PY

# Only the stub helper can simulate RPC or a write.
cat > "$scratch/bin/deploy_local_guest" <<'PY'
#!/usr/bin/env python3
import json
import os
import pathlib
import sys

network = pathlib.Path(os.environ["network"])
if sys.argv[1:] == ["--help"]:
    print("Options:" if (network / "old-helper").exists() else "Options: --attempt-dir <PATH>")
    sys.exit(0)
config = json.loads((network / "target.json").read_text())
path = pathlib.Path(sys.argv[1])
name = path.stem.replace("compat_authority", "authority")
kind = {"token": "token", "ata": "ata", "authority": "other"}.get(name, "launchpad")
args = sys.argv[2:]
check = "--check-only" in args
legacy_resume = "--resume-from" in args
journal_resume = "--resume-upload" in args
resume = legacy_resume or journal_resume

def value(flag):
    return args[args.index(flag) + 1]

def record(event):
    with (network / "trace").open("a") as trace:
        print(event, file=trace)

assert value("--kind") == kind
assert value("--test-wallet-home") == config["wallet_home"]
assert value("--payer") == config["payer"]
assert value("--public-endpoint") == config["endpoint"]
assert path.read_text().strip() == path.name
assert "RISC0_DEV_MODE" not in os.environ
assert os.environ["SUPPRESS_VERBOSE_PRINTS"] == "1"
if kind in ("token", "ata"):
    assert "--header" not in args
else:
    assert value("--header") == config[name]

mode = "resume-upload " if journal_resume else "resume " if legacy_resume else ""
record(f"{'check' if check else 'write'} {mode}{name}")
if (network / "wrong-zone").exists() or value("--expected-zone") != config["zone"]:
    sys.exit("getZoneId did not return --expected-zone")

role_pin = (network / "role-pin").read_text().strip()
if kind == "launchpad":
    assert role_pin == config["authority"]
    for dep, filename in (("token", "token.bin"), ("ata", "ata.bin"), ("authority", "compat_authority.bin")):
        guest = pathlib.Path(value(f"--{dep}-guest"))
        assert guest.parent == path.parent and guest.read_text().strip() == filename
        if not (network / f"installed-{dep}").exists() or (network / f"mismatch-{dep}").exists():
            sys.exit(f"{dep} is not the expected immutable dependency")
if (network / f"mismatch-{name}").exists():
    sys.exit(f"image mismatch: {name}")
header = network / f"installed-{name}"
state = path.parent.parent
marker = state / "attempts" / config["zone"] / config[name]
if legacy_resume:
    assert kind == "token"
    if not header.exists() and value("--resume-from") != (network / "receipt").read_text().strip():
        sys.exit("no matching Token receipt")
if journal_resume:
    assert kind == "launchpad" and not legacy_resume and "--attempt-dir" not in args
    assert pathlib.Path(value("--resume-upload")) == marker
    assert (marker / "upload" / "hashes").read_text() == f"signed upload {name}\n"
    assert "# Updated host helper" in pathlib.Path(__file__).read_text()
    if not header.exists() and (network / f"no-evidence-{name}").exists():
        sys.exit("missing signed segment evidence")
    if header.exists() and (network / f"wrong-link-{name}").exists():
        sys.exit("installed header has the wrong first-segment link")
    print("reusable_segments=2")
if check:
    assert "--attempt-dir" not in args
    balance = (network / "balance").read_text().strip()
    print(f"deployment_status={'installed' if header.exists() else 'missing'}")
    print(f"payer_balance={balance}\nrole_authority_pin={role_pin}\nprogram_account={config[name]}\nimage_id=[1]")
else:
    assert not header.exists()
    if not journal_resume:
        assert pathlib.Path(value("--attempt-dir")) == marker
    original = (marker / "bundle").read_text().strip()
    if resume:
        stage = "launchpad" if journal_resume else "dependencies"
        assert (state / f"{stage}.current").read_text().strip() == path.parent.name
        assert original != path.parent.name
        if legacy_resume:
            assert not (marker / "upload").exists()
        journal = marker / "recovery"
    else:
        assert original == path.parent.name
        journal = marker / "upload"
    journal.mkdir()
    (journal / "hashes").write_text(f"signed {'recovery' if resume else 'upload'} {name}\n")
    if (network / f"partial-{name}").exists():
        sys.exit("upload interrupted")
    if not (network / f"no-header-{name}").exists():
        header.touch()
PY
cat > "$scratch/bin/cargo" <<'SH'
#!/bin/bash
set -eu
[[ " $* " = *' +1.98.1 build --release --locked '* ]]
[[ "$RISC0_BUILD_LOCKED" = 1 ]]
[[ "${LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT:0:2}" = 02 ]]
[[ "${LAUNCHPAD_ATA_PROGRAM_ACCOUNT:0:2}" = 03 ]]
[[ "${CURVE_EMERGENCY_AUTHORITY:0:2}" = 05 ]]
[[ "${LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT:0:2}" = 06 ]]
[[ -z "${LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT:-}" ]]
guest() {
  mkdir -p "${1%/*}"
  printf '%s\n' "${1##*/}" > "$1"
}
case " $* " in
  *' --example deploy_local_guest '*)
    mkdir -p target/release/examples
    cp "${0%/*}/deploy_local_guest" target/release/examples/
    if [ -f "$network/updated-helper" ]; then
      printf '\n# Updated host helper\n' >> target/release/examples/deploy_local_guest
    fi
    ;;
  *' --manifest-path third-party/lez-programs/Cargo.toml -p token-methods -p ata-methods '*)
    for name in token ata; do
      guest "third-party/lez-programs/target/riscv-guest/$name-methods/$name-guest/riscv32im-risc0-zkvm-elf/release/$name.bin"
    done
    ;;
  *' --manifest-path packages/lez-compat/methods/Cargo.toml '*)
    guest packages/lez-compat/methods/target/riscv-guest/lez-compat-methods/lez-compat-guests/riscv32im-risc0-zkvm-elf/release/compat_authority.bin
    ;;
  *' --manifest-path methods/Cargo.toml '*)
    for name in factory curve lbp; do
      guest "methods/target/riscv-guest/launchpad_methods/launchpad_programs/riscv32im-risc0-zkvm-elf/release/$name.bin"
    done
    ;;
  *) exit 1 ;;
esac
printf 'build %s\n' "$*" >> "$network/trace"
SH
chmod +x "$scratch/bin/"*

run() { bash "$repo/scripts/public-deploy.sh" "$@" > "$scratch/output" 2>&1; }
fail() { printf '%s\n' "$*" "$(< "$scratch/output")" "$(< "$network/trace")" >&2; exit 1; }
pass_run() { run "$@" || fail "expected success: $*"; }
fail_run() {
  local message="$1"
  shift
  if run "$@"; then fail "expected failure: $*"; fi
  grep -Fq "$message" "$scratch/output" || fail "missing error: $message"
}
no_writes() { if grep -q '^write ' "$network/trace"; then fail 'unexpected write'; fi; }
no_builds() { if grep -q '^build ' "$network/trace"; then fail 'unexpected build'; fi; }
set_role_pin() {
  python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["authority"])' "$config" > "$network/role-pin"
}
reset() {
  rm -rf -- "$state/attempts"
  find "$network" -type f ! -name target.json -delete
  cp "$network/target.json" "$config"
  printf '100\n' > "$network/balance"
  printf 'wrong-pin\n' > "$network/role-pin"
  : > "$network/trace"
}

reset
hash='1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef'
fail_run 'usage:' resume ata "$hash"
fail_run 'usage:' resume token
fail_run 'hash must be 64 hex digits' resume token invalid
fail_run 'no prior Token attempt' resume token "$hash"
[ ! -s "$network/trace" ] || fail 'invalid recovery reached the build or helper'

pass_run prepare
no_writes
: > "$network/trace"
touch "$network/old-helper"
fail_run 'prepared helper is too old' deploy
no_writes
[ ! -e "$state/attempts" ] || fail 'old helper claimed an attempt'
rm "$network/old-helper"
: > "$network/trace"
touch "$network/installed-ata"
pass_run deploy
no_builds
expected=$(printf '%s\n' 'check token' 'check ata' 'check authority' 'check token' 'write token' 'check token' 'check ata' 'check authority' 'write authority' 'check authority')
[ "$(< "$network/trace")" = "$expected" ] || fail 'unexpected deployment order'
: > "$network/trace"
pass_run deploy
no_writes

reset
pass_run prepare
: > "$network/trace"
touch "$network/mismatch-authority"
fail_run 'image mismatch: authority' deploy
no_writes
rm "$network/mismatch-authority"
touch "$network/wrong-zone"
fail_run 'getZoneId did not return --expected-zone' deploy
no_writes
rm "$network/wrong-zone"
printf '0\n' > "$network/balance"
fail_run 'payer has no native test funds' deploy
no_writes
for name in token ata authority; do touch "$network/installed-$name"; done
pass_run deploy
no_writes
printf '\n' >> "$config"
fail_run 'settings changed' deploy
cp "$network/target.json" "$config"
printf 'different\n' >> "$state/$(< "$state/dependencies.current")/token.bin"
fail_run 'prepared dependencies files changed' deploy
no_writes

reset
pass_run prepare
touch "$network/partial-token"
fail_run 'upload interrupted' deploy
: > "$network/trace"
fail_run 'absent after a prior attempt' deploy
no_writes
python3 - "$config" <<'PY'
import json
import pathlib
import sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["zone"] = data["zone"].upper()
path.write_text(json.dumps(data))
PY
fail_run 'absent after a prior attempt' prepare
no_writes
cp "$network/target.json" "$config"
touch "$network/installed-token"
pass_run deploy
if grep -q '^write token$' "$network/trace"; then fail 'rewrote an installed header'; fi

reset
pass_run prepare
touch "$network/no-header-token"
fail_run 'header is still absent' deploy
: > "$network/trace"
fail_run 'absent after a prior attempt' deploy
no_writes

reset
pass_run prepare
fail_run 'compiled Role Authority pin' prepare launchpad
set_role_pin
fail_run 'deploy Token before preparing launchpad' prepare launchpad
for name in token ata authority; do touch "$network/installed-$name"; done
: > "$network/trace"
pass_run prepare launchpad
no_writes
: > "$network/trace"
touch "$network/mismatch-ata"
fail_run 'ata is not the expected immutable dependency' deploy launchpad
no_writes
rm "$network/mismatch-ata"
pass_run deploy launchpad
no_builds
[ "$(grep '^write ' "$network/trace")" = "$(printf '%s\n' 'write factory' 'write curve' 'write lbp')" ] || fail 'unexpected application writes'

reset
for bad in fixture duplicate malformed; do
  python3 - "$config" "$bad" <<'PY'
import json
import pathlib
import sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["token"] = {"fixture": "1yA7NranMkFXz98a4HUE7EFM8DXibcwfERfyXeMCW1u",
                 "duplicate": data["ata"], "malformed": "2" * 32}[sys.argv[2]]
path.write_text(json.dumps(data))
PY
  case "$bad" in
    fixture) fail_run 'local fixture accounts cannot be used' prepare ;;
    duplicate) fail_run 'accounts must be different' prepare ;;
    malformed) fail_run 'use a nonzero 32-byte base58 account ID' prepare ;;
  esac
  cp "$network/target.json" "$config"
  [ ! -s "$network/trace" ] || fail 'invalid settings reached the build or helper'
done

token_marker="$state/attempts/$(python3 -c 'import json, sys; data = json.load(open(sys.argv[1])); print(data["zone"] + "/" + data["token"])' "$network/target.json")"
legacy_attempt() {
  reset
  pass_run prepare
  original_name="$(< "$state/dependencies.current")"
  original="$state/$original_name"
  mkdir -p "$token_marker"
  printf '%s\n' "$original_name" > "$token_marker/bundle"
  printf '%s\n' "$hash" > "$network/receipt"
  touch "$network/updated-helper"
  : > "$network/trace"
}

legacy_attempt
cp -R "$original" "$scratch/original"
pass_run resume token "$hash"
expected=$(printf '%s\n' 'build +1.98.1 build --release --locked -p launchpad-cli --example deploy_local_guest' 'check resume token' 'write resume token' 'check resume token')
[ "$(< "$network/trace")" = "$expected" ] || fail 'unexpected recovery order or build'
refreshed="$state/$(< "$state/dependencies.current")"
[ "$original" != "$refreshed" ] || fail 'recovery did not publish a new bundle'
diff -r "$scratch/original" "$original" || fail 'recovery changed the original bundle'
[ "$(< "$token_marker/bundle")" = "$original_name" ] || fail 'recovery changed the original attempt'
[ "$(< "$token_marker/recovery/hashes")" = 'signed recovery token' ] || fail 'missing recovery journal'
for file in settings.json token.bin ata.bin compat_authority.bin; do
  cmp -s "$refreshed/$file" "$original/$file" || fail "recovery changed $file"
done
if cmp -s "$refreshed/deploy_local_guest" "$original/deploy_local_guest"; then fail 'host helper was not refreshed'; fi
: > "$network/trace"
pass_run deploy
no_builds
[ "$(grep '^write ' "$network/trace")" = "$(printf '%s\n' 'write ata' 'write authority')" ] || fail 'unexpected writes after recovery'

legacy_attempt
bad_hash='abcdef1234567890abcdef1234567890abcdef1234567890abcdef1234567890'
fail_run 'no matching Token receipt' resume token "$bad_hash"
touch "$network/mismatch-token"
fail_run 'image mismatch: token' resume token "$hash"
rm "$network/mismatch-token"
printf '0\n' > "$network/balance"
fail_run 'payer has no native test funds' resume token "$hash"
no_writes
[ "$(< "$state/dependencies.current")" = "$original_name" ] || fail 'failed preflight replaced the current bundle'
[ ! -e "$token_marker/recovery" ] || fail 'failed preflight claimed a recovery'

legacy_attempt
touch "$network/partial-token"
fail_run 'Token recovery stopped' resume token "$hash"
[ "$(grep '^write ' "$network/trace")" = 'write resume token' ] || fail 'interrupted recovery attempted extra writes'
[ "$(< "$token_marker/bundle")" = "$original_name" ] || fail 'failed recovery changed the original attempt'
cp -R "$token_marker/recovery" "$scratch/recovery"
: > "$network/trace"
fail_run 'Token recovery already attempted' resume token "$hash"
no_writes
no_builds
diff -r "$scratch/recovery" "$token_marker/recovery" || fail 'repeat command changed the recovery journal'

touch "$network/installed-token"
printf '0\n' > "$network/balance"
: > "$network/trace"
pass_run resume token "$bad_hash"
grep -Fq 'Token: installed' "$scratch/output" || fail 'matching header was not reused'
[ "$(< "$network/trace")" = 'check resume token' ] || fail 'installed Token did not stop recovery after the check'
diff -r "$scratch/recovery" "$token_marker/recovery" || fail 'no-op recovery changed the journal'

legacy_attempt
mkdir "$token_marker/upload"
fail_run 'Token resume is only for legacy uploads' resume token "$hash"
no_writes
[ ! -e "$token_marker/recovery" ] || fail 'journaled upload received a recovery attempt'
[ "$(< "$state/dependencies.current")" = "$original_name" ] || fail 'journaled upload replaced the current bundle'

touch "$network/installed-token"
: > "$network/trace"
pass_run resume token "$bad_hash"
grep -Fq 'Token: installed' "$scratch/output" || fail 'matching header from a journaled upload was not reused'
no_writes
[ ! -e "$token_marker/recovery" ] || fail 'no-op claimed a recovery'

legacy_attempt
printf '\n' >> "$config"
fail_run 'settings changed since the Token attempt' resume token "$hash"
[ ! -s "$network/trace" ] || fail 'changed settings reached the build or helper'
cp "$network/target.json" "$config"
printf 'edited\n' >> "$original/token.bin"
fail_run 'prepared dependencies files changed' resume token "$hash"
[ ! -s "$network/trace" ] || fail 'changed attempt bundle reached the build or helper'

legacy_attempt
touch "$network/installed-token"
pass_run prepare
rm "$network/installed-token"
other_name="$(< "$state/dependencies.current")"
: > "$network/trace"
fail_run 'current dependencies bundle does not belong to the Token attempt' resume token "$hash"
[ ! -s "$network/trace" ] || fail 'unrelated current bundle reached the build or helper'
[ "$(< "$state/dependencies.current")" = "$other_name" ] || fail 'recovery replaced an unrelated current bundle'

app_marker() {
  local guest="$1"
  printf '%s/attempts/%s\n' "$state" "$(python3 -c 'import json, sys; data = json.load(open(sys.argv[1])); print(data["zone"] + "/" + data[sys.argv[2]])' "$network/target.json" "$guest")"
}

app_attempt() {
  local guest="${1:-factory}" name
  reset
  set_role_pin
  for name in token ata authority; do touch "$network/installed-$name"; done
  pass_run prepare dependencies
  pass_run prepare launchpad
  original_name="$(< "$state/launchpad.current")"
  original="$state/$original_name"
  marker="$(app_marker "$guest")"
  if [ "$guest" != factory ]; then touch "$network/installed-factory"; fi
  touch "$network/partial-$guest"
  fail_run 'upload interrupted' deploy launchpad
  rm "$network/partial-$guest"
  touch "$network/updated-helper"
  : > "$network/trace"
}

app_attempt
cp -R "$original" "$scratch/app-original"
cp -R "$marker/upload" "$scratch/app-upload"
pass_run resume launchpad factory
expected=$(printf '%s\n' 'check factory' 'build +1.98.1 build --release --locked -p launchpad-cli --example deploy_local_guest' 'check resume-upload factory' 'write resume-upload factory' 'check resume-upload factory')
[ "$(< "$network/trace")" = "$expected" ] || fail 'unexpected Launchpad recovery order or build'
refreshed="$state/$(< "$state/launchpad.current")"
[ "$original" != "$refreshed" ] || fail 'recovery did not publish a new Launchpad bundle'
diff -r "$scratch/app-original" "$original" || fail 'recovery changed the original Launchpad bundle'
diff -r "$scratch/app-upload" "$marker/upload" || fail 'recovery changed the Launchpad upload journal'
[ "$(< "$marker/bundle")" = "$original_name" ] || fail 'recovery changed the original Launchpad attempt'
[ "$(< "$marker/recovery/hashes")" = 'signed recovery factory' ] || fail 'missing Launchpad recovery journal'
for file in settings.json token.bin ata.bin compat_authority.bin factory.bin curve.bin lbp.bin; do
  cmp -s "$refreshed/$file" "$original/$file" || fail "recovery changed $file"
done
if cmp -s "$refreshed/deploy_local_guest" "$original/deploy_local_guest"; then fail 'Launchpad host helper was not refreshed'; fi
: > "$network/trace"
touch "$network/partial-lbp"
fail_run 'LBP upload stopped' deploy launchpad
no_builds
[ "$(grep '^write ' "$network/trace")" = "$(printf '%s\n' 'write curve' 'write lbp')" ] || fail 'unexpected Launchpad writes after recovery'
for guest in curve lbp; do
  [ "$(< "$(app_marker "$guest")/bundle")" = "${refreshed##*/}" ] || fail "deploy did not use the successor for $guest"
done
rm "$network/partial-lbp"
: > "$network/trace"
pass_run resume launchpad lbp
[ "$(grep '^write ' "$network/trace")" = 'write resume-upload lbp' ] || fail 'unexpected LBP recovery writes'
next="$state/$(< "$state/launchpad.current")"
[ "$next" != "$refreshed" ] || fail 'LBP recovery did not publish a successor'
: > "$network/trace"
pass_run resume launchpad factory
no_writes
no_builds
[ "$(< "$state/launchpad.current")" = "${next##*/}" ] || fail 'Factory recovery rolled back the successor'

app_attempt curve
touch "$network/partial-curve"
fail_run 'Curve recovery stopped' resume launchpad curve
[ "$(grep '^write ' "$network/trace")" = 'write resume-upload curve' ] || fail 'interrupted recovery attempted extra writes'
cp -R "$marker" "$scratch/curve-attempt"
: > "$network/trace"
fail_run 'Curve recovery already attempted' resume launchpad curve
no_writes
no_builds
diff -r "$scratch/curve-attempt" "$marker" || fail 'repeat recovery changed the Curve attempt'

: > "$network/trace"
touch "$network/installed-curve" "$network/wrong-link-curve"
printf '0\n' > "$network/balance"
fail_run 'installed header has the wrong first-segment link' resume launchpad curve
rm "$network/wrong-link-curve"
pass_run resume launchpad curve
grep -Fq 'Curve: installed' "$scratch/output" || fail 'matching header was not reused'
no_writes
no_builds
diff -r "$scratch/curve-attempt" "$marker" || fail 'matching header changed the Curve attempt'

app_attempt
fail_run 'usage:' resume launchpad token
fail_run 'no prior LBP attempt' resume launchpad lbp
[ ! -s "$network/trace" ] || fail 'invalid Launchpad recovery reached the build or helper'
touch "$network/mismatch-ata"
fail_run 'ata is not the expected immutable dependency' resume launchpad factory
rm "$network/mismatch-ata"
no_builds
touch "$network/no-evidence-factory"
fail_run 'missing signed segment evidence' resume launchpad factory
no_writes
[ "$(< "$state/launchpad.current")" = "$original_name" ] || fail 'failed read-only check replaced the current bundle'
[ ! -e "$marker/recovery" ] || fail 'failed read-only check claimed a recovery'
rm "$network/no-evidence-factory"

: > "$network/trace"
other_name=prepared-launchpad.UnrelA01
cp -R "$original" "$state/$other_name"
printf '%s\n' "$other_name" > "$state/launchpad.current"
fail_run 'current launchpad bundle does not belong to the attempt' resume launchpad factory
[ ! -s "$network/trace" ] || fail 'unrelated current Launchpad bundle reached the build or helper'
[ "$(< "$state/launchpad.current")" = "$other_name" ] || fail 'recovery replaced unrelated Launchpad bundle'
(
  cd "$state/$other_name"
  printf '%s\n' "$original_name" > recovery-source
  printf 'edited\n' >> lbp.bin
  shasum -a 256 settings.json deploy_local_guest token.bin ata.bin compat_authority.bin factory.bin curve.bin lbp.bin recovery-source > SHA256SUMS
)
fail_run 'launchpad recovery bundle differs from the attempt: lbp.bin' resume launchpad factory
[ ! -s "$network/trace" ] || fail 'different successor guest reached the build or helper'
printf '%s\n' "$original_name" > "$state/launchpad.current"

printf '\n' >> "$config"
fail_run 'settings changed since the Factory attempt' resume launchpad factory
cp "$network/target.json" "$config"
printf 'edited\n' >> "$original/factory.bin"
fail_run 'prepared launchpad files changed' resume launchpad factory
[ ! -s "$network/trace" ] || fail 'changed Factory attempt reached the build or helper'

printf 'public-deploy offline checks passed\n'

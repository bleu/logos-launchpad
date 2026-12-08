#!/usr/bin/env bash
set -euo pipefail
umask 077

fail() { printf 'public-deploy: %s\n' "$*" >&2; exit 1; }
usage='usage: bash scripts/public-deploy.sh {prepare|deploy} [dependencies|launchpad]
       bash scripts/public-deploy.sh resume token <last-submitted-segment-hash>
       bash scripts/public-deploy.sh resume launchpad {factory|curve|lbp}'
[ "$#" -ge 1 ] || fail "$usage"
verb="$1"
case "$verb" in
  prepare|deploy)
    [ "$#" -le 2 ] || fail "$usage"
    stage="${2:-dependencies}"
    case "$stage" in dependencies|launchpad) ;; *) fail "$usage" ;; esac
    ;;
  resume)
    [ "$#" -eq 3 ] || fail "$usage"
    case "$2" in
      token)
        [[ "$3" =~ ^[0-9a-fA-F]{64}$ ]] || fail 'segment hash must be 64 hex digits with no prefix'
        stage=dependencies
        verb=resume_token
        resume_hash="$3"
        ;;
      launchpad)
        stage=launchpad
        verb=resume_launchpad
        case "$3" in
          factory) resume_index=3 ;;
          curve) resume_index=4 ;;
          lbp) resume_index=5 ;;
          *) fail "$usage" ;;
        esac
        ;;
      *) fail "$usage" ;;
    esac
    ;;
  *) fail "$usage" ;;
esac

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$root"
source verify/actor-tools.env
source verify/token-ata-guests.env
export SUPPRESS_VERBOSE_PRINTS=1
unset RISC0_DEV_MODE

state="$root/.local/launchpad"
config="$state/public-deploy.json"
[ -f "$config" ] || fail 'create .local/launchpad/public-deploy.json first (see docs/architecture/public-testnet-deploy.md)'
lock="$state/public-deploy.lock"
mkdir "$lock" 2>/dev/null || fail "deployment lock is held: $lock"
draft=''
cleanup() {
  if [ -n "$draft" ]; then rm -rf -- "$draft"; fi
  rmdir "$lock"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

parse_config() {
  python3 - "$1" "$stage" verify/fixtures/*-program-account.hex crates/curve-core/tests/fixtures/emergency-authority.hex <<'PY'
import json
import pathlib
import re
import sys
import urllib.parse

alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"

def account_hex(address):
    if not isinstance(address, str) or not 32 <= len(address) <= 44:
        raise ValueError("use a 32-byte base58 account ID")
    number = 0
    for digit in address:
        number = number * 58 + alphabet.index(digit)
    leading = len(address) - len(address.lstrip("1"))
    raw = bytes(leading) + number.to_bytes((number.bit_length() + 7) // 8, "big")
    if len(raw) != 32 or number == 0:
        raise ValueError("use a nonzero 32-byte base58 account ID")
    return raw.hex()

def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("config has duplicate fields")
    return result

try:
    data = json.loads(pathlib.Path(sys.argv[1]).read_text(), object_pairs_hook=unique_fields)
    fields = ("endpoint", "zone", "wallet_home", "payer", "token", "ata", "authority", "emergency_authority")
    app = ("factory", "curve", "lbp")
    if (not isinstance(data, dict) or not set(fields) <= data.keys()
            or data.keys() - set(fields + app)):
        raise ValueError("config has missing or unknown fields")
    if any(not isinstance(v, str) or not v or any(ord(c) < 32 or ord(c) == 127 for c in v)
           for v in data.values()):
        raise ValueError("config fields must be nonempty strings without control characters")
    endpoint = urllib.parse.urlsplit(data["endpoint"])
    if (endpoint.scheme != "https" or not endpoint.hostname or endpoint.username is not None
            or "#" in data["endpoint"] or any(c.isspace() for c in data["endpoint"])):
        raise ValueError("endpoint must be HTTPS without credentials or a fragment")
    if not re.fullmatch(r"[0-9a-fA-F]{64}", data["zone"]):
        raise ValueError("zone must be 64 hex digits with no prefix")
    if not pathlib.Path(data["wallet_home"]).is_absolute():
        raise ValueError("wallet_home must be an absolute path to the dedicated test wallet")
    if sys.argv[2] == "launchpad" and not set(app) <= data.keys():
        raise ValueError("launchpad requires reserved factory, curve and lbp accounts")
    blocked = {pathlib.Path(p).read_text().strip().lower() for p in sys.argv[3:]}
    blocked.add("e3312a1f889fdcc6c3ba03f217012fd5cc964d68cbb7cf9274cd069172a15971")
    for address in ("CcW7moBaTvevSPRaSVh7MWobnDkReSjb7Bnvdaqk7oaP", "D2c6uvpxM7wVUTZsxbc6gdeqiPWfSU5WkE6ymPRh276F"):
        blocked.add(account_hex(address))
    pins = {}
    for name in fields[3:] + app:
        if name not in data:
            continue
        try:
            pins[name] = account_hex(data[name])
        except ValueError:
            raise ValueError(f"{name}: use a nonzero 32-byte base58 account ID") from None
        if pins[name] in blocked:
            raise ValueError(f"{name}: local fixture accounts cannot be used on public testnet")
    if len(set(pins.values())) != len(pins):
        raise ValueError("payer, program and emergency authority accounts must be different")
    print(data["endpoint"], data["zone"].lower(), data["wallet_home"],
          *(data.get(name, "-") for name in fields[3:] + app),
          *(pins.get(name, "-") for name in ("token", "ata", "authority", "emergency_authority", "factory")), sep="\n")
except (OSError, ValueError) as error:
    sys.exit(f"public-deploy: {error}")
PY
}

load_config() {
  local parsed line settings=()
  parsed="$(parse_config "$1")" || exit 1
  while IFS= read -r line; do settings+=("$line"); done <<< "$parsed"
  zone="${settings[1]}"
  target_args=(--public-endpoint "${settings[0]}" --expected-zone "$zone"
    --test-wallet-home "${settings[2]}" --payer "${settings[3]}")
  accounts=("${settings[@]:4:3}" "${settings[@]:8:3}")
  export LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="${settings[11]}"
  export LAUNCHPAD_ATA_PROGRAM_ACCOUNT="${settings[12]}"
  authority_hex="${settings[13]}"
  export CURVE_EMERGENCY_AUTHORITY="${settings[14]}"
  unset LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT
  if [ "${settings[15]}" != - ]; then
    export LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="${settings[15]}"
  fi
}

names=(Token ATA 'Role Authority' Factory Curve LBP)
binaries=(token.bin ata.bin compat_authority.bin factory.bin curve.bin lbp.bin)
indices=(0 1 2)
[ "$stage" = dependencies ] || indices=(3 4 5)

path_exists() { [ -e "$1" ] || [ -L "$1" ]; }

checksums() (
  cd "$1" || exit 1
  files=(settings.json deploy_local_guest "${binaries[@]:0:3}")
  if [ "$2" = launchpad ]; then files+=("${binaries[@]:3:3}"); fi
  if path_exists recovery-source; then files+=(recovery-source); fi
  for file in "${files[@]}"; do
    [ -f "$file" ] && [ ! -L "$file" ] && [ -s "$file" ] || fail "missing or invalid prepared file: $file"
  done
  shasum -a 256 "${files[@]}"
)

current_bundle_name() {
  local pointer="$state/$1.current"
  [ -f "$pointer" ] && [ ! -L "$pointer" ] || fail "missing or invalid $1 pointer; inspect it or run prepare $1"
  printf '%s\n' "$(< "$pointer")"
}

checked_bundle() {
  local kind="$1" name="$2" bundle sums
  [[ "$name" =~ ^prepared-$kind\.[a-zA-Z0-9]{8}$ ]] || fail "invalid $kind bundle name"
  bundle="$state/$name"
  [ -d "$bundle" ] && [ ! -L "$bundle" ] || fail "missing or invalid $kind bundle: $name"
  sums="$(checksums "$bundle" "$kind")" || fail "cannot check the prepared $kind files"
  [ -f "$bundle/SHA256SUMS" ] && [ ! -L "$bundle/SHA256SUMS" ] && [ "$sums" = "$(< "$bundle/SHA256SUMS")" ] ||
    fail "prepared $kind files changed; inspect them before you prepare again"
  printf '%s\n' "$bundle"
}

prepared_bundle() {
  local name
  name="$(current_bundle_name "$1")" || exit 1
  checked_bundle "$1" "$name"
}

publish_bundle() {
  local pointer="$state/$stage.current"
  if path_exists "$pointer"; then
    [ -f "$pointer" ] && [ ! -L "$pointer" ] || fail "invalid $stage pointer: $pointer"
  fi
  printf '%s\n' "${bundle##*/}" > "$bundle/current"
  # Once publication starts, cleanup must not remove the bundle.
  draft=''
  mv -f "$bundle/current" "$pointer"
}

run_helper() {
  local i="$1" args=()
  shift
  case "$i" in
    0) args=(--kind token) ;;
    1) args=(--kind ata) ;;
    2) args=(--kind other --header "${accounts[i]}") ;;
    *) args=(--kind launchpad --header "${accounts[i]}" --token-guest "$bundle/${binaries[0]}"
         --ata-guest "$bundle/${binaries[1]}" --authority-guest "$bundle/${binaries[2]}") ;;
  esac
  "$bundle/deploy_local_guest" "$bundle/${binaries[i]}" "${target_args[@]}" "${args[@]}" "$@"
}

check_guest() {
  local i="$1" output field role_pin='' account='' image=''
  status='' balance=''
  shift
  output="$(run_helper "$i" --check-only "$@")" || fail "${names[i]} check failed; no retry"
  while IFS= read -r field; do
    case "$field" in
      deployment_status=*) status="${field#*=}" ;;
      payer_balance=*) balance="${field#*=}" ;;
      role_authority_pin=*) role_pin="${field#*=}" ;;
      program_account=*) account="${field#*=}" ;;
      image_id=*) image="${field#*=}" ;;
    esac
  done <<< "$output"
  case "$status" in installed|missing) ;; *) fail "missing status for ${names[i]}" ;; esac
  [[ "$balance" =~ ^(0|[1-9][0-9]*)$ ]] || fail "invalid payer balance for ${names[i]}"
  [ "$account" = "${accounts[i]}" ] && [ -n "$image" ] || fail "unexpected account or missing image ID for ${names[i]}"
  if [ "$stage" = launchpad ] && [ "$role_pin" != "${accounts[2]}" ]; then
    fail "compiled Role Authority pin is $role_pin; review DEFAULT_ROLE_AUTHORITY in crates/curve-core/build.rs for ${accounts[2]} ($authority_hex) before preparing launchpad"
  fi
  printf '%s: %s (%s) image %s\n' "${names[i]}" "$status" "$account" "$image"
}

check_ready() {
  local i="$1"
  check_guest "$i"
  if [ "$status" = missing ]; then
    marker="$state/attempts/$zone/${accounts[i]}"
    ! path_exists "$marker" || fail "${names[i]} is absent after a prior attempt; reconcile with the operator: $marker"
    [ "$balance" != 0 ] || fail 'payer has no native test funds'
  fi
}

check_build_environment() {
  local variable
  for variable in RISC0_SKIP_BUILD RISC0_BUILD_DEBUG RISC0_RUST_SRC RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR CARGO_BUILD_TARGET CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS CC_riscv32im_risc0_zkvm_elf CFLAGS_riscv32im_risc0_zkvm_elf; do
    [ -z "${!variable:-}" ] || fail "unset $variable before building public deployment files"
  done
}

build_helper() {
  export RISC0_BUILD_LOCKED=1
  cargo +"$ACTOR_RUST_VERSION" build --release --locked -p launchpad-cli --example deploy_local_guest
  cp target/release/examples/deploy_local_guest "$bundle/"
}

prepare() {
  local i deps vendor=third-party/lez-programs compat=packages/lez-compat/methods
  check_build_environment
  draft="$(mktemp -d "$state/prepared-$stage.XXXXXXXX")"
  bundle="$draft"
  cp "$config" "$bundle/settings.json"
  load_config "$bundle/settings.json"
  bash verify/check-pins.sh --tools
  build_helper

  if [ "$stage" = dependencies ]; then
    cargo +"$ACTOR_RUST_VERSION" build --release --locked --manifest-path "$vendor/Cargo.toml" -p token-methods -p ata-methods
    select_token_ata_guests "$root"
    cp "$LAUNCHPAD_UPSTREAM_TOKEN_ELF" "$LAUNCHPAD_ATA_ELF" "$bundle/"
    cargo +"$ACTOR_RUST_VERSION" build --release --locked --manifest-path "$compat/Cargo.toml"
    cp "$compat/target/riscv-guest/lez-compat-methods/lez-compat-guests/riscv32im-risc0-zkvm-elf/release/compat_authority.bin" "$bundle/"
  else
    deps="$(prepared_bundle dependencies)" || exit 1
    for i in 0 1 2; do
      cp "$deps/${binaries[i]}" "$bundle/"
      check_guest "$i"
      [ "$status" = installed ] || fail "deploy ${names[i]} before preparing launchpad"
    done
    cargo +"$ACTOR_RUST_VERSION" build --release --locked --manifest-path methods/Cargo.toml
    for i in "${indices[@]}"; do
      cp "methods/target/riscv-guest/launchpad_methods/launchpad_programs/riscv32im-risc0-zkvm-elf/release/${binaries[i]}" "$bundle/"
    done
  fi
  for i in "${indices[@]}"; do check_ready "$i"; done
  printf 'Payer balance: %s native LEZ smallest units\n' "$balance"
  cmp -s "$config" "$bundle/settings.json" || fail 'settings changed during prepare; run prepare again'
  checksums "$bundle" "$stage" > "$bundle/SHA256SUMS"
  publish_bundle
  printf 'Prepared %s. No transactions sent.\n' "$stage"
}

deploy() {
  local i help
  bundle="$(prepared_bundle "$stage")" || exit 1
  cmp -s "$config" "$bundle/settings.json" || fail "settings changed; run prepare $stage again"
  load_config "$bundle/settings.json"
  for i in "${indices[@]}"; do check_ready "$i"; done
  help="$("$bundle/deploy_local_guest" --help)" || fail 'cannot check the prepared helper options'
  for i in "${indices[@]}"; do
    check_ready "$i"
    if [ "$status" = installed ]; then continue; fi
    [[ "$help" = *--attempt-dir* ]] || fail "prepared helper is too old; run prepare $stage again before a new upload"
    mkdir -p "$state/attempts/$zone"
    # Claim the header before the helper can send a segment.
    mkdir "$marker" || fail "cannot record a new attempt: $marker"
    printf '%s\n' "${bundle##*/}" > "$marker/bundle"
    run_helper "$i" --attempt-dir "$marker" || fail "${names[i]} upload stopped; reconcile the attempt: $marker"
    check_guest "$i"
    [ "$status" = installed ] || fail "${names[i]} header is still absent; reconcile the attempt: $marker"
  done
  printf 'Verified %s on the expected zone.\n' "$stage"
}

build_recovery_bundle() {
  local source_bundle="$1" guests=("${binaries[@]:0:3}")
  if [ "$stage" = launchpad ]; then guests=("${binaries[@]}"); fi
  check_build_environment
  draft="$(mktemp -d "$state/prepared-$stage.XXXXXXXX")"
  bundle="$draft"
  (cd "$source_bundle" && cp settings.json "${guests[@]}" "$bundle/")
  printf '%s\n' "${source_bundle##*/}" > "$bundle/recovery-source"
  bash verify/check-pins.sh
  build_helper
  checksums "$bundle" "$stage" > "$bundle/SHA256SUMS"
}

resume_token() {
  local original original_name current latest file marker status balance
  load_config "$config"
  marker="$state/attempts/$zone/${accounts[0]}"
  [ -d "$marker" ] && [ ! -L "$marker" ] && [ -f "$marker/bundle" ] && [ ! -L "$marker/bundle" ] ||
    fail "no prior Token attempt: $marker"
  original_name="$(< "$marker/bundle")"
  original="$(checked_bundle dependencies "$original_name")" || exit 1
  cmp -s "$config" "$original/settings.json" || fail 'settings changed since the Token attempt'
  load_config "$original/settings.json"

  current="$(current_bundle_name dependencies)" || exit 1
  if [ "$current" = "$original_name" ]; then
    build_recovery_bundle "$original"
  else
    bundle="$(checked_bundle dependencies "$current")" || exit 1
    [ -f "$bundle/recovery-source" ] && [ "$(< "$bundle/recovery-source")" = "$original_name" ] ||
      fail 'current dependencies bundle does not belong to the Token attempt'
    for file in settings.json "${binaries[@]:0:3}"; do
      cmp -s "$original/$file" "$bundle/$file" || fail "current dependencies bundle differs from the Token attempt: $file"
    done
  fi

  check_guest 0 --resume-from "$resume_hash"
  if [ "$status" = missing ]; then
    ! path_exists "$marker/upload" || fail "Token resume is only for legacy uploads; reconcile the attempt: $marker"
    ! path_exists "$marker/recovery" || fail "Token recovery already attempted; reconcile the attempt: $marker"
    [ "$balance" != 0 ] || fail 'payer has no native test funds'
  fi
  cmp -s "$config" "$bundle/settings.json" || fail 'settings changed during Token recovery'
  latest="$(current_bundle_name dependencies)" || exit 1
  [ "$latest" = "$current" ] || fail 'current dependencies bundle changed during Token recovery'
  if [ -n "$draft" ]; then publish_bundle; fi
  [ "$status" != installed ] || return 0

  run_helper 0 --resume-from "$resume_hash" --attempt-dir "$marker" ||
    fail "Token recovery stopped; reconcile the attempt: $marker"
  check_guest 0 --resume-from "$resume_hash"
  [ "$status" = installed ] || fail "Token header is still absent; reconcile the attempt: $marker"
}

checked_launchpad_lineage() {
  local original="$1" name="$2" current='' candidate file seen=' '
  while [ "$name" != "${original##*/}" ]; do
    case "$seen" in *" $name "*) fail 'cycle in Launchpad recovery lineage' ;; esac
    candidate="$(checked_bundle launchpad "$name")" || exit 1
    if [ -z "$current" ]; then current="$candidate"; fi
    [ -f "$candidate/recovery-source" ] || fail 'current launchpad bundle does not belong to the attempt'
    for file in settings.json "${binaries[@]}"; do
      cmp -s "$original/$file" "$candidate/$file" || fail "launchpad recovery bundle differs from the attempt: $file"
    done
    seen+="$name "
    name="$(< "$candidate/recovery-source")"
  done
  printf '%s\n' "${current:-$original}"
}

check_recovery_ready() {
  local i="$1" marker="$2"
  if [ "$status" = missing ]; then
    ! path_exists "$marker/recovery" || fail "${names[i]} recovery already attempted; reconcile the attempt: $marker"
    [ "$balance" != 0 ] || fail 'payer has no native test funds'
  fi
}

resume_launchpad() {
  local i="$resume_index" original original_name current latest marker status balance
  load_config "$config"
  marker="$state/attempts/$zone/${accounts[i]}"
  [ -d "$marker" ] && [ ! -L "$marker" ] && [ -f "$marker/bundle" ] && [ ! -L "$marker/bundle" ] ||
    fail "no prior ${names[i]} attempt: $marker"
  [ -d "$marker/upload" ] && [ ! -L "$marker/upload" ] || fail "missing or invalid upload journal: $marker/upload"
  original_name="$(< "$marker/bundle")"
  original="$(checked_bundle launchpad "$original_name")" || exit 1
  cmp -s "$config" "$original/settings.json" || fail "settings changed since the ${names[i]} attempt"
  load_config "$original/settings.json"

  current="$(current_bundle_name launchpad)" || exit 1
  bundle="$(checked_launchpad_lineage "$original" "$current")" || exit 1
  # The saved helper can check the target even if it cannot read the upload journal.
  check_guest "$i" >/dev/null
  check_recovery_ready "$i" "$marker"
  if [ "$current" = "$original_name" ]; then build_recovery_bundle "$original"; fi
  check_guest "$i" --resume-upload "$marker"
  check_recovery_ready "$i" "$marker"
  cmp -s "$config" "$bundle/settings.json" || fail "settings changed during ${names[i]} recovery"
  [ -f "$marker/bundle" ] && [ ! -L "$marker/bundle" ] && [ "$(< "$marker/bundle")" = "$original_name" ] ||
    fail "attempt bundle changed during ${names[i]} recovery"
  latest="$(current_bundle_name launchpad)" || exit 1
  [ "$latest" = "$current" ] || fail "current launchpad bundle changed during ${names[i]} recovery"
  if [ -n "$draft" ]; then publish_bundle; fi
  [ "$status" != installed ] || return 0

  run_helper "$i" --resume-upload "$marker" || fail "${names[i]} recovery stopped; reconcile the attempt: $marker"
  check_guest "$i" --resume-upload "$marker"
  [ "$status" = installed ] || fail "${names[i]} header is still absent; reconcile the attempt: $marker"
}

"$verb"

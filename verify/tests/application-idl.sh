#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
output="$(mktemp -d)"
trap 'rm -rf "$output"' EXIT
bash verify/generate-idl.sh --output-dir "$output"
python3 - "$output" <<'PY'
import json
from pathlib import Path
import sys
root = Path(sys.argv[1])
schema = json.loads((root / 'launchpad.json').read_text())
assert schema['encoding'] == 'borsh'
messages = schema['modules']['curve']['Message']['variants']
assert any(message['name'] == 'InitializeNamespace' for message in messages)
assert 'Pool' in schema['modules']['pool']
assert 'Error' not in schema['modules']['curve']
assert {'token', 'ata'} <= set(schema['modules'])
ata_messages = schema['modules']['ata']['Message']['variants']
assert [(message['tag'], message['name']) for message in ata_messages] == [
    (0, 'Create'), (1, 'Transfer'), (2, 'Burn'),
]
compat = json.loads((root / 'compat.json').read_text())
assert set(compat['modules']) == {'authority'}
factory = schema['modules']['factory']
creation = next(message for message in factory['Message']['variants'] if message['name'] == 'CreateFactoryPool')
assert 'creator' in {field['name'] for field in creation['fields']}
assert 'creator_nft_definition' not in {field['name'] for field in creation['fields']}
state_fields = {field['name'] for field in factory['FactoryState']['fields']}
assert 'creator_role_id' in state_fields
assert not {'creator_nft_definition', 'creator_commitment'} & state_fields
authority_messages = compat['modules']['authority']['Message']['variants']
by_name = {message['name']: message for message in authority_messages}
for name, tag, fields in [
    ('Nominate', 1, ['role', 'next']),
    ('Accept', 2, ['role', 'pda_seed']),
    ('BootstrapTransferOnly', 9, ['authority']),
    ('Resolve', 10, []),
]:
    message = by_name[name]
    assert message['tag'] == tag
    assert [field['name'] for field in message['fields']] == fields
assert not (root / 'private_buy.json').exists()
PY
printf 'application-idl: generated actor messages and dependencies\n'

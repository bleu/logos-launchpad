"""Reduce the pinned LEZ node's trace stream to one public transaction hash."""

import json
import re
import sys
from pathlib import Path


PUBLIC_EXECUTION = "lee::validated_state_diff::public_backend"
BLOCK_BUILDER = "sequencer_core"


def overdraws_holding(event, actor):
    value = event.get("input", "")
    if not value.startswith(f"ReceiveInput {{ receiver: {actor}, "):
        return False
    context, _, body = value.partition(", pre_state: ActorState(")
    if actor not in context.partition(", grants: {")[2]:
        return False
    state, sep, message = body.partition("), message: ")
    if not sep or not message.endswith(" }"):
        return False
    try:
        state = bytes(json.loads(state))
        message = bytes(json.loads(message[:-2]))
    except (ValueError, TypeError):
        return False
    # The vendored Token layouts are tag, 32-byte ID, then little-endian u128.
    if len(state) != 49 or state[0] != 1 or len(message) != 49 or message[0] != 2:
        return False
    balance = int.from_bytes(state[33:], "little")
    amount = int.from_bytes(message[33:], "little")
    return balance > 0 and amount == balance + 1


def observe(stream, directory):
    last_input = None
    for line in stream:
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if not isinstance(event, dict):
            continue
        target, message = event.get("target"), event.get("message")
        if target == PUBLIC_EXECUTION:
            last_input = event if message == "Program input" else None
        elif target == BLOCK_BUILDER and "tx_hash" in event:
            # Candidate settlement runs to completion before the sequencer logs its decision.
            tx_hash = event["tx_hash"]
            span = event.get("span")
            if (
                last_input is not None
                and message == "Validated transaction, including it in block"
                and span
                and span == last_input.get("span")
                and isinstance(tx_hash, str)
                and re.fullmatch(r"[0-9a-f]{64}", tx_hash)
            ):
                target_path = directory / "rollback-holding"
                if target_path.is_file() and overdraws_holding(last_input, target_path.read_text()):
                    (directory / "rollback-included").write_text(tx_hash)
            last_input = None


if __name__ == "__main__":
    observe(sys.stdin, Path(sys.argv[1]))

#!/usr/bin/env python3
"""Captures what `runtime_orca.rs` runs against: Orca's Whirlpool program as
deployed on Solana devnet and, at one slot, every account its `swap` reads for
the devSAMO/devUSDC pool when devSAMO is sold.

    python3 programs/broker/tests/fixtures/orca/capture.py            # both
    python3 programs/broker/tests/fixtures/orca/capture.py program    # the ELF
    python3 programs/broker/tests/fixtures/orca/capture.py accounts   # the pool
    python3 programs/broker/tests/fixtures/orca/capture.py fetch      # the ELF, only if absent

`fetch` is for a copy of this repository that does not carry `whirlpool.so`
(Orca's program is under the Orca License and is not redistributed in the
public copy). It downloads the ELF when the file is absent and, either way,
checks it against the SHA-256 in `program.json`, which it never rewrites: the
captured accounts and `slice.json` belong to that build of the program.

Read-only JSON-RPC, no key, no dependency beyond Python 3. `ORCA_RPC` names
the endpoint (default `https://api.devnet.solana.com`); the public one answers
429 under load, so the calls are spaced and retried.

After `accounts`, the numbers recorded in `slice.json` no longer describe the
pool: rewrite it with

    GENERATE_FIXTURES=1 cargo test -p broker --features runtime-tests --test runtime_orca
"""

import base64
import hashlib
import json
import os
import sys
import time
import urllib.error
import urllib.request

RPC = os.environ.get("ORCA_RPC", "https://api.devnet.solana.com")
WHIRLPOOL = "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc"
POOL = "EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4"
TOKEN_PROGRAM = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
HERE = os.path.dirname(os.path.abspath(__file__))
ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
P = 2**255 - 19
D = -121665 * pow(121666, P - 2, P) % P
TICKS_PER_ARRAY = 88


def b58encode(raw):
    number = int.from_bytes(raw, "big")
    text = ""
    while number:
        number, digit = divmod(number, 58)
        text = ALPHABET[digit] + text
    return "1" * (len(raw) - len(raw.lstrip(b"\0"))) + text


def b58decode(text):
    number = 0
    for char in text:
        number = number * 58 + ALPHABET.index(char)
    return number.to_bytes(32, "big")


def on_curve(raw):
    y = int.from_bytes(raw, "little") & ((1 << 255) - 1)
    if y >= P:
        return False
    x2 = (y * y - 1) * pow(D * y * y + 1, P - 2, P) % P
    x = pow(x2, (P + 3) // 8, P)
    if (x * x - x2) % P:
        x = x * pow(2, (P - 1) // 4, P) % P
    return (x * x - x2) % P == 0


def pda(seeds, program):
    for bump in range(255, -1, -1):
        digest = hashlib.sha256(
            b"".join(seeds) + bytes([bump]) + b58decode(program) + b"ProgramDerivedAddress"
        ).digest()
        if not on_curve(digest):
            return b58encode(digest)
    raise SystemExit("no program address")


def rpc(method, params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    for attempt in range(8):
        time.sleep(1.5 * (attempt + 1))
        request = urllib.request.Request(RPC, body, {"content-type": "application/json"})
        try:
            with urllib.request.urlopen(request, timeout=120) as response:
                answer = json.load(response)
        except urllib.error.HTTPError as error:
            if error.code == 429:
                continue
            raise
        if "error" in answer:
            raise SystemExit(f"{method}: {answer['error']}")
        return answer["result"]
    raise SystemExit(f"{method}: still rate-limited by {RPC}")


def account(address):
    value = rpc("getAccountInfo", [address, {"encoding": "base64"}])["value"]
    return value and base64.b64decode(value["data"][0])


def program():
    """The ELF, as `solana program dump` writes it: the ProgramData account
    without its 45-byte header, trailing zero padding included."""
    head = account(WHIRLPOOL)
    assert head[:4] == bytes([2, 0, 0, 0]), "not an upgradeable program"
    data = account(b58encode(head[4:36]))
    assert data[:4] == bytes([3, 0, 0, 0]), "not a ProgramData account"
    deployed_slot = int.from_bytes(data[4:12], "little")
    elf = data[45:]
    out = os.path.join(HERE, "whirlpool.so")
    with open(out, "wb") as file:
        file.write(elf)
    note = {
        "program": WHIRLPOOL,
        "program_data": b58encode(head[4:36]),
        "rpc": RPC,
        "deployed_slot": deployed_slot,
        "bytes": len(elf),
        "sha256": hashlib.sha256(elf).hexdigest(),
    }
    with open(os.path.join(HERE, "program.json"), "w") as file:
        json.dump(note, file, indent=2)
        file.write("\n")
    print(f"{out}: {len(elf)} bytes, sha256 {note['sha256']}, deployed at slot {deployed_slot}")


def fetch():
    """`whirlpool.so` in place and equal to the build `program.json` records, or exit 1."""
    out = os.path.join(HERE, "whirlpool.so")
    with open(os.path.join(HERE, "program.json")) as file:
        note = json.load(file)
    if os.path.exists(out):
        with open(out, "rb") as file:
            elf = file.read()
        source = "already here"
    else:
        head = account(WHIRLPOOL)
        assert head[:4] == bytes([2, 0, 0, 0]), "not an upgradeable program"
        data = account(b58encode(head[4:36]))
        assert data[:4] == bytes([3, 0, 0, 0]), "not a ProgramData account"
        elf = data[45:]
        source = f"read from {RPC}"
    found = hashlib.sha256(elf).hexdigest()
    if found != note["sha256"]:
        sys.exit(
            f"whirlpool.so ({source}) has SHA-256 {found}, not the {note['sha256']} these fixtures were captured with "
            f"(deployed at slot {note['deployed_slot']}). Orca has upgraded the program on devnet: capture both again "
            "(`capture.py`) and rewrite slice.json, as the header of this file says."
        )
    if source != "already here":
        with open(out, "wb") as file:
            file.write(elf)
    print(f"{out}: {len(elf)} bytes, sha256 {found}, {source}, equal to program.json")


def wanted(pool):
    """Every address the swap names, derived from the pool's own bytes."""
    spacing = int.from_bytes(pool[41:43], "little")
    tick = int.from_bytes(pool[81:85], "little", signed=True)
    span = spacing * TICKS_PER_ARRAY
    start = tick // span * span
    roles = [
        ("pool", POOL),
        ("mint_a", b58encode(pool[101:133])),
        ("vault_a", b58encode(pool[133:165])),
        ("mint_b", b58encode(pool[181:213])),
        ("vault_b", b58encode(pool[213:245])),
    ]
    # Selling mint A walks the price down: this array and the two below it.
    for index in range(3):
        seeds = [b"tick_array", b58decode(POOL), str(start - index * span).encode()]
        roles.append((f"tick_array_{index}", pda(seeds, WHIRLPOOL)))
    # Named by the swap and absent on devnet; recorded as such. The swap
    # names no other account: it reads neither the Whirlpools config nor the
    # fee tier (the pool carries its own fee rate).
    roles.append(("oracle", pda([b"oracle", b58decode(POOL)], WHIRLPOOL)))
    return roles


def accounts():
    roles = wanted(account(POOL))
    for _ in range(4):
        result = rpc(
            "getMultipleAccounts",
            [[address for _, address in roles], {"encoding": "base64", "commitment": "finalized"}],
        )
        values = result["value"]
        again = wanted(base64.b64decode(values[0]["data"][0]))
        if again == roles:
            break
        roles = again  # the pool moved between the two reads
    else:
        raise SystemExit("the pool keeps moving; try again")
    slot = result["context"]["slot"]
    block_time = rpc("getBlockTime", [slot])
    folder = os.path.join(HERE, "accounts")
    os.makedirs(folder, exist_ok=True)
    for name in os.listdir(folder):
        os.remove(os.path.join(folder, name))
    listed = []
    for (role, address), value in zip(roles, values):
        entry = {"role": role, "address": address, "exists": value is not None}
        if value is not None:
            data = base64.b64decode(value["data"][0])
            with open(os.path.join(folder, f"{address}.bin"), "wb") as file:
                file.write(data)
            entry.update(
                owner=value["owner"],
                lamports=value["lamports"],
                bytes=len(data),
                sha256=hashlib.sha256(data).hexdigest(),
            )
        listed.append(entry)
    note = {"rpc": RPC, "slot": slot, "block_time": block_time, "pool": POOL, "accounts": listed}
    with open(os.path.join(HERE, "capture.json"), "w") as file:
        json.dump(note, file, indent=2)
        file.write("\n")
    total = sum(entry.get("bytes", 0) for entry in listed)
    print(f"slot {slot} (block time {block_time}): {len(listed)} addresses, {total} bytes")
    for entry in listed:
        print(f"  {entry['role']:13} {entry['address']} {entry.get('bytes', 'does not exist')}")


if __name__ == "__main__":
    what = sys.argv[1:] or ["program", "accounts"]
    if "fetch" in what:
        fetch()
    if "program" in what:
        program()
    if "accounts" in what:
        accounts()

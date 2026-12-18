"""Measured transfer-evidence rules for the channel soak.

Warm-up lines are not included. A passing run needs one armed row and one
moved row for each completed transfer, with no duplicate id. Extra moved
rows cannot stand in for a transfer that has none.
"""

import sys


def correlate(events, scenario, transfers):
    """Return problems for measured evidence lines."""
    problems = []
    armed = {}
    moved = {}
    for event in events:
        if "read_failed" in event:
            problems.append("evidence read failed: {}".format(event.get("read_failed")))
            continue
        transfer_id = event.get("transfer_id")
        outcome = event.get("outcome")
        if not transfer_id or transfer_id == "-":
            problems.append("evidence row has no transfer id: {}".format(event))
            continue
        if outcome == "armed":
            armed[transfer_id] = armed.get(transfer_id, 0) + 1
        elif outcome == "moved":
            moved[transfer_id] = moved.get(transfer_id, 0) + 1
        elif outcome == "moved_unstopped":
            problems.append("transfer {} did not stop on the source".format(transfer_id))
    for transfer_id, count in armed.items():
        if count != 1:
            problems.append("transfer {} has {} armed rows".format(transfer_id, count))
    for transfer_id, count in moved.items():
        if count != 1:
            problems.append("transfer {} has {} moved rows".format(transfer_id, count))
        if armed.get(transfer_id, 0) != 1:
            problems.append("moved transfer {} is not paired with one armed row".format(transfer_id))
    if scenario in (
        "valid",
        "spam",
        "full",
        "director",
        "ambiguous",
        "cooldown",
        "bands",
        "password",
        "slot",
    ):
        if len(moved) != transfers:
            problems.append(
                "measured moved {} != completed transfers {}".format(len(moved), transfers)
            )
    if scenario == "valid" and len(moved) < 10:
        problems.append("valid scenario recorded {} moved rows; need at least 10".format(len(moved)))
    return problems


def ambiguous(events):
    """A dropped Director reply must leave one settled row and no second move."""
    problems = []
    lost_ids = []
    moved = {}
    armed = {}
    for event in events:
        if "read_failed" in event:
            problems.append("evidence read failed: {}".format(event.get("read_failed")))
            continue
        transfer_id = event.get("transfer_id")
        outcome = event.get("outcome")
        if not transfer_id or transfer_id == "-":
            continue
        if outcome == "moved":
            moved[transfer_id] = moved.get(transfer_id, 0) + 1
        elif outcome == "armed":
            armed[transfer_id] = armed.get(transfer_id, 0) + 1
        elif outcome == "lost":
            lost_ids.append(transfer_id)
            if event.get("rows") != "1":
                problems.append("lost transfer {} does not have one lease row".format(transfer_id))
            if event.get("live_rows") != "0":
                problems.append("lost transfer {} still has a live lease".format(transfer_id))
            if event.get("continuity") != "settled":
                problems.append(
                    "lost transfer {} continuity is {}".format(
                        transfer_id, event.get("continuity")
                    )
                )
            if event.get("holder_channel") != event.get("target_channel"):
                problems.append("lost transfer {} is not held by its target".format(transfer_id))
            if event.get("pending") not in ("", "-", None):
                problems.append("lost transfer {} still has a pending id".format(transfer_id))
        elif outcome == "moved_unstopped":
            problems.append("transfer {} did not stop on the source".format(transfer_id))
    if not lost_ids:
        problems.append("no lost transfer after the dropped director reply")
    for transfer_id in lost_ids:
        if moved.get(transfer_id, 0) != 0:
            problems.append("lost transfer {} was also settled as moved".format(transfer_id))
        if armed.get(transfer_id, 0) != 1:
            problems.append("lost transfer {} is not paired with one armed row".format(transfer_id))
    return problems


def cooldown_rows(text):
    rows = []
    for line in text.splitlines():
        parts = line.split()
        if len(parts) != 3 or parts[1] == "-":
            continue
        rows.append((parts[0], parts[1], int(parts[2])))
    return rows


def cooldown_continuity(before_text, after_text, now_ms):
    """The seeded ability must still be cooling, and the deadline must have been rewritten."""
    problems = []
    before = cooldown_rows(before_text)
    after = {row[0]: row for row in cooldown_rows(after_text)}
    seeded = [row for row in before if row[1] == "40001"]
    if not seeded:
        problems.append("no active basic-strike cooldown was seeded")
    for character, ability, ready_at in seeded:
        if ability != "40001":
            continue
        later = after.get(character)
        if later is None:
            problems.append("character {} lost ability {}".format(character, ability))
            continue
        if later[1] != ability:
            problems.append("character {} cooldown ability changed to {}".format(character, later[1]))
            continue
        if later[2] == ready_at:
            problems.append("character {} cooldown deadline was not rewritten".format(character))
        if later[2] <= now_ms + 20000:
            problems.append("character {} cooldown is no longer active".format(character))
    return problems


def self_test():
    armed = {
        "outcome": "armed",
        "transfer_id": "aa",
        "rows": "1",
        "live_rows": "1",
    }
    moved = {
        "outcome": "moved",
        "transfer_id": "aa",
        "rows": "1",
        "live_rows": "0",
    }
    problems = correlate([armed, moved], "spam", 1)
    assert problems == [], problems
    # An extra warm-up-style moved id must not hide a missing soak transfer.
    extra = dict(moved)
    extra["transfer_id"] = "bb"
    problems = correlate([armed, moved, extra], "valid", 1)
    assert any("!=" in problem for problem in problems), problems
    # A completed transfer with no moved row fails even if another id exists.
    problems = correlate([armed, moved], "valid", 2)
    assert any("!=" in problem for problem in problems), problems
    duplicate = dict(moved)
    problems = correlate([armed, moved, duplicate], "spam", 1)
    assert any("moved rows" in problem for problem in problems), problems
    lone = dict(moved)
    lone["transfer_id"] = "cc"
    problems = correlate([lone], "spam", 1)
    assert any("not paired" in problem for problem in problems), problems
    ten = []
    for index in range(10):
        ident = "id{:02d}".format(index)
        ten.append({"outcome": "armed", "transfer_id": ident})
        ten.append({"outcome": "moved", "transfer_id": ident})
    problems = correlate(ten, "valid", 10)
    assert problems == [], problems
    lost = {
        "outcome": "lost",
        "transfer_id": "aa",
        "rows": "1",
        "live_rows": "0",
        "continuity": "settled",
        "holder_channel": "2",
        "target_channel": "2",
        "pending": "-",
    }
    problems = ambiguous([armed, lost])
    assert problems == [], problems
    problems = ambiguous([armed, lost, moved])
    assert any("also settled" in problem for problem in problems), problems
    problems = ambiguous([armed, moved])
    assert any("no lost" in problem for problem in problems), problems
    unchanged = cooldown_continuity("aa 40001 900000\n", "aa 40001 900000\n", 1)
    assert any("not rewritten" in problem for problem in unchanged), unchanged
    kept = cooldown_continuity("aa 40001 900000\n", "aa 40001 800000\n", 1)
    assert kept == [], kept
    print("h1 evidence rules: self-test passed")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        self_test()
    else:
        print("usage: h1_evidence_rules.py --self-test", file=sys.stderr)
        sys.exit(2)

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
    if scenario in ("valid", "spam", "full", "director"):
        if len(moved) != transfers:
            problems.append(
                "measured moved {} != completed transfers {}".format(len(moved), transfers)
            )
    if scenario == "valid" and len(moved) < 10:
        problems.append("valid scenario recorded {} moved rows; need at least 10".format(len(moved)))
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
    print("h1 evidence rules: self-test passed")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        self_test()
    else:
        print("usage: h1_evidence_rules.py --self-test", file=sys.stderr)
        sys.exit(2)

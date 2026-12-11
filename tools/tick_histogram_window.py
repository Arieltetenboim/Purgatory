#!/usr/bin/env python3
"""Tick-time percentiles for a span of a run (Phase 1, ADR-0077).

The server appends one line per second to `tick_histogram.ndjson` in
PURGATORY_CAPACITY_ARTIFACT_DIR. Each line carries that second's histogram
buckets as [upper_us, count] pairs. Adding the lines of a span gives the
span's exact histogram, so percentiles here have the same precision as the
server's own (a value is reported as its bucket's upper bound, at most 1/64
above the true value).

    python3 tools/tick_histogram_window.py ARTIFACT_DIR --from 20 --to 60
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

QUANTILES = (0.50, 0.90, 0.95, 0.99, 0.999)


def merge(lines: list[dict], start: float, end: float) -> dict[int, int]:
    buckets: dict[int, int] = {}
    for line in lines:
        if start <= line["wall_secs"] <= end:
            for upper, count in line["buckets"]:
                buckets[upper] = buckets.get(upper, 0) + count
    return buckets


def percentiles(buckets: dict[int, int]) -> dict[str, float]:
    total = sum(buckets.values())
    out: dict[str, float] = {"count": float(total)}
    if total == 0:
        return out
    ordered = sorted(buckets.items())
    for q in QUANTILES:
        rank = max(1, math.ceil(q * total))
        seen = 0
        for upper, count in ordered:
            seen += count
            if seen >= rank:
                out[f"p{q * 100:g}_ms"] = upper / 1000.0
                break
    out["max_bucket_ms"] = ordered[-1][0] / 1000.0
    return out


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("artifact_dir", type=Path)
    parser.add_argument("--from", dest="start", type=float, default=0.0)
    parser.add_argument("--to", dest="end", type=float, default=math.inf)
    args = parser.parse_args(argv)
    path = args.artifact_dir / "tick_histogram.ndjson"
    lines = [json.loads(l) for l in path.read_text().splitlines() if l.strip()]
    result = percentiles(merge(lines, args.start, args.end))
    result["from_secs"] = args.start
    result["to_secs"] = args.end if math.isfinite(args.end) else -1.0
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

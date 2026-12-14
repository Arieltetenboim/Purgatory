"""Run one gate's discovery suite and reject an empty collection."""
from pathlib import Path
import sys
import unittest

if __name__ == "__main__":
    directory, pattern = sys.argv[1:]
    suite = unittest.defaultTestLoader.discover(str(Path(directory)), pattern=pattern)
    if suite.countTestCases() == 0:
        sys.exit(f"No tests discovered in {directory} for {pattern}")
    sys.exit(0 if unittest.TextTestRunner().run(suite).wasSuccessful() else 1)

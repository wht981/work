"""Standalone entry from a trusted checkout."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from flow.queue import command

if __name__ == "__main__":
    sys.exit(command(sys.argv[1:]))

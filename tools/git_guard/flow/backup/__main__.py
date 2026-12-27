import sys

from . import command

raise SystemExit(command(sys.argv[1:]))

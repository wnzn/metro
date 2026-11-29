"""Copies stdin to stdout with every secret in a capture script's secrets
directory replaced by [redacted], never the raw text.

The secrets are each regular file's stripped text (except the *.hdr header
files, which hold a token another file already has) and, in *.json files,
every string under a "key" field at any depth (the fixture vendors' keys).
Strings shorter than 8 characters are left.

  ... | python3 -I redact.py SECRETS_DIR
"""

import json
import pathlib
import sys


def found(value, field=None):
    if isinstance(value, dict):
        for name, inner in value.items():
            yield from found(inner, name)
    elif isinstance(value, list):
        for inner in value:
            yield from found(inner)
    elif isinstance(value, str) and field == "key":
        yield value


def secrets(directory):
    out = set()
    for path in pathlib.Path(directory).iterdir():
        if not path.is_file() or path.suffix == ".hdr":
            continue
        text = path.read_text(errors="replace")
        out.add(text.strip())
        if path.suffix == ".json":
            try:
                data = json.loads(text)
            except ValueError:
                continue
            out.update(found(data))
    return sorted((s for s in out if len(s) >= 8), key=len, reverse=True)


def main():
    known = secrets(sys.argv[1])
    for line in sys.stdin:
        for s in known:
            line = line.replace(s, "[redacted]")
        sys.stdout.write(line)
        sys.stdout.flush()


if __name__ == "__main__":
    main()

"""Extrai o bitmap de referência do executável público da release 0.0.1."""
import hashlib
import sys
from pathlib import Path

SHA256 = "fbfe2c35ca45232795a3c7aea0313c6b690bb3a474eb96fdd31db9ec527fe7dc"
SIZE = 9_715_907
MAGIC = b"CNPJMIX1"


def extract(data):
    cursor = 0
    while (position := data.find(MAGIC, cursor)) >= 0:
        bitmap = data[position:position + SIZE]
        if len(bitmap) == SIZE and hashlib.sha256(bitmap).hexdigest() == SHA256:
            return bitmap
        cursor = position + len(MAGIC)
    raise ValueError("bitmap de 2026-12 não encontrado no executável da release")


if __name__ == "__main__":
    executable, output = map(Path, sys.argv[1:])
    output.write_bytes(extract(executable.read_bytes()))

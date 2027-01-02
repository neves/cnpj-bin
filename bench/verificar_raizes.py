"""Confere limites, cobertura de raízes e totais dos índices nos dois formatos."""

import argparse
import json
import struct
from itertools import zip_longest
from pathlib import Path

import pyarrow as pa
import pyarrow.parquet as pq

LIMIT = 2_000_000_000
TABLES = ("empresas", "estabelecimentos", "simples", "socios")


def directories(folder, magic):
    manifest = json.loads((folder / "indice.json").read_text())
    if len(list(folder.glob("*.cnpj"))) != len(manifest["limites"]):
        raise ValueError("quantidade incorreta de partes")
    for i, upper in enumerate(manifest["limites"]):
        with (folder / f"{i:04}.cnpj").open("rb") as f:
            if f.read(8) != magic or f.seek(0, 2) > LIMIT:
                raise ValueError("assinatura ou tamanho inválido")
            f.seek(-4, 2)
            (size,) = struct.unpack("<I", f.read(4))
            end = f.seek(-size - 4, 2)
            offsets = f.read(size)
            position = 8
            last = None
            for last, start, length in struct.iter_unpack("<III", offsets):
                if position != start or start + length > end:
                    raise ValueError("índice descontínuo")
                f.seek(start)
                raw, compressed = struct.unpack("<II", f.read(8))
                yield (
                    last,
                    pa.decompress(f.read(compressed), raw, codec="zstd").to_pybytes(),
                )
                position += length
            if position != end or last != upper:
                raise ValueError("fim de parte divergente")


def number(data, offset):
    value = 0
    for shift in range(0, 32, 7):
        byte = data[offset]
        offset += 1
        value |= (byte & 127) << shift
        if byte < 128:
            return value, offset
    raise ValueError("inteiro inválido")


def verify(source, output):
    totals = [0] * 4
    count = 0
    prev = -1
    rows = directories(output / "registro", b"CNPJREG1")
    cols = directories(output / "coluna", b"CNPJCOL1")
    for a, b in zip_longest(rows, cols):
        if a != b:
            raise ValueError("diretórios de bloco divergentes")
        upper, data = a
        offset = 0
        while offset < len(data):
            (root,) = struct.unpack_from("<I", data, offset)
            if root <= prev:
                raise ValueError("raiz repetida ou fora de ordem")
            prev = root
            offset += 4
            count += 1
            for t in range(4):
                n, offset = number(data, offset)
                totals[t] += n
                if t == 1 and n > 1:
                    matrix, offset = number(data, offset)
                    if matrix >= n:
                        raise ValueError("matriz fora da faixa")
            _, offset = number(data, offset)
        if upper != prev:
            raise ValueError("limite incorreto")
    for name, total in zip(TABLES, totals):
        if pq.ParquetFile(source / f"{name}.parquet").metadata.num_rows != total:
            raise ValueError(f"total divergente em {name}")
    print(count, dict(zip(TABLES, totals)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fonte", type=Path)
    parser.add_argument("destino", type=Path)
    args = parser.parse_args()
    verify(args.fonte, args.destino)

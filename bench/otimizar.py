"""Reempacota arquivos CNPJB003 preservando a ordem das linhas e o formato."""

import argparse
import json
import os
import statistics
import struct
import time
from concurrent.futures import ThreadPoolExecutor
from itertools import pairwise
from pathlib import Path

import numpy as np
import pyarrow as pa

HEADER = struct.Struct("<8sQ")
U32 = struct.Struct("<I")
GROUP = struct.Struct("<II")
TABLES = {"estabelecimentos", "socios", "simples"}


def index(file):
    magic, footer = HEADER.unpack(file.read(16))
    if magic != b"CNPJB003":
        raise ValueError("esperado CNPJB003")
    file.seek(footer)
    directory = json.loads(file.read(U32.unpack(file.read(4))[0]))
    records = file.read()
    tables = {}
    for name, (fields, start, count, width) in directory.items():
        item = struct.Struct("<8s8sI" + "I" * width)
        tables[name] = (
            fields,
            list(item.iter_unpack(records[start : start + count * item.size])),
        )
    return tables


def finish(out, tables):
    footer = out.tell()
    directory, records = {}, bytearray()
    for name, (fields, blocks) in tables.items():
        width = len(blocks[0]) - 3 if blocks else 0
        directory[name] = [fields, len(records), len(blocks), width]
        item = struct.Struct("<8s8sI" + "I" * width)
        for block in blocks:
            records.extend(item.pack(*block))
    encoded = json.dumps(directory, separators=(",", ":")).encode()
    out.write(U32.pack(len(encoded)) + encoded + records)
    size = out.tell()
    out.seek(0)
    out.write(HEADER.pack(b"CNPJB003", footer))
    return size


def unpack(frame):
    return pa.decompress(
        frame[4:], U32.unpack_from(frame)[0], codec="zstd"
    ).to_pybytes()


def pack(raw, level):
    codec = pa.Codec("zstd", compression_level=level)
    return U32.pack(len(raw)) + codec.compress(raw).to_pybytes()


def frames(file, block):
    offsets = block[3:]
    data = os.pread(file.fileno(), offsets[-1] - offsets[0], offsets[0])
    return [data[a - offsets[0] : b - offsets[0]] for a, b in pairwise(offsets)]


def roots(path):
    with path.open("rb") as file:
        blocks = index(file)["_raizes_bitmap"][1]
        bitmap = b"".join(unpack(frames(file, block)[0]) for block in blocks)
    return np.flatnonzero(
        np.unpackbits(np.frombuffer(bitmap, dtype="u1"), bitorder="little")
    ).astype("u4")


def groups(raw):
    if raw[0] != 11:
        raise ValueError("coluna sem grupos")
    pos = 1
    while pos < len(raw):
        rows, length = GROUP.unpack_from(raw, pos)
        end = pos + 8 + length
        if not rows or end > len(raw):
            raise ValueError("grupo inválido")
        yield rows, raw[pos:end]
        pos = end


def bounds(group, root_ids):
    rows, length = GROUP.unpack_from(group)
    if group[8] != 10 or length != 5 + 4 * rows:
        raise ValueError("grupo de raízes inválido")
    base = U32.unpack_from(group, 9)[0]
    planes = np.frombuffer(group, dtype="u1", offset=13).reshape(4, rows)
    delta = planes.T.copy().view("<u4").ravel()
    first, last = base + int(delta[0]), base + int(delta.sum())
    if not 1 <= first <= last <= len(root_ids):
        raise ValueError("posição fora do bitmap")
    return tuple(f"{root_ids[i - 1]:08d}".encode() for i in (first, last))


def split(block, columns, factor, root_ids):
    parts = [list(groups(unpack(frame))) for frame in columns]
    counts = [n for n, _ in parts[0]]
    if sum(counts) != block[2] or any([n for n, _ in col] != counts for col in parts):
        raise ValueError("grupos desalinhados")
    for i in range(0, len(counts), factor):
        end = min(i + factor, len(counts))
        lower = bounds(parts[0][i][1], root_ids)[0]
        upper = bounds(parts[0][end - 1][1], root_ids)[1]
        if (i == 0 and lower != block[0]) or (end == len(counts) and upper != block[1]):
            raise ValueError(
                f"índice incompatível com o principal: {lower}, {upper}, {block[:2]}"
            )
        yield (
            (lower, upper, sum(counts[i:end])),
            [b"\x0b" + b"".join(data for _, data in col[i:end]) for col in parts],
        )


def choose(samples, levels):
    # O custo soma os bytes comprimidos e um byte por 20 ns de descompressão.
    def cost(level):
        encoded = [pack(raw, level) for raw in samples]
        elapsed = []
        for _ in range(5):
            start = time.thread_time_ns()
            for frame in encoded:
                unpack(frame)
            elapsed.append(time.thread_time_ns() - start)
        return sum(map(len, encoded)) + statistics.median(elapsed) / 20

    return min(levels, key=cost)


def tune(file, tables, factor, root_ids, levels):
    plan = {}
    for name, (fields, blocks) in tables.items():
        if not blocks:
            continue
        samples = []
        for i in sorted({len(blocks) * n // 6 for n in (1, 3, 5)}):
            block = blocks[i]
            columns = frames(file, block)
            if factor and name in TABLES:
                samples.append(next(split(block, columns, factor, root_ids))[1])
            else:
                samples.append(list(map(unpack, columns)))
        plan[name] = [choose(col, levels) for col in zip(*samples)]
        print(name, dict(zip(fields or ["bitmap"], plan[name])), flush=True)
    return plan


def build(
    source, output, principal, factor, levels, workers, reorder=False, selected=None
):
    if output.exists() or output.is_symlink():
        raise FileExistsError(output)
    root_ids = roots(principal) if factor else None
    partial = output.with_name(output.name + ".partial")
    with source.open("rb") as file:
        tables = index(file)
        if factor and "_anexo" not in tables:
            raise ValueError("apenas o anexo aceita subdivisão")
        if reorder and (factor or "_anexo" not in tables):
            raise ValueError("a reordenação isolada requer um anexo sem --grupos")
        if selected and (factor or reorder or not set(selected) <= tables.keys()):
            raise ValueError(
                "selecione tabelas existentes para recompressão sem subdivisão"
            )
        if not reorder:
            targets = {k: tables[k] for k in selected} if selected else tables
            plan = tune(file, targets, factor, root_ids, levels)
        result = {name: (fields, []) for name, (fields, _) in tables.items()}
        work = sorted(
            (block[3], name, block)
            for name, (_, blocks) in tables.items()
            for block in blocks
        )

        if reorder:
            # A ordenação estável mantém a sequência dos blocos de cada tabela.
            work.sort(
                key=lambda item: (0, item[2][0]) if item[1] in TABLES else (1, b"")
            )

        def convert(item):
            _, name, block = item
            columns = frames(file, block)
            if reorder or (selected and name not in selected):
                return [(block[:3], columns)]
            if factor and name in TABLES:
                return [
                    (
                        key,
                        [
                            pack(raw, level)
                            for raw, level in zip(parts, plan[name], strict=True)
                        ],
                    )
                    for key, parts in split(block, columns, factor, root_ids)
                ]
            return [
                (
                    block[:3],
                    [
                        min(frame, pack(unpack(frame), level), key=len)
                        for frame, level in zip(columns, plan[name], strict=True)
                    ],
                )
            ]

        with partial.open("xb") as out, ThreadPoolExecutor(workers) as pool:
            out.write(bytes(16))
            for i in range(0, len(work), workers * 4):
                batch = work[i : i + workers * 4]
                for (_, name, _), blocks in zip(batch, pool.map(convert, batch)):
                    for key, columns in blocks:
                        offsets = [out.tell()]
                        for frame in columns:
                            out.write(frame)
                            offsets.append(out.tell())
                        result[name][1].append((*key, *offsets))
            size = finish(out, result)
    partial.rename(output)
    print(output, size, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--principal", type=Path)
    parser.add_argument("--grupos", type=int, choices=range(1, 17))
    parser.add_argument("--niveis", nargs="+", type=int, default=[3, 6, 9, 12])
    parser.add_argument("--tabelas", nargs="+")
    parser.add_argument("--so-reordenar", action="store_true")
    parser.add_argument("--threads", type=int, default=4)
    args = parser.parse_args()
    if args.threads < 1:
        parser.error("--threads deve ser positivo")
    if args.grupos and not args.principal:
        parser.error("--grupos requer --principal")
    build(
        args.source,
        args.output,
        args.principal,
        args.grupos,
        args.niveis,
        args.threads,
        args.so_reordenar,
        args.tabelas,
    )

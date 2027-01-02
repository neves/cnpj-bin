"""Compara consultas completas em pares CNPJB003 e diretórios por raiz."""

import argparse
import json
import math
import os
import random
import statistics
import subprocess
import time
from pathlib import Path

import pyarrow.parquet as pq


def keys(source, count):
    rng = random.Random(202612)
    table = pq.ParquetFile(source)
    fields = ["cnpj_basico", "cnpj_ordem", "cnpj_dv"]
    for group in rng.sample(range(table.num_row_groups), count):
        batch = table.read_row_group(group, columns=fields)
        row = rng.randrange(batch.num_rows)
        yield "".join(batch[name][row].as_py() for name in fields)


def query(command, key):
    start = time.perf_counter_ns()
    output = subprocess.check_output([*command, key])
    elapsed = (time.perf_counter_ns() - start) / 1e6
    return json.loads(output)["dados"], elapsed


def compare(executable, pairs, sample, repeats, cold):
    rng = random.Random(42)
    commands = {}
    paths = {}
    for label, principal, annex in pairs:
        if label in commands:
            raise ValueError("nome de variante repetido")
        commands[label] = [executable, "dados", "--principal", principal]
        if annex is None:
            folder = Path(principal)
            paths[label] = [folder / "indice.json", *sorted(folder.glob("*.cnpj"))]
        else:
            commands[label] += ["--anexo", annex]
            paths[label] = [Path(principal), Path(annex)]
    times = {label: [] for label in commands}
    first = {label: [] for label in commands}
    order = list(commands)
    for key in sample:
        rng.shuffle(order)
        reference = None
        for label in order:
            # Aquece os blocos específicos deste CNPJ antes de cronometrar.
            if cold:
                for path in paths[label]:
                    with open(path, "rb") as file:
                        os.posix_fadvise(file.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
            data, elapsed = query(commands[label], key)
            first[label].append(elapsed)
            if reference is None:
                reference = data
            if not data.get("estabelecimentos") or data != reference:
                raise ValueError(f"resultado divergente ou vazio em {label}, {key}")
            for _ in range(repeats):
                data, elapsed = query(commands[label], key)
                if data != reference:
                    raise ValueError(f"resultado instável em {label}, {key}")
                times[label].append(elapsed)
    for label, principal, annex in pairs:
        values = sorted(times[label])
        print(
            json.dumps(
                {
                    "variante": label,
                    "consultas": len(values),
                    "bytes": sum(path.stat().st_size for path in paths[label]),
                    "mediana_ms": statistics.median(values),
                    "p95_ms": values[math.ceil(len(values) * 0.95) - 1],
                    "media_ms": statistics.mean(values),
                    "frio_mediana_ms": statistics.median(first[label])
                    if cold
                    else None,
                    "frio_p95_ms": sorted(first[label])[
                        math.ceil(len(first[label]) * 0.95) - 1
                    ]
                    if cold
                    else None,
                }
            )
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executavel")
    parser.add_argument("estabelecimentos", type=Path)
    parser.add_argument(
        "--par",
        nargs=3,
        metavar=("NOME", "PRINCIPAL", "ANEXO"),
        action="append",
        required=True,
    )
    parser.add_argument(
        "--diretorio", nargs=2, metavar=("NOME", "PASTA"), action="append", default=[]
    )
    parser.add_argument("--amostra", type=int, default=200)
    parser.add_argument("--repeticoes", type=int, default=2)
    parser.add_argument("--frio", action="store_true")
    args = parser.parse_args()
    if args.amostra < 1 or args.repeticoes < 1:
        parser.error("amostra e repetições devem ser positivas")
    compare(
        args.executavel,
        args.par + [(name, path, None) for name, path in args.diretorio],
        keys(args.estabelecimentos, args.amostra),
        args.repeticoes,
        args.frio,
    )

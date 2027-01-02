"""Compara a situação embutida com o Parquet e mede um processo frio por consulta."""
import argparse
import json
import os
import random
import subprocess
import time
from pathlib import Path

import numpy as np
import pyarrow.parquet as pq

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("executavel", type=Path)
parser.add_argument("parquet", type=Path)
parser.add_argument("--original", type=Path)
parser.add_argument("--controle", type=Path, action="append", default=[])
args = parser.parse_args()
rng = random.Random(202612)
table = pq.ParquetFile(args.parquet)
cases = []
for group in rng.sample(range(table.num_row_groups), 100):
    batch = table.read_row_group(group, columns=["cnpj_basico", "cnpj_ordem", "cnpj_dv", "situacao_cadastral"])
    line = rng.randrange(batch.num_rows)
    root, order, dv, status = [col[line].as_py() for col in batch.columns]
    cases.append((root + order + dv, status))
key = cases[0][0]
cases.append((key[:-1] + str((int(key[-1]) + 1) % 10), None))
programs = [(args.executavel.resolve(), False)]
if args.original:
    programs.append((args.original.resolve(), True))
programs.extend((control.resolve(), False) for control in args.controle)
timings = [[] for _ in programs]
for i, (key, status) in enumerate(cases):
    expected = "ausente" if status is None else "ativo" if status == "02" else "inativo"
    for j in range(len(programs)):
        position = (i + j) % len(programs)
        executable, original = programs[position]
        with executable.open("rb") as disk:
            os.posix_fadvise(disk.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
        cmd = [str(executable), key] if original else [str(executable), "situacao", key]
        start = time.perf_counter()
        proc = subprocess.run(cmd, capture_output=True)
        timings[position].append((time.perf_counter() - start) * 1000)
        if original:
            actual = {b"0": "ausente", b"1": "ativo", b"2": "inativo"}.get(proc.stdout.strip())
            assert proc.returncode == int(expected == "ausente")
        else:
            assert proc.returncode == 0
            result = json.loads(proc.stdout)
            assert result["existe"] == (expected != "ausente")
            actual = result["status"]
        if actual != expected:
            raise ValueError(f"Situação divergente para {key}")
for (executable, _), samples in zip(programs, timings, strict=True):
    print(json.dumps({"executavel": executable.name, "consultas": len(samples),
                      "bytes": executable.stat().st_size,
                      "p50_ms": float(np.median(samples)),
                      "p95_ms": float(np.quantile(samples, .95)), "max_ms": max(samples)}, indent=2))

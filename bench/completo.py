"""Compara cada coluna decodificada com o Parquet e mede buscas completas."""
import argparse
from contextlib import ExitStack
from bisect import bisect_right
from itertools import accumulate
import json
import os
import random
import struct
import subprocess
import time
from pathlib import Path

import numpy as np
import pyarrow as pa
import pyarrow.parquet as pq
import pyarrow.compute as pc


def decode(file, start, end, rows):
    file.seek(start)
    size, = struct.unpack("<I", file.read(4))
    payload = memoryview(pa.decompress(file.read(end - start - 4), size, codec="zstd"))
    width = payload[0]
    boundary = 1 + width * rows
    lengths = np.frombuffer(payload[1:boundary], dtype={1: "<u1", 4: "<u4"}[width])
    valid = lengths != np.iinfo(lengths.dtype).max
    offsets = np.empty(rows + 1, dtype="<i4")
    offsets[0] = 0
    np.cumsum(np.where(valid, lengths, 0), out=offsets[1:])
    if offsets[-1] != len(payload) - boundary:
        raise ValueError("Tamanho dos textos inválido")
    return pa.Array.from_buffers(pa.string(), rows, [
        pa.py_buffer(np.packbits(valid, bitorder="little")),
        pa.py_buffer(offsets),
        pa.py_buffer(payload[boundary:]),
    ])


def verify(source, archive):
    with archive.open("rb") as file:
        magic, footer = struct.unpack("<8sQ", file.read(16))
        if magic != b"CNPJB001":
            raise ValueError("Assinatura inválida")
        file.seek(footer)
        manifest = json.load(file)
        annex_parquet = pq.ParquetFile(source / "estabelecimentos-anexo.parquet")
        expected = {path.stem for path in source.glob("*.parquet")} - {"estabelecimentos-anexo"}
        if set(manifest) != expected:
            raise ValueError("Tabelas divergentes")
        for name, (fields, blocks) in manifest.items():
            table = pq.ParquetFile(source / (name + ".parquet"))
            position = 0
            for group in range(table.num_row_groups):
                batch = table.read_row_group(group).combine_chunks()
                if name == "estabelecimentos":
                    extra = annex.read_row_group(group).combine_chunks()
                    for field, column in zip(extra.column_names, extra.columns):
                        batch = batch.append_column(field, column)
                if fields != batch.column_names:
                    raise ValueError(f"Colunas divergentes em {name}")
                start = 0
                while start < batch.num_rows:
                    lower, upper, rows, offsets = blocks[position]
                    if not 0 < rows <= batch.num_rows - start:
                        raise ValueError(f"Contagem inválida em {name}, bloco {position}")
                    original = batch.slice(start, rows)
                    if fields[0] == "cnpj_basico":
                        keys = original.column(0)
                        if (lower, upper) != (keys[0].as_py(), keys[-1].as_py()):
                            raise ValueError(f"Índice divergente em {name}, bloco {position}")
                    for index, field in enumerate(fields):
                        restored = decode(file, offsets[index], offsets[index + 1], rows)
                        if not restored.equals(original.column(index).chunk(0)):
                            raise ValueError(f"Divergência em {name}.{field}, bloco {position}")
                    position += 1
                    start += rows
            if position != len(blocks):
                raise ValueError(f"Blocos excedentes em {name}")
            print(f"{name}: {table.metadata.num_rows} linhas conferidas", flush=True)


def benchmark(source, archive, executable, cold=False, exceptions=None, compare=None, projection=False, annex=None, settle=0, variants=(), cold_executable=False, data_mode=False, reference_reader=None):
    rng = random.Random(202612)
    source_table = pq.ParquetFile(source / "estabelecimentos.parquet")
    selected = rng.sample(range(source_table.num_row_groups), 200)
    keys = []
    expected = {}
    annex_parquet = pq.ParquetFile(source / "estabelecimentos-anexo.parquet")
    def add_key(group, index=None):
        block = source_table.read_row_group(
            group, columns=["cnpj_basico", "cnpj_ordem", "cnpj_dv", "uf"])
        if index is None:
            index = rng.randrange(block.num_rows)
        key = "".join(column[index].as_py() for column in block.columns[:3])
        keys.append(key)
        city = annex_parquet.read_row_group(group, columns=["municipio"]).column(0)[index].as_py()
        expected[key] = (block.column(3)[index].as_py(), city)

    for group in selected:
        add_key(group)
    if exceptions:
        positions = pq.read_table(exceptions, columns=["linha"])["linha"].to_pylist()
        limits = [0, *accumulate(source_table.metadata.row_group(i).num_rows
                                  for i in range(source_table.num_row_groups))]
        for position in rng.sample(positions, 10):
            group = bisect_right(limits, position) - 1
            add_key(group, position - limits[group])
    # Esta ordem aparece no estudo do SQLite. Confira a presença na fonte
    # consultada antes de usar o caso alfanumérico como teste do binário.
    alpha = "00000000E08G12"
    keys.append(alpha)
    alpha_present = False
    for batch in source_table.iter_batches(columns=["cnpj_basico", "cnpj_ordem", "cnpj_dv"]):
        matches = batch.filter(pc.equal(batch.column(1), alpha[8:12]))
        alpha_present |= any(row["cnpj_basico"] + row["cnpj_dv"] == alpha[:8] + alpha[12:]
                             for row in matches.to_pylist())
    executables = [executable, *variants]
    commands = [[str(program.resolve()), str(archive)] for program in executables]
    if data_mode:
        for command in commands:
            command[1:1] = ["dados", "--principal"]
    if annex is not None:
        for command in commands:
            command += ["--anexo", str(annex)]
    if settle:
        time.sleep(settle)
    timed = [[] for _ in commands]
    outputs = [[] for _ in commands]
    if cold:
        with ExitStack() as stack:
            paths = [archive] + ([annex] if annex else [])
            files = [stack.enter_context(path.open("rb")) for path in paths]
            binaries = ([stack.enter_context(path.open("rb")) for path in executables]
                        if cold_executable else [])
            for i, key in enumerate(keys):
                for j in range(len(commands)):
                    variant = (i + j) % len(commands)
                    for file in files + ([binaries[variant]] if binaries else []):
                        os.posix_fadvise(file.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
                    start = time.perf_counter()
                    process = subprocess.run(commands[variant] + [key], capture_output=True, check=True)
                    timed[variant].append((time.perf_counter() - start) * 1000)
                    outputs[variant].append(process.stdout)
    else:
        for i, command in enumerate(commands):
            start = time.perf_counter()
            subprocess.run(command + [keys[0]], capture_output=True, check=True)
            timed[i].append((time.perf_counter() - start) * 1000)
            outputs[i] = subprocess.run(command + keys, capture_output=True, check=True).stdout.splitlines()
    baseline = (subprocess.run([str(reference_reader.resolve()) if reference_reader else commands[0][0], str(compare), *keys],
                              capture_output=True, check=True).stdout.splitlines() if compare else None)
    for program, results, process_times in zip(executables, outputs, timed, strict=True):
        summarize_benchmark(archive, annex, program, keys, results, process_times,
                            baseline, projection, expected, alpha, alpha_present)


def summarize_benchmark(archive, annex, executable, keys, results, process_times,
                        baseline, projection, expected, alpha, alpha_present):
    if len(results) != len(keys):
        raise ValueError("Número de resultados divergente")
    if baseline is not None:
        for key, original, resized in zip(keys, baseline, results, strict=True):
            reference = json.loads(original)["dados"]
            actual = json.loads(resized)["dados"]
            if projection:
                reference = {
                    table: [{field: row[field] for field in fields} for row, fields in
                            zip(reference[table], actual_rows, strict=True)]
                    for table, actual_rows in actual.items()
                }
            if reference != actual:
                raise ValueError(f"Consulta diverge do contêiner de referência: {key}")
    times = []
    for key, line in zip(keys, results):
        result = json.loads(line)
        found = any(row["cnpj_basico"] + row["cnpj_ordem"] + row["cnpj_dv"] == key
                    for row in result["dados"]["estabelecimentos"])
        if found != (key != alpha or alpha_present):
            raise ValueError(f"Presença divergente para {key}")
        if key in expected:
            matching = [row for row in result["dados"]["estabelecimentos"]
                        if row["cnpj_basico"] + row["cnpj_ordem"] + row["cnpj_dv"] == key]
            if not any((row.get("uf"), row.get("municipio")) == expected[key] for row in matching):
                raise ValueError(f"UF/município divergentes para {key}")
        times.append(result["consulta_ms"])
    print(json.dumps({
        "executavel": executable.name,
        "bytes_executavel": executable.stat().st_size,
        "bytes": archive.stat().st_size,
        "bytes_anexo": annex.stat().st_size if annex else None,
        "consultas": len(times),
        "p50_ms": float(np.median(times)),
        "p95_ms": float(np.quantile(times, .95)),
        "max_ms": max(times),
        "primeiro_processo_ms": process_times[0],
        "p95_processo_ms": float(np.quantile(process_times, .95)),
        "max_processo_ms": max(process_times),
        "processos_abaixo_50_ms": sum(value < 50 for value in process_times),
        "processos_medidos": len(process_times),
        "indices_acima_50_ms": [i for i, value in enumerate(process_times) if value >= 50],
    }, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("origem", type=Path)
    parser.add_argument("arquivo", type=Path)
    parser.add_argument("--buscar", type=Path)
    parser.add_argument("--variante", type=Path, action="append", default=[])
    parser.add_argument("--esfriar-executavel", action="store_true")
    parser.add_argument("--modo-dados", action="store_true")
    parser.add_argument("--leitor-referencia", type=Path)
    parser.add_argument("--anexo", type=Path)
    parser.add_argument("--cache-frio", action="store_true")
    parser.add_argument("--estabilizar", type=float, default=0,
                        help="Pausa em segundos após ler os Parquets de referência")
    parser.add_argument("--comparar", type=Path)
    parser.add_argument("--comparar-projecao", action="store_true")
    parser.add_argument("--excecoes", type=Path)
    args = parser.parse_args()
    if args.buscar:
        benchmark(args.origem, args.arquivo, args.buscar, args.cache_frio, args.excecoes, args.comparar, args.comparar_projecao, args.anexo, args.estabilizar, args.variante, args.esfriar_executavel, args.modo_dados, args.leitor_referencia)
    else:
        verify(args.origem, args.arquivo)

"""Envia lotes de colunas UTF-8 para o gerador Rust sem materializar linhas Python."""

import json
import struct
import sys
from pathlib import Path

import pyarrow.compute as pc
import pyarrow.parquet as pq


def batches(folder, name, batch_size):
    def read(table):
        file = pq.ParquetFile(folder / f"{table}.parquet", pre_buffer=False)
        # Libere cada grupo antes de avançar para o próximo Parquet.
        for group in range(file.num_row_groups):
            yield from file.iter_batches(
                batch_size=batch_size, row_groups=[group], use_threads=False
            )

    if name == "estabelecimentos":
        for base, extra in zip(read(name), read("estabelecimentos-anexo"), strict=True):
            if base.num_rows != extra.num_rows:
                raise ValueError("estabelecimentos desalinhados")
            yield base.schema.names + extra.schema.names, base.columns + extra.columns
    else:
        for batch in read(name):
            yield batch.schema.names, batch.columns


def send(folder, name, out, full=False):
    for i, (fields, columns) in enumerate(batches(folder, name, 131072 if full else 32768)):
        if not i:
            if not full and fields[0] != "cnpj_basico":
                raise ValueError("raiz ausente")
            out.write(json.dumps(fields if full else fields[1:]).encode() + b"\n")
        out.write(struct.pack("<I", len(columns[0])))
        for col in columns:
            if col.offset or str(col.type) != "string":
                raise ValueError("esperada coluna de texto sem deslocamento")
            _, offsets, payload = col.buffers()
            size = (len(col) + 1) * 4
            end = struct.unpack_from("<I", offsets, size - 4)[0]
            out.write(memoryview(offsets)[:size])
            out.write(memoryview(payload)[:end])
            out.write(
                memoryview(pc.cast(pc.is_null(col), "uint8").buffers()[1])[: len(col)]
            )
    out.write(struct.pack("<I", 0))


if __name__ == "__main__":
    send(Path(sys.argv[1]), sys.argv[2], sys.stdout.buffer, "--todas" in sys.argv)

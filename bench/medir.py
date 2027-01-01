#!/usr/bin/env python3
"""Mede latência de ponta a ponta e pico de RSS no Linux."""
import argparse
import json
import math
import os
from pathlib import Path
import statistics
import time


def medir(binario, dados, cnpj):
    ambiente = dict(os.environ, CNPJ_DATA_PATH=str(dados))
    with open(os.devnull, "wb") as nulo:
        inicio = time.perf_counter_ns()
        pid = os.posix_spawn(
            binario, [binario, cnpj], ambiente,
            file_actions=[(os.POSIX_SPAWN_DUP2, nulo.fileno(), 1)],
        )
        _, status, uso = os.wait4(pid, 0)
        duracao = (time.perf_counter_ns() - inicio) / 1_000_000
    if status != 0:
        raise RuntimeError(f"{cnpj}: código de saída {os.waitstatus_to_exitcode(status)}")
    return duracao, uso.ru_maxrss


def resumo(amostras):
    tempos, memoria = map(sorted, zip(*amostras))
    return {
        "consultas": len(tempos),
        "media_ms": statistics.mean(tempos),
        "mediana_ms": statistics.median(tempos),
        "p95_ms": tempos[math.ceil(len(tempos) * .95) - 1],
        "maximo_ms": max(tempos),
        "consultas_abaixo_100_ms": sum(tempo < 100 for tempo in tempos),
        "rss_mediana_kib": statistics.median(memoria),
        "rss_maximo_kib": max(memoria),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binario", type=Path)
    parser.add_argument("--dados", type=Path, default=Path("tmp/data"))
    parser.add_argument("--rodadas", type=int, default=3)
    args = parser.parse_args()
    binario = args.binario.resolve()
    arquivos = sorted(args.dados.glob("*.parquet"))
    cnpjs = Path(__file__).with_name("cnpjs.txt").read_text().split()
    frio, quente = [], []
    for _ in range(args.rodadas):
        for cnpj in cnpjs:
            for arquivo in [binario, *arquivos]:
                with arquivo.open("rb") as handle:
                    os.posix_fadvise(handle.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
            frio.append(medir(binario, args.dados.resolve(), cnpj))
            quente.append(medir(binario, args.dados.resolve(), cnpj))
    print(json.dumps({
        "binario_bytes": binario.stat().st_size,
        "cache_frio": resumo(frio),
        "cache_quente": resumo(quente),
    }, indent=2))


if __name__ == "__main__":
    main()
